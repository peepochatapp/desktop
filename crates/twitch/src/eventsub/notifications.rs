use chrono::{DateTime, SecondsFormat, Utc};
use peepochat_irc::parse::{
    ModerateAction, ModerateActionMessageInput, build_twitch_emote_image,
    create_moderate_action_message, empty_system_message,
};
use peepochat_irc::send::SelfModerationRestriction;
use peepochat_model::{
    AutomodHeldMessage, AutomodHeldStatus, Badge, ChatMessage, Emote, EmoteProvider, MessageFlags,
    ModActionKind, NoticeActor, SuspiciousUserMessage, SuspiciousUserStatus, SystemEventKind,
    SystemLevel, SystemMessage, Timestamp, automod_held_timeline_id, intern_channel,
    intern_room_id, normalize_login,
};
use serde_json::{Map, Value};

use crate::eventsub::client::EventSubNotification;

#[derive(Debug, Clone, PartialEq)]
pub enum EventSubUpdate {
    ModerateAction {
        channel: String,
        message: SystemMessage,
        anonymous_targets: Vec<String>,
        self_restriction: Option<SelfModerationRestriction>,
    },
    AutomodHeld {
        channel: String,
        message: AutomodHeldMessage,
    },
    AutomodResolved {
        channel: String,
        message_id: String,
        status: AutomodHeldStatus,
    },
    OwnMessageHeld {
        channel: String,
        message_id: String,
        notice_id: String,
        notice: String,
    },
    OwnMessageResolved {
        channel: String,
        message_id: String,
        notice_id: String,
        message: SystemMessage,
    },
    SuspiciousMessage {
        channel: String,
        message: SuspiciousUserMessage,
    },
    SuspiciousUpdate {
        channel: String,
        message: SystemMessage,
    },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InterpretContext<'a> {
    pub self_user_id: Option<&'a str>,
    pub self_login: Option<&'a str>,
}

pub fn own_held_notice_id(channel: &str, message_id: &str) -> Option<String> {
    let channel = normalize_login(channel);
    let id_suffix = message_id.trim();
    if channel.is_empty() || id_suffix.is_empty() {
        return None;
    }
    Some(format!("{channel}:automod:held:{id_suffix}"))
}

pub fn interpret_notification(
    notification: &EventSubNotification,
    context: &InterpretContext<'_>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let event = notification.event.as_object()?;
    match notification.subscription_type.as_str() {
        "channel.moderate" => interpret_moderate(notification, event, context, now),
        "automod.message.hold" => interpret_automod_hold(notification, event, now),
        "automod.message.update" => interpret_automod_update(notification, event),
        "channel.chat.user_message_hold" => interpret_own_message_hold(notification, event),
        "channel.chat.user_message_update" => {
            interpret_own_message_update(notification, event, now)
        }
        "channel.suspicious_user.message" => interpret_suspicious_message(notification, event, now),
        "channel.suspicious_user.update" => interpret_suspicious_update(notification, event, now),
        _ => None,
    }
}

fn as_str(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

fn non_empty_trimmed(value: Option<&Value>) -> Option<String> {
    let trimmed = as_str(value).trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn parse_rfc3339(raw: &str) -> Option<Timestamp> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn resolve_channel(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
) -> Option<String> {
    notification
        .channel_login
        .as_deref()
        .map(normalize_login)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let fallback = normalize_login(as_str(event.get("broadcaster_user_login")));
            (!fallback.is_empty()).then_some(fallback)
        })
}

