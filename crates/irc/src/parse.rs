use chrono::DateTime;
use peepochat_model::{
    Badge, ChatEvent, ChatGif, ChatMessage, ChatModesPatch, ChatReply, ClearChatEvent,
    ClearMessageEvent, Emote, EmoteImage, EmoteProvider, ImageSize, MessageFlags, ModActionKind,
    NoticeActor, RoomStateUpdate, SelfChatState, SystemEventKind, SystemLevel, SystemMessage,
    Timestamp, intern_channel, intern_color, intern_room_id, normalize_login,
};

use crate::line::{IrcMessage, decode_tag_value};
use crate::positions::code_point_range_to_byte_range;

pub fn build_twitch_emote_image(emote_id: &str) -> EmoteImage {
    let encoded = percent_encode_segment(emote_id);
    EmoteImage {
        url_1x: format!("https://static-cdn.jtvnw.net/emoticons/v2/{encoded}/default/dark/1.0")
            .into(),
        url_2x: Some(
            format!("https://static-cdn.jtvnw.net/emoticons/v2/{encoded}/default/dark/2.0").into(),
        ),
        url_4x: Some(
            format!("https://static-cdn.jtvnw.net/emoticons/v2/{encoded}/default/dark/3.0").into(),
        ),
        size_1x: Some(ImageSize {
            width: 28,
            height: 28,
        }),
    }
}

fn percent_encode_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn non_empty_tag(message: &IrcMessage, key: &str) -> Option<String> {
    message
        .tag(key)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn message_body(message: &IrcMessage) -> String {
    match message.params.len() {
        0 | 1 => String::new(),
        2 => message.params[1].clone(),
        _ => message.params[1..].join(" "),
    }
}

fn parse_optional_u64(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse::<u64>().ok()
}

fn parse_timestamp_millis(value: Option<&str>) -> Option<Timestamp> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let millis = raw.parse::<i64>().ok()?;
    DateTime::from_timestamp_millis(millis)
}

fn parse_message_received_at(message: &IrcMessage, now: Timestamp) -> Timestamp {
    parse_timestamp_millis(message.tag("rm-received-ts"))
        .or_else(|| parse_timestamp_millis(message.tag("tmi-sent-ts")))
        .unwrap_or(now)
}

fn parse_tmi_timestamp(message: &IrcMessage, now: Timestamp) -> Timestamp {
    parse_timestamp_millis(message.tag("tmi-sent-ts")).unwrap_or(now)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn stable_message_id(channel: &str, user_name: &str, text: &str, now: Timestamp) -> String {
    format!(
        "{channel}:{user_name}:{}:{}",
        now.timestamp_millis(),
        truncate_chars(text, 20)
    )
}

pub(crate) fn stable_system_message_id(
    channel: &str,
    event_type: &str,
    text: &str,
    now: Timestamp,
) -> String {
    format!(
        "{channel}:system:{event_type}:{}:{}",
        now.timestamp_millis(),
        truncate_chars(text, 24)
    )
}

pub fn parse_badges_tag(raw: &str) -> Vec<Badge> {
    if raw.is_empty() {
        return Vec::new();
    }

    raw.split(',')
        .filter_map(|entry| {
            let (set, version) = match entry.split_once('/') {
                Some((s, v)) => (s, v),
                None => (entry, "1"),
            };
            if set.is_empty() {
                return None;
            }
            Some(Badge::interned(set, version))
        })
        .collect()
}

struct SharedChatSource {
    source_room_id: Option<std::sync::Arc<str>>,
    badges: Vec<Badge>,
    badge_info: Vec<Badge>,
}

fn resolve_shared_chat_source(message: &IrcMessage, room_id: Option<&str>) -> SharedChatSource {
    let current_room_id = room_id.map(str::trim).unwrap_or("");
    let source_room_id = message.tag("source-room-id").map(str::trim).unwrap_or("");
    let from_other_room = !source_room_id.is_empty()
        && !current_room_id.is_empty()
        && source_room_id != current_room_id;

    if !from_other_room {
        return SharedChatSource {
            source_room_id: None,
            badges: parse_badges_tag(message.tag("badges").unwrap_or("")),
            badge_info: parse_badges_tag(message.tag("badge-info").unwrap_or("")),
        };
    }

    let source_badges = parse_badges_tag(message.tag("source-badges").unwrap_or(""));
    let source_badge_info = parse_badges_tag(message.tag("source-badge-info").unwrap_or(""));

    SharedChatSource {
        source_room_id: Some(intern_room_id(source_room_id)),
        badges: if !source_badges.is_empty() {
            source_badges
        } else {
            parse_badges_tag(message.tag("badges").unwrap_or(""))
        },
        badge_info: if !source_badge_info.is_empty() {
            source_badge_info
        } else {
            parse_badges_tag(message.tag("badge-info").unwrap_or(""))
        },
    }
}

pub fn parse_emotes_tag(raw: &str, text: &str) -> Vec<Emote> {
    if raw.is_empty() {
        return Vec::new();
    }

    let mut emotes = Vec::new();
    for group in raw.split('/') {
        let Some((id, positions)) = group.split_once(':') else {
            continue;
        };
        if id.is_empty() || positions.is_empty() {
            continue;
        }
        let image = build_twitch_emote_image(id);
        for pos in positions.split(',') {
            let Some((start_str, end_str)) = pos.split_once('-') else {
                continue;
            };
            let (Ok(cp_start), Ok(cp_end)) = (start_str.parse::<usize>(), end_str.parse::<usize>())
            else {
                continue;
            };
            let Some(range) = code_point_range_to_byte_range(text, cp_start, cp_end) else {
                continue;
            };
            let Some(code) = text.get(range.clone()) else {
                continue;
            };
            emotes.push(Emote {
                id: id.to_owned(),
                code: code.to_owned(),
                provider: EmoteProvider::Twitch,
                image: image.clone(),
                range,
                cheermote: None,
                overlays: Vec::new(),
            });
        }
    }

    emotes.sort_by_key(|emote| emote.range.start);
    emotes
}

fn decode_uri_component_strict(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn decode_gifs_percent(unescaped: &str) -> String {
    if !unescaped.contains("%7C") && !unescaped.contains("%7c") {
        return unescaped.to_owned();
    }
    decode_uri_component_strict(unescaped).unwrap_or_else(|| unescaped.to_owned())
}

pub fn parse_gifs_tag(raw: &str, text: &str) -> Vec<ChatGif> {
    if raw.is_empty() {
        return Vec::new();
    }
    let unescaped = decode_tag_value(raw);
    parse_gifs_tag_unescaped(&unescaped, text)
}

fn parse_gifs_tag_unescaped(unescaped: &str, text: &str) -> Vec<ChatGif> {
    if unescaped.is_empty() {
        return Vec::new();
    }

    let decoded = decode_gifs_percent(unescaped);
    let mut gifs = Vec::new();

    for segment in decoded.split(',') {
        let Some((range_part, after_first)) = segment.split_once('|') else {
            continue;
        };
        let Some((id_part, url_part)) = after_first.split_once('|') else {
            continue;
        };
        let Some((start_str, end_str)) = range_part.split_once('-') else {
            continue;
        };
        let (Ok(cp_start), Ok(cp_end)) = (start_str.parse::<usize>(), end_str.parse::<usize>())
        else {
            continue;
        };
        let id = id_part.trim();
        let url = url_part.trim();
        if id.is_empty()
            || url.is_empty()
            || (!url.starts_with("http://") && !url.starts_with("https://"))
        {
            continue;
        }
        let Some(range) = code_point_range_to_byte_range(text, cp_start, cp_end) else {
            continue;
        };
        gifs.push(ChatGif {
            id: id.to_owned(),
            url: url.to_owned(),
            range,
        });
    }

    gifs.sort_by_key(|gif| gif.range.start);
    gifs
}

fn parse_reply_tag(message: &IrcMessage) -> Option<ChatReply> {
    let parent_message_id = non_empty_tag(message, "reply-parent-msg-id")?;
    let parent_user_name = message
        .tag("reply-parent-user-login")
        .or_else(|| message.tag("reply-parent-login"))
        .unwrap_or("")
        .to_owned();
    let thread_root_message_id = non_empty_tag(message, "reply-thread-parent-msg-id")
        .unwrap_or_else(|| parent_message_id.clone());
    let parent_display_name = non_empty_tag(message, "reply-parent-display-name")
        .or_else(|| (!parent_user_name.is_empty()).then(|| parent_user_name.clone()))
        .unwrap_or_else(|| "User".to_owned());
    let parent_body = message
        .tag("reply-parent-msg-body")
        .unwrap_or("")
        .to_owned();
    let parent_color = non_empty_tag(message, "reply-parent-user-color");

    Some(ChatReply {
        parent_message_id,
        thread_root_message_id,
        parent_display_name,
        parent_user_name,
        parent_body,
        parent_color,
    })
}

fn parse_notice_actor(message: &IrcMessage) -> Option<NoticeActor> {
    let user_name = message.tag("login").unwrap_or("").to_owned();
    let display_name = non_empty_tag(message, "display-name").unwrap_or_else(|| user_name.clone());
    if display_name.is_empty() {
        return None;
    }

    Some(NoticeActor {
        user_id: non_empty_tag(message, "user-id"),
        user_name,
        display_name,
        color: non_empty_tag(message, "color"),
    })
}

fn is_subscription_notice(msg_id: &str) -> bool {
    let lower = msg_id.to_ascii_lowercase();
    lower.contains("sub")
        || lower.contains("gift")
        || lower.contains("primepaidupgrade")
        || lower.contains("anongiftpaidupgrade")
}

fn usernotice_event_kind(msg_id: &str) -> SystemEventKind {
    match msg_id {
        "announcement" => SystemEventKind::Announcement,
        "raid" => SystemEventKind::Raid,
        _ if is_subscription_notice(msg_id) => SystemEventKind::Subscription,
        _ => SystemEventKind::Status,
    }
}

fn usernotice_headline(msg_id: &str) -> &'static str {
    match msg_id {
        "announcement" => "Announcement",
        "raid" => "Raid",
        "ritual" => "Channel event",
        _ => "Channel event",
    }
}

fn resolve_announcement_color(value: Option<&str>) -> &'static str {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("blue") => "#00d6d6",
        Some("green") => "#00db84",
        Some("orange") => "#ffb31a",
        Some("purple") => "#ff75e6",
        _ => "#9146ff",
    }
}

