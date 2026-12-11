use std::sync::Arc;

use gpui_kit::{AsyncApp, Context, Task, WeakEntity};
use peepochat_model::{BlockedUsers, TimelineItem};
use peepochat_twitch::commands::scopes::{SCOPE_BLOCKED_USERS_MANAGE, SCOPE_BLOCKED_USERS_READ};

use super::{NoticeLevel, Session};
use crate::runtime;

impl Session {
    pub fn hidden_users(&self) -> Option<Arc<BlockedUsers>> {
        (self.config.chat.hide_blocked_users && !self.blocked_users.is_empty())
            .then(|| self.blocked_users.clone())
    }

    pub fn is_user_blocked(&self, user_id: Option<&str>, login: &str) -> bool {
        self.blocked_users.contains(user_id, login)
    }

    pub fn can_manage_blocked_users(&self) -> bool {
        self.account().is_some_and(|account| {
            account
                .scopes
                .iter()
                .any(|scope| scope == SCOPE_BLOCKED_USERS_MANAGE)
        })
    }

    pub(super) fn retain_visible_items(&self, items: &mut Vec<TimelineItem>) {
        let Some(hidden) = self.hidden_users() else {
            return;
        };
        items.retain(|item| {
            item.chat_like()
                .is_none_or(|message| !hidden.matches_message(message))
        });
    }

    pub(super) fn purge_blocked_messages(&mut self, cx: &mut Context<Self>) {
        let Some(hidden) = self.hidden_users() else {
            return;
        };
        for room in self.rooms.values() {
            room.update(cx, |room, cx| room.purge_blocked(&hidden, cx));
        }
    }

    pub(super) fn clear_blocked_users(&mut self) {
        self.blocked_users = Arc::new(BlockedUsers::new());
    }

    pub(super) fn load_blocked_users(&mut self, cx: &mut Context<Self>) {
        let (Some(helix), Some(account)) = (self.helix.clone(), self.account().cloned()) else {
            return;
        };
        if !account
            .scopes
            .iter()
            .any(|scope| scope == SCOPE_BLOCKED_USERS_READ)
        {
            return;
        }
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result =
                runtime::spawn(async move { helix.get_blocked_users(&account.id).await }).await;
            let users = match result {
                Ok(Ok(users)) => users,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "failed to load blocked users");
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "blocked users task failed");
                    return;
                }
            };
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                session.blocked_users = Arc::new(BlockedUsers::from_entries(
                    users
                        .iter()
                        .map(|user| (user.user_id.as_str(), user.user_login.as_str())),
                ));
                session.purge_blocked_messages(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_blocked_change(
        &mut self,
        user_id: &str,
        login: &str,
        blocked: bool,
        cx: &mut Context<Self>,
    ) {
        let mut next = (*self.blocked_users).clone();
        let changed = if blocked {
            next.insert(user_id, login)
        } else {
            next.remove(user_id, login)
        };
        if !changed {
            return;
        }
        self.blocked_users = Arc::new(next);
        if blocked {
            self.purge_blocked_messages(cx);
        }
        cx.notify();
    }

    pub fn set_user_blocked(
        &mut self,
        user_id: &str,
        login: &str,
        display_name: &str,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (Some(helix), Some(account)) = (self.helix.clone(), self.account().cloned()) else {
            let action = if blocked { "block" } else { "unblock" };
            self.emit_notice(
                NoticeLevel::Error,
                format!("Sign in with Twitch to {action} users."),
                cx,
            );
            return Task::ready(());
        };
        if !self.can_manage_blocked_users() {
            self.emit_notice(
                NoticeLevel::Error,
                format!(
                    "Missing permission ({SCOPE_BLOCKED_USERS_MANAGE}). Sign out and sign back in to grant updated scopes."
                ),
                cx,
            );
            return Task::ready(());
        }
        if account.id == user_id || account.login.eq_ignore_ascii_case(login) {
            self.emit_notice(NoticeLevel::Error, "You cannot block yourself.", cx);
            return Task::ready(());
        }
        let generation = self.auth_generation;
        let user_id = user_id.to_owned();
        let login = login.to_owned();
        let display_name = display_name.to_owned();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let target = user_id.clone();
            let result = runtime::spawn(async move {
                if blocked {
                    helix.block_user(&target).await
                } else {
                    helix.unblock_user(&target).await
                }
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(())) => {
                        session.apply_blocked_change(&user_id, &login, blocked, cx);
                        let verb = if blocked { "Blocked" } else { "Unblocked" };
                        session.emit_notice(
                            NoticeLevel::Success,
                            format!("{verb} {display_name}."),
                            cx,
                        );
                    }
                    Ok(Err(error)) => {
                        session.emit_notice(NoticeLevel::Error, error.to_string(), cx)
                    }
                    Err(_) => {
                        let fallback = if blocked {
                            "Could not block user."
                        } else {
                            "Could not unblock user."
                        };
                        session.emit_notice(NoticeLevel::Error, fallback, cx)
                    }
                }
            });
        })
    }
}
