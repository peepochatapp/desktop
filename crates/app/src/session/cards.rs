use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Utc};
use futures::{FutureExt, future::Shared};
use gpui_kit::{App, Context, Task};
use peepochat_twitch::auth::scopes::SCOPE_READ_FOLLOWERS;
use peepochat_twitch::helix::ChannelFollowersPage;
use peepochat_twitch::ivr::{self, IvrError, IvrSubage, IvrUserProfile};

use super::{AuthState, Room, Session};
use crate::runtime;

type Lookup<T> = Shared<Task<Option<Arc<T>>>>;

#[derive(Default)]
pub(super) struct CardCache {
    profiles: HashMap<String, (Instant, Lookup<IvrUserProfile>)>,
    subscriptions: HashMap<(String, String), (Instant, Lookup<IvrSubage>)>,
}

fn lookup<K: Eq + Hash, T: Send + Sync + 'static>(
    cache: &mut HashMap<K, (Instant, Lookup<T>)>,
    key: K,
    request: impl Future<Output = Result<Option<T>, IvrError>> + Send + 'static,
    cx: &mut App,
) -> Lookup<T> {
    let now = Instant::now();
    cache.retain(|_, (expires, _)| *expires > now);
    let (_, task) = cache.entry(key).or_insert_with(|| {
        let job = runtime::spawn(request);
        let task = cx.spawn(async move |_| match job.await {
            Ok(Ok(result)) => result.map(Arc::new),
            Ok(Err(error)) => {
                tracing::debug!(%error, "IVR lookup failed");
                None
            }
            Err(error) => {
                tracing::warn!(%error, "IVR task failed");
                None
            }
        });
        (now + ivr::IVR_SUBAGE_CACHE_TTL, task.shared())
    });
    task.clone()
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FollowKey {
    generation: u64,
    broadcaster_id: String,
    user_id: String,
}

impl Session {
    pub(crate) fn card_follow_lookup(
        &self,
        room: &Room,
        user_id: &str,
    ) -> Option<(
        FollowKey,
        impl Future<Output = Option<DateTime<Utc>>> + use<>,
    )> {
        let account = self.account()?;
        let broadcaster_id = room.room_id.as_deref()?;
        if !self.config().chat.user_card.info_cards_enabled
            || self.auth != AuthState::Active
            || broadcaster_id.is_empty()
            || user_id.is_empty()
            || user_id == broadcaster_id
            || !(account.id == broadcaster_id || room.can_moderate())
            || !account
                .scopes
                .iter()
                .any(|scope| scope == SCOPE_READ_FOLLOWERS)
        {
            return None;
        }
        let helix = self.helix.clone()?;
        let key = FollowKey {
            generation: self.auth_generation,
            broadcaster_id: broadcaster_id.into(),
            user_id: user_id.into(),
        };
        let request = key.clone();
        Some((key, async move {
            let response = helix
                .get_channel_followers(&request.broadcaster_id, Some(&request.user_id), None, None)
                .await;
            match response {
                Ok(page) => follow_date(page, &request.user_id),
                Err(error) => {
                    tracing::debug!(%error, "Failed to load follow date");
                    None
                }
            }
        }))
    }

    pub fn card_profile(&mut self, login: &str, cx: &mut Context<Self>) -> Lookup<IvrUserProfile> {
        let Some(cache) = self.card_cache.as_mut() else {
            return Task::ready(None).shared();
        };
        let login = ivr::normalize_ivr_login(login);
        lookup(
            &mut cache.profiles,
            login.clone(),
            async move { ivr::fetch_user_profile(&runtime::http(), &login).await },
            cx,
        )
    }

    pub fn card_subscription(
        &mut self,
        login: &str,
        channel: &str,
        cx: &mut Context<Self>,
    ) -> Lookup<IvrSubage> {
        let Some(cache) = self.card_cache.as_mut() else {
            return Task::ready(None).shared();
        };
        let key = (
            ivr::normalize_ivr_login(login),
            ivr::normalize_ivr_login(channel),
        );
        lookup(
            &mut cache.subscriptions,
            key.clone(),
            async move { ivr::fetch_subage(&runtime::http(), &key.0, &key.1).await },
            cx,
        )
    }
}

fn follow_date(page: ChannelFollowersPage, user_id: &str) -> Option<DateTime<Utc>> {
    page.followers
        .into_iter()
        .find(|entry| entry.user_id == user_id)
        .and_then(|entry| entry.followed_at.parse().ok())
        .filter(|at| *at <= Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_model::SelfChatState;
    use peepochat_twitch::helix::{HelixClient, parse_channel_followers_page};

    #[test]
    fn only_explicit_matching_followers_have_a_date() {
        for (body, expected) in [
            (r#"{"total":154,"data":[]}"#, None),
            (
                r#"{"total":1,"data":[{"user_id":"2","user_login":"bob","user_name":"Bob","followed_at":"2022-04-01T12:00:00Z"}]}"#,
                None,
            ),
            (
                r#"{"total":1,"data":[{"user_id":"1","user_login":"alice","user_name":"Alice","followed_at":"invalid"}]}"#,
                None,
            ),
            (
                r#"{"total":1,"data":[{"user_id":"1","user_login":"alice","user_name":"Alice","followed_at":"2022-04-01T12:00:00Z"}]}"#,
                Some("2022-04-01T12:00:00Z".parse().unwrap()),
            ),
        ] {
            let page = parse_channel_followers_page(body.as_bytes()).unwrap();
            assert_eq!(follow_date(page, "1"), expected);
        }
    }

    #[gpui_kit::test]
    fn follower_lookup_requires_active_scoped_channel_privileges(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = peepochat_config::ops::set_active_channel(&Default::default(), "channel");
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        session.update(cx, |session, cx| {
            session.mock_broadcaster("channel", cx);
            let mut room = Room::new("channel".into(), 100);
            room.room_id = Some(session.account().unwrap().id.clone());
            session.helix = Some(HelixClient::new(runtime::http(), "test", None));
            session.auth = AuthState::Active;
            assert!(session.card_follow_lookup(&room, "100").is_none());
            session
                .config
                .twitch
                .account
                .as_mut()
                .unwrap()
                .scopes
                .push(SCOPE_READ_FOLLOWERS.into());
            assert!(session.card_follow_lookup(&room, "100").is_some());
            assert!(session.card_follow_lookup(&room, "1").is_none());
            room.room_id = Some("2".into());
            assert!(session.card_follow_lookup(&room, "100").is_none());
            room.self_state = Some(SelfChatState {
                channel: room.login.clone(),
                room_id: room.room_id.clone(),
                display_name: "Viewer".into(),
                badges: Vec::new(),
                color: None,
                is_moderator: true,
                is_broadcaster: false,
                is_subscriber: false,
                is_vip: false,
            });
            assert!(session.card_follow_lookup(&room, "100").is_some());
            session.auth = AuthState::Expired;
            assert!(session.card_follow_lookup(&room, "100").is_none());
        });
    }
}