pub fn parse_privmsg(message: &IrcMessage, now: Timestamp) -> Option<ChatMessage> {
    if message.tags.is_empty() || !message.is_privmsg() {
        return None;
    }

    let user_name = message.nick()?.to_owned();
    let channel = intern_channel(message.channel()?);
    let raw_body = message_body(message);

    let (text, is_action) = if let Some(inner) = raw_body
        .strip_prefix("\x01ACTION ")
        .and_then(|s| s.strip_suffix('\x01'))
    {
        (inner.to_owned(), true)
    } else {
        (raw_body, false)
    };

    let room_id = message
        .tag("room-id")
        .filter(|value| !value.is_empty())
        .map(intern_room_id);
    let source = resolve_shared_chat_source(message, room_id.as_deref());
    let emotes = parse_emotes_tag(message.tag("emotes").unwrap_or(""), &text);
    let gifs = parse_gifs_tag_unescaped(message.tag("gifs").unwrap_or(""), &text);

    let display_name = non_empty_tag(message, "display-name").unwrap_or_else(|| user_name.clone());
    let color = message
        .tag("color")
        .filter(|value| !value.is_empty())
        .map(intern_color);
    let id = non_empty_tag(message, "id")
        .unwrap_or_else(|| stable_message_id(&channel, &user_name, &text, now));
    let user_id = non_empty_tag(message, "user-id");
    let reply = parse_reply_tag(message).map(Box::new);
    let received_at = parse_message_received_at(message, now);
    let from_other_room = source.source_room_id.is_some();

    let flags = MessageFlags {
        is_broadcaster: source
            .badges
            .iter()
            .any(|badge| &*badge.set == "broadcaster"),
        is_moderator: if from_other_room {
            source.badges.iter().any(|badge| &*badge.set == "moderator")
        } else {
            message.tag("mod") == Some("1")
        },
        is_subscriber: if from_other_room {
            source
                .badges
                .iter()
                .any(|badge| &*badge.set == "subscriber" || &*badge.set == "founder")
        } else {
            message.tag("subscriber") == Some("1")
        },
        is_vip: if from_other_room {
            source.badges.iter().any(|badge| &*badge.set == "vip")
        } else {
            message.tag("vip").is_some()
        },
        is_first: message.tag("first-msg") == Some("1"),
        is_action,
    };

    let mut chat_message = ChatMessage {
        id,
        channel,
        room_id,
        source_room_id: source.source_room_id,
        user_id,
        user_name,
        display_name,
        text,
        color,
        received_at,
        badges: source.badges,
        badge_info: source.badge_info,
        emotes,
        gifs,
        reply,
        bits: parse_optional_u64(message.tag("bits")),
        deleted_at: None,
        flags,
    };
    chat_message.shrink_to_fit();
    Some(chat_message)
}

pub fn parse_clearmsg(message: &IrcMessage) -> Option<ClearMessageEvent> {
    if message.tags.is_empty() || !message.is_clearmsg() {
        return None;
    }

    let channel = message.channel()?.to_owned();
    let message_id = message
        .tag("target-msg-id")
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let login = message
        .tag("login")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let body = message_body(message);
    let text = (!body.is_empty()).then_some(body);

    Some(ClearMessageEvent {
        channel,
        message_id,
        login,
        text,
    })
}

pub fn parse_clearchat(message: &IrcMessage) -> Option<ClearChatEvent> {
    if message.tags.is_empty() || !message.is_clearchat() {
        return None;
    }

    if message.params.len() > 2 {
        return None;
    }

    let channel = message.channel()?.to_owned();
    let target_user_name = match message.params.get(1) {
        Some(raw) => {
            if raw.chars().any(char::is_whitespace) {
                return None;
            }
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        None => None,
    };

    let target_user_id = message
        .tag("target-user-id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(ClearChatEvent {
        channel,
        target_user_name,
        target_user_id,
        ban_duration_seconds: parse_optional_u64(message.tag("ban-duration")),
    })
}

pub fn parse_roomstate(message: &IrcMessage) -> Option<RoomStateUpdate> {
    if message.tags.is_empty() || !message.is_roomstate() {
        return None;
    }

    let channel = message.channel()?.to_owned();
    let has_emote_only = message.tag("emote-only").is_some();
    let has_subs_only = message.tag("subs-only").is_some();
    let has_followers_only = message.tag("followers-only").is_some();
    let has_r9k = message.tag("r9k").is_some();
    let has_slow = message.tag("slow").is_some();

    let mut modes = ChatModesPatch::default();

    if let Some(value) = message.tag("emote-only") {
        modes.emote_only = Some(value == "1");
    }
    if let Some(value) = message.tag("subs-only") {
        modes.subscribers_only = Some(value == "1");
    }
    if let Some(raw) = message.tag("followers-only")
        && let Ok(value) = raw.trim().parse::<i64>()
    {
        modes.followers_only = Some(value >= 0);
        modes.followers_only_minutes = Some(if value > 0 { value as u64 } else { 0 });
    }
    if let Some(value) = message.tag("r9k") {
        modes.unique_mode = Some(value == "1");
    }
    if let Some(raw) = message.tag("slow")
        && let Ok(value) = raw.trim().parse::<i64>()
    {
        modes.slow_mode = Some(value > 0);
        modes.slow_mode_seconds = Some(if value > 0 { value as u64 } else { 0 });
    }

    Some(RoomStateUpdate {
        channel,
        room_id: non_empty_tag(message, "room-id"),
        modes,
        is_complete: has_emote_only && has_subs_only && has_followers_only && has_r9k && has_slow,
    })
}

