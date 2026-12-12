use std::time::Duration;

use gpui_kit::{
    ClipboardItem, Context, EventEmitter, FontWeight, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use peepochat_twitch::auth::{
    DeviceAuthorization, DevicePoll, TWITCH_OAUTH_SCOPES, poll_device_token,
    start_device_authorization, validate_token,
};

use super::{dialog_frame, dialog_title};
use crate::chat::row::lucide;
use crate::runtime;
use crate::session::{Session, fetch_login_user};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::text::{ShadcnRadius, TailwindText};

const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);

pub enum LoginEvent {
    Dismiss,
}

enum LoginState {
    Starting,
    Waiting(DeviceAuthorization),
    Finishing,
    Failed(String),
}

pub struct LoginDialog {
    session: gpui_kit::Entity<Session>,
    state: LoginState,
    adding: bool,
    copied: bool,
    task: Option<Task<()>>,
}

impl EventEmitter<LoginEvent> for LoginDialog {}

impl LoginDialog {
    pub fn new(
        session: gpui_kit::Entity<Session>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let adding = !session.read(cx).saved_accounts().is_empty();
        let mut dialog = Self {
            session,
            state: LoginState::Starting,
            adding,
            copied: false,
            task: None,
        };
        dialog.start(cx);
        dialog
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.state = LoginState::Starting;
        self.copied = false;
        let client_id = runtime::twitch_client_id();
        self.task = Some(cx.spawn(async move |this, cx| {
            let http = runtime::http();
            let start_client = client_id.clone();
            let started = runtime::spawn(async move {
                start_device_authorization(&http, &start_client, TWITCH_OAUTH_SCOPES).await
            })
            .await;
            let authorization = match started {
                Ok(Ok(authorization)) => authorization,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |dialog, cx| {
                        dialog.fail(format!("Could not start sign in: {error}"), cx)
                    });
                    return;
                }
                Err(_) => return,
            };
            let device_code = authorization.device_code.clone();
            let mut interval = Duration::from_secs(authorization.interval.max(1));
            let expires =
                std::time::Instant::now() + Duration::from_secs(authorization.expires_in.max(1));
            if this
                .update(cx, |dialog, cx| {
                    dialog.state = LoginState::Waiting(authorization);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            loop {
                cx.background_executor().timer(interval).await;
                if std::time::Instant::now() >= expires {
                    let _ = this.update(cx, |dialog, cx| {
                        dialog.fail("The sign in code expired.".into(), cx)
                    });
                    return;
                }
                let http = runtime::http();
                let poll_client = client_id.clone();
                let poll_code = device_code.clone();
                let polled = runtime::spawn(async move {
                    poll_device_token(&http, &poll_client, TWITCH_OAUTH_SCOPES, &poll_code).await
                })
                .await;
                let tokens = match polled {
                    Ok(Ok(DevicePoll::Pending)) => continue,
                    Ok(Ok(DevicePoll::SlowDown)) => {
                        interval += SLOW_DOWN_STEP;
                        continue;
                    }
                    Ok(Ok(DevicePoll::Denied)) => {
                        let _ = this.update(cx, |dialog, cx| {
                            dialog.fail("Sign in was denied.".into(), cx)
                        });
                        return;
                    }
                    Ok(Ok(DevicePoll::Expired)) => {
                        let _ = this.update(cx, |dialog, cx| {
                            dialog.fail("The sign in code expired.".into(), cx)
                        });
                        return;
                    }
                    Ok(Ok(DevicePoll::Authorized(tokens))) => tokens,
                    Ok(Err(error)) if error.is_transient() => continue,
                    Ok(Err(error)) => {
                        let _ = this.update(cx, |dialog, cx| {
                            dialog.fail(format!("Sign in failed: {error}"), cx)
                        });
                        return;
                    }
                    Err(_) => return,
                };
                if this
                    .update(cx, |dialog, cx| {
                        dialog.state = LoginState::Finishing;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                let access_token = tokens.access_token.clone();
                let user_client = client_id.clone();
                let finished = runtime::spawn(async move {
                    let validated = validate_token(&runtime::http(), &access_token).await?;
                    let user = fetch_login_user(user_client, access_token).await;
                    Ok::<_, peepochat_twitch::auth::AuthError>((validated, user))
                })
                .await;
                let _ = this.update(cx, |dialog, cx| match finished {
                    Ok(Ok((validated, user))) => {
                        dialog.session.update(cx, |session, cx| {
                            session.complete_login(tokens, validated, user, cx)
                        });
                        cx.emit(LoginEvent::Dismiss);
                    }
                    Ok(Err(error)) => {
                        dialog.fail(format!("Could not verify the new session: {error}"), cx)
                    }
                    Err(_) => dialog.fail("Sign in was interrupted.".into(), cx),
                });
                return;
            }
        }));
        cx.notify();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.state = LoginState::Failed(message);
        cx.notify();
    }
}

impl Render for LoginDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .border_b_1()
            .border_color(palette.border)
            .p_3()
            .pl_4()
            .pr_2p5()
            .child(dialog_title(
                if self.adding {
                    "Add a Twitch account"
                } else {
                    "Sign in with Twitch"
                },
                cx,
            ))
            .child(
                button("login-close", ButtonVariant::Ghost, ButtonSize::IconSm, cx)
                    .child(lucide("x").size(px(16.)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LoginEvent::Dismiss))),
            );

