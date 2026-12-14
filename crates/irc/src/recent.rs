use chrono::Utc;
use peepochat_model::{
    ChatMessage, SystemEventKind, SystemLevel, SystemMessage, TimelineItem, Timestamp,
    normalize_login,
};
use serde::Deserialize;
use thiserror::Error;
use url::Url;

use crate::line::parse_line_borrowed;
use crate::parse::{empty_system_message, parse_privmsg_borrowed};

pub const RECENT_MESSAGES_BASE_URL: &str =
    "https://recent-messages.robotty.de/api/v2/recent-messages";
pub const RECENT_MESSAGES_DEFAULT_LIMIT: usize = 60;
pub const RECENT_MESSAGES_CONCURRENCY: usize = 3;

pub const RECENT_MESSAGES_UNAVAILABLE_TEXT: &str =
    "Recent chat history isn't available for this channel.";
pub const RECENT_MESSAGES_ERROR_TEXT: &str = "Couldn't load recent messages right now.";
pub const RECENT_MESSAGES_GAP_DIVIDER_TEXT: &str =
    "Some messages may be missing from while you were disconnected.";

#[derive(Debug, Error)]
pub enum RecentMessagesError {
    #[error("recent messages unavailable for this channel")]
    Unavailable,
    #[error("Recent messages request failed ({0})")]
    HttpStatus(u16),
    #[error(transparent)]
    Request(#[from] reqwest::Error),
    #[error(transparent)]
    InvalidJson(#[from] serde_json::Error),
}

#[derive(Debug, Deserialize)]
struct RecentMessagesPayload {
    #[serde(default)]
    messages: Option<Vec<String>>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    _error_code: Option<String>,
}

pub fn build_recent_messages_url(login: &str, limit: usize) -> Option<Url> {
    let normalized = normalize_login(login);
    if normalized.is_empty() {
        return None;
    }

    let mut url = Url::parse(RECENT_MESSAGES_BASE_URL).ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.push(&normalized);
    }
    url.query_pairs_mut()
        .append_pair("limit", &limit.to_string())
        .append_pair("hide_moderated_messages", "false");
    Some(url)
}

pub fn create_recent_messages_status_message(
    channel_login: &str,
    text: impl Into<String>,
    now: Timestamp,
) -> SystemMessage {
    let channel = normalize_login(channel_login);
    let text = text.into();
    let id = format!("{channel}:recent-messages:{}", now.timestamp_millis());
    empty_system_message(
        id,
        Some(channel),
        None,
        text,
        now,
        SystemEventKind::Status,
        SystemLevel::Info,
    )
}

pub fn parse_recent_chat_messages(lines: &[String], now: Timestamp) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(lines.len());

    for raw in lines {
        let Some(irc_message) = parse_line_borrowed(raw) else {
            continue;
        };
        let Some(mut chat_message) = parse_privmsg_borrowed(&irc_message, now) else {
            continue;
        };
        if irc_message.tag("rm-deleted").as_deref() == Some("1") {
            chat_message.deleted_at = Some(chat_message.received_at);
        }
        messages.push(chat_message);
    }

    messages
}

pub fn parse_recent_messages(
    json: &str,
    now: Timestamp,
) -> Result<Vec<TimelineItem>, RecentMessagesError> {
    let payload: RecentMessagesPayload = serde_json::from_str(json)?;
    if payload.error.as_deref().is_some_and(|e| !e.is_empty()) {
        return Err(RecentMessagesError::Unavailable);
    }

    let lines = payload.messages.unwrap_or_default();
    let items = parse_recent_chat_messages(&lines, now)
        .into_iter()
        .map(|message| TimelineItem::chat(message, true))
        .collect();
    Ok(items)
}

