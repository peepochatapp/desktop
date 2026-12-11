use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    StyledText, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use peepochat_model::{ChatMessage, TimelineEntry, TwitchUser};

use super::pane::{TIMEOUT_PRESETS, channel_avatar, copy_text};
use super::presentation::format_timestamp;
use super::row::{RowEnv, UserTarget, lucide};
use crate::session::{Room, Session};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::text::{RADIUS_LG_INNER, ShadcnRadius, TailwindText};

const RECENT_LIMIT: usize = 30;

pub enum UserCardEvent {
    Dismiss,
    Mention(String),
}

pub struct UserCard {
    target: UserTarget,
    channel: String,
    session: Entity<Session>,
    room: Entity<Room>,
    env: Rc<RowEnv>,
    user: Option<Arc<TwitchUser>>,
    loading: bool,
    block_pending: bool,
}

impl EventEmitter<UserCardEvent> for UserCard {}

impl UserCard {
    pub fn new(
        target: UserTarget,
        channel: String,
        session: Entity<Session>,
        room: Entity<Room>,
        env: Rc<RowEnv>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lookup = session.update(cx, |session, cx| session.fetch_user(&target.login, cx));
        cx.spawn(async move |this, cx| {
            let user = lookup.await;
            let _ = this.update(cx, |card, cx| {
                card.user = user;
                card.loading = false;
                cx.notify();
            });
        })
        .detach();
        Self {
            target,
            channel,
            session,
            room,
            env,
            user: None,
            loading: true,
            block_pending: false,
        }
    }

    fn user_id(&self) -> Option<String> {
        self.target
            .user_id
            .clone()
            .or_else(|| self.user.as_ref().map(|user| user.id.clone()))
    }

    fn recent_messages(&self, cx: &App) -> Vec<Arc<ChatMessage>> {
        let login = self.target.login.to_lowercase();
        let room = self.room.read(cx);
        let mut messages: Vec<Arc<ChatMessage>> = room
            .timeline
            .items()
            .iter()
            .rev()
            .filter_map(|item| match &item.entry {
                TimelineEntry::Chat(message) if message.user_name.eq_ignore_ascii_case(&login) => {
                    Some(message.clone())
                }
                _ => None,
            })
            .take(RECENT_LIMIT)
            .collect();
        messages.reverse();
        messages
    }

    fn display_name(&self) -> String {
        let login = self.target.login.to_lowercase();
        if let Some(nickname) = self.env.nicknames.get(&login) {
            return nickname.clone();
        }
        self.user
            .as_ref()
            .map(|user| user.display_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.target.display_name.clone())
    }