        let muted = |text: &str| {
            div()
                .tw_text_sm()
                .text_color(palette.muted_foreground)
                .child(text.to_owned())
        };
        let body = match &self.state {
            LoginState::Starting => div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    lucide("loader-circle")
                        .size(px(16.))
                        .text_color(palette.muted_foreground),
                )
                .child(muted("Requesting a sign in code…"))
                .into_any_element(),
            LoginState::Finishing => div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    lucide("loader-circle")
                        .size(px(16.))
                        .text_color(palette.muted_foreground),
                )
                .child(muted("Finishing sign in…"))
                .into_any_element(),
            LoginState::Failed(message) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .tw_text_sm()
                        .text_color(palette.destructive)
                        .child(message.clone()),
                )
                .child(
                    button(
                        "login-retry",
                        ButtonVariant::Default,
                        ButtonSize::Default,
                        cx,
                    )
                    .w_full()
                    .child("Try again")
                    .on_click(cx.listener(|dialog, _, _, cx| dialog.start(cx))),
                )
                .into_any_element(),
            LoginState::Waiting(authorization) => {
                let code = authorization.user_code.clone();
                let url = authorization.verification_uri.clone();
                let copy_code = code.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(muted(if self.adding {
                        "Open Twitch in your browser while signed in as the account you want to add, then confirm this code."
                    } else {
                        "Open Twitch in your browser and confirm this code to connect your account."
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .tw_rounded_lg()
                            .bg(palette.muted.opacity(0.6))
                            .py_4()
                            .child(
                                div()
                                    .font_family(mono_font(cx))
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.foreground)
                                    .child(code),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("login-copy", ButtonVariant::Outline, ButtonSize::Default, cx)
                                    .flex_1()
                                    .child(lucide(if self.copied { "check" } else { "copy" }).size(px(16.)))
                                    .child(if self.copied { "Copied" } else { "Copy code" })
                                    .on_click(cx.listener(move |dialog, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy_code.clone()));
                                        dialog.copied = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("login-open", ButtonVariant::Default, ButtonSize::Default, cx)
                                    .flex_1()
                                    .child(lucide("external-link").size(px(16.)))
                                    .child("Open Twitch")
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child(lucide("loader-circle").size(px(12.)))
                            .child("Waiting for confirmation…"),
                    )
                    .into_any_element()
            }
        };

        dialog_frame("login-dialog", px(384.), cx)
            .child(header)
            .child(div().p_4().child(body))
    }
}
