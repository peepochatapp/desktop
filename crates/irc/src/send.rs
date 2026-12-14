use std::collections::{HashMap, VecDeque};

use chrono::Duration;
use peepochat_model::{SelfChatState, SystemEventKind, SystemMessage, Timestamp, normalize_login};

const GLOBAL_WINDOW_MS: i64 = 30_000;
const GLOBAL_LIMIT: usize = 20;
const PRIVILEGED_CHANNEL_LIMIT: usize = 100;
const PER_CHANNEL_MIN_INTERVAL_MS: i64 = 1_000;

pub const COMPOSER_NOTICE_AUTO_DISMISS_MS: u64 = 5_000;

pub const CHAT_RATE_LIMIT_TOO_FAST_MESSAGE: &str = "You're sending messages too fast.";
pub const CHAT_RATE_LIMIT_TOO_MANY_MESSAGE: &str =
    "You're sending too many messages, wait for a while and try again.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRateLimitResult {
    Ok,
    TooFast,
    TooMany,
}

#[derive(Debug, Default)]
pub struct ChatRateLimiter {
    global_sends: VecDeque<i64>,
    channel_sends: HashMap<String, VecDeque<i64>>,
    last_channel_send: HashMap<String, i64>,
}

impl ChatRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check(
        &mut self,
        channel: &str,
        is_privileged: bool,
        now: Timestamp,
    ) -> ChatRateLimitResult {
        let now_ms = now.timestamp_millis();
        Self::prune_window(&mut self.global_sends, now_ms);

        let channel_len = if let Some(channel_times) = self.channel_sends.get_mut(channel) {
            Self::prune_window(channel_times, now_ms);
            let len = channel_times.len();
            if len == 0 {
                self.channel_sends.remove(channel);
            }
            len
        } else {
            0
        };

        if !is_privileged {
            if let Some(&last_send) = self.last_channel_send.get(channel)
                && now_ms.saturating_sub(last_send) < PER_CHANNEL_MIN_INTERVAL_MS
            {
                return ChatRateLimitResult::TooFast;
            }

            if self.global_sends.len() >= GLOBAL_LIMIT {
                return ChatRateLimitResult::TooMany;
            }

            return ChatRateLimitResult::Ok;
        }

        if channel_len >= PRIVILEGED_CHANNEL_LIMIT {
            return ChatRateLimitResult::TooMany;
        }

        if channel_len < GLOBAL_LIMIT && self.global_sends.len() >= GLOBAL_LIMIT {
            return ChatRateLimitResult::TooMany;
        }

        ChatRateLimitResult::Ok
    }

    pub fn record(&mut self, channel: &str, now: Timestamp) {
        let now_ms = now.timestamp_millis();
        Self::prune_window(&mut self.global_sends, now_ms);
        self.global_sends.push_back(now_ms);

        if let Some(channel_times) = self.channel_sends.get_mut(channel) {
            Self::prune_window(channel_times, now_ms);
            channel_times.push_back(now_ms);
        } else {
            let mut channel_times = VecDeque::with_capacity(4);
            channel_times.push_back(now_ms);
            self.channel_sends.insert(channel.to_owned(), channel_times);
        }
        if let Some(last) = self.last_channel_send.get_mut(channel) {
            *last = now_ms;
        } else {
            self.last_channel_send.insert(channel.to_owned(), now_ms);
        }
    }

    pub fn unrecord_last(&mut self, channel: &str, now: Timestamp) {
        let now_ms = now.timestamp_millis();
        Self::pop_last(&mut self.global_sends, now_ms);

        if let Some(channel_times) = self.channel_sends.get_mut(channel) {
            Self::pop_last(channel_times, now_ms);
            if channel_times.is_empty() {
                self.channel_sends.remove(channel);
            }
        }

        if self.last_channel_send.contains_key(channel) {
            let last_recorded = self
                .channel_sends
                .get(channel)
                .and_then(|times| times.back().copied());
            match last_recorded {
                Some(ts) => {
                    if let Some(last) = self.last_channel_send.get_mut(channel) {
                        *last = ts;
                    }
                }
                None => {
                    self.last_channel_send.remove(channel);
                }
            }
        }
    }

    pub fn reset(&mut self) {
        self.global_sends.clear();
        self.channel_sends.clear();
        self.last_channel_send.clear();
    }

    fn pop_last(timestamps: &mut VecDeque<i64>, now_ms: i64) {
        Self::prune_window(timestamps, now_ms);
        timestamps.pop_back();
    }

    fn prune_window(timestamps: &mut VecDeque<i64>, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(GLOBAL_WINDOW_MS);
        while let Some(&oldest) = timestamps.front() {
            if oldest < cutoff {
                timestamps.pop_front();
            } else {
                break;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatSenderPrivileges {
    pub is_broadcaster: bool,
    pub is_moderator: bool,
    pub is_vip: bool,
}

impl From<&SelfChatState> for ChatSenderPrivileges {
    fn from(state: &SelfChatState) -> Self {
        Self {
            is_broadcaster: state.is_broadcaster,
            is_moderator: state.is_moderator,
            is_vip: state.is_vip,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSendFailureReason {
    Empty,
    NotConnected,
    TooFast,
    TooMany,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatSendResult {
    Ok,
    Err {
        reason: ChatSendFailureReason,
        message: Option<String>,
    },
}

pub fn is_privileged_channel_sender(
    channel_login: &str,
    account_login: Option<&str>,
    self_state: Option<ChatSenderPrivileges>,
) -> bool {
    let normalized_channel = normalize_login(channel_login);
    if !normalized_channel.is_empty()
        && let Some(account) = account_login
    {
        let normalized_account = normalize_login(account);
        if !normalized_account.is_empty() && normalized_channel == normalized_account {
            return true;
        }
    }

    self_state.is_some_and(|state| state.is_broadcaster || state.is_moderator || state.is_vip)
}

pub fn map_rate_limit_result(result: ChatRateLimitResult) -> Option<ChatSendFailureReason> {
    match result {
        ChatRateLimitResult::Ok => None,
        ChatRateLimitResult::TooFast => Some(ChatSendFailureReason::TooFast),
        ChatRateLimitResult::TooMany => Some(ChatSendFailureReason::TooMany),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendBlockKind {
    Ban,
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSendBlock {
    pub kind: SendBlockKind,
    pub message: String,
    pub expires_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfModerationRestriction {
    Timeout { duration_seconds: u64 },
    Ban,
    Clear,
}

pub fn is_automod_hold_notice_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("automod") || lower.contains("auto mod")
}

pub fn slow_mode_remaining_seconds(
    last_sent_at: Timestamp,
    slow_mode_seconds: u64,
    now: Timestamp,
) -> Option<u64> {
    let window_ms = i64::try_from(slow_mode_seconds).ok()?.checked_mul(1_000)?;
    let elapsed_ms = now
        .timestamp_millis()
        .saturating_sub(last_sent_at.timestamp_millis())
        .max(0);
    let remaining_ms = window_ms.saturating_sub(elapsed_ms);
    if remaining_ms <= 0 {
        return None;
    }
    u64::try_from((remaining_ms + 999) / 1_000).ok()
}

pub fn format_slow_mode_hint(remaining_seconds: u64) -> String {
    let unit = if remaining_seconds == 1 {
        "second"
    } else {
        "seconds"
    };
    format!(
        "This room is in slow mode. You can send another message in {remaining_seconds} {unit}."
    )
}

pub fn is_timeout_composer_notice_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout")
}

pub fn timeout_composer_notice_id(channel_login: &str) -> Option<String> {
    let channel = normalize_login(channel_login);
    if channel.is_empty() {
        return None;
    }
    Some(format!("{channel}:timeout"))
}

pub fn format_self_timeout_notice_message(duration_seconds: u64) -> String {
    format!("You are timed out for {duration_seconds} seconds.")
}

pub fn format_self_ban_notice_message() -> &'static str {
    "You are permanently banned from talking in this channel."
}

pub fn parse_timeout_remaining_seconds(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let needle = "timed out for ";
    let mut search_start = 0;

    while let Some(offset) = lower[search_start..].find(needle) {
        let after = &lower[search_start + offset + needle.len()..];
        let digit_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_len > 0 {
            let suffix = &after[digit_len..];
            if (suffix.starts_with(" more seconds") || suffix.starts_with(" seconds"))
                && let Ok(seconds) = after[..digit_len].parse::<u64>()
                && seconds > 0
            {
                return Some(seconds);
            }
        }
        search_start += offset + needle.len();
    }

    None
}

fn resolve_timeout_expires_at(message: &SystemMessage, now: Timestamp) -> Option<Timestamp> {
    let duration_sec = message
        .ban_duration_seconds
        .filter(|&seconds| seconds > 0)
        .or_else(|| parse_timeout_remaining_seconds(&message.text))?;
    let duration = Duration::try_seconds(i64::try_from(duration_sec).ok()?)?;
    now.checked_add_signed(duration)
}

pub fn classify_send_notice(message: &SystemMessage, now: Timestamp) -> Option<ChannelSendBlock> {
    if message.event != SystemEventKind::Notice || message.channel.is_none() {
        return None;
    }

    let msg_id = message.msg_id.as_deref().unwrap_or("");

    if msg_id == "msg_banned" {
        return Some(ChannelSendBlock {
            kind: SendBlockKind::Ban,
            message: message.text.clone(),
            expires_at: None,
        });
    }

    if msg_id == "msg_timedout" {
        return Some(ChannelSendBlock {
            kind: SendBlockKind::Timeout,
            message: message.text.clone(),
            expires_at: resolve_timeout_expires_at(message, now),
        });
    }

    let lower = message.text.to_ascii_lowercase();
    if lower.contains("permanently banned") {
        return Some(ChannelSendBlock {
            kind: SendBlockKind::Ban,
            message: message.text.clone(),
            expires_at: None,
        });
    }

    if lower.contains("timed out") || lower.contains("timeout") {
        return Some(ChannelSendBlock {
            kind: SendBlockKind::Timeout,
            message: message.text.clone(),
            expires_at: resolve_timeout_expires_at(message, now),
        });
    }

    None
}

pub fn is_persistent_send_block_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("permanently banned")
        || lower.contains("banned from talking")
        || lower.contains("timed out")
        || lower.contains("timeout")
}

pub fn is_send_rejection_notice(message: &SystemMessage) -> bool {
    if message.event != SystemEventKind::Notice || message.channel.is_none() {
        return false;
    }

    if classify_send_notice(message, message.received_at).is_some() {
        return true;
    }

    message
        .msg_id
        .as_deref()
        .is_some_and(|id| id.starts_with("msg_"))
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use peepochat_model::{SystemEventKind, SystemLevel, SystemMessage, Timestamp};
    use pretty_assertions::assert_eq;

    use super::{
        ChannelSendBlock, ChatRateLimitResult, ChatRateLimiter, ChatSendFailureReason,
        ChatSenderPrivileges, SendBlockKind, classify_send_notice, format_self_ban_notice_message,
        format_self_timeout_notice_message, format_slow_mode_hint, is_automod_hold_notice_text,
        is_persistent_send_block_text, is_privileged_channel_sender, is_send_rejection_notice,
        is_timeout_composer_notice_text, map_rate_limit_result, parse_timeout_remaining_seconds,
        slow_mode_remaining_seconds, timeout_composer_notice_id,
    };
    use crate::parse::empty_system_message;

    const T0: i64 = 1_700_000_000_000;

    fn ts(millis: i64) -> Timestamp {
        DateTime::from_timestamp_millis(millis).unwrap()
    }

    fn record_many(
        limiter: &mut ChatRateLimiter,
        channels: &[&str],
        count: usize,
        start: i64,
        step: i64,
    ) -> i64 {
        for index in 0..count {
            limiter.record(
                channels[index % channels.len()],
                ts(start + (index as i64) * step),
            );
        }
        start + ((count - 1) as i64) * step
    }

    fn notice(text: &str) -> SystemMessage {
        empty_system_message(
            "n".to_owned(),
            Some("room".to_owned()),
            None,
            text.to_owned(),
            ts(T0),
            SystemEventKind::Notice,
            SystemLevel::Info,
        )
    }

    #[test]
    fn rate_limiter_regular_users() {
        let mut limiter = ChatRateLimiter::new();
        assert_eq!(limiter.check("a", false, ts(T0)), ChatRateLimitResult::Ok);
        limiter.record("a", ts(T0));

        assert_eq!(
            limiter.check("a", false, ts(T0 + 999)),
            ChatRateLimitResult::TooFast
        );
        assert_eq!(
            limiter.check("b", false, ts(T0 + 1)),
            ChatRateLimitResult::Ok
        );
        assert_eq!(
            limiter.check("a", false, ts(T0 + 1_000)),
            ChatRateLimitResult::Ok
        );

        let mut capped = ChatRateLimiter::new();
        let last = record_many(&mut capped, &["a", "b", "c"], 20, T0, 100);
        assert_eq!(
            capped.check("d", false, ts(last + 1)),
            ChatRateLimitResult::TooMany
        );
        assert_eq!(
            capped.check("d", false, ts(T0 + 30_000)),
            ChatRateLimitResult::TooMany
        );
        assert_eq!(
            capped.check("d", false, ts(T0 + 30_001)),
            ChatRateLimitResult::Ok
        );
    }

    #[test]
    fn rate_limiter_privileged_users() {
        let mut limiter = ChatRateLimiter::new();
        limiter.record("a", ts(T0));
        assert_eq!(limiter.check("a", true, ts(T0)), ChatRateLimitResult::Ok);

        let mut global_cap = ChatRateLimiter::new();
        record_many(&mut global_cap, &["other"], 20, T0, 10);
        assert_eq!(
            global_cap.check("mine", true, ts(T0 + 500)),
            ChatRateLimitResult::TooMany
        );

        let mut priv_cap = ChatRateLimiter::new();
        let last = record_many(&mut priv_cap, &["mine"], 99, T0, 10);
        assert_eq!(
            priv_cap.check("mine", true, ts(last + 10)),
            ChatRateLimitResult::Ok
        );
        priv_cap.record("mine", ts(last + 10));
        assert_eq!(
            priv_cap.check("mine", true, ts(last + 20)),
            ChatRateLimitResult::TooMany
        );
        assert_eq!(
            priv_cap.check("mine", true, ts(T0 + 30_001)),
            ChatRateLimitResult::Ok
        );
    }

    #[test]
    fn rate_limiter_unrecord_and_reset() {
        let mut limiter = ChatRateLimiter::new();
        limiter.record("a", ts(T0));
        limiter.unrecord_last("a", ts(T0));
        assert_eq!(
            limiter.check("a", false, ts(T0 + 1)),
            ChatRateLimitResult::Ok
        );

        let mut restore = ChatRateLimiter::new();
        restore.record("a", ts(T0));
        restore.record("a", ts(T0 + 1_500));
        restore.unrecord_last("a", ts(T0 + 1_500));
        assert_eq!(
            restore.check("a", false, ts(T0 + 999)),
            ChatRateLimitResult::TooFast
        );
        assert_eq!(
            restore.check("a", false, ts(T0 + 1_600)),
            ChatRateLimitResult::Ok
        );

        let mut release = ChatRateLimiter::new();
        let last = record_many(&mut release, &["a", "b"], 20, T0, 10);
        assert_eq!(
            release.check("c", false, ts(last + 1)),
            ChatRateLimitResult::TooMany
        );
        release.unrecord_last("b", ts(last));
        assert_eq!(
            release.check("c", false, ts(last + 1)),
            ChatRateLimitResult::Ok
        );

        let mut empty = ChatRateLimiter::new();
        empty.unrecord_last("nobody", ts(T0));
        assert_eq!(
            empty.check("nobody", false, ts(T0)),
            ChatRateLimitResult::Ok
        );

        release.reset();
        assert_eq!(release.check("a", false, ts(last)), ChatRateLimitResult::Ok);
        assert_eq!(release.check("a", true, ts(last)), ChatRateLimitResult::Ok);
    }

    #[test]
    fn privileged_channel_sender_and_rate_limit_mapping() {
        let no_roles = ChatSenderPrivileges::default();
        assert!(is_privileged_channel_sender(
            "#SomeRoom",
            Some("someroom"),
            None
        ));
        assert!(is_privileged_channel_sender(
            "someroom",
            Some(" SomeRoom "),
            Some(no_roles)
        ));
        assert!(is_privileged_channel_sender(
            "room",
            Some("viewer"),
            Some(ChatSenderPrivileges {
                is_broadcaster: true,
                ..no_roles
            })
        ));
        assert!(is_privileged_channel_sender(
            "room",
            Some("viewer"),
            Some(ChatSenderPrivileges {
                is_moderator: true,
                ..no_roles
            })
        ));
        assert!(is_privileged_channel_sender(
            "room",
            Some("viewer"),
            Some(ChatSenderPrivileges {
                is_vip: true,
                ..no_roles
            })
        ));
        assert!(!is_privileged_channel_sender(
            "room",
            Some("viewer"),
            Some(no_roles)
        ));
        assert!(!is_privileged_channel_sender("room", None, None));
        assert!(!is_privileged_channel_sender("", Some(""), None));

        assert_eq!(map_rate_limit_result(ChatRateLimitResult::Ok), None);
        assert_eq!(
            map_rate_limit_result(ChatRateLimitResult::TooFast),
            Some(ChatSendFailureReason::TooFast)
        );
        assert_eq!(
            map_rate_limit_result(ChatRateLimitResult::TooMany),
            Some(ChatSendFailureReason::TooMany)
        );
    }

    #[test]
    fn send_notice_classification_and_helpers() {
        assert_eq!(
            parse_timeout_remaining_seconds("You are timed out for 42 more seconds."),
            Some(42)
        );
        assert_eq!(
            parse_timeout_remaining_seconds("Timed out for 600 seconds"),
            Some(600)
        );
        assert_eq!(
            parse_timeout_remaining_seconds("timed out for 0 seconds"),
            None
        );
        assert_eq!(parse_timeout_remaining_seconds("You are banned."), None);
        assert_eq!(
            parse_timeout_remaining_seconds("timed out for a while"),
            None
        );

        let mut status_msg = notice("You are banned");
        status_msg.msg_id = Some("msg_banned".to_owned());
        status_msg.event = SystemEventKind::Status;
        assert_eq!(classify_send_notice(&status_msg, ts(T0)), None);

        let mut no_chan = notice("You are banned");
        no_chan.msg_id = Some("msg_banned".to_owned());
        no_chan.channel = None;
        assert_eq!(classify_send_notice(&no_chan, ts(T0)), None);

        let mut banned = notice("Nope");
        banned.msg_id = Some("msg_banned".to_owned());
        assert_eq!(
            classify_send_notice(&banned, ts(T0)),
            Some(ChannelSendBlock {
                kind: SendBlockKind::Ban,
                message: "Nope".to_owned(),
                expires_at: None,
            })
        );
        assert_eq!(
            classify_send_notice(
                &notice("You are permanently banned from talking in room."),
                ts(T0)
            )
            .unwrap()
            .kind,
            SendBlockKind::Ban
        );

        let mut timed_out = notice("You are timed out for 5 more seconds.");
        timed_out.msg_id = Some("msg_timedout".to_owned());
        timed_out.ban_duration_seconds = Some(600);
        assert_eq!(
            classify_send_notice(&timed_out, ts(T0)),
            Some(ChannelSendBlock {
                kind: SendBlockKind::Timeout,
                message: "You are timed out for 5 more seconds.".to_owned(),
                expires_at: Some(ts(T0 + 600_000)),
            })
        );

        let mut text_timeout = notice("You are timed out for 42 more seconds.");
        text_timeout.msg_id = Some("msg_timedout".to_owned());
        text_timeout.ban_duration_seconds = Some(0);
        assert_eq!(
            classify_send_notice(&text_timeout, ts(T0))
                .unwrap()
                .expires_at,
            Some(ts(T0 + 42_000))
        );

        assert_eq!(
            classify_send_notice(&notice("Your timeout has not expired yet."), ts(T0)),
            Some(ChannelSendBlock {
                kind: SendBlockKind::Timeout,
                message: "Your timeout has not expired yet.".to_owned(),
                expires_at: None,
            })
        );

        let mut slow = notice("This room is in slow mode.");
        slow.msg_id = Some("msg_slowmode".to_owned());
        assert_eq!(classify_send_notice(&slow, ts(T0)), None);

        assert!(is_send_rejection_notice(&notice("timed out")));
        assert!(is_send_rejection_notice(&slow));

        let mut slow_on = notice("Slow mode on");
        slow_on.msg_id = Some("slow_on".to_owned());
        assert!(!is_send_rejection_notice(&slow_on));
        assert!(!is_send_rejection_notice(&notice("hello")));
        slow.channel = None;
        assert!(!is_send_rejection_notice(&slow));

        assert!(is_timeout_composer_notice_text("You are TIMED OUT"));
        assert!(is_timeout_composer_notice_text("Your timeout ends soon"));
        assert!(!is_timeout_composer_notice_text("You are banned"));
        assert!(is_persistent_send_block_text(
            "You are banned from talking in x"
        ));
        assert!(is_persistent_send_block_text("You are permanently banned"));
        assert!(!is_persistent_send_block_text("This room is in slow mode"));
        assert_eq!(
            timeout_composer_notice_id(" #SomeRoom "),
            Some("someroom:timeout".to_owned())
        );
        assert_eq!(timeout_composer_notice_id("#"), None);
        assert_eq!(
            format_self_timeout_notice_message(59),
            "You are timed out for 59 seconds."
        );
        assert_eq!(
            format_self_ban_notice_message(),
            "You are permanently banned from talking in this channel."
        );
    }

    #[test]
    fn slow_mode_remaining_rounds_up_and_expires() {
        assert_eq!(slow_mode_remaining_seconds(ts(T0), 30, ts(T0)), Some(30));
        assert_eq!(
            slow_mode_remaining_seconds(ts(T0), 30, ts(T0 + 1)),
            Some(30)
        );
        assert_eq!(
            slow_mode_remaining_seconds(ts(T0), 30, ts(T0 + 29_001)),
            Some(1)
        );
        assert_eq!(
            slow_mode_remaining_seconds(ts(T0), 30, ts(T0 + 30_000)),
            None
        );
        assert_eq!(slow_mode_remaining_seconds(ts(T0), 0, ts(T0)), None);
        assert_eq!(
            slow_mode_remaining_seconds(ts(T0 + 5_000), 3, ts(T0)),
            Some(3)
        );
        assert_eq!(
            format_slow_mode_hint(1),
            "This room is in slow mode. You can send another message in 1 second."
        );
        assert_eq!(
            format_slow_mode_hint(12),
            "This room is in slow mode. You can send another message in 12 seconds."
        );
    }

    #[test]
    fn detects_automod_hold_notices() {
        assert!(!is_automod_hold_notice_text(
            "Your message is being checked by mods and has not been sent."
        ));
        assert!(is_automod_hold_notice_text(
            "Your message was held for review by AutoMod."
        ));
        assert!(is_automod_hold_notice_text("Held by Auto Mod"));
    }
}
