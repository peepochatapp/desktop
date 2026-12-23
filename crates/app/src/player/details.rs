use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use gpui_kit::{
    Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder, px, relative,
};
use peepochat_model::{Timestamp, TwitchUser};

use crate::chat::pane::{channel_avatar, format_stream_uptime};
use crate::chat::row::lucide;
use crate::session::{Room, Session, SessionEvent};
use crate::theme::ActivePalette;
use crate::ui::text::{ShadcnRadius, TailwindText};

const UPTIME_INTERVAL: Duration = Duration::from_secs(1);

enum Profile {
    Loading,
    Loaded(Arc<TwitchUser>),
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Content {
    display_name: String,
    avatar: Option<String>,
    description: String,
    title: String,
    category: String,
    viewers: Option<String>,
    uptime: Option<String>,
}

pub struct PlayerDetails {
    login: String,
    session: Entity<Session>,
    room: Option<(Entity<Room>, Subscription)>,
    profile: Profile,
    profile_task: Task<()>,
    content: Content,
    _uptime_task: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl PlayerDetails {
    pub fn new(login: String, session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(&session, |details, _, cx| {
                details.sync_room(cx);
                details.refresh(cx);
            }),
            cx.subscribe(&session, |details, _, event: &SessionEvent, cx| {
                if matches!(event, SessionEvent::AuthChanged)
                    && !matches!(details.profile, Profile::Loaded(_))
                {
                    details.load_profile(cx);
                }
            }),
        ];
        let uptime_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(UPTIME_INTERVAL).await;
                if this.update(cx, |details, cx| details.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut details = Self {
            login,
            session,
            room: None,
            profile: Profile::Loading,
            profile_task: Task::ready(()),
            content: Content::default(),
            _uptime_task: uptime_task,
            _subscriptions: subscriptions,
        };
        details.sync_room(cx);
        details.load_profile(cx);
        details
    }

    pub fn login(&self) -> &str {
        &self.login
    }

    fn sync_room(&mut self, cx: &mut Context<Self>) {
        let room = self.session.read(cx).room(&self.login);
        if room.as_ref() == self.room.as_ref().map(|(room, _)| room) {
            return;
        }
        self.room = room.map(|room| {
            let subscription = cx.observe(&room, |details, _, cx| details.refresh(cx));
            (room, subscription)
        });
    }

    fn load_profile(&mut self, cx: &mut Context<Self>) {
        self.profile = Profile::Loading;
        let lookup = self
            .session
            .update(cx, |session, cx| session.fetch_user(&self.login, cx));
        self.profile_task = cx.spawn(async move |this, cx| {
            let profile = lookup.await.map_or(Profile::Failed, Profile::Loaded);
            let _ = this.update(cx, |details, cx| {
                details.profile = profile;
                details.refresh(cx);
            });
        });
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let content = self.current_content(Utc::now(), cx);
        if content != self.content {
            self.content = content;
            cx.notify();
        }
    }

    fn current_content(&self, now: Timestamp, cx: &Context<Self>) -> Content {
        let user = match &self.profile {
            Profile::Loaded(user) => Some(user),
            Profile::Loading | Profile::Failed => None,
        };
        let channel = self
            .session
            .read(cx)
            .config()
            .twitch
            .channels
            .iter()
            .find(|channel| channel.login == self.login);
        let present = |value: &String| !value.is_empty();
        let display_name = channel
            .and_then(|channel| channel.display_name.clone())
            .filter(present)
            .or_else(|| user.map(|user| user.display_name.clone()).filter(present))
            .unwrap_or_else(|| self.login.clone());
        let avatar = channel
            .and_then(|channel| channel.profile_image_url.clone())
            .filter(present)
            .or_else(|| {
                user.map(|user| user.profile_image_url.clone())
                    .filter(present)
            });
        let description = match &self.profile {
            Profile::Loading => "Loading channel details…".to_owned(),
            Profile::Failed => "Channel details could not be loaded.".to_owned(),
            Profile::Loaded(user) if user.description.trim().is_empty() => {
                "This channel has not added a description.".to_owned()
            }
            Profile::Loaded(user) => user.description.trim().to_owned(),
        };

        let room = self.room.as_ref().map(|(room, _)| room.read(cx));
        let stream = room.and_then(|room| room.stream.as_ref());
        let offline = room.and_then(|room| room.offline_info.as_ref());
        let title = stream
            .map(|stream| stream.title.clone())
            .or_else(|| offline.map(|info| info.title.clone()))
            .filter(present)
            .unwrap_or_else(|| format!("{display_name}'s stream"));
        let category = stream
            .map(|stream| stream.game_name.clone())
            .or_else(|| offline.map(|info| info.game_name.clone()))
            .filter(present)
            .unwrap_or_else(|| {
                if stream.is_some() {
                    "Uncategorized".to_owned()
                } else {
                    "Offline".to_owned()
                }
            });
        Content {
            display_name,
            avatar,
            description,
            title,
            category,
            viewers: stream.map(|stream| format_viewer_count(stream.viewer_count)),
            uptime: stream
                .map(|stream| format_stream_uptime((now - stream.started_at).num_milliseconds())),
        }
    }
}

impl Render for PlayerDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let content = self.content.clone();
        let stat = |icon: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(lucide(icon).size(px(14.)))
                .child(value)
        };

