mod actions;
pub(super) use actions::{action_button, action_footer, action_group, user_links, user_safety};
mod info;
mod messages;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ObjectFit, ParentElement, Pixels, Render, Size, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px, size,
};
use peepochat_config::nicknames::find_nickname_by_login;
use peepochat_model::TwitchUser;

use super::pane::{ChatPane, channel_avatar, copy_text};
use super::row::{ModerationContext, UserTarget, lucide};
use crate::images::remote_image;
use crate::runtime;
use crate::session::{FollowKey, ModerationAction, Room, Session};
use crate::theme::{ActivePalette, mono_font, radius};
use crate::ui::menu::{Dismissible, TriggerBounds, capture_bounds};
use crate::ui::text::ShadcnRadius;
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows::WindowFrame;
use peepochat_twitch::ivr::IvrUserProfile;
use peepochat_twitch::user_card::twitch_channel_url;

const HEADER_HEIGHT: f32 = 164.;
const INFO_HEIGHT: f32 = 210.;
const MIN_INFO_HEIGHT: f32 = 130.;
const MODERATION_HEIGHT: f32 = 83.;
const MENU_CLEARANCE: f32 = 280.;

pub struct UserCard {
    owner: gpui_kit::WeakEntity<ChatPane>,
    frame: WindowFrame,
    focus: FocusHandle,
    pinned: bool,
    _subscriptions: Vec<Subscription>,
    target: UserTarget,
    channel: String,
    session: Entity<Session>,
    room: Entity<Room>,
    user: Option<Arc<TwitchUser>>,
    profile: Option<Arc<IvrUserProfile>>,
    channel_info: info::ChannelInfo,
    follow_lookup: Option<(FollowKey, Task<()>)>,
    followed_at: Option<DateTime<Utc>>,
    copied: Option<(&'static str, Task<()>)>,
    pending_profiles: u8,
    menu: Dismissible<()>,
    menu_trigger: TriggerBounds,
    moderation_pending: Option<ModerationAction>,
    block_pending: bool,
    messages: messages::Messages,
}

pub(super) fn card_pin(
    pinned: bool,
    kind: &str,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
    let palette = *cx.palette();

    div()
        .id("card-pin")
        .test_support()
        .size(px(28.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_md()
        .cursor_pointer()
        .text_color(match (pinned, palette.is_dark) {
            (true, true) => palette.foreground,
            (true, false) => palette.primary_foreground,
            (false, _) => palette.muted_foreground,
        })
        .when(pinned && !palette.is_dark, |button| {
            button.bg(palette.primary)
        })
        .hover(move |style| {
            if pinned && !palette.is_dark {
                style.bg(palette.primary.opacity(0.85))
            } else {
                style.bg(palette.accent)
            }
        })
        .app_tooltip(Tooltip::text(if pinned {
            format!("Unpin {kind} card")
        } else {
            format!("Pin {kind} card")
        }))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(lucide(if pinned { "pin-filled" } else { "pin-off" }).size(px(17.)))
}

fn card_control(
    cx: &App,
    id: &'static str,
    icon: &'static str,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
    let palette = *cx.palette();
    div()
        .id(id)
        .test_support()
        .relative()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_md()
        .bg(palette.popover.opacity(0.88))
        .text_color(palette.popover_foreground)
        .border_1()
        .border_color(palette.border)
        .shadow_sm()
        .child(lucide(icon).size(px(16.)))
}

impl UserCard {
    pub(super) fn window_sizes(
        target: &UserTarget,
        session: &Session,
        room: &Room,
    ) -> (Size<Pixels>, Size<Pixels>) {
        let config = &session.config().chat.user_card;
        let (height, minimum) = if config.recent_messages_enabled {
            (660., 440.)
        } else {
            let moderated = config.moderation_actions_enabled
                && ModerationContext::new(session, room).can_target_user(
                    Some(target.user_id.as_deref().unwrap_or_default()),
                    &target.login,
                    false,
                    false,
                );
            let fixed = HEADER_HEIGHT + if moderated { MODERATION_HEIGHT } else { 0. };
            let (info, min_info) = if config.info_cards_enabled {
                (INFO_HEIGHT, MIN_INFO_HEIGHT)
            } else {
                (0., 0.)
            };
            (
                (fixed + info).max(MENU_CLEARANCE),
                (fixed + min_info).max(MENU_CLEARANCE),
            )
        };
        (size(px(420.), px(height)), size(px(352.), px(minimum)))
    }

    pub fn new(
        owner: &Entity<ChatPane>,
        target: UserTarget,
        session: Entity<Session>,
        room: Entity<Room>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let channel = room.read(cx).login.clone();
        let title = target.display_name.clone();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let subscriptions = vec![
            cx.observe_window_activation(window, |card, window, cx| {
                if !window.is_window_active() {
                    card.menu.close(cx);
                    card.messages.close_menu(cx);
                    if !card.pinned {
                        window.remove_window();
                    }
                    cx.notify();
                }
            }),
            cx.observe(&room, |card, _, cx| {
                card.sync_following(cx);
                cx.notify();
            }),
            cx.observe(&session, |card, _, cx| {
                card.load_channel_info(cx);
                card.sync_following(cx);
                cx.notify();
            }),
        ];
        let lookup = session.update(cx, |session, cx| session.fetch_user(&target.login, cx));
        cx.spawn(async move |this, cx| {
            let user = lookup.await;
            let _ = this.update(cx, |card, cx| {
                card.pending_profiles -= 1;
                card.user = user.filter(|user| card.matches_user(&user.login, &user.id));
                card.sync_following(cx);
                cx.notify();
            });
        })
        .detach();
        let lookup = session.update(cx, |session, cx| session.card_profile(&target.login, cx));
        cx.spawn(async move |this, cx| {
            let profile = lookup.await;
            let _ = this.update(cx, |card, cx| {
                card.profile =
                    profile.filter(|profile| card.matches_user(&profile.login, &profile.id));
                card.pending_profiles -= 1;
                cx.notify();
            });
        })
        .detach();
        let owner_pane = owner.downgrade();
        let messages = messages::Messages::new(&owner_pane, &channel, &target.login, &session, cx);
        let mut card = Self {
            owner: owner_pane,
            frame: WindowFrame::new(owner, title, window, cx).without_zoom(window),
            focus,
            pinned: false,
            _subscriptions: subscriptions,
            target,
            channel,
            session,
            room,
            user: None,
            profile: None,
            channel_info: info::ChannelInfo::Idle,
            follow_lookup: None,
            followed_at: None,
            copied: None,
            pending_profiles: 2,
            menu: Dismissible::default(),
            menu_trigger: TriggerBounds::default(),
            moderation_pending: None,
            block_pending: false,
            messages,
        };
        card.load_channel_info(cx);
        card.sync_following(cx);
        card
    }

    pub(crate) fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        if !self.menu.close(cx) {
            self.menu.open(());
        }
        cx.notify();
    }

    pub(crate) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        cx.notify();
    }

    fn user_id(&self) -> Option<&str> {
        self.target
            .user_id
            .as_deref()
            .or_else(|| self.user.as_ref().map(|user| user.id.as_str()))
            .filter(|id| !id.is_empty())
    }

    fn display_id(&self) -> Option<&str> {
        self.user_id().or_else(|| {
            self.profile
                .as_ref()
                .map(|profile| profile.id.as_str())
                .filter(|id| !id.is_empty())
        })
    }

    fn display_name(&self, cx: &App) -> String {
        let nicknames = &self.session.read(cx).config().nicknames.entries;
        if let Some(nickname) = find_nickname_by_login(nicknames, Some(&self.target.login)) {
            return nickname.to_owned();
        }
        self.user
            .as_ref()
            .map(|user| user.display_name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                self.profile
                    .as_ref()
                    .map(|profile| profile.display_name.clone())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| self.target.display_name.clone())
    }

    fn sync_following(&mut self, cx: &mut Context<Self>) {
        let lookup = self.user_id().and_then(|id| {
            self.session
                .read(cx)
                .card_follow_lookup(self.room.read(cx), id)
        });
        let Some((key, request)) = lookup else {
            self.follow_lookup = None;
            self.followed_at = None;
            return;
        };
        if self
            .follow_lookup
            .as_ref()
            .is_some_and(|(current, _)| current == &key)
        {
            return;
        }
        self.followed_at = None;
        let job = runtime::spawn(request);
        let task = cx.spawn(async move |this, cx| {
            let followed_at = job.await.ok().flatten();
            let _ = this.update(cx, |card, cx| {
                card.followed_at = followed_at;
                cx.notify();
            });
        });
        self.follow_lookup = Some((key, task));
    }

    fn load_channel_info(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.channel_info, info::ChannelInfo::Idle)
            || !self
                .session
                .read(cx)
                .config()
                .chat
                .user_card
                .info_cards_enabled
        {
            return;
        }
        self.channel_info = info::ChannelInfo::Loading;
        let lookup = self.session.update(cx, |session, cx| {
            session.card_subscription(&self.target.login, &self.channel, cx)
        });
        cx.spawn(async move |this, cx| {
            let data = lookup.await;
            let _ = this.update(cx, |card, cx| {
                let channel_info = data.filter(|data| {
                    data.user
                        .as_ref()
                        .is_none_or(|user| card.matches_user(&user.login, &user.id))
                        && data
                            .channel
                            .as_ref()
                            .is_none_or(|channel| channel.login.eq_ignore_ascii_case(&card.channel))
                });
                card.channel_info = info::ChannelInfo::Ready(channel_info);
                cx.notify();
            });
        })
        .detach();
    }

