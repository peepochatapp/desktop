use std::sync::Arc;

use chrono::Utc;
use gpui_kit::{AsyncApp, Context, Task, WeakEntity};
use peepochat_emotes::providers::SevenTvRoomBinding;
use peepochat_emotes::seventv::{
    EventClient, EventClientOptions, SevenTvEvent, SevenTvLiveUpdateNotice,
    SevenTvLiveUpdateResult, SevenTvRoomSubscriptionManager, apply_emote_set_update,
    apply_user_emote_set_change, refresh_rooms,
};
use peepochat_irc::parse::empty_system_message;
use peepochat_model::{SystemEventKind, SystemLevel};

use super::Session;
use crate::runtime;

#[derive(Default)]
pub(super) struct SevenTvLive {
    client: Option<EventClient>,
    events_task: Option<Task<()>>,
    subscriptions: SevenTvRoomSubscriptionManager,
    next_notice_id: u64,
}

impl Session {
    pub(super) fn sync_seventv_live(&mut self, cx: &mut Context<Self>) {
        let emotes = &self.config.chat.emotes;
        let enabled = emotes.seventv_enabled && emotes.live_emote_updates_enabled;
        let rooms: Vec<(String, Option<SevenTvRoomBinding>)> = self
            .rooms
            .iter()
            .filter_map(|(login, room)| {
                let room_id = room.read(cx).room_id.clone()?;
                let binding = self
                    .room_assets
                    .get(login)
                    .and_then(|assets| assets.third_party.as_ref())
                    .and_then(|emotes| emotes.seventv_binding.clone());
                Some((room_id, binding))
            })
            .collect();
        let diff = self.seventv_live.subscriptions.set_enabled(enabled, &rooms);
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        if self.seventv_live.client.is_none() && diff.has_subscriptions() {
            self.start_seventv_live(cx);
        }
        if let Some(client) = &self.seventv_live.client {
            diff.apply_to(client);
        }
    }

    fn start_seventv_live(&mut self, cx: &mut Context<Self>) {
        let (client, events) = {
            let _guard = runtime::handle().enter();
            EventClient::spawn(EventClientOptions::default())
        };
        self.seventv_live.client = Some(client);
        self.seventv_live.events_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                while let Ok(event) = events.recv().await {
                    if this
                        .update(cx, |session, cx| session.handle_seventv_event(event, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            },
        ));
    }

    fn handle_seventv_event(&mut self, event: SevenTvEvent, cx: &mut Context<Self>) {
        if !self.seventv_live.subscriptions.is_enabled() {
            return;
        }
        let show_unlisted = self.config.chat.emotes.show_unlisted_emotes;
        match event {
            SevenTvEvent::EmoteSetUpdate(event) => {
                let result = apply_emote_set_update(&self.emote_service, &event, show_unlisted);
                self.apply_seventv_update(result, cx);
            }
            SevenTvEvent::UserEmoteSetChange(event) => {
                let service = self.emote_service.clone();
                self.spawn_seventv_update(
                    async move { apply_user_emote_set_change(&service, &event, show_unlisted).await },
                    cx,
                );
            }
            SevenTvEvent::UpdatesMissed => {
                let room_ids: Vec<String> = self
                    .rooms
                    .values()
                    .filter_map(|room| room.read(cx).room_id.clone())
                    .collect();
                let service = self.emote_service.clone();
                self.spawn_seventv_update(
                    async move {
                        SevenTvLiveUpdateResult {
                            updated_rooms: refresh_rooms(&service, room_ids).await,
                            notices: Vec::new(),
                        }
                    },
                    cx,
                );
            }
        }
    }

