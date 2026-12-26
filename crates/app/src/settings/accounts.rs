use gpui_kit::{
    AnyElement, AppContext, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::Settings;
use super::widgets::{group, section, tab};
use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::dialogs::login::{LoginDialog, LoginEvent};
use crate::session::{AuthState, SavedAccount};
use crate::theme::{ActivePalette, mono_font, radius};
use crate::ui::button::{ButtonSize, ButtonVariant, button, icon_button};
use crate::ui::motion;
use crate::ui::text::TailwindText;

impl Settings {
    fn open_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.login.is_some() {
            return;
        }
        let session = self.session.clone();
        let dialog = cx.new(|cx| LoginDialog::new(session, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |settings, _, event: &LoginEvent, _, cx| match event {
                LoginEvent::Dismiss => settings.close_login(cx),
            },
        )
        .detach();
        self.closing_login = None;
        self.login = Some(dialog);
        cx.notify();
    }

    pub(super) fn close_login(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.login.take() {
            self.closing_login = Some(dialog);
            cx.notify();
        }
    }

    pub(super) fn render_login(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sample = motion::presence(
            "settings-login-dialog",
            self.login.is_some(),
            motion::animate(motion::DIALOG_DURATION),
            window,
            cx,
        );
        if !sample.should_render() {
            self.closing_login = None;
            return None;
        }
        let closing = self.login.is_none();
        let dialog = self.login.as_ref().or(self.closing_login.as_ref())?.clone();
        let progress = motion::presence_progress(sample);
        Some(
            div()
                .id("settings-login-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(cx.palette().overlay.opacity(progress))
                .when(!closing, |this| {
                    this.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|settings, _, _, cx| settings.close_login(cx)),
                    )
                })
                .child(
                    div()
                        .opacity(progress)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(dialog),
                )
                .into_any_element(),
        )
    }

    fn render_account_row(
        &self,
        account: SavedAccount,
        active: bool,
        active_expired: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let expired = account.expired || (active && active_expired);
        let confirming = self.confirming_remove.as_deref() == Some(account.id.as_str());
        let badge = |label: &'static str, color: gpui_kit::Hsla| {
            div()
                .flex_shrink_0()
                .px_1p5()
                .rounded(radius(4.))
                .bg(color.opacity(if palette.is_dark { 0.2 } else { 0.12 }))
                .text_size(px(11.))
                .line_height(px(18.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(label)
        };
        let name = div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(account.display_name.clone()),
                    )
                    .when(active, |this| this.child(badge("Active", palette.primary)))
                    .when(expired, |this| {
                        this.child(badge("Expired", palette.destructive))
                    }),
            )
            .child(
                div()
                    .truncate()
                    .font_family(mono_font(cx))
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(account.login.clone()),
            );

        let id = account.id.clone();
        let actions = if confirming {
            let remove_id = id.clone();
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(
                    button(
                        SharedString::from(format!("settings-account-cancel-{id}")),
                        ButtonVariant::Ghost,
                        ButtonSize::Sm,
                        cx,
                    )
                    .child("Cancel")
                    .on_click(cx.listener(|settings, _, _, cx| {
                        settings.confirming_remove = None;
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        SharedString::from(format!("settings-account-confirm-{id}")),
                        ButtonVariant::Destructive,
                        ButtonSize::Sm,
                        cx,
                    )
                    .child(lucide("log-out").size(px(14.)))
                    .child("Remove")
                    .on_click(cx.listener(move |settings, _, _, cx| {
                        settings.confirming_remove = None;
                        let id = remove_id.clone();
                        settings
                            .session
                            .update(cx, |session, cx| session.remove_account(&id, cx));
                    })),
                )
        } else {
            let switch_id = id.clone();
            let remove_id = id.clone();
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .when(expired, |this| {
                    this.child(
                        button(
                            SharedString::from(format!("settings-account-reauth-{id}")),
                            ButtonVariant::Outline,
                            ButtonSize::Sm,
                            cx,
                        )
                        .child(lucide("refresh-ccw").size(px(14.)))
                        .child("Sign in again")
                        .on_click(
                            cx.listener(|settings, _, window, cx| settings.open_login(window, cx)),
                        ),
                    )
                })
                .when(!active && !expired, |this| {
                    this.child(
                        button(
                            SharedString::from(format!("settings-account-switch-{id}")),
                            ButtonVariant::Outline,
                            ButtonSize::Sm,
                            cx,
                        )
                        .child(lucide("arrow-right-left").size(px(14.)))
                        .child("Switch")
                        .on_click(cx.listener(
                            move |settings, _, _, cx| {
                                let id = switch_id.clone();
                                settings
                                    .session
                                    .update(cx, |session, cx| session.switch_account(&id, cx));
                            },
                        )),
                    )
                })
                .child(
                    icon_button(
                        SharedString::from(format!("settings-account-remove-{id}")),
                        "trash",
                        ButtonVariant::GhostDanger,
                        ButtonSize::IconSm,
                        cx,
                    )
                    .on_click(cx.listener(move |settings, _, _, cx| {
                        settings.confirming_remove = Some(remove_id.clone());
                        cx.notify();
                    })),
                )
        };

        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2p5()
            .child(channel_avatar(
                &account.login,
                Some(&account.profile_image_url),
                px(36.),
                cx,
            ))
            .child(name)
            .child(actions)
            .into_any_element()
    }

    pub(super) fn render_accounts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let accounts = session.saved_accounts();
        let active = session.active_account_id().map(str::to_owned);
        let active_expired = matches!(session.auth(), AuthState::Expired);
        if self
            .confirming_remove
            .as_ref()
            .is_some_and(|id| !accounts.iter().any(|account| &account.id == id))
        {
            self.confirming_remove = None;
        }

        let mut rows: Vec<AnyElement> = Vec::with_capacity(accounts.len() + 1);
        if accounts.is_empty() {
            rows.push(
                div()
                    .px_3()
                    .py_6()
                    .text_center()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child("You haven't added any accounts yet. Add one to start chatting.")
                    .into_any_element(),
            );
        }
        for account in accounts {
            let is_active = active.as_deref() == Some(account.id.as_str());
            rows.push(self.render_account_row(account, is_active, active_expired, cx));
        }

        let add = button(
            "settings-add-account",
            ButtonVariant::Outline,
            ButtonSize::Sm,
            cx,
        )
        .child(lucide("user-plus").size(px(14.)))
        .child("Add account")
        .on_click(cx.listener(|settings, _, window, cx| settings.open_login(window, cx)));

        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group(rows, cx))
            .child(div().flex().child(add));

        tab(vec![section(
            "Saved accounts",
            Some(
                "Switching accounts keeps chat connected. Only sending messages and moderation move to the new account.",
            ),
            content,
            cx,
        )])
    }
}