    fn matches_user(&self, login: &str, id: &str) -> bool {
        self.target.login.eq_ignore_ascii_case(login)
            && self
                .target
                .user_id
                .as_deref()
                .is_none_or(|expected| expected == id)
    }

    fn avatar(&self) -> Option<&str> {
        self.user
            .as_ref()
            .map(|user| user.profile_image_url.as_str())
            .filter(|url| !url.is_empty())
            .or_else(|| {
                self.profile
                    .as_ref()
                    .and_then(|profile| twitch_image(&profile.profile_image_url))
            })
    }

    fn banner(&self) -> Option<&str> {
        self.profile
            .as_ref()
            .and_then(|profile| twitch_image(&profile.banner_image_url))
    }

    fn role(&self) -> Option<&'static str> {
        let roles = [
            self.user
                .as_ref()
                .map(|user| user.broadcaster_type.as_str()),
            self.profile
                .as_ref()
                .map(|profile| profile.broadcaster_type.as_str()),
        ];
        ["Staff", "Partner", "Affiliate"].into_iter().find(|label| {
            roles
                .iter()
                .flatten()
                .any(|role| role.eq_ignore_ascii_case(label))
        })
    }

    fn copy_field(&mut self, id: &'static str, value: &str, cx: &mut Context<Self>) {
        copy_text(value, cx);
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |card, cx| {
                card.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((id, reset));
        cx.notify();
    }

    fn copied(&self, id: &str) -> bool {
        self.copied.as_ref().is_some_and(|(field, _)| *field == id)
    }

    fn copy_button(
        &self,
        id: &'static str,
        tooltip: &'static str,
        value: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let value = value.to_owned();
        div()
            .id(id)
            .test_support()
            .flex_shrink_0()
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius(4.))
            .cursor_pointer()
            .text_color(palette.muted_foreground)
            .hover(move |style| {
                style
                    .text_color(palette.foreground)
                    .bg(palette.foreground.opacity(0.1))
            })
            .app_tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |card, _, _, cx| card.copy_field(id, &value, cx)))
            .child(lucide(if self.copied(id) { "check" } else { "copy" }).size(px(11.)))
            .into_any_element()
    }

    fn render_header(&self, cx: &Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let login = &self.target.login;
        let display_name = self.display_name(cx);
        let channel_url = twitch_channel_url(login);
        let controls = div()
            .absolute()
            .top_3()
            .right_3()
            .flex()
            .gap_1p5()
            .child(
                card_control(cx, "card-search", "search")
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.accent))
                    .app_tooltip(Tooltip::text("Search messages from this user"))
                    .on_click(cx.listener(|card, _, window, cx| {
                        let _ = card.owner.update(cx, |_, cx| {
                            cx.emit(super::pane::PaneEvent::SearchUser(
                                card.target.login.clone(),
                            ))
                        });
                        window.remove_window();
                    })),
            )
            .child(
                card_control(cx, "card-more", "ellipsis")
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.accent))
                    .when(self.menu.is_open(), |button| button.bg(palette.accent))
                    .when(!self.menu.is_open(), |button| {
                        button.app_tooltip(Tooltip::text("More actions"))
                    })
                    .child(capture_bounds(self.menu_trigger.clone()))
                    .on_click(cx.listener(|card, _, _, cx| card.toggle_menu(cx))),
            );
        let identity = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_end()
            .gap_3()
            .px_4()
            .pb_3()
            .child(
                div()
                    .flex_shrink_0()
                    .rounded_full()
                    .border_2()
                    .border_color(palette.background)
                    .bg(palette.background)
                    .shadow_md()
                    .child(channel_avatar(login, self.avatar(), px(60.), cx)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .pb_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("card-name")
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(18.))
                                    .line_height(px(23.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|style| style.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&channel_url))
                                    .child(display_name.clone()),
                            )
                            .child(self.copy_button(
                                "card-copy-name",
                                "Copy display name",
                                &display_name,
                                cx,
                            )),
                    )
                    .when_some(self.display_id(), |name, id| {
                        name.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(mono_font(cx))
                                        .text_size(px(11.))
                                        .text_color(palette.muted_foreground)
                                        .child(format!("ID {id}")),
                                )
                                .child(self.copy_button("card-copy-id", "Copy user ID", id, cx)),
                        )
                    }),
            );
        div()
            .relative()
            .h(px(128.))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(linear_gradient(
                150.,
                linear_color_stop(palette.primary.opacity(0.5), 0.),
                linear_color_stop(palette.muted, 1.),
            ))
            .when_some(self.banner(), |header, url| {
                header.child(
                    remote_image(url.to_owned())
                        .object_fit(ObjectFit::Cover)
                        .absolute()
                        .inset_0()
                        .size_full(),
                )
            })
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(palette.background.opacity(0.38), 0.25),
                linear_color_stop(palette.background, 1.),
            )))
            .child(identity)
            .child(controls)
            .into_any_element()
    }
}

