use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Anchor, AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder,
    px,
};
use peepochat_model::TimelineEntry;
use peepochat_twitch::moderation::{
    chatlogs_user_url, twitch_report_user_url, twitch_viewer_card_url,
};

use super::UserCard;
use crate::chat::pane::{TIMEOUT_PRESETS, copy_text};
use crate::chat::row::{ModerationContext, lucide};
use crate::session::ModerationAction;
use crate::theme::ActivePalette;
use crate::ui::menu::{Menu, MenuItem, popup_at};
use crate::ui::text::{ShadcnRadius, radius_inner};

pub(crate) fn user_links(menu: Menu, channel: &str, login: &str) -> Menu {
    let card = twitch_viewer_card_url(channel, login);
    let logs = chatlogs_user_url(channel, login);
    menu.entry(MenuItem::new("Open viewer card", move |_, cx| cx.open_url(&card)).icon("id-card"))
        .entry(MenuItem::new("View chatlogs", move |_, cx| cx.open_url(&logs)).icon("scroll-text"))
}

pub(crate) fn user_safety(
    menu: Menu,
    session: &crate::session::Session,
    login: &str,
    user_id: Option<&str>,
    pending: bool,
    toggle: impl Fn(&mut App) + 'static,
) -> Menu {
    if session.account().is_some_and(|account| {
        account.login.eq_ignore_ascii_case(login) || user_id == Some(&account.id)
    }) {
        return menu;
    }
    let mut menu = menu.separator();
    if user_id.is_some() && session.can_manage_blocked_users() {
        let blocked = session.is_user_blocked(user_id, login);
        menu = menu.entry(
            MenuItem::new(
                if blocked {
                    "Unblock user"
                } else {
                    "Block user"
                },
                move |_, cx| toggle(cx),
            )
            .icon("user-x")
            .disabled(pending)
            .destructive(),
        );
    }
    let report = twitch_report_user_url(login);
    menu.entry(
        MenuItem::new("Report user", move |_, cx| cx.open_url(&report))
            .icon("flag")
            .destructive(),
    )
}

impl UserCard {
    fn toggle_block(&mut self, cx: &mut Context<Self>) {
        let Some(user_id) = self.user_id() else {
            return;
        };
        if self.block_pending {
            return;
        }
        let login = self.target.login.to_lowercase();
        let name = self.display_name(cx);
        let blocked = !self.session.read(cx).is_user_blocked(Some(user_id), &login);
        let task = self.session.update(cx, |session, cx| {
            session.set_user_blocked(user_id, &login, &name, blocked, cx)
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

    pub(super) fn render_menu(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let ((), phase) = self.menu.visible(window, cx)?;
        let bounds = self.menu_trigger.get()?;
        let login = &self.target.login;
        let weak = cx.weak_entity();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |card, cx| {
                card.menu.close(cx);
                cx.notify();
            });
        };
        let copy = |label: &'static str, value: Option<&str>| {
            let value = value.unwrap_or_default().to_owned();
            let disabled = value.is_empty();
            MenuItem::new(label, move |_, cx| copy_text(value.clone(), cx))
                .icon("copy")
                .disabled(disabled)
        };
        let user_id = self.display_id();
        let menu = user_links(
            Menu::new("card-actions", dismiss)
                .phase(phase)
                .trigger(bounds)
                .width(px(224.)),
            &self.channel,
            login,
        )
        .separator()
        .entry(copy("Copy username", Some(login)))
        .entry(copy("Copy user ID", user_id))
        .entry(copy("Copy profile picture URL", self.avatar()))
        .entry(copy("Copy banner URL", self.banner()));
        let weak = cx.weak_entity();
        let menu = user_safety(
            menu,
            self.session.read(cx),
            login,
            self.user_id(),
            self.block_pending,
            move |cx| {
                let _ = weak.update(cx, Self::toggle_block);
            },
        );
        Some(popup_at(
            bounds.bottom_right() + point(px(0.), px(4.)),
            Anchor::TopRight,
            menu.render(cx),
        ))
    }