    fn toggle_block(&mut self, cx: &mut Context<Self>) {
        let Some(user_id) = self.user_id() else {
            return;
        };
        if self.block_pending {
            return;
        }
        let login = self.target.login.to_lowercase();
        let name = self.display_name();
        let blocked = !self
            .session
            .read(cx)
            .is_user_blocked(Some(&user_id), &login);
        let task = self.session.update(cx, |session, cx| {
            session.set_user_blocked(&user_id, &login, &name, blocked, cx)
        });
        self.block_pending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |card, cx| {
                card.block_pending = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn block_action(&self, cx: &App) -> Option<bool> {
        let session = self.session.read(cx);
        let user_id = self.user_id()?;
        let account = session.account()?;
        if !session.can_manage_blocked_users()
            || account.id == user_id
            || account.login.eq_ignore_ascii_case(&self.target.login)
        {
            return None;
        }
        Some(session.is_user_blocked(Some(&user_id), &self.target.login))
    }

    fn moderation_flags(&self, cx: &App) -> (bool, bool) {
        let login = self.target.login.to_lowercase();
        let room = self.room.read(cx);
        room.timeline
            .items()
            .iter()
            .rev()
            .find_map(|item| match &item.entry {
                TimelineEntry::Chat(message) if message.user_name.eq_ignore_ascii_case(&login) => {
                    Some((message.flags.is_broadcaster, message.flags.is_moderator))
                }
                _ => None,
            })
            .unwrap_or((false, false))
    }

    fn render_stat(&self, icon: &'static str, label: &str, value: String, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        div()
            .tw_rounded_lg()
            .bg(palette.muted.opacity(0.6))
            .p_2()
            .tw_text_xs()
            .child(
                div()
                    .mb_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(palette.muted_foreground)
                    .child(lucide(icon).size(px(12.)))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.popover_foreground)
                    .child(value),
            )
            .into_any_element()
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let (is_broadcaster, is_moderator) = self.moderation_flags(cx);
        let user_id = self.user_id();
        let can_moderate = self
            .session
            .read(cx)
            .config()
            .chat
            .user_card
            .moderation_actions_enabled
            && self.env.moderation.can_target_user(
                user_id.as_deref(),
                &self.target.login,
                is_broadcaster,
                is_moderator,
            );
        let pill = |id: SharedString, label: SharedString, destructive: bool| {
            let color = if destructive {
                palette.destructive
            } else {
                palette.popover_foreground
            };
            div()
                .id(id)
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .tw_rounded_md()
                .border_1()
                .border_color(palette.border)
                .bg(palette.background.opacity(0.4))
                .tw_text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .hover(move |style| style.bg(color.opacity(0.1)))
                .child(label)
        };
        let mention_name = self.display_name();
        let mut footer = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .border_t_1()
            .border_color(palette.border)
            .rounded_b(RADIUS_LG_INNER)
            .bg(palette.muted.opacity(0.35))
            .px_3()
            .py_2()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        pill("card-mention".into(), "Mention".into(), false)
                            .flex_1()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(UserCardEvent::Mention(mention_name.clone()));
                            })),
                    )
                    .child(
                        pill("card-copy".into(), "Copy name".into(), false)
                            .flex_1()
                            .on_click({
                                let name = self.target.login.clone();
                                cx.listener(move |_, _, _, cx| {
                                    copy_text(name.clone(), cx);
                                    cx.emit(UserCardEvent::Dismiss);
                                })
                            }),
                    )
                    .when_some(self.block_action(cx), |row, blocked| {
                        let pending = self.block_pending;
                        row.child(
                            pill(
                                "card-block".into(),
                                if blocked { "Unblock" } else { "Block" }.into(),
                                true,
                            )
                            .flex_1()
                            .child(
                                lucide("user-x")
                                    .size(px(12.))
                                    .text_color(palette.destructive),
                            )
                            .when(pending, |this| this.opacity(0.5))
                            .when(!pending, |this| {
                                this.on_click(cx.listener(|card, _, _, cx| card.toggle_block(cx)))
                            }),
                        )
                    }),
            );
        if can_moderate && let Some(user_id) = user_id {
            let mut timeouts = div().flex().gap_1();
            for (label, seconds) in TIMEOUT_PRESETS {
                let user_id = user_id.clone();
                let login = self.channel.clone();
                let name = self.display_name();
                timeouts = timeouts.child(
                    pill(
                        SharedString::from(format!("card-timeout-{seconds}")),
                        label.into(),
                        false,
                    )
                    .flex_1()
                    .px_0()
                    .on_click(cx.listener(move |card, _, _, cx| {
                        card.session.update(cx, |session, cx| {
                            session.ban_user(&login, &user_id, &name, Some(seconds), cx);
                        });
                        cx.emit(UserCardEvent::Dismiss);
                    })),
                );
            }
            let login = self.channel.clone();
            let name = self.display_name();
            footer = footer.child(timeouts).child(
                pill("card-ban".into(), "Ban".into(), true)
                    .child(lucide("ban").size(px(12.)).text_color(palette.destructive))
                    .on_click(cx.listener(move |card, _, _, cx| {
                        card.session.update(cx, |session, cx| {
                            session.ban_user(&login, &user_id, &name, None, cx);
                        });
                        cx.emit(UserCardEvent::Dismiss);
                    })),
            );
        }
        footer.into_any_element()
    }
}

fn stamped_text(stamp: Option<String>, text: &str, stamp_color: gpui_kit::Hsla) -> StyledText {
    let Some(stamp) = stamp else {
        return StyledText::new(text.to_owned());
    };
    let combined = format!("{stamp}  {text}");
    let highlight = HighlightStyle {
        color: Some(stamp_color),
        ..HighlightStyle::default()
    };
    StyledText::new(combined).with_highlights([(0..stamp.len(), highlight)])
}

