use std::time::Duration;

use chrono::Utc;
use gpui_kit::{AsyncApp, Context, WeakEntity};
use peepochat_config::TwitchAccount;
use peepochat_irc::send::ChatRateLimiter;
use peepochat_model::TwitchUser;
use peepochat_twitch::auth::{
    TokenSet, ValidatedToken, refresh_access_token, revoke_token, validate_token,
};
use peepochat_twitch::helix::HelixClient;
use tokio::sync::broadcast::error::RecvError;

use super::roster::{SavedAccount, StoredAccount};
use super::secrets::{AccountSecrets, migrate_legacy_credentials};
use super::{NoticeLevel, Session, SessionEvent};
use crate::runtime;

const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);
const MIN_REFRESH_DELAY: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_secs(60);
const REFRESH_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const UNKNOWN_TOKEN_LIFETIME_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthState {
    LoggedOut,
    Validating,
    Active,
    Expired,
}

enum RestoreOutcome {
    Valid {
        access_token: String,
        validated: ValidatedToken,
    },
    Refreshed {
        tokens: TokenSet,
        validated: ValidatedToken,
    },
    Offline {
        access_token: String,
        refresh_token: Option<String>,
    },
    RetryRefresh,
    Expired,
}

enum RefreshOutcome {
    Refreshed {
        tokens: TokenSet,
        validated: Option<ValidatedToken>,
    },
    Retry,
    Expired,
}

fn next_refresh_wait(expires_at_ms: f64, now_ms: f64) -> Option<Duration> {
    let remaining = expires_at_ms - REFRESH_MARGIN.as_millis() as f64 - now_ms;
    (remaining >= 1.0).then(|| Duration::from_millis(remaining as u64).min(REFRESH_CHECK_INTERVAL))
}

async fn request_token_refresh(client_id: String, refresh_token: String) -> RefreshOutcome {
    let http = runtime::http();
    let tokens = match refresh_access_token(&http, &client_id, &refresh_token).await {
        Ok(tokens) => tokens,
        Err(error) if error.is_invalid_grant() => {
            tracing::warn!(%error, "token refresh rejected");
            return RefreshOutcome::Expired;
        }
        Err(error) => {
            tracing::warn!(%error, "token refresh failed; retrying");
            return RefreshOutcome::Retry;
        }
    };
    match validate_token(&http, &tokens.access_token).await {
        Ok(validated) => RefreshOutcome::Refreshed {
            tokens,
            validated: Some(validated),
        },
        Err(error) if error.is_invalid_grant() => {
            tracing::warn!(%error, "refreshed token rejected");
            RefreshOutcome::Expired
        }
        Err(error) => {
            tracing::warn!(%error, "could not validate refreshed token");
            RefreshOutcome::Refreshed {
                tokens,
                validated: None,
            }
        }
    }
}

async fn validate_or_refresh(
    client_id: String,
    access_token: String,
    refresh_token: Option<String>,
) -> RestoreOutcome {
    let http = runtime::http();
    let has_access = !access_token.trim().is_empty();
    if has_access {
        match validate_token(&http, &access_token).await {
            Ok(validated) => {
                return RestoreOutcome::Valid {
                    access_token,
                    validated,
                };
            }
            Err(error) if !error.is_invalid_grant() => {
                return RestoreOutcome::Offline {
                    access_token,
                    refresh_token: None,
                };
            }
            Err(_) => {}
        }
    }
    let Some(refresh) = refresh_token.filter(|token| !token.trim().is_empty()) else {
        return RestoreOutcome::Expired;
    };
    match refresh_access_token(&http, &client_id, &refresh).await {
        Ok(tokens) => match validate_token(&http, &tokens.access_token).await {
            Ok(validated) => RestoreOutcome::Refreshed { tokens, validated },
            Err(error) if !error.is_invalid_grant() => RestoreOutcome::Offline {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
            },
            Err(_) => RestoreOutcome::Expired,
        },
        Err(error) if !error.is_invalid_grant() => {
            if has_access {
                RestoreOutcome::Offline {
                    access_token,
                    refresh_token: None,
                }
            } else {
                RestoreOutcome::RetryRefresh
            }
        }
        Err(_) => RestoreOutcome::Expired,
    }
}