pub fn parse_userstate(message: &IrcMessage) -> Option<SelfChatState> {
    if message.tags.is_empty() {
        return None;
    }

    let channel = if message.is_userstate() {
        message.channel()?.to_owned()
    } else if message.is_globaluserstate() {
        String::new()
    } else {
        return None;
    };

    let badges = parse_badges_tag(message.tag("badges").unwrap_or(""));

    Some(SelfChatState {
        channel,
        room_id: non_empty_tag(message, "room-id"),
        display_name: message.tag("display-name").unwrap_or("").to_owned(),
        color: non_empty_tag(message, "color"),
        is_broadcaster: badges.iter().any(|badge| &*badge.set == "broadcaster"),
        is_moderator: message.tag("mod") == Some("1"),
        is_subscriber: message.tag("subscriber") == Some("1"),
        is_vip: badges.iter().any(|badge| &*badge.set == "vip"),
        badges,
    })
}

pub fn parse_usernotice(message: &IrcMessage, now: Timestamp) -> Option<SystemMessage> {
    if message.tags.is_empty() || !message.is_usernotice() {
        return None;
    }

    let channel = message.channel()?.to_owned();
    let room_id = non_empty_tag(message, "room-id");
    let trailing_text = message_body(message);
    let system_text = message.tag("system-msg").unwrap_or("");
    let msg_id = message.tag("msg-id").unwrap_or("");
    let event = usernotice_event_kind(msg_id);
    let headline = if system_text.is_empty() {
        usernotice_headline(msg_id).to_owned()
    } else {
        system_text.to_owned()
    };
    let trimmed_details = trailing_text.trim();
    let details = (!trimmed_details.is_empty()).then(|| trimmed_details.to_owned());
    let details_emotes = match (&details, message.tag("emotes")) {
        (Some(details_text), Some(raw_emotes)) if !raw_emotes.trim().is_empty() => {
            let leading = trailing_text.len() - trailing_text.trim_start().len();
            parse_emotes_tag(raw_emotes, &trailing_text)
                .into_iter()
                .filter(|emote| {
                    emote.range.start >= leading && emote.range.end - leading <= details_text.len()
                })
                .map(|mut emote| {
                    emote.range = emote.range.start - leading..emote.range.end - leading;
                    emote
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let announcement_theme = message.tag("msg-param-color").map(str::to_owned);

    let combined = match &details {
        Some(details_text) if !headline.is_empty() => format!("{headline} {details_text}"),
        Some(details_text) => details_text.clone(),
        None => headline.clone(),
    };
    let text = if combined.trim().is_empty() {
        "Channel event".to_owned()
    } else {
        combined.trim().to_owned()
    };

    let id = non_empty_tag(message, "id").unwrap_or_else(|| {
        stable_system_message_id(
            &channel,
            if msg_id.is_empty() {
                "usernotice"
            } else {
                msg_id
            },
            &text,
            now,
        )
    });

    let level = match event {
        SystemEventKind::Subscription | SystemEventKind::Raid => SystemLevel::Success,
        _ => SystemLevel::Info,
    };

    let accent_color = if event == SystemEventKind::Announcement {
        Some(resolve_announcement_color(announcement_theme.as_deref()).to_owned())
    } else {
        None
    };

    Some(SystemMessage {
        id,
        channel: Some(channel),
        room_id,
        text,
        headline,
        details,
        details_emotes,
        received_at: parse_tmi_timestamp(message, now),
        event,
        level,
        accent_color,
        msg_id: (!msg_id.is_empty()).then(|| msg_id.to_owned()),
        ban_duration_seconds: None,
        actor: parse_notice_actor(message),
        target: None,
        badges: parse_badges_tag(message.tag("badges").unwrap_or("")),
        mod_action_kind: None,
        viewer_count: parse_optional_u64(message.tag("msg-param-viewerCount")),
        cumulative_months: parse_optional_u64(
            message
                .tag("msg-param-cumulative-months")
                .or_else(|| message.tag("msg-param-months")),
        ),
        streak_months: parse_optional_u64(message.tag("msg-param-streak-months")),
        gift_count: parse_optional_u64(
            message
                .tag("msg-param-mass-gift-count")
                .or_else(|| message.tag("msg-param-sender-count")),
        ),
        sub_plan: non_empty_tag(message, "msg-param-sub-plan"),
        announcement_theme,
    })
}

pub fn parse_notice(message: &IrcMessage, now: Timestamp) -> Option<SystemMessage> {
    if message.tags.is_empty() || !message.is_notice() {
        return None;
    }

    let channel = message.channel()?.to_owned();
    let body = message_body(message);
    let text = body.trim();
    if text.is_empty() {
        return None;
    }

    Some(SystemMessage {
        id: stable_system_message_id(&channel, "notice", text, now),
        channel: Some(channel),
        room_id: non_empty_tag(message, "room-id"),
        text: text.to_owned(),
        headline: text.to_owned(),
        details: None,
        details_emotes: Vec::new(),
        received_at: parse_tmi_timestamp(message, now),
        event: SystemEventKind::Notice,
        level: SystemLevel::Warning,
        accent_color: None,
        msg_id: non_empty_tag(message, "msg-id"),
        ban_duration_seconds: parse_optional_u64(message.tag("ban-duration")),
        actor: None,
        target: None,
        badges: Vec::new(),
        mod_action_kind: None,
        viewer_count: None,
        cumulative_months: None,
        streak_months: None,
        gift_count: None,
        sub_plan: None,
        announcement_theme: None,
    })
}

pub fn events_from_line(message: &IrcMessage, now: Timestamp) -> Vec<ChatEvent> {
    if message.is_privmsg() {
        return parse_privmsg(message, now)
            .map(|msg| vec![ChatEvent::Message(Box::new(msg))])
            .unwrap_or_default();
    }

    if message.is_welcome() {
        return vec![ChatEvent::Connected];
    }

    if message.is_reconnect() {
        return vec![ChatEvent::ConnectionLost {
            reason: "Twitch requested reconnect".to_owned(),
        }];
    }

    if message.is_join() {
        return message
            .channel()
            .map(|ch| {
                vec![ChatEvent::ChannelJoined {
                    channel: normalize_login(ch),
                }]
            })
            .unwrap_or_default();
    }

    if message.is_part() {
        return message
            .channel()
            .map(|ch| {
                vec![ChatEvent::ChannelParted {
                    channel: normalize_login(ch),
                }]
            })
            .unwrap_or_default();
    }

    if message.is_roomstate() {
        return parse_roomstate(message)
            .map(|state| vec![ChatEvent::RoomState(state)])
            .unwrap_or_default();
    }

    if message.is_userstate() || message.is_globaluserstate() {
        return parse_userstate(message)
            .map(|state| vec![ChatEvent::SelfState(state)])
            .unwrap_or_default();
    }

    if message.is_usernotice() {
        return parse_usernotice(message, now)
            .map(|msg| vec![ChatEvent::System(Box::new(msg))])
            .unwrap_or_default();
    }

    if message.is_clearmsg() {
        return parse_clearmsg(message)
            .map(|event| vec![ChatEvent::ClearMessage(event)])
            .unwrap_or_default();
    }

    if message.is_clearchat() {
        return parse_clearchat(message)
            .map(|event| vec![ChatEvent::ClearChat(event)])
            .unwrap_or_default();
    }

    if message.auth_failure_notice().is_some() {
        return vec![ChatEvent::AuthFailure];
    }

    if message.is_notice() {
        return parse_notice(message, now)
            .map(|msg| vec![ChatEvent::System(Box::new(msg))])
            .unwrap_or_default();
    }

    Vec::new()
}

pub fn empty_system_message(
    id: String,
    channel: Option<String>,
    room_id: Option<String>,
    text: String,
    received_at: Timestamp,
    event: SystemEventKind,
    level: SystemLevel,
) -> SystemMessage {
    SystemMessage {
        id,
        channel,
        room_id,
        headline: text.clone(),
        text,
        details: None,
        details_emotes: Vec::new(),
        received_at,
        event,
        level,
        accent_color: None,
        msg_id: None,
        ban_duration_seconds: None,
        actor: None,
        target: None,
        badges: Vec::new(),
        mod_action_kind: None,
        viewer_count: None,
        cumulative_months: None,
        streak_months: None,
        gift_count: None,
        sub_plan: None,
        announcement_theme: None,
    }
}

pub fn create_chat_modes_system_message(
    channel: &str,
    room_id: Option<String>,
    text: impl Into<String>,
    received_at: Timestamp,
) -> SystemMessage {
    let channel = normalize_login(channel);
    let text = text.into();
    let id = stable_system_message_id(&channel, "notice", &text, received_at);
    empty_system_message(
        id,
        Some(channel),
        room_id,
        text,
        received_at,
        SystemEventKind::Notice,
        SystemLevel::Warning,
    )
}

pub fn create_channel_connect_failure_system_message(
    channel: &str,
    received_at: Timestamp,
) -> SystemMessage {
    let normalized = normalize_login(channel);
    let text = format!(
        "Couldn't connect to #{normalized}. The channel may have been removed or renamed on Twitch."
    );
    let id = stable_system_message_id(&normalized, "notice", &text, received_at);
    empty_system_message(
        id,
        Some(normalized),
        None,
        text,
        received_at,
        SystemEventKind::Notice,
        SystemLevel::Warning,
    )
}

pub fn create_clear_chat_mod_action_message(
    event: &ClearChatEvent,
    received_at: Timestamp,
) -> Option<SystemMessage> {
    let target_user_name = event.target_user_name.as_deref()?.trim();
    if target_user_name.is_empty() {
        return None;
    }

    let channel = normalize_login(&event.channel);
    let duration_seconds = event.ban_duration_seconds.filter(|&d| d > 0);
    let is_timeout = duration_seconds.is_some();

    let text = match duration_seconds {
        Some(seconds) => format!("{target_user_name} was timed out for {seconds}s."),
        None => format!("{target_user_name} was banned."),
    };

    let id = stable_system_message_id(&channel, "mod_action", &text, received_at);
    let mut message = empty_system_message(
        id,
        Some(channel),
        None,
        text,
        received_at,
        SystemEventKind::ModAction,
        SystemLevel::Info,
    );
    message.ban_duration_seconds = duration_seconds;
    message.mod_action_kind = Some(if is_timeout {
        ModActionKind::AnonymousTimeout
    } else {
        ModActionKind::AnonymousBan
    });
    message.target = Some(NoticeActor {
        user_id: event
            .target_user_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        user_name: target_user_name.to_lowercase(),
        display_name: target_user_name.to_owned(),
        color: None,
    });

    Some(message)
}

pub fn is_anonymous_ban_timeout_system_message(
    message: &SystemMessage,
    target_user_name: &str,
) -> bool {
    if message.event != SystemEventKind::ModAction || message.actor.is_some() {
        return false;
    }

    let target = target_user_name.trim().to_lowercase();
    if target.is_empty() {
        return false;
    }

    let text = message.text.trim().to_lowercase();
    if text == format!("{target} was banned.") {
        return true;
    }

    let timeout_prefix = format!("{target} was timed out for ");
    let Some(rest) = text.strip_prefix(&timeout_prefix) else {
        return false;
    };
    let Some(digits) = rest.strip_suffix("s.") else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModerateAction {
    Timeout,
    Ban,
    Untimeout,
    Unban,
}

#[derive(Debug, Clone)]
pub struct ModerateActionMessageInput {
    pub channel_login: String,
    pub room_id: Option<String>,
    pub action: ModerateAction,
    pub moderator_user_id: Option<String>,
    pub moderator_user_name: String,
    pub moderator_display_name: String,
    pub target_user_id: Option<String>,
    pub target_user_name: String,
    pub target_display_name: String,
    pub ban_duration_seconds: Option<u64>,
    pub message_id: Option<String>,
    pub received_at: Timestamp,
}

fn moderate_action_display_name<'a>(display_name: &'a str, user_name: &'a str) -> &'a str {
    let display = display_name.trim();
    if !display.is_empty() {
        display
    } else {
        user_name.trim()
    }
}

pub fn create_moderate_action_message(input: ModerateActionMessageInput) -> Option<SystemMessage> {
    let channel = normalize_login(&input.channel_login);
    let moderator =
        moderate_action_display_name(&input.moderator_display_name, &input.moderator_user_name);
    let target = moderate_action_display_name(&input.target_display_name, &input.target_user_name);

    if channel.is_empty() || moderator.is_empty() || target.is_empty() {
        return None;
    }

    let mut ban_duration_seconds = None;
    let (text, mod_action_kind) = match input.action {
        ModerateAction::Timeout => {
            if let Some(seconds) = input.ban_duration_seconds.filter(|&d| d > 0) {
                ban_duration_seconds = Some(seconds);
                (
                    format!("{moderator} timed out {target} for {seconds}s."),
                    ModActionKind::Timeout,
                )
            } else {
                (
                    format!("{moderator} timed out {target}."),
                    ModActionKind::Timeout,
                )
            }
        }
        ModerateAction::Ban => (format!("{moderator} banned {target}."), ModActionKind::Ban),
        ModerateAction::Untimeout => (
            format!("{moderator} removed {target}'s timeout."),
            ModActionKind::Untimeout,
        ),
        ModerateAction::Unban => (
            format!("{moderator} unbanned {target}."),
            ModActionKind::Unban,
        ),
    };

    let id = match input
        .message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(msg_id) => format!("{channel}:eventsub:mod_action:{msg_id}"),
        None => stable_system_message_id(&channel, "mod_action", &text, input.received_at),
    };

    let mut message = empty_system_message(
        id,
        Some(channel),
        input.room_id,
        text,
        input.received_at,
        SystemEventKind::ModAction,
        SystemLevel::Info,
    );
    message.ban_duration_seconds = ban_duration_seconds;
    message.mod_action_kind = Some(mod_action_kind);
    message.actor = Some(NoticeActor {
        user_id: input
            .moderator_user_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        user_name: input.moderator_user_name.trim().to_lowercase(),
        display_name: moderator.to_owned(),
        color: None,
    });
    message.target = Some(NoticeActor {
        user_id: input
            .target_user_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        user_name: input.target_user_name.trim().to_lowercase(),
        display_name: target.to_owned(),
        color: None,
    });

    Some(message)
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use peepochat_model::{
        Badge, ChatEvent, ChatGif, ChatMessage, ChatModesPatch, ChatReply, ClearChatEvent,
        ClearMessageEvent, EmoteProvider, ImageSize, MessageFlags, ModActionKind, NoticeActor,
        RoomStateUpdate, SelfChatState, SystemEventKind, SystemLevel, Timestamp,
    };
    use pretty_assertions::assert_eq;

    use super::{
        ModerateAction, ModerateActionMessageInput, build_twitch_emote_image,
        create_channel_connect_failure_system_message, create_chat_modes_system_message,
        create_clear_chat_mod_action_message, create_moderate_action_message, events_from_line,
        is_anonymous_ban_timeout_system_message, parse_clearchat, parse_clearmsg, parse_gifs_tag,
        parse_notice, parse_privmsg, parse_roomstate, parse_usernotice, parse_userstate,
    };
    use crate::line::parse_line;

    const TMI_TS: i64 = 1_700_000_000_000;

    fn ts(millis: i64) -> Timestamp {
        DateTime::from_timestamp_millis(millis).unwrap()
    }

    fn parse_privmsg_raw(raw: &str) -> Option<ChatMessage> {
        let line = parse_line(raw)?;
        parse_privmsg(&line, ts(TMI_TS))
    }

    #[test]
    fn parses_standard_tagged_privmsg() {
        let raw = format!(
            "@badge-info=subscriber/14;badges=moderator/1,subscriber/12;color=#1E90FF;display-name=CoolGuy;emotes=;first-msg=0;id=b3f5c7a9-1111-2222-3333-444455556666;mod=1;room-id=22484632;subscriber=1;tmi-sent-ts={TMI_TS};user-id=12345 :coolguy!coolguy@coolguy.tmi.twitch.tv PRIVMSG #forsen :hello chat"
        );
        let msg = parse_privmsg_raw(&raw).unwrap();

        assert_eq!(
            msg,
            ChatMessage {
                id: "b3f5c7a9-1111-2222-3333-444455556666".to_owned(),
                channel: "forsen".into(),
                room_id: Some("22484632".into()),
                source_room_id: None,
                user_id: Some("12345".to_owned()),
                user_name: "coolguy".to_owned(),
                display_name: "CoolGuy".to_owned(),
                text: "hello chat".to_owned(),
                color: Some("#1E90FF".into()),
                received_at: ts(TMI_TS),
                badges: vec![Badge::new("moderator", "1"), Badge::new("subscriber", "12")],
                badge_info: vec![Badge::new("subscriber", "14")],
                emotes: Vec::new(),
                gifs: Vec::new(),
                reply: None,
                bits: None,
                deleted_at: None,
                flags: MessageFlags {
                    is_broadcaster: false,
                    is_moderator: true,
                    is_subscriber: true,
                    is_vip: false,
                    is_first: false,
                    is_action: false,
                },
            }
        );
    }

    #[test]
    fn rejects_untagged_and_non_privmsg_lines() {
        assert_eq!(
            parse_privmsg_raw(":a!a@a.tmi.twitch.tv PRIVMSG #chan :untagged"),
            None
        );
        assert_eq!(
            parse_privmsg_raw("@room-id=1 :tmi.twitch.tv USERNOTICE #chan :hello"),
            None
        );
        assert_eq!(parse_privmsg_raw("@id=1"), None);
    }

    #[test]
    fn handles_colons_no_colon_and_empty_body() {
        assert_eq!(
            parse_privmsg_raw("@id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan ::)  spaced: out")
                .unwrap()
                .text,
            ":)  spaced: out"
        );
        assert_eq!(
            parse_privmsg_raw("@id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan hi")
                .unwrap()
                .text,
            "hi"
        );
        assert_eq!(
            parse_privmsg_raw("@id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan")
                .unwrap()
                .text,
            ""
        );
    }

    #[test]
    fn unescapes_display_name_and_falls_back_to_login() {
        let escaped = parse_privmsg_raw(
            r"@display-name=Some\sName;id=1 :somename!somename@somename.tmi.twitch.tv PRIVMSG #chan :hi",
        )
        .unwrap();
        let missing = parse_privmsg_raw(
            "@display-name=;id=2 :somename!somename@somename.tmi.twitch.tv PRIVMSG #chan :hi",
        )
        .unwrap();

        assert_eq!(escaped.display_name, "Some Name");
        assert_eq!(missing.display_name, "somename");
    }

    #[test]
    fn detects_action_messages() {
        let msg = parse_privmsg_raw(
            "@id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :\x01ACTION waves hello\x01",
        )
        .unwrap();

        assert_eq!(msg.text, "waves hello");
        assert!(msg.flags.is_action);
    }

    #[test]
    fn maps_emote_code_point_ranges_to_utf8_byte_ranges() {
        let msg = parse_privmsg_raw(
            "@emotes=25:2-6,14-18/1902:8-12;id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :😀 Kappa Keepo Kappa",
        )
        .unwrap();

        let summary: Vec<(&str, &str, std::ops::Range<usize>)> = msg
            .emotes
            .iter()
            .map(|e| (e.id.as_str(), e.code.as_str(), e.range.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("25", "Kappa", 5..10),
                ("1902", "Keepo", 11..16),
                ("25", "Kappa", 17..22),
            ]
        );
        assert_eq!(msg.emotes[0].provider, EmoteProvider::Twitch);
        assert_eq!(msg.emotes[0].image, build_twitch_emote_image("25"));
        assert_eq!(
            &*msg.emotes[0].image.url_1x,
            "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/1.0"
        );
        assert_eq!(
            msg.emotes[0].image.url_2x.as_deref(),
            Some("https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/2.0")
        );
        assert_eq!(
            msg.emotes[0].image.url_4x.as_deref(),
            Some("https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/3.0")
        );
        assert_eq!(
            msg.emotes[0].image.size_1x,
            Some(ImageSize {
                width: 28,
                height: 28
            })
        );
        for emote in &msg.emotes {
            assert_eq!(&msg.text[emote.range.clone()], emote.code);
        }
    }

    #[test]
    fn drops_malformed_and_out_of_range_emote_positions() {
        let msg = parse_privmsg_raw(
            "@emotes=25:0-4,abc-def,40-44/:1-2/99;id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :Kappa",
        )
        .unwrap();
        let codes: Vec<&str> = msg.emotes.iter().map(|e| e.code.as_str()).collect();
        assert_eq!(codes, vec!["Kappa"]);
    }

    #[test]
    fn parses_reply_tags_and_single_pass_escapes() {
        let msg = parse_privmsg_raw(
            r"@id=2;reply-parent-display-name=Parent;reply-parent-msg-body=hey\sthere\:\sok\\;reply-parent-msg-id=parent-id;reply-parent-user-id=7;reply-parent-user-login=parent;reply-thread-parent-msg-id=root-id;reply-thread-parent-user-login=root :a!a@a.tmi.twitch.tv PRIVMSG #chan :@Parent yes",
        )
        .unwrap();

        assert_eq!(
            msg.reply.as_deref(),
            Some(&ChatReply {
                parent_message_id: "parent-id".to_owned(),
                thread_root_message_id: "root-id".to_owned(),
                parent_display_name: "Parent".to_owned(),
                parent_user_name: "parent".to_owned(),
                parent_body: "hey there; ok\\".to_owned(),
                parent_color: None,
            })
        );

        let escaped = parse_privmsg_raw(
            r"@display-name=A\\sB;id=3;reply-parent-display-name=Par\\sent;reply-parent-msg-body=a\\\\b\\:c\\\:d\\r\\n\x\:\s\r\n\\end\;reply-parent-msg-id=parent-id;reply-parent-user-login=parent :a!a@a.tmi.twitch.tv PRIVMSG #chan :hi",
        )
        .unwrap();
        assert_eq!(escaped.display_name, "A\\sB");
        assert_eq!(
            escaped.reply.as_ref().unwrap().parent_display_name,
            "Par\\sent"
        );
        assert_eq!(
            escaped.reply.as_ref().unwrap().parent_body,
            "a\\\\b\\:c\\;d\\r\\nx; \r\n\\end"
        );

        let fallback = parse_privmsg_raw(
            "@id=2;reply-parent-msg-id=parent-id;reply-parent-user-login=parent :a!a@a.tmi.twitch.tv PRIVMSG #chan :hi",
        )
        .unwrap();
        let reply = fallback.reply.unwrap();
        assert_eq!(reply.thread_root_message_id, "parent-id");
        assert_eq!(reply.parent_display_name, "parent");
        assert_eq!(reply.parent_body, "");
    }

    #[test]
    fn parses_bits_role_flags_shared_chat_and_timestamps() {
        assert_eq!(
            parse_privmsg_raw("@bits=100;id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :Cheer100 nice")
                .unwrap()
                .bits,
            Some(100)
        );
        assert_eq!(
            parse_privmsg_raw("@bits=lots;id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :Cheer100 nice")
                .unwrap()
                .bits,
            None
        );

        let roles = parse_privmsg_raw(
            "@badges=broadcaster/1,vip/1;first-msg=1;id=1;mod=0;subscriber=0;vip :a!a@a.tmi.twitch.tv PRIVMSG #a :hi",
        )
        .unwrap();
        assert_eq!(
            roles.flags,
            MessageFlags {
                is_broadcaster: true,
                is_moderator: false,
                is_subscriber: false,
                is_vip: true,
                is_first: true,
                is_action: false,
            }
        );

        let shared = parse_privmsg_raw(
            "@badges=;badge-info=;id=1;mod=0;room-id=111;source-badges=moderator/1,founder/0;source-badge-info=founder/3;source-room-id=222;subscriber=0 :a!a@a.tmi.twitch.tv PRIVMSG #chan :shared",
        )
        .unwrap();
        assert_eq!(shared.source_room_id.as_deref(), Some("222"));
        assert_eq!(
            shared.badges,
            vec![Badge::new("moderator", "1"), Badge::new("founder", "0")]
        );
        assert_eq!(shared.badge_info, vec![Badge::new("founder", "3")]);
        assert!(shared.flags.is_moderator);
        assert!(shared.flags.is_subscriber);
        assert!(!shared.flags.is_vip);

        let local = parse_privmsg_raw(
            "@badges=subscriber/6;id=1;mod=1;room-id=111;source-badges=vip/1;source-room-id=111;subscriber=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :local",
        )
        .unwrap();
        assert_eq!(local.source_room_id, None);
        assert_eq!(local.badges, vec![Badge::new("subscriber", "6")]);
        assert!(local.flags.is_moderator);
        assert!(!local.flags.is_vip);

        let shared_fallback = parse_privmsg_raw(
            "@badges=vip/1;id=1;room-id=111;source-room-id=222 :a!a@a.tmi.twitch.tv PRIVMSG #chan :x",
        )
        .unwrap();
        assert_eq!(shared_fallback.badges, vec![Badge::new("vip", "1")]);
        assert!(shared_fallback.flags.is_vip);

        let defaulted_badges = parse_privmsg_raw(
            "@badges=premium,,turbo/1;id=1 :a!a@a.tmi.twitch.tv PRIVMSG #chan :x",
        )
        .unwrap();
        assert_eq!(
            defaulted_badges.badges,
            vec![Badge::new("premium", "1"), Badge::new("turbo", "1")]
        );

        let rm_ts = parse_privmsg_raw(&format!(
            "@id=1;rm-received-ts={};tmi-sent-ts={TMI_TS} :a!a@a.tmi.twitch.tv PRIVMSG #chan :x",
            TMI_TS + 5000
        ))
        .unwrap();
        let fallback_ts = parse_privmsg_raw(&format!(
            "@id=1;rm-received-ts=nope;tmi-sent-ts={TMI_TS} :a!a@a.tmi.twitch.tv PRIVMSG #chan :x"
        ))
        .unwrap();
        assert_eq!(rm_ts.received_at, ts(TMI_TS + 5000));
        assert_eq!(fallback_ts.received_at, ts(TMI_TS));

        let no_id = parse_privmsg_raw("@color= :a!a@a.tmi.twitch.tv PRIVMSG #chan :x").unwrap();
        assert_eq!(no_id.id, format!("chan:a:{TMI_TS}:x"));
        assert_eq!(no_id.received_at, ts(TMI_TS));
    }

    #[test]
    fn parses_gifs_tag_with_emoji_and_percent_encoding() {
        let text = "😀 gif1 gif2";
        let gifs = parse_gifs_tag(
            "7-10|second|https://media.example/b.gif,2-5|first|https://media.example/a.gif",
            text,
        );
        assert_eq!(
            gifs,
            vec![
                ChatGif {
                    id: "first".to_owned(),
                    url: "https://media.example/a.gif".to_owned(),
                    range: 5..9,
                },
                ChatGif {
                    id: "second".to_owned(),
                    url: "https://media.example/b.gif".to_owned(),
                    range: 10..14,
                },
            ]
        );
        assert_eq!(&text[gifs[0].range.clone()], "gif1");
        assert_eq!(&text[gifs[1].range.clone()], "gif2");

        assert_eq!(
            parse_gifs_tag("0-3%7Cabc%7Chttps%3A%2F%2Fmedia.example%2Fa.gif", "test"),
            vec![ChatGif {
                id: "abc".to_owned(),
                url: "https://media.example/a.gif".to_owned(),
                range: 0..4,
            }]
        );

        assert!(parse_gifs_tag("", "abc").is_empty());
        assert!(parse_gifs_tag("0-2|id|ftp://x", "abc").is_empty());
        assert!(parse_gifs_tag("10-12|id|https://x/a.gif", "abc").is_empty());
        assert!(parse_gifs_tag("garbage", "abc").is_empty());
        assert_eq!(
            parse_gifs_tag("0-2|id|https://x/%7C%E0%A4%A", "abc"),
            vec![ChatGif {
                id: "id".to_owned(),
                url: "https://x/%7C%E0%A4%A".to_owned(),
                range: 0..3,
            }]
        );
    }

    #[test]
    fn parses_roomstate_complete_partial_and_invalid() {
        let complete = parse_roomstate(
            &parse_line(
                "@emote-only=0;followers-only=10;r9k=1;room-id=22484632;slow=30;subs-only=1 :tmi.twitch.tv ROOMSTATE #forsen",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            complete,
            RoomStateUpdate {
                channel: "forsen".to_owned(),
                room_id: Some("22484632".to_owned()),
                modes: ChatModesPatch {
                    emote_only: Some(false),
                    subscribers_only: Some(true),
                    followers_only: Some(true),
                    followers_only_minutes: Some(10),
                    unique_mode: Some(true),
                    slow_mode: Some(true),
                    slow_mode_seconds: Some(30),
                },
                is_complete: true,
            }
        );

        let off = parse_roomstate(
            &parse_line("@followers-only=-1;room-id=1 :tmi.twitch.tv ROOMSTATE #a").unwrap(),
        )
        .unwrap();
        let on = parse_roomstate(
            &parse_line("@followers-only=0;room-id=1 :tmi.twitch.tv ROOMSTATE #a").unwrap(),
        )
        .unwrap();
        assert_eq!(off.modes.followers_only, Some(false));
        assert_eq!(off.modes.followers_only_minutes, Some(0));
        assert_eq!(on.modes.followers_only, Some(true));
        assert_eq!(on.modes.followers_only_minutes, Some(0));

        let partial =
            parse_roomstate(&parse_line("@room-id=1;slow=0 :tmi.twitch.tv ROOMSTATE #a").unwrap())
                .unwrap();
        assert_eq!(partial.modes.slow_mode, Some(false));
        assert_eq!(partial.modes.slow_mode_seconds, Some(0));
        assert!(!partial.is_complete);

        let invalid = parse_roomstate(
            &parse_line("@room-id=1;slow=abc :tmi.twitch.tv ROOMSTATE #a").unwrap(),
        )
        .unwrap();
        assert_eq!(invalid.modes, ChatModesPatch::default());
    }

    #[test]
    fn parses_userstate_and_globaluserstate() {
        let state = parse_userstate(
            &parse_line(
                r"@badge-info=;badges=vip/1,premium/1;color=#00FF7F;display-name=Me\sToo;emote-sets=0;mod=0;subscriber=1 :tmi.twitch.tv USERSTATE #chan",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            state,
            SelfChatState {
                channel: "chan".to_owned(),
                room_id: None,
                display_name: "Me Too".to_owned(),
                color: Some("#00FF7F".to_owned()),
                badges: vec![Badge::new("vip", "1"), Badge::new("premium", "1")],
                is_broadcaster: false,
                is_moderator: false,
                is_subscriber: true,
                is_vip: true,
            }
        );

        let global = parse_userstate(
            &parse_line(
                "@badge-info=;badges=turbo/1;color=#123456;display-name=GlobalMe;emote-sets=0 :tmi.twitch.tv GLOBALUSERSTATE",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(global.channel, "");
        assert_eq!(global.display_name, "GlobalMe");
        assert_eq!(global.badges, vec![Badge::new("turbo", "1")]);
    }

    #[test]
    fn parses_usernotice_variants() {
        let resub_raw = format!(
            r"@badge-info=subscriber/14;badges=subscriber/12,premium/1;color=#8A2BE2;display-name=Foo;emotes=25:11-15;id=sub-1;login=foo;msg-id=resub;msg-param-cumulative-months=14;msg-param-streak-months=3;msg-param-sub-plan=1000;room-id=123;system-msg=Foo\ssubscribed\sat\sTier\s1.\sThey've\ssubscribed\sfor\s14\smonths!;tmi-sent-ts={TMI_TS};user-id=42 :tmi.twitch.tv USERNOTICE #chan :love you 😀 Kappa"
        );
        let resub = parse_usernotice(&parse_line(&resub_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(resub.id, "sub-1");
        assert_eq!(resub.channel.as_deref(), Some("chan"));
        assert_eq!(resub.room_id.as_deref(), Some("123"));
        assert_eq!(
            resub.headline,
            "Foo subscribed at Tier 1. They've subscribed for 14 months!"
        );
        assert_eq!(resub.details.as_deref(), Some("love you 😀 Kappa"));
        assert_eq!(
            resub.text,
            "Foo subscribed at Tier 1. They've subscribed for 14 months! love you 😀 Kappa"
        );
        assert_eq!(resub.event, SystemEventKind::Subscription);
        assert_eq!(resub.level, SystemLevel::Success);
        assert_eq!(resub.cumulative_months, Some(14));
        assert_eq!(resub.streak_months, Some(3));
        assert_eq!(resub.sub_plan.as_deref(), Some("1000"));
        assert_eq!(resub.gift_count, None);
        assert_eq!(resub.details_emotes.len(), 1);
        assert_eq!(resub.details_emotes[0].code, "Kappa");
        assert_eq!(
            &resub.details.as_deref().unwrap()[resub.details_emotes[0].range.clone()],
            "Kappa"
        );

        let backslash_raw = format!(
            r"@display-name=Foo;emotes=25:12-16;id=sub-2;login=foo;msg-id=resub;room-id=123;system-msg=Foo\ssubscribed!;tmi-sent-ts={TMI_TS};user-id=42 :tmi.twitch.tv USERNOTICE #chan :C:\server x Kappa"
        );
        let backslash = parse_usernotice(&parse_line(&backslash_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(backslash.details.as_deref(), Some(r"C:\server x Kappa"));
        assert_eq!(backslash.text, r"Foo subscribed! C:\server x Kappa");
        assert_eq!(backslash.details_emotes[0].range, 12..17);

        let padded_raw = format!(
            r"@display-name=Foo;emotes=25:1-5;id=sub-3;login=foo;msg-id=resub;room-id=123;system-msg=Foo\ssubscribed!;tmi-sent-ts={TMI_TS};user-id=42 :tmi.twitch.tv USERNOTICE #chan : Kappa"
        );
        let padded = parse_usernotice(&parse_line(&padded_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(padded.details.as_deref(), Some("Kappa"));
        assert_eq!(padded.details_emotes.len(), 1);
        assert_eq!(padded.details_emotes[0].code, "Kappa");
        assert_eq!(padded.details_emotes[0].range, 0..5);

        let raid_raw = format!(
            r"@display-name=Raider;id=raid-1;login=raider;msg-id=raid;msg-param-viewerCount=1234;room-id=1;system-msg=1234\sraiders\sfrom\sRaider\shave\sjoined!;tmi-sent-ts={TMI_TS};user-id=5 :tmi.twitch.tv USERNOTICE #chan"
        );
        let raid = parse_usernotice(&parse_line(&raid_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(raid.event, SystemEventKind::Raid);
        assert_eq!(raid.level, SystemLevel::Success);
        assert_eq!(raid.viewer_count, Some(1234));
        assert_eq!(raid.text, "1234 raiders from Raider have joined!");

        let gift_raw = format!(
            r"@display-name=Gifter;id=g-1;login=gifter;msg-id=submysterygift;msg-param-mass-gift-count=5;msg-param-sender-count=50;msg-param-sub-plan=1000;room-id=1;system-msg=Gifter\sis\sgifting\s5\sTier\s1\sSubs!;tmi-sent-ts={TMI_TS};user-id=6 :tmi.twitch.tv USERNOTICE #chan"
        );
        let gift = parse_usernotice(&parse_line(&gift_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(gift.event, SystemEventKind::Subscription);
        assert_eq!(gift.gift_count, Some(5));

        let themes = [
            ("BLUE", "#00d6d6"),
            ("green", "#00db84"),
            ("ORANGE", "#ffb31a"),
            ("purple", "#ff75e6"),
            ("PRIMARY", "#9146ff"),
            ("weird", "#9146ff"),
        ];
        for (theme, expected_color) in themes {
            let ann_raw = format!(
                "@display-name=Mod;id=ann;login=mod;msg-id=announcement;msg-param-color={theme};room-id=1;system-msg=;tmi-sent-ts={TMI_TS};user-id=7 :tmi.twitch.tv USERNOTICE #chan :Important news"
            );
            let ann = parse_usernotice(&parse_line(&ann_raw).unwrap(), ts(TMI_TS)).unwrap();
            assert_eq!(ann.accent_color.as_deref(), Some(expected_color));
            assert_eq!(ann.event, SystemEventKind::Announcement);
            assert_eq!(ann.headline, "Announcement");
            assert_eq!(ann.text, "Announcement Important news");
            assert_eq!(ann.announcement_theme.as_deref(), Some(theme));
        }

        let ritual_raw = format!(
            "@id=r-1;msg-id=ritual;room-id=1;tmi-sent-ts={TMI_TS} :tmi.twitch.tv USERNOTICE #chan"
        );
        let ritual = parse_usernotice(&parse_line(&ritual_raw).unwrap(), ts(TMI_TS)).unwrap();
        assert_eq!(ritual.event, SystemEventKind::Status);
        assert_eq!(ritual.level, SystemLevel::Info);
        assert_eq!(ritual.headline, "Channel event");
        assert_eq!(ritual.text, "Channel event");
        assert_eq!(ritual.actor, None);
    }

    #[test]
    fn parses_clearmsg_clearchat_and_notice() {
        let clearmsg = parse_clearmsg(
            &parse_line(&format!(
                "@login=baduser;room-id=1;target-msg-id=abc-123;tmi-sent-ts={TMI_TS} :tmi.twitch.tv CLEARMSG #chan :some: bad words"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            clearmsg,
            ClearMessageEvent {
                channel: "chan".to_owned(),
                message_id: "abc-123".to_owned(),
                login: Some("baduser".to_owned()),
                text: Some("some: bad words".to_owned()),
            }
        );
        assert_eq!(
            parse_clearmsg(
                &parse_line("@login=baduser :tmi.twitch.tv CLEARMSG #chan :text").unwrap()
            ),
            None
        );

        let timeout = parse_clearchat(
            &parse_line(&format!(
                "@ban-duration=600;room-id=1;target-user-id=99;tmi-sent-ts={TMI_TS} :tmi.twitch.tv CLEARCHAT #chan :baduser"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            timeout,
            ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: Some("baduser".to_owned()),
                target_user_id: Some("99".to_owned()),
                ban_duration_seconds: Some(600),
            }
        );

        let full_clear =
            parse_clearchat(&parse_line("@room-id=1 :tmi.twitch.tv CLEARCHAT #chan").unwrap())
                .unwrap();
        assert_eq!(full_clear.target_user_name, None);
        assert_eq!(full_clear.ban_duration_seconds, None);

        let notice = parse_notice(
            &parse_line(
                r"@msg-id=msg_banned;room-id=1 :tmi.twitch.tv NOTICE #chan :Path C:\server\new has\sa \\ in it",
            )
            .unwrap(),
            ts(TMI_TS),
        )
        .unwrap();
        assert_eq!(notice.text, r"Path C:\server\new has\sa \\ in it");
        assert_eq!(notice.level, SystemLevel::Warning);
        assert_eq!(notice.msg_id.as_deref(), Some("msg_banned"));
    }

    #[test]
    fn events_from_line_handles_auth_failure_and_privmsg_with_001() {
        let auth = events_from_line(
            &parse_line(":tmi.twitch.tv NOTICE * :Login authentication failed").unwrap(),
            ts(TMI_TS),
        );
        assert_eq!(auth, vec![ChatEvent::AuthFailure]);

        let privmsg_events = events_from_line(
            &parse_line(
                "@id=1;room-id=1001;user-id=100135110 :a!a@a.tmi.twitch.tv PRIVMSG #chan :001 hi",
            )
            .unwrap(),
            ts(TMI_TS),
        );
        assert_eq!(privmsg_events.len(), 1);
        match &privmsg_events[0] {
            ChatEvent::Message(msg) => assert_eq!(msg.text, "001 hi"),
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn system_message_builders_match_exact_strings() {
        let modes_msg = create_chat_modes_system_message(
            " #Chan ",
            Some("1".to_owned()),
            "Slow mode enabled (30s).",
            ts(TMI_TS),
        );
        assert_eq!(modes_msg.channel.as_deref(), Some("chan"));
        assert_eq!(modes_msg.text, "Slow mode enabled (30s).");
        assert_eq!(modes_msg.event, SystemEventKind::Notice);
        assert_eq!(modes_msg.level, SystemLevel::Warning);

        let fail_msg = create_channel_connect_failure_system_message("#Forsen", ts(TMI_TS));
        assert_eq!(
            fail_msg.text,
            "Couldn't connect to #forsen. The channel may have been removed or renamed on Twitch."
        );

        let timeout_mod = create_clear_chat_mod_action_message(
            &ClearChatEvent {
                channel: "#Forsen".to_owned(),
                target_user_name: Some("BadUser".to_owned()),
                target_user_id: Some(" 99 ".to_owned()),
                ban_duration_seconds: Some(600),
            },
            ts(TMI_TS),
        )
        .unwrap();
        assert_eq!(timeout_mod.text, "BadUser was timed out for 600s.");
        assert_eq!(
            timeout_mod.mod_action_kind,
            Some(ModActionKind::AnonymousTimeout)
        );
        assert_eq!(
            timeout_mod.target,
            Some(NoticeActor {
                user_id: Some("99".to_owned()),
                user_name: "baduser".to_owned(),
                display_name: "BadUser".to_owned(),
                color: None,
            })
        );
        assert!(is_anonymous_ban_timeout_system_message(
            &timeout_mod,
            " baduser "
        ));

        let ban_mod = create_clear_chat_mod_action_message(
            &ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: Some("user".to_owned()),
                target_user_id: None,
                ban_duration_seconds: Some(0),
            },
            ts(TMI_TS),
        )
        .unwrap();
        assert_eq!(ban_mod.text, "user was banned.");
        assert_eq!(ban_mod.mod_action_kind, Some(ModActionKind::AnonymousBan));
        assert_eq!(ban_mod.ban_duration_seconds, None);
        assert!(is_anonymous_ban_timeout_system_message(&ban_mod, "USER"));
        assert!(!is_anonymous_ban_timeout_system_message(&ban_mod, "user2"));
        assert!(!is_anonymous_ban_timeout_system_message(&ban_mod, ""));

        assert_eq!(
            create_clear_chat_mod_action_message(
                &ClearChatEvent {
                    channel: "chan".to_owned(),
                    target_user_name: Some("  ".to_owned()),
                    target_user_id: None,
                    ban_duration_seconds: None,
                },
                ts(TMI_TS),
            ),
            None
        );

        let base = ModerateActionMessageInput {
            channel_login: "#Chan".to_owned(),
            room_id: None,
            action: ModerateAction::Timeout,
            moderator_user_id: Some(" 1 ".to_owned()),
            moderator_user_name: "ModLogin".to_owned(),
            moderator_display_name: "ModName".to_owned(),
            target_user_id: Some("2".to_owned()),
            target_user_name: "TargetLogin".to_owned(),
            target_display_name: "TargetName".to_owned(),
            ban_duration_seconds: Some(599),
            message_id: Some(" evt-1 ".to_owned()),
            received_at: ts(TMI_TS),
        };
        let mod_timeout = create_moderate_action_message(base.clone()).unwrap();
        assert_eq!(mod_timeout.id, "chan:eventsub:mod_action:evt-1");
        assert_eq!(mod_timeout.text, "ModName timed out TargetName for 599s.");
        assert!(!is_anonymous_ban_timeout_system_message(
            &mod_timeout,
            "targetlogin"
        ));

        let mut no_dur = base.clone();
        no_dur.ban_duration_seconds = None;
        assert_eq!(
            create_moderate_action_message(no_dur).unwrap().text,
            "ModName timed out TargetName."
        );

        let mut ban = base.clone();
        ban.action = ModerateAction::Ban;
        assert_eq!(
            create_moderate_action_message(ban).unwrap().text,
            "ModName banned TargetName."
        );

        let mut untimeout = base.clone();
        untimeout.action = ModerateAction::Untimeout;
        assert_eq!(
            create_moderate_action_message(untimeout).unwrap().text,
            "ModName removed TargetName's timeout."
        );

        let mut unban = base;
        unban.action = ModerateAction::Unban;
        assert_eq!(
            create_moderate_action_message(unban).unwrap().text,
            "ModName unbanned TargetName."
        );
    }
}
