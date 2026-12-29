use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use gpui_kit::{AsyncApp, Context, WeakEntity};
use peepochat_irc::send::{
    SelfModerationRestriction, SendBlockKind, format_self_ban_notice_message,
    format_self_timeout_notice_message, timeout_composer_notice_id,
};
use peepochat_model::{AutomodHeldStatus, automod_held_timeline_id, normalize_login};
use peepochat_twitch::eventsub::{
    DesiredSubscription, EventSubChannelTarget, EventSubClient, EventSubEvent, EventSubUpdate,
    InterpretContext, build_desired_subscriptions, interpret_notification,
};
use peepochat_twitch::moderation::permissions::actor_can_moderate;

use super::{ComposerNotice, ComposerNoticeKind, SendBlock, Session};
use crate::runtime;

impl Session {
    pub(super) fn start_eventsub(&mut self, cx: &mut Context<Self>) {
        self.stop_eventsub();
        let Some(helix) = self.helix.clone() else {
            return;
        };
        let (handle, events) = {
            let _guard = runtime::handle().enter();
            EventSubClient::spawn(Arc::new(helix))
        };
        self.eventsub_generation = self.eventsub_generation.wrapping_add(1);
        let generation = self.eventsub_generation;
        self.eventsub = Some(handle);
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            while let Ok(event) = events.recv().await {
                let alive = this.update(cx, |session, cx| {
                    if session.eventsub_generation == generation {
                        session.handle_eventsub_event(event, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.sync_eventsub(cx);
    }

    pub(super) fn stop_eventsub(&mut self) {
        if let Some(handle) = self.eventsub.take() {
            handle.shutdown();
        }
        self.eventsub_generation = self.eventsub_generation.wrapping_add(1);
        self.eventsub_desired = None;
    }

    pub(super) fn sync_eventsub(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.eventsub.clone() else {
            return;
        };
        let desired = self.desired_eventsub_subscriptions(cx);
        if self.eventsub_desired.as_ref() == Some(&desired) {
            return;
        }
        handle.set_subscriptions(desired.clone());
        self.eventsub_desired = Some(desired);
    }

    fn desired_eventsub_subscriptions(&self, cx: &Context<Self>) -> Vec<DesiredSubscription> {
        let Some(account) = self.account_context() else {
            return Vec::new();
        };
        let channels: Vec<EventSubChannelTarget> = self
            .rooms
            .iter()
            .filter_map(|(login, room)| {
                let room = room.read(cx);
                let room_id = room.room_id.clone()?;
                Some(EventSubChannelTarget {
                    login: login.clone(),
                    can_moderate: actor_can_moderate(
                        Some(&account),
                        Some(&room_id),
                        room.self_state.as_ref(),
                        Some(login),
                    ),
                    room_id,
                })
            })
            .collect();
        build_desired_subscriptions(
            &account,
            &channels,
            self.config.chat.show_suspicious_activity,
        )
    }

    fn handle_eventsub_event(&mut self, event: EventSubEvent, cx: &mut Context<Self>) {
        match event {
            EventSubEvent::Connected { .. } | EventSubEvent::Disconnected => {}
            EventSubEvent::AuthFailure => self.verify_current_access_token(cx),
            EventSubEvent::Notification(notification) => {
                let account = self.account();
                let context = InterpretContext {
                    self_user_id: account.map(|account| account.id.as_str()),
                    self_login: account.map(|account| account.login.as_str()),
                };
                if let Some(update) = interpret_notification(&notification, &context, Utc::now()) {
                    self.apply_eventsub_update(update, cx);
                }
            }
        }
    }

    fn apply_eventsub_update(&mut self, update: EventSubUpdate, cx: &mut Context<Self>) {
        match update {
            EventSubUpdate::ModerateAction {
                channel,
                message,
                anonymous_targets,
                self_restriction,
            } => {
                let login = normalize_login(&channel);
                let Some(room) = self.rooms.get(&login).cloned() else {
                    return;
                };
                room.update(cx, |room, cx| {
                    room.replace_anonymous_mod_actions(&anonymous_targets, message, cx)
                });
                if let Some(restriction) = self_restriction {
                    self.apply_self_moderation_restriction(&login, restriction, cx);
                }
            }
            EventSubUpdate::AutomodHeld { channel, message } => {
                if let Some(room) = self.rooms.get(&normalize_login(&channel)).cloned() {
                    room.update(cx, |room, cx| room.upsert_automod(message, cx));
                }
            }
            EventSubUpdate::AutomodResolved {
                channel,
                message_id,
                status,
            } => {
                let Some(room) = self.rooms.get(&normalize_login(&channel)).cloned() else {
                    return;
                };
                let id = automod_held_timeline_id(&channel, &message_id);
                room.update(cx, |room, cx| {
                    if status == AutomodHeldStatus::Expired {
                        room.resolve_automod(&id, status, cx);
                    } else {
                        room.remove_timeline_entry(&id, cx);
                    }
                });
            }
            EventSubUpdate::OwnMessageHeld {
                channel,
                notice_id,
                notice,
                ..
            } => {
                let login = normalize_login(&channel);
                let Some(room) = self.rooms.get(&login).cloned() else {
                    return;
                };
                let discarded = room.update(cx, |room, cx| {
                    room.push_composer_notice(
                        ComposerNotice::new(notice_id, notice)
                            .kind(ComposerNoticeKind::AutomodHold),
                        cx,
                    );
                    room.take_recent_pending_send(Instant::now()).is_some()
                });
                if discarded {
                    self.forget_last_send(&login, Utc::now());
                }
            }
            EventSubUpdate::OwnMessageResolved {
                channel,
                notice_id,
                message,
                ..
            } => {
                if let Some(room) = self.rooms.get(&normalize_login(&channel)).cloned() {
                    room.update(cx, |room, cx| {
                        room.dismiss_composer_notice(&notice_id, cx);
                        room.push_system(message, cx);
                    });
                }
            }
            EventSubUpdate::SuspiciousMessage { channel, message } => {
                if !self.config.chat.show_suspicious_activity {
                    return;
                }
                let login = normalize_login(&channel);
                if let Some(room) = self.rooms.get(&login).cloned() {
                    if !room.read(cx).timeline.contains_id(&message.message.id) {
                        self.incoming_ping(&login, &message.message, cx);
                    }
                    room.update(cx, |room, cx| room.upsert_suspicious(message, cx));
                }
            }
            EventSubUpdate::SuspiciousUpdate { channel, message } => {
                if !self.config.chat.show_suspicious_activity {
                    return;
                }
                if let Some(room) = self.rooms.get(&normalize_login(&channel)).cloned() {
                    room.update(cx, |room, cx| room.push_system(message, cx));
                }
            }
        }
    }

    pub(super) fn apply_self_moderation_restriction(
        &mut self,
        login: &str,
        restriction: SelfModerationRestriction,
        cx: &mut Context<Self>,
    ) {
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        match restriction {
            SelfModerationRestriction::Clear => {
                self.send_block_tasks.remove(login);
                room.update(cx, |room, cx| {
                    room.set_send_block(None, cx);
                    room.dismiss_composer_notice_kind(ComposerNoticeKind::Timeout, cx);
                });
            }
            SelfModerationRestriction::Ban => {
                room.update(cx, |room, cx| {
                    room.dismiss_composer_notice_kind(ComposerNoticeKind::Timeout, cx)
                });
                self.set_send_block(
                    login,
                    SendBlock {
                        kind: SendBlockKind::Ban,
                        message: format_self_ban_notice_message().to_owned(),
                        expires_at: None,
                    },
                    cx,
                );
            }
            SelfModerationRestriction::Timeout { duration_seconds } => {
                let Some(expires_at) = i64::try_from(duration_seconds)
                    .ok()
                    .filter(|seconds| *seconds > 0)
                    .and_then(chrono::Duration::try_seconds)
                    .and_then(|duration| Utc::now().checked_add_signed(duration))
                else {
                    return;
                };
                let message = format_self_timeout_notice_message(duration_seconds);
                self.set_send_block(
                    login,
                    SendBlock {
                        kind: SendBlockKind::Timeout,
                        message: message.clone(),
                        expires_at: Some(expires_at),
                    },
                    cx,
                );
                if let Some(id) = timeout_composer_notice_id(login) {
                    room.update(cx, |room, cx| {
                        room.push_composer_notice(
                            ComposerNotice::new(id, message).kind(ComposerNoticeKind::Timeout),
                            cx,
                        )
                    });
                }
            }
        }
    }
}