pub async fn fetch_recent_messages(
    http: &reqwest::Client,
    login: &str,
    limit: usize,
) -> Result<Vec<TimelineItem>, RecentMessagesError> {
    let Some(url) = build_recent_messages_url(login, limit) else {
        return Ok(Vec::new());
    };

    let response = http.get(url).send().await?;
    let status = response.status().as_u16();
    if status == 400 || status == 403 {
        return Err(RecentMessagesError::Unavailable);
    }
    if !(200..300).contains(&status) {
        return Err(RecentMessagesError::HttpStatus(status));
    }

    let body = response.text().await?;
    parse_recent_messages(&body, Utc::now())
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use peepochat_model::{SystemEventKind, SystemLevel, Timestamp};
    use pretty_assertions::assert_eq;

    use super::{
        RecentMessagesError, build_recent_messages_url, create_recent_messages_status_message,
        parse_recent_chat_messages, parse_recent_messages,
    };

    const TMI_TS: i64 = 1_700_000_000_000;

    fn ts(millis: i64) -> Timestamp {
        DateTime::from_timestamp_millis(millis).unwrap()
    }

    fn privmsg(id: &str, text: &str, extra_tags: &[&str]) -> String {
        let mut tags = vec![
            "badge-info=".to_owned(),
            "badges=moderator/1".to_owned(),
            "color=#FF0000".to_owned(),
            "display-name=Alice".to_owned(),
            "emotes=".to_owned(),
            format!("id={id}"),
            "mod=1".to_owned(),
            "room-id=1".to_owned(),
            format!("tmi-sent-ts={TMI_TS}"),
            "user-id=42".to_owned(),
        ];
        tags.extend(extra_tags.iter().map(|t| (*t).to_owned()));
        format!(
            "@{} :alice!alice@alice.tmi.twitch.tv PRIVMSG #room :{text}",
            tags.join(";")
        )
    }

    #[test]
    fn builds_normalized_url_and_skips_empty_channel() {
        assert_eq!(build_recent_messages_url("  #  ", 50), None);
        let url = build_recent_messages_url("#Forsen", 50).unwrap();
        assert_eq!(
            url.as_str(),
            "https://recent-messages.robotty.de/api/v2/recent-messages/forsen?limit=50&hide_moderated_messages=false"
        );
    }

    #[test]
    fn parses_privmsg_lines_skips_others_and_handles_rm_tags() {
        let lines = vec![
            "@room-id=1;slow=0 :tmi.twitch.tv ROOMSTATE #room".to_owned(),
            privmsg("a", "hello", &[]),
            "@ban-duration=10;room-id=1;target-user-id=7 :tmi.twitch.tv CLEARCHAT #room :spammer"
                .to_owned(),
            privmsg("b", "world", &[]),
            ":tmi.twitch.tv PRIVMSG #room :untagged".to_owned(),
        ];
        let messages = parse_recent_chat_messages(&lines, ts(TMI_TS));
        let pairs: Vec<(&str, &str)> = messages
            .iter()
            .map(|m| (m.id.as_str(), m.text.as_str()))
            .collect();
        assert_eq!(pairs, vec![("a", "hello"), ("b", "world")]);
        assert_eq!(&*messages[0].channel, "room");
        assert_eq!(messages[0].user_name, "alice");
        assert_eq!(messages[0].display_name, "Alice");
        assert_eq!(messages[0].user_id.as_deref(), Some("42"));
        assert_eq!(messages[0].deleted_at, None);

        let received = parse_recent_chat_messages(
            &[privmsg("a", "hi", &["rm-received-ts=1700000005000"])],
            ts(TMI_TS),
        );
        assert_eq!(received[0].received_at, ts(1_700_000_005_000));

        let deleted_and_kept = parse_recent_chat_messages(
            &[
                privmsg("a", "bad", &["rm-deleted=1"]),
                privmsg("b", "rm-deleted=1 is just text", &[]),
            ],
            ts(TMI_TS),
        );
        assert_eq!(
            deleted_and_kept[0].deleted_at,
            Some(deleted_and_kept[0].received_at)
        );
        assert_eq!(deleted_and_kept[1].deleted_at, None);

        let similar_tags = parse_recent_chat_messages(
            &[privmsg("a", "hi", &["rm-deleted=10", "xrm-deleted=1"])],
            ts(TMI_TS),
        );
        assert_eq!(similar_tags[0].deleted_at, None);
    }

    #[test]
    fn parses_recent_messages_json_payloads() {
        let json = serde_json::json!({
            "messages": [privmsg("a", "hi", &[])],
            "error": null
        })
        .to_string();
        let items = parse_recent_messages(&json, ts(TMI_TS)).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].is_historical);
        assert_eq!(items[0].id(), "a");

        let empty = parse_recent_messages("{}", ts(TMI_TS)).unwrap();
        assert!(empty.is_empty());

        let api_err = serde_json::json!({
            "messages": [],
            "error": "channel ignored",
            "error_code": "x"
        })
        .to_string();
        assert!(matches!(
            parse_recent_messages(&api_err, ts(TMI_TS)),
            Err(RecentMessagesError::Unavailable)
        ));

        assert!(matches!(
            parse_recent_messages("not json", ts(TMI_TS)),
            Err(RecentMessagesError::InvalidJson(_))
        ));
    }

    #[test]
    fn creates_recent_messages_status_message() {
        let now = DateTime::parse_from_rfc3339("2024-05-01T12:00:00.000Z")
            .unwrap()
            .to_utc();
        let msg = create_recent_messages_status_message("#SomeRoom ", "Nope", now);
        assert_eq!(
            msg.id,
            format!("someroom:recent-messages:{}", now.timestamp_millis())
        );
        assert_eq!(msg.channel.as_deref(), Some("someroom"));
        assert_eq!(msg.text, "Nope");
        assert_eq!(msg.headline, "Nope");
        assert_eq!(msg.event, SystemEventKind::Status);
        assert_eq!(msg.level, SystemLevel::Info);
        assert_eq!(msg.received_at, now);
        assert_eq!(msg.msg_id, None);
    }
}