        div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .bg(palette.background)
            .p_5()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_start()
                    .justify_between()
                    .gap_5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.foreground)
                                    .child(content.title),
                            )
                            .child(
                                div()
                                    .mt_0p5()
                                    .truncate()
                                    .tw_text_xs()
                                    .text_color(palette.muted_foreground)
                                    .child(content.category),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .tw_text_xs()
                            .when_some(content.viewers, |this, viewers| {
                                this.child(stat("eye", viewers).text_color(palette.live))
                            })
                            .when_some(content.uptime, |this, uptime| {
                                this.child(
                                    stat("clock", uptime).text_color(palette.muted_foreground),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .mt_4()
                    .p_4()
                    .flex()
                    .min_w_0()
                    .items_start()
                    .gap_3()
                    .tw_rounded_xl()
                    .bg(palette.sidebar)
                    .child(channel_avatar(
                        &self.login,
                        content.avatar.as_deref(),
                        px(40.),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.foreground)
                                    .child(format!("About {}", content.display_name)),
                            )
                            .child(
                                div()
                                    .mt_0p5()
                                    .tw_text_xs()
                                    .line_height(relative(1.625))
                                    .text_color(palette.muted_foreground)
                                    .child(content.description),
                            ),
                    ),
            )
    }
}

fn format_viewer_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, TestAppContext};
    use peepochat_model::LiveStream;

    use super::*;
    use crate::windows::tests::workspace;

    #[test]
    fn viewer_counts_are_grouped() {
        for (count, expected) in [
            (0, "0"),
            (999, "999"),
            (1_274, "1,274"),
            (123_456, "123,456"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(format_viewer_count(count), expected);
        }
    }

    #[gpui_kit::test]
    fn details_follow_the_stream_and_load_the_bio(cx: &mut TestAppContext) {
        let (_dir, _, _, session) = workspace(cx);
        let details = cx.new(|cx| PlayerDetails::new("channel".into(), session.clone(), cx));
        cx.run_until_parked();
        details.read_with(cx, |details, _| {
            assert_eq!(details.content.title, "channel's stream");
            assert_eq!(details.content.category, "Offline");
            assert_eq!(
                details.content.description,
                "Channel details could not be loaded."
            );
            assert_eq!(details.content.viewers, None);
        });

        session.update(cx, |session, cx| {
            session.cache_user(TwitchUser {
                id: "1".into(),
                login: "channel".into(),
                display_name: "Channel".into(),
                profile_image_url: String::new(),
                description: "follow if you eat crayons.".into(),
                created_at: None,
                broadcaster_type: String::new(),
            });
            cx.emit(SessionEvent::AuthChanged);
            session.room("channel").unwrap().update(cx, |room, cx| {
                room.stream = Some(LiveStream {
                    user_id: "1".into(),
                    user_login: "channel".into(),
                    user_name: "Channel".into(),
                    title: "Last day".into(),
                    game_name: "Just Chatting".into(),
                    viewer_count: 1_274,
                    started_at: Utc::now() - chrono::Duration::hours(46),
                    thumbnail_url: String::new(),
                });
                cx.notify();
            });
        });
        cx.run_until_parked();
        details.read_with(cx, |details, _| {
            assert_eq!(
                details.content,
                Content {
                    display_name: "Channel".into(),
                    avatar: None,
                    description: "follow if you eat crayons.".into(),
                    title: "Last day".into(),
                    category: "Just Chatting".into(),
                    viewers: Some("1,274".into()),
                    uptime: Some("1d 22h".into()),
                }
            );
        });
    }
}