fn resolve_room_id(event: &Map<String, Value>) -> Option<String> {
    non_empty_trimmed(event.get("broadcaster_user_id"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EventSubMessageBody {
    text: String,
    emotes: Vec<Emote>,
    bits: Option<u64>,
}

fn cheermote_fragment_bits(cheermote: Option<&Value>) -> u64 {
    let Some(record) = cheermote.and_then(Value::as_object) else {
        return 0;
    };
    let Some(raw) = record.get("bits") else {
        return 0;
    };
    if let Some(n) = raw.as_u64() {
        return n;
    }
    if let Some(f) = raw.as_f64()
        && f.is_finite()
        && f > 0.0
    {
        return f as u64;
    }
    if let Some(s) = raw.as_str()
        && let Ok(parsed) = s.trim().parse::<u64>()
    {
        return parsed;
    }
    0
}

fn emotes_from_v2_fragments(fragments: Option<&Value>) -> EventSubMessageBody {
    let Some(items) = fragments.and_then(Value::as_array) else {
        return EventSubMessageBody {
            text: String::new(),
            emotes: Vec::new(),
            bits: None,
        };
    };

    let mut text = String::new();
    let mut emotes = Vec::new();
    let mut bits: u64 = 0;

    for fragment in items {
        let Some(record) = fragment.as_object() else {
            continue;
        };
        let fragment_text = as_str(record.get("text"));
        if fragment_text.is_empty() {
            continue;
        }

        let frag_type = as_str(record.get("type"));
        if frag_type == "cheermote" {
            bits = bits.saturating_add(cheermote_fragment_bits(record.get("cheermote")));
            text.push_str(fragment_text);
            continue;
        }

        let start = text.len();
        text.push_str(fragment_text);
        let end = text.len();

        if frag_type != "emote" {
            continue;
        }

        let Some(emote_record) = record.get("emote").and_then(Value::as_object) else {
            continue;
        };
        let emote_id = as_str(emote_record.get("id")).trim();
        if emote_id.is_empty() {
            continue;
        }

        emotes.push(Emote {
            id: emote_id.to_owned(),
            code: fragment_text.to_owned(),
            provider: EmoteProvider::Twitch,
            image: build_twitch_emote_image(emote_id),
            range: start..end,
            cheermote: None,
            overlays: Vec::new(),
        });
    }

    EventSubMessageBody {
        text,
        emotes,
        bits: (bits > 0).then_some(bits),
    }
}

fn is_whitespace_before(text: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 {
        return true;
    }
    text[..byte_idx]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
}

fn is_whitespace_after(text: &str, byte_end: usize) -> bool {
    if byte_end >= text.len() {
        return true;
    }
    text[byte_end..]
        .chars()
        .next()
        .is_none_or(char::is_whitespace)
}

fn find_free_occurrence(
    text: &str,
    code: &str,
    claimed: &[Emote],
    whole_token_only: bool,
) -> Option<usize> {
    let mut search_from = 0;
    while search_from <= text.len() {
        let rel = text[search_from..].find(code)?;
        let start = search_from + rel;
        let end = start + code.len();
        let is_free = claimed
            .iter()
            .all(|emote| end <= emote.range.start || start >= emote.range.end);
        let is_whole_token = is_whitespace_before(text, start) && is_whitespace_after(text, end);
        if is_free && (!whole_token_only || is_whole_token) {
            return Some(start);
        }
        let ch = text[start..].chars().next()?;
        search_from = start + ch.len_utf8();
    }
    None
}

fn emotes_from_v1_fragments(message_text: &str, fragments: Option<&Value>) -> Vec<Emote> {
    let Some(record) = fragments.and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(emote_list) = record.get("emotes").and_then(Value::as_array) else {
        return Vec::new();
    };
    if emote_list.is_empty() || message_text.is_empty() {
        return Vec::new();
    }

    let mut candidates: Vec<(&str, &str)> = Vec::new();
    for entry in emote_list {
        let Some(emote) = entry.as_object() else {
            continue;
        };
        let code = as_str(emote.get("text"));
        let emote_id = as_str(emote.get("id")).trim();
        if code.is_empty() || emote_id.is_empty() {
            continue;
        }
        candidates.push((code, emote_id));
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

    let mut emotes = Vec::new();
    for (code, emote_id) in candidates {
        let start = find_free_occurrence(message_text, code, &emotes, true)
            .or_else(|| find_free_occurrence(message_text, code, &emotes, false));
        let Some(start) = start else {
            continue;
        };
        emotes.push(Emote {
            id: emote_id.to_owned(),
            code: code.to_owned(),
            provider: EmoteProvider::Twitch,
            image: build_twitch_emote_image(emote_id),
            range: start..(start + code.len()),
            cheermote: None,
            overlays: Vec::new(),
        });
    }

    emotes.sort_by_key(|emote| emote.range.start);
    emotes
}

fn parse_event_sub_message_body(event: &Map<String, Value>) -> EventSubMessageBody {
    match event.get("message") {
        Some(Value::String(message)) => EventSubMessageBody {
            text: message.clone(),
            emotes: emotes_from_v1_fragments(message, event.get("fragments")),
            bits: None,
        },
        Some(Value::Object(record)) => {
            let from_fragments = emotes_from_v2_fragments(record.get("fragments"));
            let raw_text = as_str(record.get("text"));
            let text = if !raw_text.is_empty() {
                raw_text.to_owned()
            } else {
                from_fragments.text
            };
            if !from_fragments.emotes.is_empty() {
                return EventSubMessageBody {
                    text,
                    emotes: from_fragments.emotes,
                    bits: from_fragments.bits,
                };
            }
            let emotes = emotes_from_v1_fragments(&text, event.get("fragments"));
            EventSubMessageBody {
                text,
                emotes,
                bits: from_fragments.bits,
            }
        }
        _ => EventSubMessageBody {
            text: String::new(),
            emotes: Vec::new(),
            bits: None,
        },
    }
}

fn badges_from_event_sub(value: Option<&Value>) -> Vec<Badge> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut badges = Vec::new();
    for entry in items {
        let Some(record) = entry.as_object() else {
            continue;
        };
        let set_id = as_str(record.get("set_id")).trim();
        let set = if !set_id.is_empty() {
            set_id
        } else {
            as_str(record.get("setId")).trim()
        };
        if set.is_empty() {
            continue;
        }
        let id = as_str(record.get("id")).trim();
        let version = if !id.is_empty() {
            id
        } else {
            let alt = as_str(record.get("version")).trim();
            if !alt.is_empty() { alt } else { "1" }
        };
        badges.push(Badge::interned(set, version));
    }
    badges
}

fn flags_from_badges(badges: &[Badge]) -> MessageFlags {
    MessageFlags {
        is_broadcaster: badges.iter().any(|badge| &*badge.set == "broadcaster"),
        is_moderator: badges.iter().any(|badge| &*badge.set == "moderator"),
        is_subscriber: badges
            .iter()
            .any(|badge| &*badge.set == "subscriber" || &*badge.set == "founder"),
        is_vip: badges.iter().any(|badge| &*badge.set == "vip"),
        is_first: false,
        is_action: false,
    }
}

fn extract_moderate_target_names(event: &Map<String, Value>) -> Vec<String> {
    let action = as_str(event.get("action")).trim();
    if action.is_empty() {
        return Vec::new();
    }
    let Some(target) = event.get(action).and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for key in ["user_login", "user_name"] {
        if let Some(value) = non_empty_trimmed(target.get(key))
            && !names.contains(&value)
        {
            names.push(value);
        }
    }
    names
}

fn parse_automod_status(value: Option<&Value>) -> Option<AutomodHeldStatus> {
    match as_str(value).trim().to_ascii_lowercase().as_str() {
        "pending" => Some(AutomodHeldStatus::Pending),
        "approved" => Some(AutomodHeldStatus::Approved),
        "denied" => Some(AutomodHeldStatus::Denied),
        "expired" => Some(AutomodHeldStatus::Expired),
        _ => None,
    }
}

fn interpret_automod_hold(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let channel = resolve_channel(notification, event)?;
    let message_id = non_empty_trimmed(event.get("message_id"))?;
    let user_id = non_empty_trimmed(event.get("user_id"))?;
    let raw_login = as_str(event.get("user_login")).trim().to_lowercase();
    let raw_display = as_str(event.get("user_name")).trim();
    let display_name = if !raw_display.is_empty() {
        raw_display.to_owned()
    } else {
        raw_login.clone()
    };
    if raw_login.is_empty() && display_name.is_empty() {
        return None;
    }
    let user_name = if !raw_login.is_empty() {
        raw_login
    } else {
        display_name.to_lowercase()
    };

    let body = parse_event_sub_message_body(event);
    if body.text.trim().is_empty() {
        return None;
    }

    let held_at = parse_rfc3339(as_str(event.get("held_at"))).unwrap_or(now);
    let badges = badges_from_event_sub(event.get("badges"));
    let flags = flags_from_badges(&badges);
    let timeline_id = automod_held_timeline_id(&channel, &message_id);

    let mut chat_message = ChatMessage {
        id: message_id,
        channel: intern_channel(&channel),
        room_id: resolve_room_id(event).map(|id| intern_room_id(&id)),
        source_room_id: None,
        user_id: Some(user_id),
        user_name,
        display_name,
        text: body.text,
        color: None,
        received_at: held_at,
        badges,
        badge_info: Vec::new(),
        emotes: body.emotes,
        gifs: Vec::new(),
        reply: None,
        bits: body.bits,
        deleted_at: None,
        flags,
    };
    chat_message.shrink_to_fit();

    Some(EventSubUpdate::AutomodHeld {
        channel,
        message: AutomodHeldMessage {
            id: timeline_id,
            message: chat_message,
            held_at,
            status: AutomodHeldStatus::Pending,
        },
    })
}

fn interpret_automod_update(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
) -> Option<EventSubUpdate> {
    let message_id = non_empty_trimmed(event.get("message_id"))?;
    let status = parse_automod_status(event.get("status"))?;
    if status == AutomodHeldStatus::Pending {
        return None;
    }
    let channel = resolve_channel(notification, event)?;
    Some(EventSubUpdate::AutomodResolved {
        channel,
        message_id,
        status,
    })
}

fn interpret_own_message_hold(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
) -> Option<EventSubUpdate> {
    let message_id = non_empty_trimmed(event.get("message_id"))?;
    let channel = resolve_channel(notification, event)?;
    let notice_id = own_held_notice_id(&channel, &message_id)?;
    Some(EventSubUpdate::OwnMessageHeld {
        channel,
        message_id,
        notice_id,
        notice: "Your message was held for review by Automod.".to_owned(),
    })
}

fn interpret_own_message_update(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let message_id = non_empty_trimmed(event.get("message_id"))?;
    let status = parse_automod_status(event.get("status"))?;
    let (text, status_key) = match status {
        AutomodHeldStatus::Approved => ("Your message was approved and sent.", "approved"),
        AutomodHeldStatus::Denied => ("Your message was denied by a moderator.", "denied"),
        AutomodHeldStatus::Expired => ("Your held message expired without a review.", "expired"),
        AutomodHeldStatus::Pending => return None,
    };
    let channel = resolve_channel(notification, event)?;
    let notice_id = own_held_notice_id(&channel, &message_id)?;
    let received_at = notification.message_timestamp.unwrap_or(now);
    let id = format!("{channel}:eventsub:mod_action:automod_user:{message_id}:{status_key}");
    let message = empty_system_message(
        id,
        Some(channel.clone()),
        resolve_room_id(event),
        text.to_owned(),
        received_at,
        SystemEventKind::ModAction,
        SystemLevel::Info,
    );
    Some(EventSubUpdate::OwnMessageResolved {
        channel,
        message_id,
        notice_id,
        message,
    })
}

fn parse_suspicious_status(value: Option<&Value>) -> Option<SuspiciousUserStatus> {
    match as_str(value).trim().to_ascii_lowercase().as_str() {
        "active_monitoring" => Some(SuspiciousUserStatus::Monitored),
        "restricted" => Some(SuspiciousUserStatus::Restricted),
        _ => None,
    }
}

fn interpret_suspicious_message(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let channel = resolve_channel(notification, event)?;
    let status = parse_suspicious_status(event.get("low_trust_status"))?;
    let user_id = non_empty_trimmed(event.get("user_id"))?;
    let raw_login = as_str(event.get("user_login")).trim().to_lowercase();
    let raw_display = as_str(event.get("user_name")).trim();
    let display_name = if !raw_display.is_empty() {
        raw_display.to_owned()
    } else {
        raw_login.clone()
    };
    if raw_login.is_empty() && display_name.is_empty() {
        return None;
    }
    let user_name = if !raw_login.is_empty() {
        raw_login
    } else {
        display_name.to_lowercase()
    };

    let message_record = event.get("message").and_then(Value::as_object)?;
    let message_id = non_empty_trimmed(message_record.get("message_id"))?;
    let from_fragments = emotes_from_v2_fragments(message_record.get("fragments"));
    let raw_text = as_str(message_record.get("text"));
    let text = if !raw_text.is_empty() {
        raw_text.to_owned()
    } else {
        from_fragments.text
    };
    if text.trim().is_empty() {
        return None;
    }

    let badges = badges_from_event_sub(event.get("badges"));
    let flags = flags_from_badges(&badges);
    let received_at = notification.message_timestamp.unwrap_or(now);

    let mut chat_message = ChatMessage {
        id: message_id,
        channel: intern_channel(&channel),
        room_id: resolve_room_id(event).map(|id| intern_room_id(&id)),
        source_room_id: None,
        user_id: Some(user_id),
        user_name,
        display_name,
        text,
        color: None,
        received_at,
        badges,
        badge_info: Vec::new(),
        emotes: from_fragments.emotes,
        gifs: Vec::new(),
        reply: None,
        bits: from_fragments.bits,
        deleted_at: None,
        flags,
    };
    chat_message.shrink_to_fit();

    Some(EventSubUpdate::SuspiciousMessage {
        channel,
        message: SuspiciousUserMessage {
            message: chat_message,
            status,
        },
    })
}

fn interpret_suspicious_update(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let channel = resolve_channel(notification, event)?;
    let (status_key, mod_action_kind) = match as_str(event.get("low_trust_status"))
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "active_monitoring" => ("monitored", ModActionKind::SuspiciousMonitored),
        "restricted" => ("restricted", ModActionKind::SuspiciousRestricted),
        "none" => ("none", ModActionKind::SuspiciousRemoved),
        _ => return None,
    };

    let moderator_user_id = non_empty_trimmed(event.get("moderator_user_id"));
    let raw_mod_login = as_str(event.get("moderator_user_login"))
        .trim()
        .to_lowercase();
    let raw_mod_display = as_str(event.get("moderator_user_name")).trim();
    let moderator_display = if !raw_mod_display.is_empty() {
        raw_mod_display.to_owned()
    } else {
        raw_mod_login.clone()
    };
    if raw_mod_login.is_empty() && moderator_display.is_empty() {
        return None;
    }
    let moderator_login = if !raw_mod_login.is_empty() {
        raw_mod_login
    } else {
        moderator_display.to_lowercase()
    };

    let target_user_id = non_empty_trimmed(event.get("user_id"));
    let raw_target_login = as_str(event.get("user_login")).trim().to_lowercase();
    let raw_target_display = as_str(event.get("user_name")).trim();
    let target_display = if !raw_target_display.is_empty() {
        raw_target_display.to_owned()
    } else {
        raw_target_login.clone()
    };
    if raw_target_login.is_empty() && target_display.is_empty() {
        return None;
    }
    let target_login = if !raw_target_login.is_empty() {
        raw_target_login.clone()
    } else {
        target_display.to_lowercase()
    };

    let text = match mod_action_kind {
        ModActionKind::SuspiciousMonitored => {
            format!("{moderator_display} added {target_display} as a monitored suspicious chatter.")
        }
        ModActionKind::SuspiciousRestricted => {
            format!(
                "{moderator_display} added {target_display} as a restricted suspicious chatter."
            )
        }
        ModActionKind::SuspiciousRemoved => {
            format!("{moderator_display} removed {target_display} from the suspicious user list.")
        }
        _ => return None,
    };

    let received_at = notification.message_timestamp.unwrap_or(now);
    let trimmed_msg_id = notification.message_id.trim();
    let id = if !trimmed_msg_id.is_empty() {
        format!("{channel}:eventsub:mod_action:suspicious_update:{trimmed_msg_id}")
    } else {
        let target_key = if !raw_target_login.is_empty() {
            raw_target_login.as_str()
        } else {
            target_display.as_str()
        };
        format!(
            "{channel}:eventsub:mod_action:suspicious_update:{status_key}:{target_key}:{}",
            received_at.to_rfc3339_opts(SecondsFormat::Millis, true)
        )
    };

    let mut message = empty_system_message(
        id,
        Some(channel.clone()),
        resolve_room_id(event),
        text,
        received_at,
        SystemEventKind::ModAction,
        SystemLevel::Info,
    );
    message.mod_action_kind = Some(mod_action_kind);
    message.actor = Some(NoticeActor {
        user_id: moderator_user_id,
        user_name: moderator_login,
        display_name: moderator_display,
        color: None,
    });
    message.target = Some(NoticeActor {
        user_id: target_user_id,
        user_name: target_login,
        display_name: target_display,
        color: None,
    });

    Some(EventSubUpdate::SuspiciousUpdate { channel, message })
}

fn normalize_moderate_action(action: &str) -> Option<ModerateAction> {
    match action {
        "timeout" | "shared_chat_timeout" => Some(ModerateAction::Timeout),
        "ban" | "shared_chat_ban" => Some(ModerateAction::Ban),
        "untimeout" | "shared_chat_untimeout" => Some(ModerateAction::Untimeout),
        "unban" | "shared_chat_unban" => Some(ModerateAction::Unban),
        _ => None,
    }
}

fn duration_seconds_from_expires_at(expires_at: Option<&str>, baseline: Timestamp) -> Option<u64> {
    let ends_at = parse_rfc3339(expires_at?)?;
    let diff_ms = (ends_at - baseline).num_milliseconds();
    let seconds = ((diff_ms as f64) / 1000.0).round();
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Some(seconds as u64)
}

fn interpret_moderate(
    notification: &EventSubNotification,
    event: &Map<String, Value>,
    context: &InterpretContext<'_>,
    now: Timestamp,
) -> Option<EventSubUpdate> {
    let action_raw = as_str(event.get("action")).trim();
    let action = normalize_moderate_action(action_raw)?;
    let target_record = event.get(action_raw).and_then(Value::as_object)?;

    let target_user_id = non_empty_trimmed(target_record.get("user_id"));
    let raw_target_login = as_str(target_record.get("user_login")).trim();
    let raw_target_display = as_str(target_record.get("user_name")).trim();
    let target_display_name = if !raw_target_display.is_empty() {
        raw_target_display.to_owned()
    } else {
        raw_target_login.to_owned()
    };
    if raw_target_login.is_empty() && target_display_name.is_empty() {
        return None;
    }
    let target_user_name = if !raw_target_login.is_empty() {
        raw_target_login.to_owned()
    } else {
        target_display_name.to_lowercase()
    };

    let moderator_user_id = non_empty_trimmed(event.get("moderator_user_id"));
    let raw_mod_login = as_str(event.get("moderator_user_login")).trim();
    let raw_mod_display = as_str(event.get("moderator_user_name")).trim();
    let moderator_display_name = if !raw_mod_display.is_empty() {
        raw_mod_display.to_owned()
    } else {
        raw_mod_login.to_owned()
    };
    if raw_mod_login.is_empty() && moderator_display_name.is_empty() {
        return None;
    }
    let moderator_user_name = if !raw_mod_login.is_empty() {
        raw_mod_login.to_owned()
    } else {
        moderator_display_name.to_lowercase()
    };

    let channel = resolve_channel(notification, event)?;
    let received_at = notification.message_timestamp.unwrap_or(now);
    let expires_at = non_empty_trimmed(target_record.get("expires_at"));
    let ban_duration_seconds = if action == ModerateAction::Timeout {
        duration_seconds_from_expires_at(expires_at.as_deref(), received_at)
    } else {
        None
    };

    let message_id = {
        let trimmed = notification.message_id.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };

    let message = create_moderate_action_message(ModerateActionMessageInput {
        channel_login: channel.clone(),
        room_id: resolve_room_id(event),
        action,
        moderator_user_id,
        moderator_user_name,
        moderator_display_name,
        target_user_id: target_user_id.clone(),
        target_user_name: target_user_name.clone(),
        target_display_name,
        ban_duration_seconds,
        message_id,
        received_at,
    })?;

    let anonymous_targets = extract_moderate_target_names(event);

    let is_self_target = context
        .self_user_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .is_some_and(|self_id| target_user_id.as_deref() == Some(self_id))
        || context
            .self_login
            .map(normalize_login)
            .filter(|login| !login.is_empty())
            .is_some_and(|self_login| normalize_login(&target_user_name) == self_login);

    let self_restriction = if is_self_target {
        match action {
            ModerateAction::Timeout => ban_duration_seconds
                .filter(|&d| d > 0)
                .map(|duration_seconds| SelfModerationRestriction::Timeout { duration_seconds }),
            ModerateAction::Ban => Some(SelfModerationRestriction::Ban),
            ModerateAction::Untimeout | ModerateAction::Unban => {
                Some(SelfModerationRestriction::Clear)
            }
        }
    } else {
        None
    };

    Some(EventSubUpdate::ModerateAction {
        channel,
        message,
        anonymous_targets,
        self_restriction,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ops::Range;

    use pretty_assertions::assert_eq;
    use serde_json::json;

    use super::*;

    fn ts(raw: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(raw)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn notification(
        sub_type: &str,
        event: Value,
        channel_login: Option<&str>,
        message_id: &str,
        message_timestamp: Option<Timestamp>,
    ) -> EventSubNotification {
        EventSubNotification {
            message_id: message_id.to_owned(),
            message_timestamp,
            subscription_type: sub_type.to_owned(),
            subscription_version: "2".to_owned(),
            subscription_id: "sub-1".to_owned(),
            condition: BTreeMap::new(),
            event,
            channel_login: channel_login.map(str::to_owned),
        }
    }

    fn positions(emotes: &[Emote]) -> Vec<(&str, &str, Range<usize>)> {
        emotes
            .iter()
            .map(|e| (e.id.as_str(), e.code.as_str(), e.range.clone()))
            .collect()
    }

    #[test]
    fn v2_fragments_produce_utf8_byte_ranges_and_bits() {
        let fragments = json!([
            {
                "type": "text",
                "text": "😀 hi ",
                "cheermote": null,
                "emote": null,
                "mention": null,
            },
            {
                "type": "emote",
                "text": "Kappa",
                "emote": {
                    "id": "25",
                    "emote_set_id": "0",
                    "owner_id": "0",
                    "format": ["static"],
                },
            },
            { "type": "text", "text": " " },
            { "type": "mention", "text": "@friend", "mention": { "user_login": "friend" } },
            { "type": "text", "text": " " },
            { "type": "emote", "text": "LUL", "emote": { "id": "425618" } },
        ]);

        let body = emotes_from_v2_fragments(Some(&fragments));
        assert_eq!(body.text, "😀 hi Kappa @friend LUL");
        assert_eq!(
            positions(&body.emotes),
            vec![("25", "Kappa", 8..13), ("425618", "LUL", 22..25)]
        );
        assert_eq!(&body.text[8..13], "Kappa");
        assert_eq!(&body.text[22..25], "LUL");
        assert_eq!(body.emotes[0].provider, EmoteProvider::Twitch);
        assert!(body.emotes[0].image.url_1x.contains("/emoticons/v2/25/"));
        assert_eq!(body.bits, None);

        let cheer = json!([
            { "type": "cheermote", "text": "Cheer100", "cheermote": { "prefix": "cheer", "bits": 100, "tier": 100 } },
            { "type": "text", "text": " " },
            { "type": "cheermote", "text": "Cheer50", "cheermote": { "prefix": "cheer", "bits": "50", "tier": 1 } },
            { "type": "text", "text": " " },
            { "type": "cheermote", "text": "Cheer0", "cheermote": { "bits": 0 } },
            { "type": "cheermote", "text": "CheerX", "cheermote": { "bits": "abc" } },
        ]);
        let cheer_body = emotes_from_v2_fragments(Some(&cheer));
        assert_eq!(cheer_body.text, "Cheer100 Cheer50 Cheer0CheerX");
        assert_eq!(cheer_body.bits, Some(150));
        assert!(cheer_body.emotes.is_empty());

        let malformed = json!([
            null,
            "text",
            { "type": "text" },
            { "type": "emote", "text": "Kappa", "emote": { "id": "  " } },
            { "type": "emote", "text": "Keepo", "emote": null },
            { "type": "text", "text": "!" },
        ]);
        let malformed_body = emotes_from_v2_fragments(Some(&malformed));
        assert_eq!(malformed_body.text, "KappaKeepo!");
        assert!(malformed_body.emotes.is_empty());
        assert_eq!(malformed_body.bits, None);
    }

    #[test]
    fn parse_message_body_handles_v2_and_v1_fragments_with_multibyte_utf8() {
        let v2 = json!({
            "message": {
                "text": "hi Kappa",
                "fragments": [
                    { "type": "text", "text": "hi " },
                    { "type": "emote", "text": "Kappa", "emote": { "id": "25" } },
                ],
            },
        });
        let body = parse_event_sub_message_body(v2.as_object().unwrap());
        assert_eq!(body.text, "hi Kappa");
        assert_eq!(positions(&body.emotes), vec![("25", "Kappa", 3..8)]);

        let fallback_text = json!({
            "message": { "fragments": [{ "type": "text", "text": "from fragments" }] },
        });
        assert_eq!(
            parse_event_sub_message_body(fallback_text.as_object().unwrap()).text,
            "from fragments"
        );

        let cheer_only = json!({
            "message": {
                "text": "Cheer100 gg",
                "fragments": [
                    { "type": "cheermote", "text": "Cheer100", "cheermote": { "bits": 100 } },
                    { "type": "text", "text": " gg" },
                ],
            },
        });
        assert_eq!(
            parse_event_sub_message_body(cheer_only.as_object().unwrap()),
            EventSubMessageBody {
                text: "Cheer100 gg".to_owned(),
                emotes: Vec::new(),
                bits: Some(100),
            }
        );

        let v1_ordered = json!({
            "message": "Kappa hi Kappa LUL",
            "fragments": {
                "emotes": [
                    { "text": "Kappa", "id": "25" },
                    { "text": "Kappa", "id": "25" },
                    { "text": "LUL", "id": "425618" },
                    { "text": "Missing", "id": "1" },
                    { "text": "", "id": "2" },
                    { "text": "LUL", "id": "" },
                ],
            },
        });
        let b1 = parse_event_sub_message_body(v1_ordered.as_object().unwrap());
        assert_eq!(
            positions(&b1.emotes),
            vec![
                ("25", "Kappa", 0..5),
                ("25", "Kappa", 9..14),
                ("425618", "LUL", 15..18),
            ]
        );

        let v1_unordered = json!({
            "message": "😀 Kappa LUL Kappa",
            "fragments": {
                "emotes": [
                    { "text": "LUL", "id": "425618" },
                    { "text": "Kappa", "id": "25" },
                    { "text": "Kappa", "id": "25" },
                    { "text": "Kappa", "id": "25" },
                ],
            },
        });
        let b2 = parse_event_sub_message_body(v1_unordered.as_object().unwrap());
        assert_eq!(
            positions(&b2.emotes),
            vec![
                ("25", "Kappa", 5..10),
                ("425618", "LUL", 11..14),
                ("25", "Kappa", 15..20),
            ]
        );
        assert_eq!(&b2.text[5..10], "Kappa");
        assert_eq!(&b2.text[11..14], "LUL");
        assert_eq!(&b2.text[15..20], "Kappa");

        let v1_whole_word = json!({
            "message": "KappaHD Kappa",
            "fragments": {
                "emotes": [
                    { "text": "Kappa", "id": "25" },
                    { "text": "KappaHD", "id": "2867" },
                ],
            },
        });
        let b3 = parse_event_sub_message_body(v1_whole_word.as_object().unwrap());
        assert_eq!(
            positions(&b3.emotes),
            vec![("2867", "KappaHD", 0..7), ("25", "Kappa", 8..13)]
        );

        let v2_empty_v1_fallback = json!({
            "message": { "text": "hello Kappa", "fragments": [] },
            "fragments": { "emotes": [{ "text": "Kappa", "id": "25" }] },
        });
        let b4 = parse_event_sub_message_body(v2_empty_v1_fallback.as_object().unwrap());
        assert_eq!(positions(&b4.emotes), vec![("25", "Kappa", 6..11)]);
    }

    #[test]
    fn badges_and_flags_map_correctly() {
        let raw = json!([
            { "set_id": "moderator", "id": "1", "info": "" },
            { "set_id": "founder", "id": "0", "info": "14" },
            { "setId": "vip", "version": "1" },
            { "set_id": "premium" },
            { "id": "1" },
            null,
            "x",
        ]);
        let badges = badges_from_event_sub(Some(&raw));
        assert_eq!(
            badges,
            vec![
                Badge::new("moderator", "1"),
                Badge::new("founder", "0"),
                Badge::new("vip", "1"),
                Badge::new("premium", "1"),
            ]
        );
        let flags = flags_from_badges(&badges);
        assert!(!flags.is_broadcaster);
        assert!(flags.is_moderator);
        assert!(flags.is_subscriber);
        assert!(flags.is_vip);
    }

    #[test]
    fn interprets_automod_hold_and_update_events() {
        let now = ts("2024-05-01T12:00:00Z");
        let hold_event = json!({
            "broadcaster_user_id": "1001",
            "broadcaster_user_login": "streamer",
            "user_id": "2002",
            "user_login": "Chatter",
            "user_name": "ChatterName",
            "message_id": " held-1 ",
            "message": {
                "text": "😀 bad Kappa",
                "fragments": [
                    { "type": "text", "text": "😀 bad " },
                    { "type": "emote", "text": "Kappa", "emote": { "id": "25" } },
                ],
            },
            "badges": [{ "set_id": "broadcaster", "id": "1" }],
            "held_at": "2024-05-01T11:59:00Z",
        });

        let update = interpret_notification(
            &notification("automod.message.hold", hold_event, None, "evt-1", None),
            &InterpretContext::default(),
            now,
        )
        .unwrap();

        match update {
            EventSubUpdate::AutomodHeld { channel, message } => {
                assert_eq!(channel, "streamer");
                assert_eq!(message.id, "streamer:automod:held-1");
                assert_eq!(message.status, AutomodHeldStatus::Pending);
                assert_eq!(message.held_at, ts("2024-05-01T11:59:00Z"));
                assert_eq!(message.message.id, "held-1");
                assert_eq!(message.message.room_id.as_deref(), Some("1001"));
                assert_eq!(message.message.user_id.as_deref(), Some("2002"));
                assert_eq!(message.message.user_name, "chatter");
                assert_eq!(message.message.display_name, "ChatterName");
                assert_eq!(message.message.text, "😀 bad Kappa");
                assert_eq!(
                    positions(&message.message.emotes),
                    vec![("25", "Kappa", 9..14)]
                );
                assert_eq!(&message.message.text[9..14], "Kappa");
                assert!(message.message.flags.is_broadcaster);
            }
            other => panic!("unexpected update: {other:?}"),
        }

        let hold_missing_time = json!({
            "broadcaster_user_login": "streamer",
            "user_id": "2002",
            "user_login": "chatter",
            "message_id": "held-2",
            "message": "Kappa bad",
            "fragments": { "emotes": [{ "text": "Kappa", "id": "25" }] },
            "held_at": "",
        });
        let update2 = interpret_notification(
            &notification(
                "automod.message.hold",
                hold_missing_time,
                Some("#OtherChan"),
                "evt-2",
                None,
            ),
            &InterpretContext::default(),
            now,
        )
        .unwrap();
        match update2 {
            EventSubUpdate::AutomodHeld { channel, message } => {
                assert_eq!(channel, "otherchan");
                assert_eq!(message.id, "otherchan:automod:held-2");
                assert_eq!(message.held_at, now);
                assert_eq!(message.message.display_name, "chatter");
                assert_eq!(
                    positions(&message.message.emotes),
                    vec![("25", "Kappa", 0..5)]
                );
            }
            other => panic!("unexpected update: {other:?}"),
        }

        for invalid in [
            json!({ "broadcaster_user_login": "", "user_id": "1", "user_login": "u", "message_id": "m", "message": { "text": "x" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "message_id": "  ", "message": { "text": "x" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "", "user_login": "u", "message_id": "m", "message": { "text": "x" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "", "user_name": "", "message_id": "m", "message": { "text": "x" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "message_id": "m", "message": { "text": "   " } }),
        ] {
            assert_eq!(
                interpret_notification(
                    &notification("automod.message.hold", invalid, None, "e", None),
                    &InterpretContext::default(),
                    now,
                ),
                None
            );
        }

        assert_eq!(
            interpret_notification(
                &notification(
                    "automod.message.update",
                    json!({ "message_id": "m1", "status": " Approved ", "broadcaster_user_login": "Streamer" }),
                    None,
                    "e",
                    None,
                ),
                &InterpretContext::default(),
                now,
            ),
            Some(EventSubUpdate::AutomodResolved {
                channel: "streamer".to_owned(),
                message_id: "m1".to_owned(),
                status: AutomodHeldStatus::Approved,
            })
        );
        assert_eq!(
            interpret_notification(
                &notification(
                    "automod.message.update",
                    json!({ "message_id": "m1", "status": "pending", "broadcaster_user_login": "streamer" }),
                    None,
                    "e",
                    None,
                ),
                &InterpretContext::default(),
                now,
            ),
            None
        );
        assert_eq!(
            interpret_notification(
                &notification(
                    "automod.message.update",
                    json!({ "message_id": "m1", "status": "maybe", "broadcaster_user_login": "streamer" }),
                    None,
                    "e",
                    None,
                ),
                &InterpretContext::default(),
                now,
            ),
            None
        );
    }

    #[test]
    fn interprets_own_user_message_hold_and_update() {
        let now = ts("2024-05-01T12:00:00Z");
        assert_eq!(
            own_held_notice_id(" #Chan", " m1 "),
            Some("chan:automod:held:m1".to_owned())
        );
        assert_eq!(own_held_notice_id("#", "m1"), None);
        assert_eq!(own_held_notice_id("chan", " "), None);

        let held = interpret_notification(
            &notification(
                "channel.chat.user_message_hold",
                json!({
                    "broadcaster_user_id": "1001",
                    "broadcaster_user_login": "Streamer",
                    "message_id": " m1 ",
                }),
                None,
                "e1",
                None,
            ),
            &InterpretContext::default(),
            now,
        );
        assert_eq!(
            held,
            Some(EventSubUpdate::OwnMessageHeld {
                channel: "streamer".to_owned(),
                message_id: "m1".to_owned(),
                notice_id: "streamer:automod:held:m1".to_owned(),
                notice: "Your message was held for review by Automod.".to_owned(),
            })
        );

        let msg_ts = ts("2024-05-01T00:00:00Z");
        for (status, expected_id, expected_text) in [
            (
                "approved",
                "chan:eventsub:mod_action:automod_user:m1:approved",
                "Your message was approved and sent.",
            ),
            (
                "denied",
                "chan:eventsub:mod_action:automod_user:m1:denied",
                "Your message was denied by a moderator.",
            ),
            (
                "expired",
                "chan:eventsub:mod_action:automod_user:m1:expired",
                "Your held message expired without a review.",
            ),
        ] {
            let resolved = interpret_notification(
                &notification(
                    "channel.chat.user_message_update",
                    json!({
                        "broadcaster_user_id": "1",
                        "broadcaster_user_login": "Chan",
                        "message_id": "m1",
                        "status": status,
                    }),
                    Some("#Chan"),
                    "e2",
                    Some(msg_ts),
                ),
                &InterpretContext::default(),
                now,
            )
            .unwrap();
            match resolved {
                EventSubUpdate::OwnMessageResolved {
                    channel,
                    message_id,
                    notice_id,
                    message,
                } => {
                    assert_eq!(channel, "chan");
                    assert_eq!(message_id, "m1");
                    assert_eq!(notice_id, "chan:automod:held:m1");
                    assert_eq!(message.id, expected_id);
                    assert_eq!(message.text, expected_text);
                    assert_eq!(message.room_id.as_deref(), Some("1"));
                    assert_eq!(message.event, SystemEventKind::ModAction);
                    assert_eq!(message.level, SystemLevel::Info);
                    assert_eq!(message.received_at, msg_ts);
                }
                other => panic!("unexpected update: {other:?}"),
            }
        }

        assert_eq!(
            interpret_notification(
                &notification(
                    "channel.chat.user_message_update",
                    json!({ "broadcaster_user_login": "chan", "message_id": "m1", "status": "pending" }),
                    None,
                    "e3",
                    None,
                ),
                &InterpretContext::default(),
                now,
            ),
            None
        );
    }

    #[test]
    fn interprets_suspicious_user_message_and_update() {
        let now = ts("2024-05-01T12:00:00Z");
        let msg_ts = ts("2024-05-01T11:00:00Z");
        let event = json!({
            "broadcaster_user_id": "1001",
            "broadcaster_user_login": "streamer",
            "user_id": "2002",
            "user_name": "SusUser",
            "user_login": "SusUser",
            "low_trust_status": "active_monitoring",
            "message": {
                "message_id": " msg-1 ",
                "text": "hello 😀 Kappa",
                "fragments": [
                    { "type": "text", "text": "hello 😀 " },
                    { "type": "emote", "text": "Kappa", "emote": { "id": "25" } },
                ],
            },
            "badges": [{ "set_id": "subscriber", "id": "3" }],
        });

        let update = interpret_notification(
            &notification(
                "channel.suspicious_user.message",
                event,
                None,
                "e1",
                Some(msg_ts),
            ),
            &InterpretContext::default(),
            now,
        )
        .unwrap();

        match update {
            EventSubUpdate::SuspiciousMessage { channel, message } => {
                assert_eq!(channel, "streamer");
                assert_eq!(message.status, SuspiciousUserStatus::Monitored);
                assert_eq!(message.message.id, "msg-1");
                assert_eq!(message.message.room_id.as_deref(), Some("1001"));
                assert_eq!(message.message.user_name, "sususer");
                assert_eq!(message.message.display_name, "SusUser");
                assert_eq!(message.message.received_at, msg_ts);
                assert_eq!(
                    positions(&message.message.emotes),
                    vec![("25", "Kappa", 11..16)]
                );
                assert_eq!(&message.message.text[11..16], "Kappa");
                assert!(message.message.flags.is_subscriber);
            }
            other => panic!("unexpected update: {other:?}"),
        }

        for invalid in [
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "low_trust_status": "none", "message": { "message_id": "m", "text": "hi" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "low_trust_status": "restricted", "message": "plain string" }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "low_trust_status": "restricted", "message": { "text": "hi" } }),
            json!({ "broadcaster_user_login": "s", "user_id": "1", "user_login": "u", "low_trust_status": "restricted", "message": { "message_id": "m", "text": "  " } }),
        ] {
            assert_eq!(
                interpret_notification(
                    &notification("channel.suspicious_user.message", invalid, None, "e", None),
                    &InterpretContext::default(),
                    now,
                ),
                None
            );
        }

        for (raw_status, expected_text, expected_kind) in [
            (
                "active_monitoring",
                "ModName added SusUser as a monitored suspicious chatter.",
                ModActionKind::SuspiciousMonitored,
            ),
            (
                "restricted",
                "ModName added SusUser as a restricted suspicious chatter.",
                ModActionKind::SuspiciousRestricted,
            ),
            (
                "none",
                "ModName removed SusUser from the suspicious user list.",
                ModActionKind::SuspiciousRemoved,
            ),
        ] {
            let upd = interpret_notification(
                &notification(
                    "channel.suspicious_user.update",
                    json!({
                        "broadcaster_user_id": "1001",
                        "broadcaster_user_login": "streamer",
                        "moderator_user_id": "3003",
                        "moderator_user_name": "ModName",
                        "moderator_user_login": "ModLogin",
                        "user_id": "2002",
                        "user_name": "SusUser",
                        "user_login": "SusUser",
                        "low_trust_status": raw_status,
                    }),
                    None,
                    "evt-1",
                    Some(msg_ts),
                ),
                &InterpretContext::default(),
                now,
            )
            .unwrap();

            match upd {
                EventSubUpdate::SuspiciousUpdate { channel, message } => {
                    assert_eq!(channel, "streamer");
                    assert_eq!(
                        message.id,
                        "streamer:eventsub:mod_action:suspicious_update:evt-1"
                    );
                    assert_eq!(message.text, expected_text);
                    assert_eq!(message.headline, expected_text);
                    assert_eq!(message.mod_action_kind, Some(expected_kind));
                    assert_eq!(message.event, SystemEventKind::ModAction);
                    assert_eq!(message.received_at, msg_ts);
                    assert_eq!(
                        message.actor,
                        Some(NoticeActor {
                            user_id: Some("3003".to_owned()),
                            user_name: "modlogin".to_owned(),
                            display_name: "ModName".to_owned(),
                            color: None,
                        })
                    );
                    assert_eq!(
                        message.target,
                        Some(NoticeActor {
                            user_id: Some("2002".to_owned()),
                            user_name: "sususer".to_owned(),
                            display_name: "SusUser".to_owned(),
                            color: None,
                        })
                    );
                }
                other => panic!("unexpected update: {other:?}"),
            }
        }

        let fallback_upd = interpret_notification(
            &notification(
                "channel.suspicious_user.update",
                json!({
                    "broadcaster_user_login": "streamer",
                    "moderator_user_name": "ModName",
                    "user_name": "SusUser",
                    "user_login": "sususer",
                    "low_trust_status": "restricted",
                }),
                None,
                "   ",
                None,
            ),
            &InterpretContext::default(),
            now,
        )
        .unwrap();
        match fallback_upd {
            EventSubUpdate::SuspiciousUpdate { message, .. } => {
                assert_eq!(
                    message.id,
                    "streamer:eventsub:mod_action:suspicious_update:restricted:sususer:2024-05-01T12:00:00.000Z"
                );
            }
            other => panic!("unexpected update: {other:?}"),
        }
    }

    #[test]
    fn interprets_channel_moderate_actions_and_self_restrictions() {
        let msg_ts = ts("2024-05-01T12:00:00Z");
        let now = ts("2024-05-01T12:00:00Z");
        let ctx = InterpretContext {
            self_user_id: Some("2002"),
            self_login: Some("baduser"),
        };

        let timeout_event = json!({
            "broadcaster_user_id": "1001",
            "broadcaster_user_login": "streamer",
            "moderator_user_id": "3003",
            "moderator_user_login": "modlogin",
            "moderator_user_name": "ModName",
            "action": "timeout",
            "timeout": {
                "user_id": "2002",
                "user_login": "baduser",
                "user_name": "BadUser",
                "expires_at": "2024-05-01T12:00:59.600Z",
            },
        });
        let timeout_upd = interpret_notification(
            &notification(
                "channel.moderate",
                timeout_event,
                None,
                "evt-123",
                Some(msg_ts),
            ),
            &ctx,
            now,
        )
        .unwrap();
        match timeout_upd {
            EventSubUpdate::ModerateAction {
                channel,
                message,
                anonymous_targets,
                self_restriction,
            } => {
                assert_eq!(channel, "streamer");
                assert_eq!(message.id, "streamer:eventsub:mod_action:evt-123");
                assert_eq!(message.text, "ModName timed out BadUser for 60s.");
                assert_eq!(message.ban_duration_seconds, Some(60));
                assert_eq!(message.mod_action_kind, Some(ModActionKind::Timeout));
                assert_eq!(anonymous_targets, vec!["baduser", "BadUser"]);
                assert_eq!(
                    self_restriction,
                    Some(SelfModerationRestriction::Timeout {
                        duration_seconds: 60
                    })
                );
            }
            other => panic!("unexpected update: {other:?}"),
        }

        for (action_name, expected_kind, expected_restriction) in [
            (
                "shared_chat_ban",
                ModActionKind::Ban,
                Some(SelfModerationRestriction::Ban),
            ),
            (
                "shared_chat_untimeout",
                ModActionKind::Untimeout,
                Some(SelfModerationRestriction::Clear),
            ),
            (
                "shared_chat_unban",
                ModActionKind::Unban,
                Some(SelfModerationRestriction::Clear),
            ),
            ("shared_chat_timeout", ModActionKind::Timeout, None),
        ] {
            let ev = json!({
                "broadcaster_user_id": "1001",
                "broadcaster_user_login": "streamer",
                "moderator_user_login": "modlogin",
                "moderator_user_name": "ModName",
                "action": action_name,
                action_name: {
                    "user_login": "BadUser",
                    "user_name": " BadUser ",
                },
            });
            let upd = interpret_notification(
                &notification("channel.moderate", ev, None, "evt-sc", Some(msg_ts)),
                &InterpretContext {
                    self_user_id: None,
                    self_login: Some("BADUSER"),
                },
                now,
            )
            .unwrap();
            match upd {
                EventSubUpdate::ModerateAction {
                    message,
                    anonymous_targets,
                    self_restriction,
                    ..
                } => {
                    assert_eq!(message.mod_action_kind, Some(expected_kind));
                    assert_eq!(anonymous_targets, vec!["BadUser"]);
                    assert_eq!(self_restriction, expected_restriction);
                }
                other => panic!("unexpected update: {other:?}"),
            }
        }

        let other_ban = json!({
            "broadcaster_user_login": "streamer",
            "moderator_user_login": "modlogin",
            "action": "ban",
            "ban": {
                "user_id": "9999",
                "user_login": "someone",
                "user_name": "Someone",
                "expires_at": "2024-05-01T12:10:00Z",
            },
        });
        match interpret_notification(
            &notification("channel.moderate", other_ban, None, "evt-b", Some(msg_ts)),
            &ctx,
            now,
        )
        .unwrap()
        {
            EventSubUpdate::ModerateAction {
                message,
                self_restriction,
                ..
            } => {
                assert_eq!(message.ban_duration_seconds, None);
                assert_eq!(self_restriction, None);
            }
            other => panic!("unexpected update: {other:?}"),
        }

        assert_eq!(
            interpret_notification(
                &notification(
                    "channel.moderate",
                    json!({ "broadcaster_user_login": "streamer", "moderator_user_login": "m", "action": "clear", "clear": null }),
                    None,
                    "e",
                    Some(msg_ts),
                ),
                &ctx,
                now,
            ),
            None
        );

        assert_eq!(
            interpret_notification(
                &notification("unknown.type", json!({}), Some("streamer"), "e", None),
                &ctx,
                now,
            ),
            None
        );
    }
}