pub(super) async fn revoke_account_tokens(
    client_id: &str,
    stored: Option<&AccountSecrets>,
    in_memory_access_token: Option<&str>,
) {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return;
    }
    let http = runtime::http();
    let access_token = stored
        .map(|secrets| secrets.access_token.trim())
        .filter(|token| !token.is_empty())
        .or_else(|| {
            in_memory_access_token
                .map(str::trim)
                .filter(|token| !token.is_empty())
        });
    if let Some(token) = access_token {
        let _ = revoke_token(&http, client_id, token).await;
    }
    if let Some(refresh) = stored
        .and_then(|secrets| secrets.refresh_token.as_deref())
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        let _ = revoke_token(&http, client_id, refresh).await;
    }
}

impl Session {
    pub fn saved_accounts(&self) -> Vec<SavedAccount> {
        self.roster.to_saved_accounts()
    }

    pub fn active_account_id(&self) -> Option<&str> {
        self.account().map(|account| account.id.as_str())
    }

    pub(super) fn bootstrap_auth(&mut self, roster_needs_save: bool, cx: &mut Context<Self>) {
        let active_account = self.account().cloned();
        self.auth = if active_account.is_some() {
            AuthState::Validating
        } else {
            AuthState::LoggedOut
        };
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        let dir = self.dir.clone();
        let startup_config = self.config.clone();
        let startup_roster = self.roster.clone();
        let roster_writer = self.roster_writer.clone();
        let config_writer = self.writer.clone();
        let secrets = self.secrets.clone();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let active_for_worker = active_account.clone();
            let loaded_secret = secrets
                .run(move |backend| {
                    let config_for_strip = startup_config.clone();
                    if let Err(error) = migrate_legacy_credentials(
                        &dir,
                        &startup_config,
                        &startup_roster,
                        roster_needs_save,
                        &roster_writer,
                        backend,
                        || config_writer.strip_token_on_disk(&config_for_strip),
                    ) {
                        tracing::error!(%error, "failed to migrate legacy credentials");
                    }
                    active_for_worker
                        .as_ref()
                        .and_then(|account| match backend.get(&account.id) {
                            Ok(secret) => secret,
                            Err(error) => {
                                tracing::error!(%error, "failed to load account secrets");
                                None
                            }
                        })
                })
                .await
                .ok()
                .flatten();

            let Some(account) = active_account else {
                return;
            };
            let access_token = loaded_secret
                .as_ref()
                .map(|secret| secret.access_token.clone())
                .filter(|token| !token.trim().is_empty())
                .unwrap_or_else(|| account.access_token.clone());
            let refresh_token = loaded_secret.and_then(|secret| secret.refresh_token);
            let fallback_token = access_token.clone();
            let outcome = runtime::spawn(validate_or_refresh(
                account.client_id.clone(),
                access_token,
                refresh_token,
            ))
            .await
            .unwrap_or_else(|_| {
                if fallback_token.trim().is_empty() {
                    RestoreOutcome::RetryRefresh
                } else {
                    RestoreOutcome::Offline {
                        access_token: fallback_token,
                        refresh_token: None,
                    }
                }
            });
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                session.finish_restore_outcome(outcome, cx);
            });
        })
        .detach();
    }

    pub(super) fn restore_auth(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account().cloned() else {
            self.auth = AuthState::LoggedOut;
            return;
        };
        self.auth = AuthState::Validating;
        self.auth_generation = self.auth_generation.wrapping_add(1);
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        let generation = self.auth_generation;
        let secrets = self.secrets.clone();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let loaded_secret = secrets.get(account.id.clone()).await.ok().flatten();
            let access_token = loaded_secret
                .as_ref()
                .map(|secret| secret.access_token.clone())
                .filter(|token| !token.trim().is_empty())
                .unwrap_or_else(|| account.access_token.clone());
            let refresh_token = loaded_secret.and_then(|secret| secret.refresh_token);
            let fallback_token = access_token.clone();
            let outcome = runtime::spawn(validate_or_refresh(
                account.client_id.clone(),
                access_token,
                refresh_token,
            ))
            .await
            .unwrap_or_else(|_| {
                if fallback_token.trim().is_empty() {
                    RestoreOutcome::RetryRefresh
                } else {
                    RestoreOutcome::Offline {
                        access_token: fallback_token,
                        refresh_token: None,
                    }
                }
            });
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                session.finish_restore_outcome(outcome, cx);
            });
        })
        .detach();
    }

    fn finish_restore_outcome(&mut self, outcome: RestoreOutcome, cx: &mut Context<Self>) {
        match outcome {
            RestoreOutcome::Valid {
                access_token,
                validated,
            } => {
                self.apply_validated(&validated, Some(access_token), None, cx);
                self.on_authenticated(cx);
            }
            RestoreOutcome::Refreshed { tokens, validated } => {
                self.apply_validated(
                    &validated,
                    Some(tokens.access_token),
                    tokens.refresh_token,
                    cx,
                );
                self.on_authenticated(cx);
            }
            RestoreOutcome::Offline {
                access_token,
                refresh_token,
            } => {
                if let Some(account) = self.config.twitch.account.as_mut() {
                    account.access_token = access_token.clone();
                    if refresh_token.is_some() {
                        self.secrets.upsert_tokens_queued(
                            account.id.clone(),
                            access_token,
                            refresh_token,
                        );
                    }
                }
                self.on_authenticated(cx);
            }
            RestoreOutcome::RetryRefresh => self.retry_refresh_later(cx),
            RestoreOutcome::Expired => self.mark_expired(cx),
        }
    }

    fn apply_validated(
        &mut self,
        validated: &ValidatedToken,
        access_token: Option<String>,
        refresh_token: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let expires_at = (validated.expires_in > 0)
            .then(|| Utc::now().timestamp_millis() as f64 + validated.expires_in as f64 * 1000.0);
        let login = validated.login.clone();
        let scopes = validated.scopes.clone();
        let next_token = access_token.clone();
        self.update_config(cx, |config| {
            let mut next = config.clone();
            if let Some(account) = next.twitch.account.as_mut() {
                if let Some(token) = next_token {
                    account.access_token = token;
                }
                if !login.is_empty() {
                    account.login = login;
                }
                account.scopes = scopes;
                account.access_token_expires_at = expires_at;
            }
            next
        });
        if let Some(account) = self.account().cloned() {
            if !account.access_token.trim().is_empty() || refresh_token.is_some() {
                self.secrets.upsert_tokens_queued(
                    account.id.clone(),
                    account.access_token.clone(),
                    refresh_token,
                );
            }
            if self.roster.sync_from_twitch_account(&account, Some(false)) {
                self.save_roster(cx);
            }
            if let Some(helix) = &self.helix {
                helix.set_access_token(Some(account.access_token));
            }
        }
        self.update_send_credentials();
    }

    fn mark_expired(&mut self, cx: &mut Context<Self>) {
        self.auth = AuthState::Expired;
        self.stop_send_connection();
        self.stop_eventsub();
        self.cancel_token_tasks();
        if let Some(active_id) = self.active_account_id().map(str::to_owned)
            && self.roster.set_expired(&active_id, true)
        {
            self.save_roster(cx);
        }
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
        let generation = self.auth_generation;
        self.refresh_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                cx.background_executor().timer(MIN_REFRESH_DELAY).await;
                while let Some(wait) =
                    next_refresh_wait(expires_at, Utc::now().timestamp_millis() as f64)
                {
                    cx.background_executor().timer(wait).await;
                }
                let _ = this.update(cx, |session, cx| {
                    if session.auth_generation == generation {
                        session.refresh_access_token(cx);
                    }
                });
            },
        ));
    }

    pub(super) fn watch_auth_invalidation(&mut self, helix: &HelixClient, cx: &mut Context<Self>) {
        let mut invalidations = helix.subscribe_auth_invalidation();
        self.auth_watch_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                loop {
                    match invalidations.recv().await {
                        Ok(token) => {
                            if this
                                .update(cx, |session, cx| session.verify_access_token(&token, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            },
        ));
    }

    pub(super) fn verify_current_access_token(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = self.account().map(|account| account.access_token.clone()) {
            self.verify_access_token(&token, cx);
        }
    }

    fn verify_access_token(&mut self, rejected: &str, cx: &mut Context<Self>) {
        if self.auth != AuthState::Active
            || self.token_request.is_some()
            || self.token_check.is_some()
        {
            return;
        }
        let Some(token) = self
            .account()
            .map(|account| account.access_token.clone())
            .filter(|token| token.trim() == rejected.trim())
        else {
            return;
        };
        #[cfg(test)]
        if self.offline_mode {
            self.token_check = Some(gpui_kit::Task::ready(()));
            return;
        }
        let generation = self.auth_generation;
        self.token_check = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                let candidate = token.clone();
                let result =
                    runtime::spawn(
                        async move { validate_token(&runtime::http(), &candidate).await },
                    )
                    .await;
                let _ = this.update(cx, |session, cx| {
                    if session.auth_generation != generation {
                        return;
                    }
                    session.token_check = None;
                    if matches!(&result, Ok(Err(error)) if error.is_invalid_grant()) {
                        session.refresh_access_token(cx);
                    } else if let Some(helix) = &session.helix {
                        helix.reset_auth_invalidation(Some(&token));
                    }
                });
            },
        ));
    }

    pub(super) fn refresh_access_token(&mut self, cx: &mut Context<Self>) {
        if self.token_request.is_some() {
            return;
        }
        let Some(account) = self.account().cloned() else {
            return;
        };
        self.token_check = None;
        let generation = self.auth_generation;
        let secrets = self.secrets.clone();
        self.token_request = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                let result = match secrets.get(account.id.clone()).await {
                    Ok(stored) => {
                        let refresh_token = stored
                            .and_then(|secret| secret.refresh_token)
                            .filter(|token| !token.trim().is_empty());
                        match refresh_token {
                            Some(refresh_token) => runtime::spawn(request_token_refresh(
                                account.client_id,
                                refresh_token,
                            ))
                            .await
                            .unwrap_or(RefreshOutcome::Retry),
                            None => RefreshOutcome::Expired,
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "failed to load refresh token");
                        RefreshOutcome::Retry
                    }
                };
                let _ = this.update(cx, |session, cx| {
                    if session.auth_generation == generation {
                        session.finish_token_refresh(result, cx);
                    }
                });
            },
        ));
    }

    fn finish_token_refresh(&mut self, outcome: RefreshOutcome, cx: &mut Context<Self>) {
        self.token_request = None;
        let (tokens, validated) = match outcome {
            RefreshOutcome::Refreshed { tokens, validated } => (tokens, validated),
            RefreshOutcome::Retry => {
                self.retry_refresh_later(cx);
                return;
            }
            RefreshOutcome::Expired => {
                self.mark_expired(cx);
                return;
            }
        };
        let Some(account) = self.account() else {
            return;
        };
        let validated = validated.unwrap_or_else(|| ValidatedToken {
            client_id: account.client_id.clone(),
            login: account.login.clone(),
            user_id: account.id.clone(),
            expires_in: tokens.expires_in.unwrap_or(UNKNOWN_TOKEN_LIFETIME_SECS),
            scopes: if tokens.scopes.is_empty() {
                account.scopes.clone()
            } else {
                tokens.scopes.clone()
            },
        });
        self.apply_validated(
            &validated,
            Some(tokens.access_token),
            tokens.refresh_token,
            cx,
        );
        if self.helix.is_none() {
            self.on_authenticated(cx);
            return;
        }
        self.auth = AuthState::Active;
        cx.emit(SessionEvent::AuthChanged);
        cx.notify();
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        if self.send.is_none() {
            self.start_send_connection(cx);
        }
        if self.eventsub.is_none() {
            self.start_eventsub(cx);
        } else {
            self.eventsub_desired = None;
            self.sync_eventsub(cx);
        }
        self.load_blocked_users(cx);
        self.schedule_token_refresh(cx);
        self.start_polling(cx);
    }

    fn retry_refresh_later(&mut self, cx: &mut Context<Self>) {
        let generation = self.auth_generation;
        self.refresh_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                cx.background_executor().timer(RETRY_DELAY).await;
                let _ = this.update(cx, |session, cx| {
                    if session.auth_generation == generation {
                        session.refresh_access_token(cx);
                    }
                });
            },
        ));
    }

    fn cancel_token_tasks(&mut self) {
        self.refresh_task = None;
        self.token_request = None;
        self.token_check = None;
    }

    fn persist_active_account_before_switch(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.account().cloned() else {
            return;
        };
        if self.roster.sync_from_twitch_account(&current, None) {
            self.save_roster(cx);
        }
        if !current.access_token.trim().is_empty() {
            self.secrets
                .upsert_tokens_queued(current.id, current.access_token, None);
        }
    }

    pub(super) fn deactivate_active_account(&mut self, cx: &mut Context<Self>) {
        self.stop_send_connection();
        self.stop_eventsub();
        self.cancel_token_tasks();
        self._poll_task = None;
        self.auth_watch_task = None;
        self.helix = None;
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.global_badges = Default::default();
        self.user_emotes.clear();
        self.global_twitch_emotes.clear();
        self.broadcaster_profiles.clear();
        self.resolved_profile_ids.clear();
        self.inflight_profile_ids.clear();
        self.clear_blocked_users();
        self.rate_limiter = ChatRateLimiter::new();
        self.last_sent_at.clear();
        self.send_block_tasks.clear();
        for assets in self.room_assets.values_mut() {
            assets.channel_badges = None;
            assets.twitch_channel_emotes.clear();
            assets.twitch_user_emotes.clear();
            assets.loading_room_id = None;
        }
        for room in self.rooms.values() {
            room.update(cx, |room, cx| room.clear_account_state(cx));
        }
        let logins: Vec<String> = self.rooms.keys().cloned().collect();
        for login in logins {
            self.rebuild_room_badges(&login, cx);
            self.rebuild_room_catalog(&login, cx);
        }
    }

    pub fn switch_account(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.active_account_id() == Some(id) {
            return;
        }
        let Some(target) = self.roster.get(id).cloned() else {
            return;
        };
        self.persist_active_account_before_switch(cx);
        self.deactivate_active_account(cx);
        self.auth = AuthState::Validating;
        self.update_config(cx, |config| {
            let mut next = config.clone();
            next.twitch.account = Some(target.to_twitch_account(String::new()));
            next
        });
        cx.emit(SessionEvent::AuthChanged);
        cx.notify();
        self.restore_auth(cx);
    }

    pub fn remove_account(&mut self, id: &str, cx: &mut Context<Self>) {
        let was_active = self.active_account_id() == Some(id);
        let removed = self.roster.remove(id);
        if !was_active && removed.is_none() {
            return;
        }
        let client_id = removed
            .as_ref()
            .map(|(_, account)| account.client_id.clone())
            .or_else(|| {
                self.account()
                    .filter(|account| account.id == id)
                    .map(|account| account.client_id.clone())
            })
            .filter(|client_id| !client_id.trim().is_empty())
            .unwrap_or_else(runtime::twitch_client_id);
        let in_memory_token = self
            .account()
            .filter(|account| account.id == id)
            .map(|account| account.access_token.clone())
            .filter(|token| !token.trim().is_empty());
        if removed.is_some() {
            self.save_roster(cx);
        }
        let taken_rx = self.secrets.take_queued(id.to_owned());
        #[cfg(test)]
        let offline = self.offline_mode;
        #[cfg(not(test))]
        let offline = false;
        if !offline {
            runtime::spawn(async move {
                let stored = taken_rx.await.ok().and_then(Result::ok).flatten();
                revoke_account_tokens(&client_id, stored.as_ref(), in_memory_token.as_deref())
                    .await;
            });
        }
        if !was_active {
            cx.emit(SessionEvent::AuthChanged);
            cx.notify();
            return;
        }
        self.deactivate_active_account(cx);
        let next = removed
            .and_then(|(index, _)| self.roster.next_after_removal(index))
            .or_else(|| self.roster.accounts.first())
            .cloned();
        if let Some(next_account) = next {
            self.auth = AuthState::Validating;
            self.update_config(cx, |config| {
                let mut next = config.clone();
                next.twitch.account = Some(next_account.to_twitch_account(String::new()));
                next
            });
            cx.emit(SessionEvent::AuthChanged);
            cx.notify();
            self.restore_auth(cx);
        } else {
            self.auth = AuthState::LoggedOut;
            self.update_config(cx, |config| {
                let mut next = config.clone();
                next.twitch.account = None;
                next
            });
            cx.emit(SessionEvent::AuthChanged);
            cx.notify();
        }
    }

    pub fn complete_login(
        &mut self,
        tokens: TokenSet,
        validated: ValidatedToken,
        user: Option<TwitchUser>,
        cx: &mut Context<Self>,
    ) {
        if self
            .active_account_id()
            .is_some_and(|active_id| active_id != validated.user_id)
        {
            self.persist_active_account_before_switch(cx);
        }
        if self.account().is_some()
            || self.helix.is_some()
            || self.send.is_some()
            || self.eventsub.is_some()
        {
            self.deactivate_active_account(cx);
        }
        let expires_at = (validated.expires_in > 0)
            .then(|| Utc::now().timestamp_millis() as f64 + validated.expires_in as f64 * 1000.0);
        let existing = self.roster.get(&validated.user_id).cloned();
        let account = TwitchAccount {
            id: validated.user_id.clone(),
            login: validated.login.clone(),
            display_name: user
                .as_ref()
                .map(|user| user.display_name.clone())
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    existing
                        .as_ref()
                        .map(|entry| entry.display_name.clone())
                        .filter(|name| !name.is_empty())
                })
                .unwrap_or_else(|| validated.login.clone()),
            profile_image_url: user
                .as_ref()
                .map(|user| user.profile_image_url.clone())
                .filter(|url| !url.is_empty())
                .or_else(|| {
                    existing
                        .as_ref()
                        .map(|entry| entry.profile_image_url.clone())
                })
                .unwrap_or_default(),
            banner_image_url: existing
                .as_ref()
                .map(|entry| entry.banner_image_url.clone())
                .unwrap_or_default(),
            access_token: tokens.access_token.clone(),
            client_id: validated.client_id.clone(),
            scopes: validated.scopes.clone(),
            access_token_expires_at: expires_at,
        };
        self.secrets.set_queued(
            validated.user_id,
            AccountSecrets {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
            },
        );
        self.roster
            .upsert(StoredAccount::from_twitch_account(&account, false));
        self.save_roster(cx);
        self.update_config(cx, |config| {
            let mut next = config.clone();
            next.twitch.account = Some(account);
            next
        });
        self.on_authenticated(cx);
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_account_id().map(str::to_owned) else {
            return;
        };
        self.remove_account(&id, cx);
    }

    pub(super) fn refresh_active_profile(
        &mut self,
        helix: HelixClient,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move { helix.get_current_user().await }).await;
            let Ok(Ok(user)) = result else {
                return;
            };
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                session.apply_account_profile(&user, cx);
            });
        })
        .detach();
    }

    pub(super) fn apply_account_profile(&mut self, user: &TwitchUser, cx: &mut Context<Self>) {
        if self.active_account_id() != Some(user.id.as_str()) {
            return;
        }
        let roster_changed = self.roster.update_profile(user);
        if roster_changed {
            self.save_roster(cx);
        }
        let config_changed = self.account().is_some_and(|account| {
            (!user.login.is_empty() && account.login != user.login)
                || (!user.display_name.is_empty() && account.display_name != user.display_name)
                || (!user.profile_image_url.is_empty()
                    && account.profile_image_url != user.profile_image_url)
        });
        if config_changed {
            let login = user.login.clone();
            let display_name = user.display_name.clone();
            let profile_image_url = user.profile_image_url.clone();
            self.update_config(cx, |config| {
                let mut next = config.clone();
                if let Some(account) = next.twitch.account.as_mut() {
                    if !login.is_empty() {
                        account.login = login;
                    }
                    if !display_name.is_empty() {
                        account.display_name = display_name;
                    }
                    if !profile_image_url.is_empty() {
                        account.profile_image_url = profile_image_url;
                    }
                }
                next
            });
        }
        if roster_changed || config_changed {
            cx.emit(SessionEvent::AuthChanged);
            cx.notify();
        }
    }
}