    fn moderation_target(&self, cx: &App) -> Option<&str> {
        let user_id = self.user_id()?;
        let session = self.session.read(cx);
        if !session.config().chat.user_card.moderation_actions_enabled {
            return None;
        }
        let (is_broadcaster, is_moderator) = self.moderation_flags(cx);
        ModerationContext::new(session, self.room.read(cx))
            .can_target_user(
                Some(user_id),
                &self.target.login,
                is_broadcaster,
                is_moderator,
            )
            .then_some(user_id)
    }

    fn moderate(&mut self, action: ModerationAction, cx: &mut Context<Self>) {
        if self.moderation_pending.is_some() {
            return;
        }
        let Some(user_id) = self.moderation_target(cx) else {
            return;
        };
        let name = self.display_name(cx);
        let task = self.session.update(cx, |session, cx| {
            session.moderate_user(&self.channel, user_id, &name, action, cx)
        });
        self.moderation_pending = Some(action);
        cx.notify();
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |card, cx| {
                card.moderation_pending = None;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_moderation(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.moderation_target(cx)?;
        let palette = *cx.palette();
        let button = |id: SharedString,
                      label: &'static str,
                      icon: Option<&'static str>,
                      action: ModerationAction,
                      index: usize,
                      count: usize| {
            let danger = action == ModerationAction::Ban;
            let pending = self.moderation_pending == Some(action);
            let color = if danger {
                palette.destructive
            } else {
                palette.foreground
            };
            action_button(id, index, count, cx)
                .text_color(if danger {
                    color
                } else {
                    palette.muted_foreground
                })
                .when(self.moderation_pending.is_some(), |button| {
                    button.opacity(0.55)
                })
                .when(self.moderation_pending.is_none(), |button| {
                    button
                        .cursor_pointer()
                        .hover(move |style| style.bg(color.opacity(0.1)).text_color(color))
                        .on_click(cx.listener(move |card, _, _, cx| card.moderate(action, cx)))
                })
                .when_some(icon, |button, icon| {
                    button.child(lucide(icon).size(px(12.)))
                })
                .child(if pending { "…" } else { label })
        };
        let mut timeouts = action_group(cx);
        for (index, (label, seconds)) in TIMEOUT_PRESETS.into_iter().enumerate() {
            timeouts = timeouts.child(button(
                format!("card-timeout-{seconds}").into(),
                label,
                None,
                ModerationAction::Timeout(seconds),
                index,
                TIMEOUT_PRESETS.len(),
            ));
        }
        Some(
            action_footer(cx)
                .child(timeouts)
                .child(
                    action_group(cx)
                        .child(button(
                            "card-ban".into(),
                            "Ban",
                            Some("ban"),
                            ModerationAction::Ban,
                            0,
                            2,
                        ))
                        .child(button(
                            "card-pardon".into(),
                            "Pardon",
                            Some("shield-check"),
                            ModerationAction::Pardon,
                            1,
                            2,
                        )),
                )
                .into_any_element(),
        )
    }
}

pub(crate) fn action_footer(cx: &App) -> gpui_kit::Div {
    let palette = *cx.palette();
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1p5()
        .border_t_1()
        .border_color(palette.border)
        .bg(palette.muted.opacity(0.35))
        .px_3()
        .py_2()
}

pub(crate) fn action_group(cx: &App) -> gpui_kit::Div {
    let palette = *cx.palette();
    div()
        .flex()
        .overflow_hidden()
        .tw_rounded_md()
        .border_1()
        .border_color(palette.border)
        .bg(palette.background.opacity(0.4))
}

pub(crate) fn action_button(
    id: SharedString,
    index: usize,
    count: usize,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
    let palette = *cx.palette();
    div()
        .id(id)
        .test_support()
        .flex_1()
        .min_w_0()
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .when(index == 0, |button| {
            button
                .rounded_tl(radius_inner(8.))
                .rounded_bl(radius_inner(8.))
        })
        .when(index + 1 == count, |button| {
            button
                .rounded_tr(radius_inner(8.))
                .rounded_br(radius_inner(8.))
        })
        .when(index != 0, |button| {
            button.border_l_1().border_color(palette.border)
        })
}