impl Render for UserCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let config = self.session.read(cx).config().chat.user_card.clone();
        let display_name = self.display_name();
        let login = self.target.login.to_lowercase();
        let avatar_url = self
            .user
            .as_ref()
            .map(|user| user.profile_image_url.clone());
        let created = self
            .user
            .as_ref()
            .and_then(|user| user.created_at)
            .map(|at| {
                at.with_timezone(&chrono::Local)
                    .format("%b %-d, %Y")
                    .to_string()
            });
        let recent = if config.recent_messages_enabled {
            self.recent_messages(cx)
        } else {
            Vec::new()
        };
        let timestamp_format = self.env.timestamp_format;
        let channel_url = format!("https://www.twitch.tv/{login}");

        let close_button = div()
            .id("card-close")
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .bg(palette.popover.opacity(0.85))
            .shadow_sm()
            .hover(|style| style.bg(palette.accent))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(UserCardEvent::Dismiss)))
            .child(lucide("x").size(px(14.)));

        let banner = div()
            .relative()
            .h(px(128.))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded_t(RADIUS_LG_INNER)
            .bg(linear_gradient(
                160.,
                linear_color_stop(palette.primary.opacity(0.4), 0.),
                linear_color_stop(palette.popover, 1.),
            ))
            .child(div().absolute().top_2().right_2().child(close_button))
            .child(
                div()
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
                            .rounded_full()
                            .border_2()
                            .border_color(palette.popover.opacity(0.9))
                            .shadow_md()
                            .child(channel_avatar(&login, avatar_url.as_deref(), px(64.), cx)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pb_1()
                            .child(
                                div()
                                    .id("card-name")
                                    .truncate()
                                    .tw_text_lg()
                                    .line_height(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.popover_foreground)
                                    .hover(|style| style.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&channel_url))
                                    .child(display_name.clone()),
                            )
                            .when(!display_name.eq_ignore_ascii_case(&login), |this| {
                                this.child(
                                    div()
                                        .truncate()
                                        .font_family(mono_font(cx))
                                        .text_size(px(11.))
                                        .text_color(palette.muted_foreground)
                                        .child(login.clone()),
                                )
                            }),
                    ),
            );

        let mut body = div()
            .id("card-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4();
        if config.info_cards_enabled {
            let stat = match (created, self.loading) {
                (Some(created), _) => self.render_stat("calendar-days", "Created", created, cx),
                (None, true) => div()
                    .h(px(56.))
                    .tw_rounded_lg()
                    .bg(palette.muted.opacity(0.6))
                    .into_any_element(),
                (None, false) => self.render_stat("calendar-days", "Created", "Unknown".into(), cx),
            };
            body = body.child(div().flex().flex_col().gap_2().child(stat));
        }
        if config.recent_messages_enabled {
            let mut list = div().flex().flex_col().gap_1p5();
            if recent.is_empty() {
                list = list.child(
                    div()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child("No recent messages in this channel."),
                );
            }
            for message in &recent {
                let stamp = format_timestamp(message.received_at, timestamp_format);
                list = list.child(
                    div()
                        .tw_rounded_lg()
                        .bg(palette.muted.opacity(0.5))
                        .px_2p5()
                        .py_2()
                        .tw_text_xs()
                        .line_height(px(16.))
                        .text_color(palette.popover_foreground)
                        .when(message.deleted_at.is_some(), |this| {
                            this.line_through().opacity(0.6)
                        })
                        .child(stamped_text(stamp, &message.text, palette.muted_foreground)),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .tw_text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted_foreground)
                            .child("RECENT MESSAGES"),
                    )
                    .child(list),
            );
        }

        div()
            .id("user-card")
            .occlude()
            .w(px(352.))
            .max_h(px(544.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .bg(palette.popover)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(UserCardEvent::Dismiss)))
            .child(banner)
            .child(body)
            .child(self.render_actions(cx))
    }
}