fn twitch_image(value: &str) -> Option<&str> {
    let url = url::Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host.ends_with(".jtvnw.net") || host.ends_with(".twitchcdn.net")))
    .then_some(value)
}

impl Render for UserCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        self.frame.set_title(&self.display_name(cx), window);
        let config = self.session.read(cx).config().chat.user_card.clone();
        let scroll = crate::ui::scroll::scroll_handle("card-body-scroll", window, cx);
        let info = config.info_cards_enabled.then(|| self.render_info(cx));
        let body = div()
            .id("card-body")
            .min_h_0()
            .when(!config.recent_messages_enabled, |body| body.flex_1())
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap_4()
            .px_4()
            .pt_3()
            .pb_4()
            .children(info);
        let messages = config
            .recent_messages_enabled
            .then(|| self.render_messages(window, cx));

        self.frame
            .render(
                Some(
                    card_pin(self.pinned, "user", cx)
                        .on_click(cx.listener(|card, _, _, cx| card.toggle_pin(cx)))
                        .into_any_element(),
                ),
                window,
                cx,
            )
            .id("user-card")
            .bg(palette.background)
            .text_color(palette.foreground)
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|card, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if card.menu.close(cx) || card.messages.close_menu(cx) {
                            cx.notify();
                        } else {
                            window.remove_window();
                        }
                    }
                }),
            )
            .child(self.render_header(cx))
            .when(config.info_cards_enabled || messages.is_none(), |card| {
                card.child(body.child(crate::ui::scroll::vertical_scrollbar(
                    "card-body-scrollbar",
                    &scroll,
                )))
            })
            .children(messages)
            .children(self.render_moderation(cx))
            .children(self.render_menu(window, cx))
            .children(self.render_message_menu(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ivr_images_require_a_secure_twitch_cdn_url() {
        let url = "https://static-cdn.jtvnw.net/banner.png";
        assert_eq!(twitch_image(url), Some(url));
        for invalid in [
            "",
            "http://static-cdn.jtvnw.net/a",
            "https://fakejtvnw.net/a",
            "https://static-cdn.jtvnw.net@example.com/a",
        ] {
            assert_eq!(twitch_image(invalid), None);
        }
    }
}
