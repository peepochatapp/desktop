use gpui_kit::component::TitleBar;
use gpui_kit::{
    Anchor, AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};

use super::{Workspace, WorkspaceMenu};
use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::session::AuthState;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::menu::popover_at;
use crate::ui::text::{ShadcnRadius, TailwindText};

impl Workspace {
    pub(super) fn render_title_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let account = session.config().twitch.account.clone();
        let busy = matches!(session.auth(), AuthState::Validating);

        let sidebar_toggle = button(
            "toggle-sidebar",
            ButtonVariant::Outline,
            ButtonSize::IconSm,
            cx,
        )
        .child(lucide("panel-left").size(px(16.)))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_sidebar(cx)));

        let account_button: AnyElement = match account {
            Some(account) => button("account-button", ButtonVariant::Outline, ButtonSize::Sm, cx)
                .px_1p5()
                .gap_1p5()
                .tw_text_sm()
                .when(busy, |this| this.opacity(0.5))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(|workspace, event: &ClickEvent, _, cx| {
                    workspace.menu = Some(WorkspaceMenu::Account {
                        position: event.position(),
                    });
                    cx.notify();
                }))
                .child(channel_avatar(
                    &account.login,
                    Some(&account.profile_image_url),
                    px(20.),
                    cx,
                ))
                .child(div().max_w(px(128.)).truncate().child(account.display_name))
                .into_any_element(),
            None => button("sign-in-button", ButtonVariant::Outline, ButtonSize::Sm, cx)
                .when(busy, |this| this.opacity(0.5))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(|workspace, _, window, cx| workspace.open_login(window, cx)))
                .child(lucide("user").size(px(14.)))
                .child("Sign in with Twitch")
                .into_any_element(),
        };

        let settings_button = button(
            "open-settings",
            ButtonVariant::Outline,
            ButtonSize::IconSm,
            cx,
        )
        .child(lucide("settings").size(px(16.)))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(|workspace, _, window, cx| workspace.open_settings(window, cx)));

        TitleBar::new()
            .h(px(44.))
            .pl(px(8.))
            .bg(palette.sidebar)
            .border_color(palette.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pr_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(sidebar_toggle)
                            .child(account_button),
                    )
                    .child(div().flex().items_center().gap_2().child(settings_button)),
            )
            .into_any_element()
    }

    pub(super) fn render_account_menu(
        &self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = *cx.palette();
        let account = self.session.read(cx).config().twitch.account.clone()?;
        let dismiss = cx.listener(|workspace, _, _, cx| {
            workspace.menu = None;
            cx.notify();
        });
        let card = div()
            .id("account-menu")
            .occlude()
            .w(px(320.))
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .bg(palette.popover)
            .shadow_md()
            .on_mouse_down_out(dismiss)
            .child(
                div()
                    .relative()
                    .h(px(128.))
                    .overflow_hidden()
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(palette.primary.opacity(0.4), 0.),
                        linear_color_stop(palette.background, 1.),
                    ))
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(gpui_kit::transparent_black(), 0.),
                        linear_color_stop(palette.popover, 1.),
                    )))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .pb_3()
                            .child(
                                div()
                                    .rounded_full()
                                    .border_2()
                                    .border_color(palette.popover.opacity(0.9))
                                    .shadow_sm()
                                    .child(channel_avatar(
                                        &account.login,
                                        Some(&account.profile_image_url),
                                        px(56.),
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .tw_text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.foreground)
                                            .child(account.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(mono_font(cx))
                                            .tw_text_xs()
                                            .text_color(palette.muted_foreground)
                                            .child(account.login.clone()),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_3()
                    .child(div().mb_3().h_px().bg(palette.border))
                    .child(
                        button("logout", ButtonVariant::Ghost, ButtonSize::Sm, cx)
                            .w_full()
                            .justify_start()
                            .child(lucide("log-out").size(px(14.)))
                            .child("Log out")
                            .on_click(cx.listener(|workspace, _, _, cx| {
                                workspace.menu = None;
                                workspace
                                    .session
                                    .update(cx, |session, cx| session.logout(cx));
                                cx.notify();
                            })),
                    ),
            );
        Some(popover_at(
            position,
            Anchor::TopLeft,
            card.into_any_element(),
        ))
    }
}
