use std::time::Duration;

use chrono::Utc;
use gpui_kit::{AsyncApp, Context, WeakEntity};
use peepochat_config::TwitchAccount;
use peepochat_twitch::auth::{
    AuthError, TokenSet, ValidatedToken, refresh_access_token, revoke_token, validate_token,
};
use peepochat_twitch::helix::HelixClient;

use super::{NoticeLevel, Session, SessionEvent, StoredCredentials};
use crate::runtime;

const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);
const MIN_REFRESH_DELAY: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthState {
    LoggedOut,
    Validating,
    Active,
    Expired,
}

enum RestoreOutcome {
    Valid(ValidatedToken),
    Refreshed(TokenSet, ValidatedToken),
    Expired,
    Offline,
}

impl Session {
    pub(super) fn restore_auth(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account().cloned() else {
            self.auth = super::AuthState::LoggedOut;
            return;
        };
        self.auth = AuthState::Validating;
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        let refresh = self
            .credentials
            .load()
            .filter(|stored| stored.user_id == account.id)
            .map(|stored| stored.refresh_token);
        let client_id = account.client_id.clone();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let outcome = runtime::spawn(async move {
                let http = runtime::http();
                match validate_token(&http, &account.access_token).await {
                    Ok(validated) => return RestoreOutcome::Valid(validated),
                    Err(error) if error.is_transient() => return RestoreOutcome::Offline,
                    Err(_) => {}
                }
                let Some(refresh) = refresh else {
                    return RestoreOutcome::Expired;
                };
                match refresh_access_token(&http, &client_id, &refresh).await {
                    Ok(tokens) => match validate_token(&http, &tokens.access_token).await {
                        Ok(validated) => RestoreOutcome::Refreshed(tokens, validated),
                        Err(error) if error.is_transient() => RestoreOutcome::Offline,
                        Err(_) => RestoreOutcome::Expired,
                    },
                    Err(error) if error.is_transient() => RestoreOutcome::Offline,
                    Err(_) => RestoreOutcome::Expired,
                }
            })
            .await
            .unwrap_or(RestoreOutcome::Offline);
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match outcome {
                    RestoreOutcome::Valid(validated) => {
                        session.apply_validated(&validated, None, cx);
                        session.on_authenticated(cx);
                    }
                    RestoreOutcome::Refreshed(tokens, validated) => {
                        session.apply_validated(&validated, Some(&tokens), cx);
                        session.on_authenticated(cx);
                    }
                    RestoreOutcome::Offline => {
                        session.on_authenticated(cx);
                    }
                    RestoreOutcome::Expired => session.mark_expired(cx),
                }
            });
        })
        .detach();
    }

    fn apply_validated(
        &mut self,
        validated: &ValidatedToken,
        tokens: Option<&TokenSet>,
        cx: &mut Context<Self>,
    ) {
        let expires_at =
            Utc::now().timestamp_millis() as f64 + validated.expires_in as f64 * 1000.0;
        if let Some(tokens) = tokens
            && let Some(refresh) = tokens.refresh_token.clone()
            && let Err(error) = self.credentials.save(&StoredCredentials {
                user_id: validated.user_id.clone(),
                refresh_token: refresh,
            })
        {
            tracing::error!(%error, "failed to store refresh token");
        }
        let access_token = tokens.map(|tokens| tokens.access_token.clone());
        let scopes = validated.scopes.clone();
        self.update_config(cx, |config| {
            let mut next = config.clone();
            if let Some(account) = next.twitch.account.as_mut() {
                if let Some(token) = access_token {
                    account.access_token = token;
                }
                account.scopes = scopes;
                account.access_token_expires_at = (validated.expires_in > 0).then_some(expires_at);
            }
            next
        });
        if let Some(helix) = &self.helix
            && let Some(account) = self.account()
        {
            helix.set_access_token(Some(account.access_token.clone()));
        }
        self.update_send_credentials();
    }

    fn mark_expired(&mut self, cx: &mut Context<Self>) {
        self.auth = AuthState::Expired;
        self.stop_send_connection();
        self.stop_eventsub();
        self.refresh_task = None;
        cx.emit(SessionEvent::AuthChanged);
        self.emit_notice(
            NoticeLevel::Error,
            "Your session has expired, please log back in to send messages.",
            cx,
        );
        cx.notify();
    }

    pub(super) fn schedule_token_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(expires_at) = self
            .account()
            .and_then(|account| account.access_token_expires_at)
        else {
            self.refresh_task = None;
            return;
        };
        let remaining_ms = expires_at - Utc::now().timestamp_millis() as f64;
        let delay = Duration::from_millis(remaining_ms.max(0.0) as u64)
            .saturating_sub(REFRESH_MARGIN)
            .max(MIN_REFRESH_DELAY);
        self.refresh_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |session, cx| session.refresh_access_token(cx));
            },
        ));
    }

    pub(super) fn refresh_access_token(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account().cloned() else {
            return;
        };
        let Some(stored) = self
            .credentials
            .load()
            .filter(|stored| stored.user_id == account.id)
        else {
            self.mark_expired(cx);
            return;
        };
        self.refresh_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                let result = runtime::spawn(async move {
                    let http = runtime::http();
                    let tokens =
                        refresh_access_token(&http, &account.client_id, &stored.refresh_token)
                            .await?;
                    let validated = validate_token(&http, &tokens.access_token).await?;
                    Ok::<_, AuthError>((tokens, validated))
                })
                .await;
                let _ = this.update(cx, |session, cx| match result {
                    Ok(Ok((tokens, validated))) => {
                        session.apply_validated(&validated, Some(&tokens), cx);
                        if session.send.is_none() {
                            session.start_send_connection(cx);
                        }
                        if session.eventsub.is_none() {
                            session.start_eventsub(cx);
                        } else {
                            session.sync_eventsub(cx);
                        }
                        session.auth = AuthState::Active;
                        session.load_blocked_users(cx);
                        session.schedule_token_refresh(cx);
                        cx.notify();
                    }
                    Ok(Err(error)) if error.is_transient() => session.retry_refresh_later(cx),
                    Err(_) => session.retry_refresh_later(cx),
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "token refresh rejected");
                        session.mark_expired(cx);
                    }
                });
            },
        ));
    }

    fn retry_refresh_later(&mut self, cx: &mut Context<Self>) {
        self.refresh_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                cx.background_executor().timer(RETRY_DELAY).await;
                let _ = this.update(cx, |session, cx| session.refresh_access_token(cx));
            },
        ));
    }

    pub fn complete_login(
        &mut self,
        tokens: TokenSet,
        validated: ValidatedToken,
        user: Option<peepochat_model::TwitchUser>,
        cx: &mut Context<Self>,
    ) {
        let expires_at = (validated.expires_in > 0)
            .then(|| Utc::now().timestamp_millis() as f64 + validated.expires_in as f64 * 1000.0);
        if let Some(refresh) = tokens.refresh_token.clone() {
            if let Err(error) = self.credentials.save(&StoredCredentials {
                user_id: validated.user_id.clone(),
                refresh_token: refresh,
            }) {
                tracing::error!(%error, "failed to store refresh token");
            }
        } else {
            self.credentials.clear();
        }
        let account = TwitchAccount {
            id: validated.user_id.clone(),
            login: validated.login.clone(),
            display_name: user
                .as_ref()
                .map(|user| user.display_name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| validated.login.clone()),
            profile_image_url: user
                .as_ref()
                .map(|user| user.profile_image_url.clone())
                .unwrap_or_default(),
            banner_image_url: String::new(),
            access_token: tokens.access_token.clone(),
            client_id: validated.client_id.clone(),
            scopes: validated.scopes.clone(),
            access_token_expires_at: expires_at,
        };
        self.update_config(cx, |config| {
            let mut next = config.clone();
            next.twitch.account = Some(account);
            next
        });
        self.on_authenticated(cx);
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        let account = self.account().cloned();
        self.stop_send_connection();
        self.stop_eventsub();
        self.refresh_task = None;
        self._poll_task = None;
        self.helix = None;
        self.credentials.clear();
        self.auth = AuthState::LoggedOut;
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.global_badges = Default::default();
        self.user_emotes.clear();
        self.global_twitch_emotes.clear();
        self.broadcaster_profiles.clear();
        self.resolved_profile_ids.clear();
        self.inflight_profile_ids.clear();
        self.clear_blocked_users();
        for assets in self.room_assets.values_mut() {
            assets.channel_badges = None;
            assets.twitch_channel_emotes.clear();
            assets.twitch_user_emotes.clear();
        }
        self.update_config(cx, |config| {
            let mut next = config.clone();
            next.twitch.account = None;
            next
        });
        if let Some(account) = account {
            runtime::spawn(async move {
                let _ =
                    revoke_token(&runtime::http(), &account.client_id, &account.access_token).await;
            });
        }
        let logins: Vec<String> = self.rooms.keys().cloned().collect();
        for login in logins {
            self.rebuild_room_badges(&login, cx);
            self.rebuild_room_catalog(&login, cx);
        }
        cx.emit(SessionEvent::AuthChanged);
        cx.notify();
    }
}

pub async fn fetch_login_user(
    client_id: String,
    access_token: String,
) -> Option<peepochat_model::TwitchUser> {
    let helix = HelixClient::new(runtime::http(), client_id, Some(access_token));
    helix.get_current_user().await.ok()
}
