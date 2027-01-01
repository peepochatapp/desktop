use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px,
};

use super::title_bar::icon_button;
use super::{Workspace, WorkspaceMenu, is_compact};
use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::session::AuthState;
use crate::settings::SettingsPage;
use crate::theme::ActivePalette;
use crate::ui::button::surface;
use crate::ui::menu::{Menu, MenuEntry, MenuItem, Phase, capture_bounds, popup_at};
use crate::ui::text::TailwindText;
use crate::ui::tooltip::{Tooltip, TooltipExt};

const AVATAR_BUTTON: Pixels = px(28.);
const AVATAR_SIZE: Pixels = px(22.);
const AVATAR_INSET: Pixels = px(3.);
const LABEL_MAX_WIDTH: Pixels = px(160.);
const MENU_AVATAR_SIZE: Pixels = px(20.);

impl Workspace {
    pub(super) fn render_account_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let Some(account) = session.account().cloned() else {
            return icon_button("account-menu-button", "user", false, cx)
                .app_tooltip(Tooltip::text("Sign in with Twitch"))
                .on_click(cx.listener(|workspace, _: &ClickEvent, window, cx| {
                    workspace.open_login(window, cx)
                }))
                .into_any_element();
        };
        let label = (!is_compact(window))
            .then(|| session.account_label().map(str::to_owned))
            .flatten();
        let busy = matches!(session.auth(), AuthState::Validating);
        let expired = matches!(session.auth(), AuthState::Expired);
        let open = matches!(self.menu.get(), Some(WorkspaceMenu::Account));
        surface("account-menu-button")
            .colors(
                if open {
                    palette.accent
                } else if label.is_some() {
                    palette.accent.opacity(0.5)
                } else {
                    gpui_kit::transparent_black()
                },
                palette.accent,
            )
            .relative()
            .h(AVATAR_BUTTON)
            .flex()
            .flex_shrink_0()
            .items_center()
            .map(|this| {
                if label.is_some() {
                    this.gap(px(6.)).pl(AVATAR_INSET).pr(px(10.))
                } else {
                    this.w(AVATAR_BUTTON).justify_center()
                }
            })
            .rounded_full()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .app_tooltip(Tooltip::text(if expired {
                "Session expired, switch accounts or sign in again"
            } else {
                "Switch accounts"
            }))
            .on_click(cx.listener(|workspace, _: &ClickEvent, _, cx| {
                if matches!(workspace.menu.get(), Some(WorkspaceMenu::Account)) {
                    workspace.close_menu(cx);
                } else {
                    workspace.set_menu(Some(WorkspaceMenu::Account), cx);
                }
            }))
            .child(capture_bounds(self.account_bounds.clone()))
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        div()
                            .when(busy, |this| this.opacity(0.5))
                            .child(channel_avatar(
                                &account.login,
                                Some(&account.profile_image_url),
                                AVATAR_SIZE,
                                cx,
                            )),
                    )
                    .when(expired, |this| {
                        this.child(
                            div()
                                .absolute()
                                .right(px(-2.))
                                .bottom(px(-2.))
                                .size(px(9.))
                                .rounded_full()
                                .border_2()
                                .border_color(palette.sidebar)
                                .bg(palette.destructive),
                        )
                    }),
            )
            .when_some(label, |this, label| {
                this.child(
                    div()
                        .max_w(LABEL_MAX_WIDTH)
                        .truncate()
                        .tw_text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.foreground)
                        .child(label),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_account_menu(
        &self,
        phase: Phase,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = *cx.palette();
        let anchor = self.account_bounds.get()?;
        let session = self.session.read(cx);
        let active = session.active_account_id().map(str::to_owned);
        let accounts = session.saved_accounts();
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.close_menu(cx));
            }
        };
        let mut menu = Menu::new("account-menu", dismiss)
            .phase(phase)
            .width(px(256.))
            .trigger(anchor)
            .entry(MenuEntry::Label("Switch accounts".into()));
        for account in accounts {
            let is_active = active.as_deref() == Some(account.id.as_str());
            let trailing: Option<AnyElement> = if is_active {
                Some(
                    lucide("circle-check")
                        .size(px(16.))
                        .flex_shrink_0()
                        .text_color(palette.popover_foreground)
                        .into_any_element(),
                )
            } else if account.expired {
                Some(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(palette.destructive)
                        .child("Expired")
                        .into_any_element(),
                )
            } else {
                None
            };
            let switch = {
                let weak = weak.clone();
                let id = account.id.clone();
                move |_: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |workspace, cx| {
                        workspace
                            .session
                            .update(cx, |session, cx| session.switch_account(&id, cx))
                    });
                }
            };
            let mut item =
                MenuItem::new(account.display_name.clone(), switch).leading(channel_avatar(
                    &account.login,
                    Some(&account.profile_image_url),
                    MENU_AVATAR_SIZE,
                    cx,
                ));
            if let Some(trailing) = trailing {
                item = item.trailing(trailing);
            }
            menu = menu.entry(item);
        }
        let manage = {
            let weak = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.open_settings_page(SettingsPage::Accounts, window, cx)
                });
            }
        };
        let logout = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| {
                    workspace
                        .session
                        .update(cx, |session, cx| session.logout(cx))
                });
            }
        };
        let menu = menu
            .separator()
            .entry(
                MenuItem::new("Manage accounts", manage)
                    .leading(menu_icon("user-cog", palette.popover_foreground)),
            )
            .entry(
                MenuItem::new("Log out", logout)
                    .leading(menu_icon("log-out", palette.destructive))
                    .destructive(),
            )
            .render(cx);
        Some(popup_at(
            point(anchor.right(), anchor.bottom() + px(2.)),
            Anchor::TopRight,
            menu,
        ))
    }
}

fn menu_icon(name: &'static str, color: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .size(MENU_AVATAR_SIZE)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(lucide(name).size(px(16.)).text_color(color))
}
