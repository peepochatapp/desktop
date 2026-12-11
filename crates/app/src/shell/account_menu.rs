use gpui_kit::{
    Anchor, AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, div, linear_color_stop,
    linear_gradient, point, prelude::FluentBuilder, px,
};

use super::title_bar::icon_button;
use super::{Workspace, WorkspaceMenu};
use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::images::remote_image;
use crate::session::AuthState;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::menu::{capture_bounds, popover_at};
use crate::ui::text::{RADIUS_LG_INNER, ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

impl Workspace {
    pub(super) fn render_account_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let signed_in = session.config().twitch.account.is_some();
        let busy = matches!(session.auth(), AuthState::Validating);
        let open = signed_in && matches!(self.menu, Some(WorkspaceMenu::Account));
        icon_button("account-menu-button", "user", false, cx)
            .relative()
            .when(open, |this| this.bg(palette.accent))
            .when(busy, |this| this.opacity(0.5))
            .app_tooltip(Tooltip::text(if signed_in {
                "Account"
            } else {
                "Sign in with Twitch"
            }))
            .on_click(cx.listener(|workspace, _: &ClickEvent, window, cx| {
                if workspace.config(cx).twitch.account.is_none() {
                    workspace.open_login(window, cx);
                } else if matches!(workspace.menu, Some(WorkspaceMenu::Account)) {
                    workspace.close_menu(cx);
                } else {
                    workspace.set_menu(Some(WorkspaceMenu::Account), cx);
                }
            }))
            .child(capture_bounds(self.account_bounds.clone()))
            .into_any_element()
    }

    pub(super) fn render_account_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = *cx.palette();
        let anchor = self.account_bounds.get()?;
        let account = self.config(cx).twitch.account.clone()?;
        let dismiss = cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
            if !anchor.contains(&event.position) {
                workspace.close_menu(cx);
            }
        });
        let banner = (!account.banner_image_url.is_empty()).then(|| {
            remote_image(account.banner_image_url.clone())
                .absolute()
                .inset_0()
                .size_full()
                .rounded_t(RADIUS_LG_INNER)
        });
        let card = div()
            .id("account-card")
            .occlude()
            .w(px(300.))
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .bg(palette.popover)
            .shadow_lg()
            .on_mouse_down_out(dismiss)
            .child(
                div()
                    .relative()
                    .h(px(104.))
                    .overflow_hidden()
                    .rounded_t(RADIUS_LG_INNER)
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(palette.primary.opacity(0.45), 0.),
                        linear_color_stop(palette.background, 1.),
                    ))
                    .children(banner)
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(gpui_kit::transparent_black(), 0.3),
                        linear_color_stop(palette.popover, 1.),
                    ))),
            )
            .child(
                div()
                    .relative()
                    .mt(px(-40.))
                    .px_4()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .flex_shrink_0()
                            .rounded_full()
                            .border_4()
                            .border_color(palette.popover)
                            .bg(palette.popover)
                            .child(channel_avatar(
                                &account.login,
                                Some(&account.profile_image_url),
                                px(64.),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pb_1()
                            .child(
                                div()
                                    .truncate()
                                    .tw_text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.popover_foreground)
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
            )
            .child(
                div()
                    .m_3()
                    .p_1()
                    .flex()
                    .flex_col()
                    .tw_rounded_lg()
                    .bg(palette
                        .muted
                        .opacity(if palette.is_dark { 0.5 } else { 0.7 }))
                    .child(
                        div()
                            .px_2()
                            .pt_1()
                            .pb_0p5()
                            .tw_text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.muted_foreground)
                            .child("Accounts"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1p5()
                            .tw_rounded_md()
                            .child(channel_avatar(
                                &account.login,
                                Some(&account.profile_image_url),
                                px(24.),
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .tw_text_sm()
                                    .text_color(palette.popover_foreground)
                                    .child(account.display_name.clone()),
                            )
                            .child(
                                lucide("circle-check")
                                    .size(px(16.))
                                    .flex_shrink_0()
                                    .text_color(palette.primary),
                            ),
                    )
                    .child(div().mx_2().my_1().h_px().bg(palette.border))
                    .child(
                        button("logout", ButtonVariant::GhostDanger, ButtonSize::Sm, cx)
                            .w_full()
                            .justify_start()
                            .px_2()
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
            point(anchor.left(), anchor.bottom() + px(2.)),
            Anchor::TopLeft,
            card.into_any_element(),
        ))
    }
}