pub async fn fetch_login_user(client_id: String, access_token: String) -> Option<TwitchUser> {
    let helix = HelixClient::new(runtime::http(), client_id, Some(access_token));
    helix.get_current_user().await.ok()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Entity, TestAppContext};
    use peepochat_config::create_default_config;

    use super::*;

    fn tokens(access: &str, refresh: &str) -> TokenSet {
        TokenSet {
            access_token: access.into(),
            refresh_token: Some(refresh.into()),
            expires_in: Some(3600),
            scopes: vec!["chat:read".into()],
        }
    }

    fn logged_in(dir: &std::path::Path, cx: &mut TestAppContext) -> Entity<Session> {
        runtime::init().unwrap();
        let session = cx.update(|cx| Session::offline(dir.into(), create_default_config(), cx));
        session.update(cx, |session, cx| {
            let validated = ValidatedToken {
                client_id: "client".into(),
                login: "alice".into(),
                user_id: "1".into(),
                expires_in: 3600,
                scopes: vec!["chat:read".into()],
            };
            session.complete_login(tokens("old", "refresh-old"), validated, None, cx);
        });
        session
    }

    #[test]
    fn refresh_wait_follows_the_wall_clock() {
        let margin = REFRESH_MARGIN.as_millis() as f64;
        let expires_at = 10_000_000.0;
        assert_eq!(
            next_refresh_wait(expires_at, 0.0),
            Some(REFRESH_CHECK_INTERVAL)
        );
        assert_eq!(
            next_refresh_wait(expires_at, expires_at - margin - 5_000.0),
            Some(Duration::from_secs(5))
        );
        assert_eq!(next_refresh_wait(expires_at, expires_at - margin), None);
        assert_eq!(next_refresh_wait(expires_at, expires_at + 1.0e9), None);
    }

    #[gpui_kit::test]
    fn only_the_current_rejected_token_is_verified(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = logged_in(dir.path(), cx);
        session.update(cx, |session, cx| {
            session.verify_access_token("stale", cx);
            assert!(session.token_check.is_none());
            session.verify_access_token("old", cx);
            assert!(session.token_check.is_some());
        });
    }

    #[gpui_kit::test]
    fn unvalidated_refresh_keeps_the_rotated_tokens(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = logged_in(dir.path(), cx);
        let secrets = session.update(cx, |session, cx| {
            session.finish_token_refresh(
                RefreshOutcome::Refreshed {
                    tokens: tokens("new", "refresh-new"),
                    validated: None,
                },
                cx,
            );
            assert_eq!(session.auth(), &AuthState::Active);
            assert_eq!(session.account().unwrap().access_token, "new");
            assert_eq!(
                session.helix.as_ref().unwrap().access_token().as_deref(),
                Some("new")
            );
            session.secrets.clone()
        });
        let stored = futures::executor::block_on(secrets.get("1".into()))
            .unwrap()
            .unwrap();
        assert_eq!(stored.access_token, "new");
        assert_eq!(stored.refresh_token.as_deref(), Some("refresh-new"));
    }

    #[gpui_kit::test]
    fn failed_refresh_expires_only_when_rejected(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let session = logged_in(dir.path(), cx);
        session.update(cx, |session, cx| {
            session.finish_token_refresh(RefreshOutcome::Retry, cx);
            assert_eq!(session.auth(), &AuthState::Active);
            assert!(session.refresh_task.is_some());
            session.finish_token_refresh(RefreshOutcome::Expired, cx);
            assert_eq!(session.auth(), &AuthState::Expired);
            assert!(session.refresh_task.is_none());
        });
    }
}