    fn spawn_seventv_update(
        &self,
        update: impl Future<Output = SevenTvLiveUpdateResult> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            match runtime::spawn(update).await {
                Ok(result) => {
                    let _ = this.update(cx, |session, cx| session.apply_seventv_update(result, cx));
                }
                Err(error) => tracing::warn!(%error, "7TV live update task failed"),
            }
        })
        .detach();
    }

    fn apply_seventv_update(&mut self, result: SevenTvLiveUpdateResult, cx: &mut Context<Self>) {
        for room_id in &result.updated_rooms {
            for login in self.logins_for_room_id(room_id, cx) {
                self.pull_seventv_room_emotes(&login, cx);
                self.rebuild_room_catalog(&login, cx);
            }
        }
        for notice in result.notices {
            self.push_seventv_notice(notice, cx);
        }
        self.sync_seventv_live(cx);
    }

    pub(super) fn pull_seventv_room_emotes(&mut self, login: &str, cx: &Context<Self>) {
        let Some(room_id) = self
            .rooms
            .get(login)
            .and_then(|room| room.read(cx).room_id.clone())
        else {
            return;
        };
        let emotes = &self.config.chat.emotes;
        if !emotes.seventv_enabled {
            return;
        }
        let Some(current) = self
            .emote_service
            .room_seventv_emotes(&room_id, emotes.show_unlisted_emotes)
        else {
            return;
        };
        let Some(third_party) = self
            .room_assets
            .get_mut(login)
            .and_then(|assets| assets.third_party.as_mut())
        else {
            return;
        };
        let third_party = Arc::make_mut(third_party);
        third_party.seventv.emotes = current;
        third_party.seventv_binding = self.emote_service.get_seventv_room_binding(&room_id);
    }

    fn push_seventv_notice(&mut self, notice: SevenTvLiveUpdateNotice, cx: &mut Context<Self>) {
        for login in self.logins_for_room_id(&notice.room_id, cx) {
            let Some(room) = self.rooms.get(&login).cloned() else {
                continue;
            };
            let now = Utc::now();
            let id = format!(
                "{login}:7tv:{}:{}",
                now.timestamp_millis(),
                self.seventv_live.next_notice_id
            );
            self.seventv_live.next_notice_id = self.seventv_live.next_notice_id.wrapping_add(1);
            let message = empty_system_message(
                id,
                Some(login),
                Some(notice.room_id.clone()),
                notice.text.clone(),
                now,
                SystemEventKind::Status,
                SystemLevel::Info,
            );
            room.update(cx, |room, cx| room.push_system(message, cx));
        }
    }

    fn logins_for_room_id(&self, room_id: &str, cx: &Context<Self>) -> Vec<String> {
        self.rooms
            .iter()
            .filter(|(_, room)| room.read(cx).room_id.as_deref() == Some(room_id))
            .map(|(login, _)| login.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{Entity, TestAppContext};
    use peepochat_config::create_default_config;
    use peepochat_emotes::providers::{
        BoxFuture, HttpResponse, HttpTransport, ProviderError, RoomEmotes, SevenTvActiveEmote,
        ThirdPartyEmoteFetchOptions, ThirdPartyEmoteService,
    };
    use peepochat_emotes::seventv::{
        SevenTvEmoteSetUpdateEvent, SevenTvEvent, SevenTvRemovedEmote,
    };
    use peepochat_model::{TimelineEntry, TimelineItem};

    use super::Session;
    use crate::runtime;

    struct Stub;

    impl HttpTransport for Stub {
        fn get(&self, url: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            Box::pin(async move {
                let id = url.rsplit('/').next().unwrap_or_default().to_owned();
                Ok(if url.contains("7tv.io/v3/users/twitch/") {
                    HttpResponse {
                        status: 200,
                        body: format!(
                            r#"{{"user":{{"id":"user-{id}","connections":[{{"platform":"TWITCH","id":"{id}"}}]}},"emote_set":{{"id":"set-{id}","emotes":[]}}}}"#
                        ),
                    }
                } else {
                    HttpResponse {
                        status: 404,
                        body: String::new(),
                    }
                })
            })
        }
    }

    fn load(service: &ThirdPartyEmoteService, room_id: &'static str) -> RoomEmotes {
        let service = service.clone();
        futures::executor::block_on(runtime::spawn(async move {
            service
                .load_room(room_id, &ThirdPartyEmoteFetchOptions::default())
                .await
        }))
        .unwrap()
    }

    fn fixture(dir: &std::path::Path, cx: &mut TestAppContext) -> Entity<Session> {
        runtime::init().unwrap();
        let mut config = create_default_config();
        config.twitch.channels = vec![
            peepochat_config::create_twitch_channel("alpha", None, None),
            peepochat_config::create_twitch_channel("beta", None, None),
        ];
        let session = cx.update(|cx| Session::offline(dir.into(), config, cx));
        let service = ThirdPartyEmoteService::with_transport(Arc::new(Stub));
        session.update(cx, |session, cx| {
            session.emote_service = service.clone();
            for (login, room_id) in [("alpha", "100"), ("beta", "200")] {
                session
                    .room(login)
                    .unwrap()
                    .update(cx, |room, _| room.room_id = Some(room_id.into()));
                session
                    .room_assets
                    .entry(login.into())
                    .or_default()
                    .third_party = Some(Arc::new(load(&service, room_id)));
            }
            session.sync_seventv_live(cx);
        });
        session
    }

    fn emote(id: &str, name: &str) -> SevenTvActiveEmote {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "data": {
                "host": { "url": format!("//cdn.7tv.app/emote/{id}"), "files": [{ "name": "1x.webp" }] }
            }
        }))
        .unwrap()
    }

    fn update(
        set: &str,
        added: Vec<SevenTvActiveEmote>,
        removed: Vec<SevenTvRemovedEmote>,
    ) -> SevenTvEvent {
        SevenTvEvent::EmoteSetUpdate(SevenTvEmoteSetUpdateEvent {
            emote_set_id: set.into(),
            actor_name: "SomeLongModeratorName".into(),
            added,
            removed,
            renamed: Vec::new(),
        })
    }

    fn system_texts(session: &Session, login: &str, cx: &gpui_kit::App) -> Vec<String> {
        session
            .room(login)
            .unwrap()
            .read(cx)
            .timeline
            .items()
            .iter()
            .filter_map(|item: &TimelineItem| match &item.entry {
                TimelineEntry::System(message) => Some(message.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[gpui_kit::test]
    fn live_updates_change_the_catalog_and_post_every_notice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = fixture(dir.path(), cx);
        session.update(cx, |session, cx| {
            let has = |session: &Session, login: &str, code: &str, cx: &gpui_kit::App| {
                session
                    .room(login)
                    .unwrap()
                    .read(cx)
                    .catalog
                    .get_third_party(code)
                    .is_some()
            };
            session.handle_seventv_event(
                update(
                    "set-100",
                    vec![emote("e1", "PeepoOne"), emote("e2", "PeepoTwo")],
                    Vec::new(),
                ),
                cx,
            );
            assert!(has(session, "alpha", "PeepoOne", cx));
            assert!(has(session, "alpha", "PeepoTwo", cx));
            assert!(!has(session, "beta", "PeepoOne", cx));

            session.handle_seventv_event(
                update(
                    "set-100",
                    Vec::new(),
                    vec![SevenTvRemovedEmote {
                        id: "e1".into(),
                        name: "PeepoOne".into(),
                    }],
                ),
                cx,
            );
            assert!(!has(session, "alpha", "PeepoOne", cx));
            assert_eq!(
                system_texts(session, "alpha", cx),
                vec![
                    "SomeLongModeratorName added 7TV emote PeepoOne",
                    "SomeLongModeratorName added 7TV emote PeepoTwo",
                    "SomeLongModeratorName removed 7TV emote PeepoOne",
                ]
            );
            assert!(system_texts(session, "beta", cx).is_empty());
        });
    }

    #[gpui_kit::test]
    fn subscriptions_follow_the_setting_and_the_open_channels(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = fixture(dir.path(), cx);
        session.update(cx, |session, cx| {
            let count =
                |session: &Session| session.seventv_live.subscriptions.subscribed_room_count();
            assert_eq!(count(session), 2);
            session.update_config(cx, |config| {
                let mut next = config.clone();
                next.twitch
                    .channels
                    .retain(|channel| channel.login != "beta");
                next
            });
            assert_eq!(count(session), 1);
            session.update_config(cx, |config| {
                let mut next = config.clone();
                next.chat.emotes.live_emote_updates_enabled = false;
                next
            });
            assert_eq!(count(session), 0);
            session.handle_seventv_event(
                update("set-100", vec![emote("e1", "PeepoOne")], Vec::new()),
                cx,
            );
            assert!(system_texts(session, "alpha", cx).is_empty());
        });
    }

    #[gpui_kit::test]
    fn reloading_one_channel_keeps_live_updates_working_in_the_others(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = fixture(dir.path(), cx);
        session.update(cx, |session, cx| {
            session.reload_room_emotes("alpha", cx);
            session.handle_seventv_event(
                update("set-200", vec![emote("e1", "PeepoOne")], Vec::new()),
                cx,
            );
            assert_eq!(system_texts(session, "beta", cx).len(), 1);
        });
    }
}
