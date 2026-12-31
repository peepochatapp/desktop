use std::collections::{BTreeMap, HashSet};

use futures::future::try_join_all;
use peepochat_model::{CatalogEmote, LiveStream, TwitchUser};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::helix::{
    BlockedUser, ChannelFollower, ChannelFollowersPage, ChannelInformation, ChatBadgeSet,
    ChatBadgeVersion, ChatSettings, ChatSettingsUpdate, Chatter, ChattersPage, CommercialResult,
    FollowedChannel, HelixCheermote, HelixClient, HelixError, MAX_FOLLOWED_CHANNELS_PAGES,
    ModeratorStatus, SearchChannel, SearchChannelsPage, SharedChatParticipant, SharedChatSession,
    StreamMarker, TwitchEmote, TwitchEmoteAnimationSetting, TwitchEmoteFormat, VipStatus,
    build_twitch_emote_cdn_url,
};
use crate::util::{normalize_id_list, normalize_login_list};

const BATCH_SIZE: usize = 100;

#[derive(Debug, Deserialize)]
struct PaginationPayload {
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DataResponse<T> {
    #[serde(default = "Vec::new")]
    data: Vec<T>,
    pagination: Option<PaginationPayload>,
    total: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct HelixUserPayload {
    id: String,
    login: String,
    display_name: String,
    #[serde(default)]
    profile_image_url: String,
    #[serde(default)]
    offline_image_url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    broadcaster_type: String,
}

impl HelixUserPayload {
    fn into_model(self) -> TwitchUser {
        let created_at = if self.created_at.trim().is_empty() {
            None
        } else {
            chrono::DateTime::parse_from_rfc3339(self.created_at.trim())
                .ok()
                .map(|dt| dt.with_timezone(&chrono::Utc))
        };
        TwitchUser {
            id: self.id,
            login: self.login,
            display_name: self.display_name,
            profile_image_url: self.profile_image_url,
            offline_image_url: self.offline_image_url,
            description: self.description,
            created_at,
            broadcaster_type: self.broadcaster_type,
        }
    }
}

#[derive(Debug, Deserialize)]
struct HelixStreamPayload {
    user_id: String,
    user_login: String,
    user_name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    game_name: String,
    #[serde(default)]
    viewer_count: u64,
    #[serde(default)]
    started_at: String,
    #[serde(default)]
    thumbnail_url: String,
}

impl HelixStreamPayload {
    fn into_model(self) -> Result<LiveStream, HelixError> {
        let started_at = if self.started_at.trim().is_empty() {
            chrono::DateTime::UNIX_EPOCH
        } else {
            chrono::DateTime::parse_from_rfc3339(self.started_at.trim())
                .map(|dt| dt.with_timezone(&chrono::Utc))
                .map_err(|err| HelixError::Decode(format!("invalid stream started_at: {err}")))?
        };
        Ok(LiveStream {
            user_id: self.user_id,
            user_login: self.user_login.to_lowercase(),
            user_name: self.user_name,
            title: self.title,
            game_name: self.game_name,
            viewer_count: self.viewer_count,
            started_at,
            thumbnail_url: self.thumbnail_url,
        })
    }
}

#[derive(Debug, Deserialize)]
struct HelixBadgeVersionPayload {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    image_url_1x: String,
    #[serde(default)]
    image_url_2x: String,
    #[serde(default)]
    image_url_4x: String,
    click_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelixBadgeSetPayload {
    set_id: String,
    #[serde(default)]
    versions: Vec<HelixBadgeVersionPayload>,
}

#[derive(Debug, Deserialize)]
struct HelixEmoteImagesPayload {
    #[serde(default)]
    url_1x: String,
}

#[derive(Debug, Deserialize)]
struct HelixEmotePayload {
    id: String,
    name: String,
    images: Option<HelixEmoteImagesPayload>,
    format: Option<Vec<String>>,
    tier: Option<String>,
    emote_type: Option<String>,
    owner_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelixEmoteListResponse {
    #[serde(default)]
    data: Vec<HelixEmotePayload>,
    template: Option<String>,
    pagination: Option<PaginationPayload>,
}

#[derive(Debug, Deserialize)]
struct HelixSharedChatParticipantPayload {
    broadcaster_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelixSharedChatSessionPayload {
    session_id: Option<String>,
    host_broadcaster_id: Option<String>,
    #[serde(default)]
    participants: Vec<HelixSharedChatParticipantPayload>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct HelixUserRolePayload {
    user_id: String,
    user_login: String,
    user_name: String,
}

#[derive(Debug, Deserialize)]
struct HelixBlockedUserPayload {
    #[serde(default)]
    user_id: String,
    #[serde(default)]
    user_login: String,
    #[serde(default, alias = "user_name")]
    display_name: String,
}

#[derive(Debug, Deserialize)]
struct HelixFollowedChannelPayload {
    broadcaster_id: String,
    broadcaster_login: String,
    broadcaster_name: String,
    #[serde(default)]
    followed_at: String,
}

#[derive(Debug, Deserialize)]
struct HelixChannelInfoPayload {
    broadcaster_id: String,
    broadcaster_login: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    game_name: String,
    #[serde(default)]
    game_id: String,
}

#[derive(Debug, Deserialize)]
struct HelixSearchChannelPayload {
    id: String,
    broadcaster_login: String,
    display_name: String,
    #[serde(default)]
    game_id: String,
    #[serde(default)]
    game_name: String,
    #[serde(default)]
    is_live: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    thumbnail_url: String,
    started_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelixChatSettingsPayload {
    #[serde(default)]
    broadcaster_id: String,
    #[serde(default)]
    slow_mode: bool,
    slow_mode_wait_time: Option<u64>,
    #[serde(default)]
    follower_mode: bool,
    follower_mode_duration: Option<u64>,
    #[serde(default)]
    subscriber_mode: bool,
    #[serde(default)]
    emote_mode: bool,
    #[serde(default)]
    unique_chat_mode: bool,
}

#[derive(Debug, Deserialize)]
struct HelixChatColorPayload {
    color: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelixCommercialPayload {
    length: Option<u32>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    retry_after: u64,
}

#[derive(Debug, Deserialize)]
struct HelixStreamMarkerPayload {
    id: Value,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    position_seconds: u64,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
struct HelixChannelFollowerPayload {
    user_id: String,
    user_login: String,
    user_name: String,
    #[serde(default)]
    followed_at: String,
}

#[derive(Debug, Deserialize)]
struct HelixEventSubSubscriptionPayload {
    id: String,
}

pub fn build_users_by_id_batches(ids: &[&str]) -> Vec<Vec<(String, String)>> {
    normalize_id_list(ids)
        .chunks(BATCH_SIZE)
        .map(|chunk| {
            chunk
                .iter()
                .map(|id| ("id".to_string(), id.clone()))
                .collect()
        })
        .collect()
}

pub fn build_users_by_login_batches(logins: &[&str]) -> Vec<Vec<(String, String)>> {
    normalize_login_list(logins)
        .chunks(BATCH_SIZE)
        .map(|chunk| {
            chunk
                .iter()
                .map(|login| ("login".to_string(), login.clone()))
                .collect()
        })
        .collect()
}

pub fn build_streams_by_login_batches(logins: &[&str]) -> Vec<Vec<(String, String)>> {
    normalize_login_list(logins)
        .chunks(BATCH_SIZE)
        .map(|chunk| {
            chunk
                .iter()
                .map(|login| ("user_login".to_string(), login.clone()))
                .collect()
        })
        .collect()
}

pub fn build_channels_by_id_batches(broadcaster_ids: &[&str]) -> Vec<Vec<(String, String)>> {
    normalize_id_list(broadcaster_ids)
        .chunks(BATCH_SIZE)
        .map(|chunk| {
            chunk
                .iter()
                .map(|id| ("broadcaster_id".to_string(), id.clone()))
                .collect()
        })
        .collect()
}

pub fn build_ban_body(user_id: &str, duration_seconds: Option<u64>, reason: Option<&str>) -> Value {
    let mut data = Map::new();
    data.insert("user_id".to_string(), Value::String(user_id.to_string()));
    if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
        data.insert("reason".to_string(), Value::String(reason.to_string()));
    }
    if let Some(duration) = duration_seconds.filter(|d| *d > 0) {
        data.insert("duration".to_string(), json!(duration));
    }
    json!({ "data": data })
}

pub fn build_warn_body(user_id: &str, reason: &str) -> Value {
    json!({
        "data": {
            "user_id": user_id,
            "reason": reason.trim(),
        }
    })
}

pub fn build_chat_settings_body(settings: &ChatSettingsUpdate) -> Value {
    let mut body = Map::new();
    if let Some(v) = settings.slow_mode {
        body.insert("slow_mode".to_string(), Value::Bool(v));
    }
    if let Some(v) = settings.slow_mode_wait_time {
        body.insert("slow_mode_wait_time".to_string(), json!(v));
    }
    if let Some(v) = settings.follower_mode {
        body.insert("follower_mode".to_string(), Value::Bool(v));
    }
    if let Some(v) = settings.follower_mode_duration {
        body.insert("follower_mode_duration".to_string(), json!(v));
    }
    if let Some(v) = settings.subscriber_mode {
        body.insert("subscriber_mode".to_string(), Value::Bool(v));
    }
    if let Some(v) = settings.emote_mode {
        body.insert("emote_mode".to_string(), Value::Bool(v));
    }
    if let Some(v) = settings.unique_chat_mode {
        body.insert("unique_chat_mode".to_string(), Value::Bool(v));
    }
    Value::Object(body)
}

pub fn build_announcement_body(message: &str, color: Option<&str>) -> Value {
    let mut body = Map::new();
    body.insert("message".to_string(), Value::String(message.to_string()));
    if let Some(color) = color.filter(|c| !c.is_empty()) {
        body.insert("color".to_string(), Value::String(color.to_string()));
    }
    Value::Object(body)
}

pub fn build_stream_marker_body(user_id: &str, description: Option<&str>) -> Value {
    let mut body = Map::new();
    body.insert("user_id".to_string(), Value::String(user_id.to_string()));
    if let Some(desc) = description.map(str::trim).filter(|d| !d.is_empty()) {
        let truncated: String = desc.chars().take(140).collect();
        body.insert("description".to_string(), Value::String(truncated));
    }
    Value::Object(body)
}

pub fn build_create_eventsub_subscription_body(
    kind: &str,
    version: &str,
    condition: &BTreeMap<String, String>,
    session_id: &str,
) -> Value {
    json!({
        "type": kind,
        "version": version,
        "condition": condition,
        "transport": {
            "method": "websocket",
            "session_id": session_id,
        },
    })
}

pub fn build_manage_held_automod_message_body(
    moderator_user_id: &str,
    msg_id: &str,
    allow: bool,
) -> Value {
    json!({
        "user_id": moderator_user_id,
        "msg_id": msg_id,
        "action": if allow { "ALLOW" } else { "DENY" },
    })
}

pub fn parse_create_eventsub_subscription_response(
    body: &[u8],
    kind: &str,
) -> Result<String, HelixError> {
    let parsed: DataResponse<HelixEventSubSubscriptionPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    parsed
        .data
        .into_iter()
        .next()
        .map(|entry| entry.id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| HelixError::Status {
            code: 500,
            message: format!("EventSub subscription response was empty ({kind})."),
        })
}

pub fn parse_users_response(body: &[u8]) -> Result<Vec<TwitchUser>, HelixError> {
    let parsed: DataResponse<HelixUserPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed
        .data
        .into_iter()
        .map(HelixUserPayload::into_model)
        .collect())
}

pub fn parse_streams_page(body: &[u8]) -> Result<(Vec<LiveStream>, Option<String>), HelixError> {
    let parsed: DataResponse<HelixStreamPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let streams = parsed
        .data
        .into_iter()
        .map(HelixStreamPayload::into_model)
        .collect::<Result<Vec<_>, _>>()?;
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok((streams, cursor))
}

pub fn parse_badge_sets_response(body: &[u8]) -> Result<Vec<ChatBadgeSet>, HelixError> {
    let parsed: DataResponse<HelixBadgeSetPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed
        .data
        .into_iter()
        .map(|set| ChatBadgeSet {
            set_id: set.set_id,
            versions: set
                .versions
                .into_iter()
                .map(|v| ChatBadgeVersion {
                    id: v.id,
                    title: v.title,
                    description: v.description,
                    image_url_1x: v.image_url_1x,
                    image_url_2x: v.image_url_2x,
                    image_url_4x: v.image_url_4x,
                    click_url: v.click_url.filter(|u| !u.trim().is_empty()),
                })
                .collect(),
        })
        .collect())
}

pub fn parse_emotes_page(body: &[u8]) -> Result<(Vec<TwitchEmote>, Option<String>), HelixError> {
    let parsed: HelixEmoteListResponse =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let template = parsed.template.as_deref();
    let emotes = parsed
        .data
        .into_iter()
        .map(|emote| {
            let formats = normalize_emote_formats(emote.format.as_deref());
            let image_url = resolve_emote_image_url(&emote, template, &formats);
            TwitchEmote {
                id: emote.id,
                name: emote.name,
                image_url,
                formats,
                tier: emote.tier,
                emote_type: emote.emote_type,
                owner_id: emote.owner_id,
            }
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok((emotes, cursor))
}

fn normalize_emote_formats(raw: Option<&[String]>) -> Vec<TwitchEmoteFormat> {
    let mut formats = Vec::new();
    if let Some(items) = raw {
        for item in items {
            match item.to_ascii_lowercase().as_str() {
                "static" => formats.push(TwitchEmoteFormat::Static),
                "animated" => formats.push(TwitchEmoteFormat::Animated),
                _ => {}
            }
        }
    }
    if formats.is_empty() {
        formats.push(TwitchEmoteFormat::Static);
    }
    formats
}

fn resolve_emote_image_url(
    emote: &HelixEmotePayload,
    template: Option<&str>,
    formats: &[TwitchEmoteFormat],
) -> String {
    let animated = formats.contains(&TwitchEmoteFormat::Animated);
    let format_str = if animated { "animated" } else { "static" };
    let format_setting = if animated {
        TwitchEmoteAnimationSetting::Animated
    } else {
        TwitchEmoteAnimationSetting::Static
    };

    if let Some(images) = &emote.images
        && !images.url_1x.is_empty()
    {
        if animated && images.url_1x.contains("/static/") {
            return images.url_1x.replacen("/static/", "/animated/", 1);
        }
        return images.url_1x.clone();
    }

    if let Some(tpl) = template {
        return tpl
            .replace("{{id}}", &emote.id)
            .replace("{{format}}", format_str)
            .replace("{{theme_mode}}", "dark")
            .replace("{{scale}}", "1.0");
    }

    build_twitch_emote_cdn_url(&emote.id, format_setting, "dark", "1.0")
}

pub fn parse_cheermotes_response(body: &[u8]) -> Result<Vec<HelixCheermote>, HelixError> {
    let parsed: DataResponse<HelixCheermote> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed.data)
}

pub fn parse_shared_chat_session_response(
    body: &[u8],
    broadcaster_id: &str,
) -> Result<Option<SharedChatSession>, HelixError> {
    let parsed: DataResponse<HelixSharedChatSessionPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let Some(session) = parsed.data.into_iter().next() else {
        return Ok(None);
    };
    let session_id = session
        .session_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let host_broadcaster_id = session
        .host_broadcaster_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| broadcaster_id.to_string());
    let participants = session
        .participants
        .into_iter()
        .filter_map(|p| {
            p.broadcaster_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
                .map(|id| SharedChatParticipant { broadcaster_id: id })
        })
        .collect();

    Ok(Some(SharedChatSession {
        session_id,
        host_broadcaster_id,
        participants,
        created_at: session.created_at,
        updated_at: session.updated_at,
    }))
}

pub fn parse_moderator_status_response(body: &[u8]) -> Result<Option<ModeratorStatus>, HelixError> {
    let parsed: DataResponse<HelixUserRolePayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed.data.into_iter().next().map(|entry| ModeratorStatus {
        user_id: entry.user_id,
        user_login: entry.user_login,
        user_name: entry.user_name,
    }))
}

pub fn parse_vip_status_response(body: &[u8]) -> Result<Option<VipStatus>, HelixError> {
    let parsed: DataResponse<HelixUserRolePayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed.data.into_iter().next().map(|entry| VipStatus {
        user_id: entry.user_id,
        user_login: entry.user_login,
        user_name: entry.user_name,
    }))
}

pub fn parse_blocked_users_page(
    body: &[u8],
) -> Result<(Vec<BlockedUser>, Option<String>), HelixError> {
    let parsed: DataResponse<HelixBlockedUserPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let users = parsed
        .data
        .into_iter()
        .filter(|entry| !entry.user_id.is_empty() || !entry.user_login.is_empty())
        .map(|entry| BlockedUser {
            user_id: entry.user_id,
            user_login: entry.user_login,
            user_name: entry.display_name,
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok((users, cursor))
}

pub fn parse_followed_channels_page(
    body: &[u8],
) -> Result<(Vec<FollowedChannel>, Option<String>), HelixError> {
    let parsed: DataResponse<HelixFollowedChannelPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let channels = parsed
        .data
        .into_iter()
        .map(|entry| FollowedChannel {
            id: entry.broadcaster_id,
            login: entry.broadcaster_login.to_lowercase(),
            display_name: entry.broadcaster_name,
            followed_at: entry.followed_at,
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok((channels, cursor))
}

pub fn parse_channels_info_response(body: &[u8]) -> Result<Vec<ChannelInformation>, HelixError> {
    let parsed: DataResponse<HelixChannelInfoPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    Ok(parsed
        .data
        .into_iter()
        .map(|channel| ChannelInformation {
            broadcaster_id: channel.broadcaster_id,
            broadcaster_login: channel.broadcaster_login.to_lowercase(),
            title: channel.title,
            game_name: channel.game_name,
            game_id: channel.game_id,
        })
        .collect())
}

pub fn parse_search_channels_page(body: &[u8]) -> Result<SearchChannelsPage, HelixError> {
    let parsed: DataResponse<HelixSearchChannelPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let channels = parsed
        .data
        .into_iter()
        .map(|ch| SearchChannel {
            id: ch.id,
            broadcaster_login: ch.broadcaster_login.to_lowercase(),
            display_name: ch.display_name,
            game_id: ch.game_id,
            game_name: ch.game_name,
            is_live: ch.is_live,
            title: ch.title,
            thumbnail_url: ch.thumbnail_url,
            started_at: ch.started_at.filter(|s| !s.trim().is_empty()),
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok(SearchChannelsPage { channels, cursor })
}

pub fn parse_chat_settings_response(body: &[u8]) -> Result<ChatSettings, HelixError> {
    let parsed: DataResponse<HelixChatSettingsPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let entry = parsed
        .data
        .into_iter()
        .next()
        .ok_or_else(|| HelixError::NotFound {
            message: "Chat settings were not found.".to_string(),
        })?;
    Ok(ChatSettings {
        broadcaster_id: entry.broadcaster_id,
        slow_mode: entry.slow_mode,
        slow_mode_wait_time: entry.slow_mode_wait_time,
        follower_mode: entry.follower_mode,
        follower_mode_duration: entry.follower_mode_duration,
        subscriber_mode: entry.subscriber_mode,
        emote_mode: entry.emote_mode,
        unique_chat_mode: entry.unique_chat_mode,
    })
}

pub fn parse_chat_color_response(body: &[u8]) -> Result<Option<String>, HelixError> {
    let parsed: DataResponse<HelixChatColorPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let color = parsed
        .data
        .into_iter()
        .next()
        .and_then(|entry| entry.color)
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    Ok(color)
}

pub fn parse_commercial_response(
    body: &[u8],
    requested_length: u32,
) -> Result<CommercialResult, HelixError> {
    let parsed: DataResponse<HelixCommercialPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let entry = parsed.data.into_iter().next();
    Ok(match entry {
        Some(e) => CommercialResult {
            length: e.length.unwrap_or(requested_length),
            message: e.message,
            retry_after: e.retry_after,
        },
        None => CommercialResult {
            length: requested_length,
            message: String::new(),
            retry_after: 0,
        },
    })
}

pub fn parse_stream_marker_response(body: &[u8]) -> Result<StreamMarker, HelixError> {
    let parsed: DataResponse<HelixStreamMarkerPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let entry = parsed
        .data
        .into_iter()
        .next()
        .ok_or_else(|| HelixError::Status {
            code: 500,
            message: "Stream marker response was empty.".to_string(),
        })?;
    let id = match entry.id {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    };
    Ok(StreamMarker {
        id,
        created_at: entry.created_at,
        position_seconds: entry.position_seconds,
        description: entry.description,
    })
}

pub fn parse_chatters_page(body: &[u8]) -> Result<ChattersPage, HelixError> {
    let parsed: DataResponse<HelixUserRolePayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let chatters = parsed
        .data
        .into_iter()
        .map(|entry| Chatter {
            user_id: entry.user_id,
            user_login: entry.user_login,
            user_name: entry.user_name,
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok(ChattersPage {
        chatters,
        total: parsed.total.unwrap_or(0),
        cursor,
    })
}

pub fn parse_channel_followers_page(body: &[u8]) -> Result<ChannelFollowersPage, HelixError> {
    let parsed: DataResponse<HelixChannelFollowerPayload> =
        serde_json::from_slice(body).map_err(|err| HelixError::Decode(err.to_string()))?;
    let followers = parsed
        .data
        .into_iter()
        .map(|entry| ChannelFollower {
            user_id: entry.user_id,
            user_login: entry.user_login,
            user_name: entry.user_name,
            followed_at: entry.followed_at,
        })
        .collect();
    let cursor = parsed
        .pagination
        .and_then(|p| p.cursor)
        .filter(|c| !c.is_empty());
    Ok(ChannelFollowersPage {
        followers,
        total: parsed.total.unwrap_or(0),
        cursor,
    })
}

impl HelixClient {
    pub async fn get_current_user(&self) -> Result<TwitchUser, HelixError> {
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/users",
                &[],
                None,
                "Could not load Twitch user profile.",
            )
            .await?;
        parse_users_response(&body)?
            .into_iter()
            .next()
            .ok_or_else(|| HelixError::NotFound {
                message: "Twitch user profile was not found.".to_string(),
            })
    }

    pub async fn get_users_by_id(&self, ids: &[&str]) -> Result<Vec<TwitchUser>, HelixError> {
        let batches = build_users_by_id_batches(ids);
        if batches.is_empty() {
            return Ok(Vec::new());
        }
        let futures = batches.into_iter().map(|query| async move {
            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/users",
                    &query,
                    None,
                    "Could not load Twitch users.",
                )
                .await?;
            parse_users_response(&body)
        });
        let chunks = try_join_all(futures).await?;
        Ok(chunks.into_iter().flatten().collect())
    }

    pub async fn get_users_by_login(&self, logins: &[&str]) -> Result<Vec<TwitchUser>, HelixError> {
        let batches = build_users_by_login_batches(logins);
        if batches.is_empty() {
            return Ok(Vec::new());
        }
        let futures = batches.into_iter().map(|query| async move {
            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/users",
                    &query,
                    None,
                    "Could not load Twitch channels.",
                )
                .await?;
            parse_users_response(&body)
        });
        let chunks = try_join_all(futures).await?;
        Ok(chunks.into_iter().flatten().collect())
    }

    pub async fn get_live_streams_by_login(
        &self,
        logins: &[&str],
    ) -> Result<Vec<LiveStream>, HelixError> {
        let batches = build_streams_by_login_batches(logins);
        if batches.is_empty() {
            return Ok(Vec::new());
        }
        let futures = batches.into_iter().map(|query| async move {
            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/streams",
                    &query,
                    None,
                    "Could not load live streams.",
                )
                .await?;
            let (streams, _) = parse_streams_page(&body)?;
            Ok::<_, HelixError>(streams)
        });
        let chunks = try_join_all(futures).await?;
        Ok(chunks.into_iter().flatten().collect())
    }

    pub async fn get_followed_channels(
        &self,
        user_id: &str,
        max_pages: Option<usize>,
    ) -> Result<Vec<FollowedChannel>, HelixError> {
        self.get_followed_channels_with_progress(user_id, max_pages, |_| {})
            .await
    }

    pub async fn get_followed_channels_with_progress<F>(
        &self,
        user_id: &str,
        max_pages: Option<usize>,
        mut on_page: F,
    ) -> Result<Vec<FollowedChannel>, HelixError>
    where
        F: FnMut(&[FollowedChannel]),
    {
        let limit = max_pages.unwrap_or(MAX_FOLLOWED_CHANNELS_PAGES).max(1);
        let mut channels = Vec::new();
        let mut seen_cursors = HashSet::new();
        let mut cursor: Option<String> = None;

        for _ in 0..limit {
            let mut query = vec![
                ("user_id".to_string(), user_id.to_string()),
                ("first".to_string(), "100".to_string()),
            ];
            if let Some(ref c) = cursor {
                query.push(("after".to_string(), c.clone()));
            }

            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/channels/followed",
                    &query,
                    None,
                    "Could not load followed channels.",
                )
                .await?;
            let (page, next_cursor) = parse_followed_channels_page(&body)?;
            channels.extend(page);
            on_page(&channels);

            match next_cursor {
                Some(next) if seen_cursors.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }

        Ok(channels)
    }

    pub async fn get_followed_live_streams(
        &self,
        user_id: &str,
        max_pages: Option<usize>,
    ) -> Result<Vec<LiveStream>, HelixError> {
        let limit = max_pages.unwrap_or(MAX_FOLLOWED_CHANNELS_PAGES).max(1);
        let mut streams = Vec::new();
        let mut seen_cursors = HashSet::new();
        let mut cursor: Option<String> = None;

        for _ in 0..limit {
            let mut query = vec![
                ("user_id".to_string(), user_id.to_string()),
                ("first".to_string(), "100".to_string()),
            ];
            if let Some(ref c) = cursor {
                query.push(("after".to_string(), c.clone()));
            }

            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/streams/followed",
                    &query,
                    None,
                    "Could not load followed live streams.",
                )
                .await?;
            let (page, next_cursor) = parse_streams_page(&body)?;
            streams.extend(page);

            match next_cursor {
                Some(next) if seen_cursors.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }

        Ok(streams)
    }

    pub async fn get_channels_by_broadcaster_id(
        &self,
        broadcaster_ids: &[&str],
    ) -> Result<Vec<ChannelInformation>, HelixError> {
        let batches = build_channels_by_id_batches(broadcaster_ids);
        if batches.is_empty() {
            return Ok(Vec::new());
        }
        let futures = batches.into_iter().map(|query| async move {
            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/channels",
                    &query,
                    None,
                    "Could not load channel information.",
                )
                .await?;
            parse_channels_info_response(&body)
        });
        let chunks = try_join_all(futures).await?;
        Ok(chunks.into_iter().flatten().collect())
    }

    pub async fn search_channels(
        &self,
        query_text: &str,
        live_only: bool,
        first: Option<u32>,
        after: Option<&str>,
    ) -> Result<SearchChannelsPage, HelixError> {
        let trimmed = query_text.trim();
        if trimmed.is_empty() {
            return Ok(SearchChannelsPage {
                channels: Vec::new(),
                cursor: None,
            });
        }
        let mut query = vec![
            ("query".to_string(), trimmed.to_string()),
            ("live_only".to_string(), live_only.to_string()),
        ];
        if let Some(first) = first {
            query.push(("first".to_string(), first.clamp(1, 100).to_string()));
        }
        if let Some(after) = after.filter(|c| !c.is_empty()) {
            query.push(("after".to_string(), after.to_string()));
        }
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/search/channels",
                &query,
                None,
                "Could not search Twitch channels.",
            )
            .await?;
        parse_search_channels_page(&body)
    }

    pub async fn get_global_chat_badges(&self) -> Result<Vec<ChatBadgeSet>, HelixError> {
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/badges/global",
                &[],
                None,
                "Could not load global chat badges.",
            )
            .await?;
        parse_badge_sets_response(&body)
    }

    pub async fn get_channel_chat_badges(
        &self,
        broadcaster_id: &str,
    ) -> Result<Vec<ChatBadgeSet>, HelixError> {
        let query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/badges",
                &query,
                None,
                "Could not load channel chat badges.",
            )
            .await?;
        parse_badge_sets_response(&body)
    }

    pub async fn get_global_chat_emotes(&self) -> Result<Vec<TwitchEmote>, HelixError> {
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/emotes/global",
                &[],
                None,
                "Could not load global Twitch emotes.",
            )
            .await?;
        let (emotes, _) = parse_emotes_page(&body)?;
        Ok(emotes)
    }

    pub async fn get_channel_chat_emotes(
        &self,
        broadcaster_id: &str,
    ) -> Result<Vec<TwitchEmote>, HelixError> {
        let query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/emotes",
                &query,
                None,
                "Could not load channel Twitch emotes.",
            )
            .await?;
        let (emotes, _) = parse_emotes_page(&body)?;
        Ok(emotes)
    }

    pub async fn get_user_chat_emotes(
        &self,
        user_id: &str,
        broadcaster_id: Option<&str>,
    ) -> Result<Vec<TwitchEmote>, HelixError> {
        let mut emotes = Vec::new();
        let mut seen_cursors = HashSet::new();
        let mut cursor: Option<String> = None;

        loop {
            let mut query = vec![("user_id".to_string(), user_id.to_string())];
            if let Some(bid) = broadcaster_id.filter(|b| !b.trim().is_empty()) {
                query.push(("broadcaster_id".to_string(), bid.to_string()));
            }
            if let Some(ref c) = cursor {
                query.push(("after".to_string(), c.clone()));
            }

            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/chat/emotes/user",
                    &query,
                    None,
                    "Could not load user Twitch emotes.",
                )
                .await?;
            let (page, next_cursor) = parse_emotes_page(&body)?;
            emotes.extend(page);

            match next_cursor {
                Some(next) if seen_cursors.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }

        Ok(emotes)
    }

    pub async fn get_global_catalog_emotes(&self) -> Result<Vec<CatalogEmote>, HelixError> {
        Ok(self
            .get_global_chat_emotes()
            .await?
            .iter()
            .map(TwitchEmote::to_catalog_emote)
            .collect())
    }

    pub async fn get_channel_catalog_emotes(
        &self,
        broadcaster_id: &str,
    ) -> Result<Vec<CatalogEmote>, HelixError> {
        Ok(self
            .get_channel_chat_emotes(broadcaster_id)
            .await?
            .iter()
            .map(TwitchEmote::to_catalog_emote)
            .collect())
    }

    pub async fn get_user_catalog_emotes(
        &self,
        user_id: &str,
        broadcaster_id: Option<&str>,
    ) -> Result<Vec<CatalogEmote>, HelixError> {
        Ok(self
            .get_user_chat_emotes(user_id, broadcaster_id)
            .await?
            .iter()
            .map(TwitchEmote::to_catalog_emote)
            .collect())
    }

    pub async fn get_cheermotes(
        &self,
        broadcaster_id: Option<&str>,
    ) -> Result<Vec<HelixCheermote>, HelixError> {
        let mut query = Vec::new();
        if let Some(bid) = broadcaster_id.map(str::trim).filter(|b| !b.is_empty()) {
            query.push(("broadcaster_id".to_string(), bid.to_string()));
        }
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/bits/cheermotes",
                &query,
                None,
                "Could not load Twitch cheermotes.",
            )
            .await?;
        parse_cheermotes_response(&body)
    }

    pub async fn get_shared_chat_session(
        &self,
        broadcaster_id: &str,
    ) -> Result<Option<SharedChatSession>, HelixError> {
        let id = broadcaster_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let query = vec![("broadcaster_id".to_string(), id.to_string())];
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/shared_chat/session",
                &query,
                None,
                "Could not load shared chat session.",
            )
            .await?;
        parse_shared_chat_session_response(&body, id)
    }

    pub async fn get_moderator_status(
        &self,
        broadcaster_id: &str,
        user_id: &str,
    ) -> Result<Option<ModeratorStatus>, HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("user_id".to_string(), user_id.to_string()),
        ];
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/moderation/moderators",
                &query,
                None,
                "Could not load moderator status.",
            )
            .await?;
        parse_moderator_status_response(&body)
    }

    pub async fn get_vip_status(
        &self,
        broadcaster_id: &str,
        user_id: &str,
    ) -> Result<Option<VipStatus>, HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("user_id".to_string(), user_id.to_string()),
        ];
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/channels/vips",
                &query,
                None,
                "Could not load VIP status.",
            )
            .await?;
        parse_vip_status_response(&body)
    }

    pub async fn get_chat_settings(
        &self,
        broadcaster_id: &str,
        moderator_id: Option<&str>,
    ) -> Result<ChatSettings, HelixError> {
        let mut query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
        if let Some(mid) = moderator_id.filter(|m| !m.trim().is_empty()) {
            query.push(("moderator_id".to_string(), mid.to_string()));
        }
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/settings",
                &query,
                None,
                "Could not load chat settings.",
            )
            .await?;
        parse_chat_settings_response(&body)
    }

    pub async fn update_chat_settings(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        settings: &ChatSettingsUpdate,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        let body = build_chat_settings_body(settings);
        self.send_json_request(
            Method::PATCH,
            "/chat/settings",
            &query,
            Some(&body),
            "Could not update chat settings.",
        )
        .await?;
        Ok(())
    }

    pub async fn ban_user(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        user_id: &str,
        duration_seconds: Option<u64>,
        reason: Option<&str>,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        let body = build_ban_body(user_id, duration_seconds, reason);
        self.send_json_request(
            Method::POST,
            "/moderation/bans",
            &query,
            Some(&body),
            "Could not update ban status.",
        )
        .await?;
        Ok(())
    }

    pub async fn unban_user(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        user_id: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
            ("user_id".to_string(), user_id.to_string()),
        ];
        self.send_json_request(
            Method::DELETE,
            "/moderation/bans",
            &query,
            None,
            "Could not remove ban or timeout.",
        )
        .await?;
        Ok(())
    }

    pub async fn warn_user(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        user_id: &str,
        reason: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        let body = build_warn_body(user_id, reason);
        self.send_json_request(
            Method::POST,
            "/moderation/warnings",
            &query,
            Some(&body),
            "Could not warn user.",
        )
        .await?;
        Ok(())
    }

    pub async fn delete_chat_message(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        message_id: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
            ("message_id".to_string(), message_id.to_string()),
        ];
        self.send_json_request(
            Method::DELETE,
            "/moderation/chat",
            &query,
            None,
            "Could not delete message.",
        )
        .await?;
        Ok(())
    }

    pub async fn clear_chat(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        self.send_json_request(
            Method::DELETE,
            "/moderation/chat",
            &query,
            None,
            "Could not clear chat.",
        )
        .await?;
        Ok(())
    }

    pub async fn send_announcement(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        message: &str,
        color: Option<&str>,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        let body = build_announcement_body(message, color);
        self.send_json_request(
            Method::POST,
            "/chat/announcements",
            &query,
            Some(&body),
            "Could not send announcement.",
        )
        .await?;
        Ok(())
    }

    pub async fn send_shoutout(
        &self,
        from_broadcaster_id: &str,
        to_broadcaster_id: &str,
        moderator_id: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            (
                "from_broadcaster_id".to_string(),
                from_broadcaster_id.to_string(),
            ),
            (
                "to_broadcaster_id".to_string(),
                to_broadcaster_id.to_string(),
            ),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        self.send_json_request(
            Method::POST,
            "/chat/shoutouts",
            &query,
            None,
            "Could not send shoutout.",
        )
        .await?;
        Ok(())
    }

    pub async fn start_commercial(
        &self,
        broadcaster_id: &str,
        length: u32,
    ) -> Result<CommercialResult, HelixError> {
        let body = json!({
            "broadcaster_id": broadcaster_id,
            "length": length,
        });
        let (_, _, raw) = self
            .send_json_request(
                Method::POST,
                "/channels/commercial",
                &[],
                Some(&body),
                "Could not start commercial.",
            )
            .await?;
        parse_commercial_response(&raw, length)
    }

    pub async fn create_stream_marker(
        &self,
        user_id: &str,
        description: Option<&str>,
    ) -> Result<StreamMarker, HelixError> {
        let body = build_stream_marker_body(user_id, description);
        let (_, _, raw) = self
            .send_json_request(
                Method::POST,
                "/streams/markers",
                &[],
                Some(&body),
                "Could not create stream marker.",
            )
            .await?;
        parse_stream_marker_response(&raw)
    }

    pub async fn start_raid(
        &self,
        from_broadcaster_id: &str,
        to_broadcaster_id: &str,
    ) -> Result<(), HelixError> {
        let query = vec![
            (
                "from_broadcaster_id".to_string(),
                from_broadcaster_id.to_string(),
            ),
            (
                "to_broadcaster_id".to_string(),
                to_broadcaster_id.to_string(),
            ),
        ];
        self.send_json_request(
            Method::POST,
            "/raids",
            &query,
            None,
            "Could not start raid.",
        )
        .await?;
        Ok(())
    }

    pub async fn cancel_raid(&self, broadcaster_id: &str) -> Result<(), HelixError> {
        let query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
        self.send_json_request(
            Method::DELETE,
            "/raids",
            &query,
            None,
            "Could not cancel raid.",
        )
        .await?;
        Ok(())
    }

    pub async fn set_moderator_status(
        &self,
        broadcaster_id: &str,
        user_id: &str,
        moderated: bool,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("user_id".to_string(), user_id.to_string()),
        ];
        let (method, fallback) = if moderated {
            (Method::POST, "Could not add moderator.")
        } else {
            (Method::DELETE, "Could not remove moderator.")
        };
        self.send_json_request(method, "/moderation/moderators", &query, None, fallback)
            .await?;
        Ok(())
    }

    pub async fn set_vip_status(
        &self,
        broadcaster_id: &str,
        user_id: &str,
        is_vip: bool,
    ) -> Result<(), HelixError> {
        let query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("user_id".to_string(), user_id.to_string()),
        ];
        let (method, fallback) = if is_vip {
            (Method::POST, "Could not add VIP.")
        } else {
            (Method::DELETE, "Could not remove VIP.")
        };
        self.send_json_request(method, "/channels/vips", &query, None, fallback)
            .await?;
        Ok(())
    }

    pub async fn get_chat_color(&self, user_id: &str) -> Result<Option<String>, HelixError> {
        let id = user_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let query = vec![("user_id".to_string(), id.to_string())];
        match self
            .send_json_request(
                Method::GET,
                "/chat/color",
                &query,
                None,
                "Could not load user chat color.",
            )
            .await
        {
            Ok((_, _, body)) => parse_chat_color_response(&body),
            Err(HelixError::Unauthorized { message }) => Err(HelixError::Unauthorized { message }),
            Err(_) => Ok(None),
        }
    }

    pub async fn get_blocked_users(
        &self,
        broadcaster_id: &str,
    ) -> Result<Vec<BlockedUser>, HelixError> {
        let mut blocked = Vec::new();
        let mut seen_cursors = HashSet::new();
        let mut cursor: Option<String> = None;

        loop {
            let mut query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
            if let Some(ref c) = cursor {
                query.push(("after".to_string(), c.clone()));
            }
            let (_, _, body) = self
                .send_json_request(
                    Method::GET,
                    "/users/blocks",
                    &query,
                    None,
                    "Could not load blocked users.",
                )
                .await?;
            let (page, next_cursor) = parse_blocked_users_page(&body)?;
            blocked.extend(page);

            match next_cursor {
                Some(next) if seen_cursors.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }

        Ok(blocked)
    }

    pub async fn block_user(&self, target_user_id: &str) -> Result<(), HelixError> {
        let query = vec![("target_user_id".to_string(), target_user_id.to_string())];
        self.send_json_request(
            Method::PUT,
            "/users/blocks",
            &query,
            None,
            "Could not block user.",
        )
        .await?;
        Ok(())
    }

    pub async fn unblock_user(&self, target_user_id: &str) -> Result<(), HelixError> {
        let query = vec![("target_user_id".to_string(), target_user_id.to_string())];
        self.send_json_request(
            Method::DELETE,
            "/users/blocks",
            &query,
            None,
            "Could not unblock user.",
        )
        .await?;
        Ok(())
    }

    pub async fn get_chatters(
        &self,
        broadcaster_id: &str,
        moderator_id: &str,
        first: Option<u32>,
        after: Option<&str>,
    ) -> Result<ChattersPage, HelixError> {
        let mut query = vec![
            ("broadcaster_id".to_string(), broadcaster_id.to_string()),
            ("moderator_id".to_string(), moderator_id.to_string()),
        ];
        if let Some(first) = first {
            query.push(("first".to_string(), first.clamp(1, 1000).to_string()));
        }
        if let Some(after) = after.filter(|c| !c.is_empty()) {
            query.push(("after".to_string(), after.to_string()));
        }
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/chat/chatters",
                &query,
                None,
                "Could not load chatters.",
            )
            .await?;
        parse_chatters_page(&body)
    }

    pub async fn get_channel_followers(
        &self,
        broadcaster_id: &str,
        user_id: Option<&str>,
        first: Option<u32>,
        after: Option<&str>,
    ) -> Result<ChannelFollowersPage, HelixError> {
        let mut query = vec![("broadcaster_id".to_string(), broadcaster_id.to_string())];
        if let Some(uid) = user_id.map(str::trim).filter(|u| !u.is_empty()) {
            query.push(("user_id".to_string(), uid.to_string()));
        }
        if let Some(first) = first {
            query.push(("first".to_string(), first.clamp(1, 100).to_string()));
        }
        if let Some(after) = after.filter(|c| !c.is_empty()) {
            query.push(("after".to_string(), after.to_string()));
        }
        let (_, _, body) = self
            .send_json_request(
                Method::GET,
                "/channels/followers",
                &query,
                None,
                "Could not load channel followers.",
            )
            .await?;
        parse_channel_followers_page(&body)
    }

    pub async fn create_eventsub_subscription(
        &self,
        kind: &str,
        version: &str,
        condition: &BTreeMap<String, String>,
        session_id: &str,
    ) -> Result<String, HelixError> {
        let body = build_create_eventsub_subscription_body(kind, version, condition, session_id);
        let fallback = format!("Could not create EventSub subscription ({kind}).");
        let (_, _, raw) = self
            .send_json_request(
                Method::POST,
                "/eventsub/subscriptions",
                &[],
                Some(&body),
                &fallback,
            )
            .await?;
        parse_create_eventsub_subscription_response(&raw, kind)
    }

    pub async fn delete_eventsub_subscription(&self, id: &str) -> Result<(), HelixError> {
        let query = vec![("id".to_string(), id.to_string())];
        match self
            .send_json_request(
                Method::DELETE,
                "/eventsub/subscriptions",
                &query,
                None,
                "Could not delete EventSub subscription.",
            )
            .await
        {
            Ok(_) | Err(HelixError::NotFound { .. }) => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub async fn manage_held_automod_message(
        &self,
        moderator_user_id: &str,
        msg_id: &str,
        allow: bool,
    ) -> Result<(), HelixError> {
        let body = build_manage_held_automod_message_body(moderator_user_id, msg_id, allow);
        let fallback = if allow {
            "Could not approve AutoMod message."
        } else {
            "Could not deny AutoMod message."
        };
        self.send_json_request(
            Method::POST,
            "/moderation/automod/message",
            &[],
            Some(&body),
            fallback,
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use peepochat_model::{EmoteOwner, EmoteProvider, ImageSize};
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn batches_and_dedupes_ids_and_logins_by_100() {
        let ids: Vec<String> = (0..150).map(|i| i.to_string()).collect();
        let mut id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        id_refs.extend([" 0 ", "", "  "]);
        let batches = build_users_by_id_batches(&id_refs);
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].len(), 100);
        assert_eq!(batches[1].len(), 50);
        assert_eq!(batches[0][0], ("id".to_string(), "0".to_string()));
        assert!(build_users_by_id_batches(&[" ", ""]).is_empty());

        let logins: Vec<String> = (0..150).map(|i| format!("user{i}")).collect();
        let mut login_refs: Vec<&str> = logins.iter().map(String::as_str).collect();
        login_refs.extend([" #USER0 ", "", "  "]);
        let login_batches = build_users_by_login_batches(&login_refs);
        assert_eq!(login_batches.len(), 2);
        assert_eq!(login_batches[0].len(), 100);
        assert_eq!(login_batches[1].len(), 50);
        assert!(build_users_by_login_batches(&[" ", "#", ""]).is_empty());

        let stream_batches = build_streams_by_login_batches(&["#Forsen", "forsen", "xQc"]);
        assert_eq!(
            stream_batches,
            vec![vec![
                ("user_login".to_string(), "forsen".to_string()),
                ("user_login".to_string(), "xqc".to_string()),
            ]]
        );
    }

    #[test]
    fn parses_offline_banners() {
        let users = parse_users_response(
            br#"{"data":[{"id":"1","login":"viewer","display_name":"Viewer","offline_image_url":"https://static-cdn.jtvnw.net/offline.png"}]}"#,
        )
        .unwrap();
        assert_eq!(
            users[0].offline_image_url,
            "https://static-cdn.jtvnw.net/offline.png"
        );
    }

    #[test]
    fn parses_users_with_defaults_and_rejects_malformed_json() {
        let users = parse_users_response(
            br#"{"data":[{"id":"1","login":"viewer","display_name":"Viewer"}]}"#,
        )
        .unwrap();
        assert_eq!(
            users,
            vec![TwitchUser {
                id: "1".to_string(),
                login: "viewer".to_string(),
                display_name: "Viewer".to_string(),
                profile_image_url: String::new(),
                offline_image_url: String::new(),
                description: String::new(),
                created_at: None,
                broadcaster_type: String::new(),
            }]
        );
        assert!(matches!(
            parse_users_response(b"not json"),
            Err(HelixError::Decode(_))
        ));
    }

    #[test]
    fn parses_emotes_and_maps_to_catalog_emote() {
        let body = br#"{
            "data": [
                {
                    "id": "e1",
                    "name": "Kappa",
                    "images": { "url_1x": "https://cdn/e1/static/1.0" },
                    "format": ["static", "animated"],
                    "emote_type": "subscriptions",
                    "owner_id": "99",
                    "tier": "1000"
                },
                {
                    "id": "e2",
                    "name": "PogChamp"
                }
            ],
            "template": "https://static-cdn.jtvnw.net/emoticons/v2/{{id}}/{{format}}/{{theme_mode}}/{{scale}}",
            "pagination": { "cursor": "more" }
        }"#;
        let (emotes, cursor) = parse_emotes_page(body).unwrap();
        assert_eq!(cursor.as_deref(), Some("more"));
        assert_eq!(emotes.len(), 2);
        assert_eq!(emotes[0].image_url, "https://cdn/e1/animated/1.0");
        assert!(emotes[0].is_animated());
        assert!(emotes[0].is_subscription_emote());
        assert_eq!(
            emotes[1].image_url,
            "https://static-cdn.jtvnw.net/emoticons/v2/e2/static/dark/1.0"
        );
        assert!(!emotes[1].is_animated());

        let catalog = emotes[0].to_catalog_emote();
        assert_eq!(catalog.provider, EmoteProvider::Twitch);
        assert_eq!(
            &*catalog.image.url_1x,
            "https://static-cdn.jtvnw.net/emoticons/v2/e1/default/dark/1.0"
        );
        assert_eq!(
            catalog.image.url_2x.as_deref(),
            Some("https://static-cdn.jtvnw.net/emoticons/v2/e1/default/dark/2.0")
        );
        assert_eq!(
            catalog.image.url_4x.as_deref(),
            Some("https://static-cdn.jtvnw.net/emoticons/v2/e1/default/dark/3.0")
        );
        assert_eq!(
            catalog.image.size_1x,
            Some(ImageSize {
                width: 28,
                height: 28
            })
        );
        assert_eq!(catalog.animated, Some(true));
        assert_eq!(
            catalog.owner,
            Some(EmoteOwner {
                id: Some("99".to_string()),
                login: None,
                display_name: None,
            })
        );
    }

    #[test]
    fn parses_shared_chat_session_and_drops_blank_ids() {
        let body = br#"{
            "data": [{
                "session_id": " s1 ",
                "host_broadcaster_id": "",
                "participants": [
                    {"broadcaster_id": "a"},
                    {"broadcaster_id": " "},
                    {}
                ],
                "created_at": "c"
            }]
        }"#;
        let session = parse_shared_chat_session_response(body, "b1")
            .unwrap()
            .unwrap();
        assert_eq!(
            session,
            SharedChatSession {
                session_id: "s1".to_string(),
                host_broadcaster_id: "b1".to_string(),
                participants: vec![SharedChatParticipant {
                    broadcaster_id: "a".to_string(),
                }],
                created_at: "c".to_string(),
                updated_at: String::new(),
            }
        );

        assert_eq!(
            parse_shared_chat_session_response(br#"{"data":[{"session_id":"  "}]}"#, "b1").unwrap(),
            None
        );
    }

    #[test]
    fn parses_followed_channels_streams_cheermotes_and_markers() {
        let (channels, cursor) = parse_followed_channels_page(
            br#"{"data":[{"broadcaster_id":"1","broadcaster_login":"Alpha","broadcaster_name":"Alpha","followed_at":"2024-01-01T00:00:00Z"}],"pagination":{"cursor":"next"}}"#,
        )
        .unwrap();
        assert_eq!(cursor.as_deref(), Some("next"));
        assert_eq!(channels[0].login, "alpha");

        let (streams, _) = parse_streams_page(
            br#"{"data":[{"id":"s1","user_id":"1","user_login":"Alpha","user_name":"Alpha","title":"Live","game_name":"Celeste","viewer_count":42,"started_at":"2024-01-01T00:00:00Z","thumbnail_url":"https://t"}]}"#,
        )
        .unwrap();
        assert_eq!(streams[0].user_login, "alpha");
        assert_eq!(streams[0].viewer_count, 42);

        let cheermotes = parse_cheermotes_response(
            br##"{"data":[{"prefix":"Cheer","tiers":[{"min_bits":1,"id":"1","color":"#979797","images":{"dark":{"animated":{"1":"a.gif"},"static":{"1":"s.png"}}}}]}]}"##,
        )
        .unwrap();
        assert_eq!(cheermotes.len(), 1);
        assert_eq!(cheermotes[0].prefix, "Cheer");
        assert_eq!(cheermotes[0].tiers[0].min_bits, 1);

        let marker_body = build_stream_marker_body("u", Some(&format!("  {}  ", "x".repeat(200))));
        assert_eq!(
            marker_body,
            json!({ "user_id": "u", "description": "x".repeat(140) })
        );
        assert_eq!(
            parse_stream_marker_response(br#"{"data":[]}"#)
                .unwrap_err()
                .status_code(),
            Some(500)
        );
    }

    #[test]
    fn builds_ban_warn_announcement_and_chat_settings_bodies() {
        assert_eq!(
            build_ban_body("42", Some(600), Some("  spam  ")),
            json!({ "data": { "user_id": "42", "duration": 600, "reason": "spam" } })
        );
        assert_eq!(
            build_ban_body("42", None, None),
            json!({ "data": { "user_id": "42" } })
        );
        assert_eq!(
            build_warn_body("42", "  be nice "),
            json!({ "data": { "user_id": "42", "reason": "be nice" } })
        );
        assert_eq!(
            build_announcement_body("hello", Some("blue")),
            json!({ "message": "hello", "color": "blue" })
        );
        assert_eq!(
            build_chat_settings_body(&ChatSettingsUpdate {
                slow_mode: Some(true),
                slow_mode_wait_time: Some(30),
                ..Default::default()
            }),
            json!({ "slow_mode": true, "slow_mode_wait_time": 30 })
        );
    }

    #[test]
    fn parses_search_chat_settings_chatters_and_followers() {
        let search = parse_search_channels_page(
            br#"{"data":[{"id":"1","broadcaster_login":"Forsen","display_name":"forsen","game_id":"509658","game_name":"Just Chatting","is_live":true,"title":"hi","thumbnail_url":"t"}],"pagination":{"cursor":"c1"}}"#,
        )
        .unwrap();
        assert_eq!(search.channels[0].broadcaster_login, "forsen");
        assert_eq!(search.cursor.as_deref(), Some("c1"));

        let settings = parse_chat_settings_response(
            br#"{"data":[{"broadcaster_id":"1","slow_mode":true,"slow_mode_wait_time":10,"follower_mode":true,"follower_mode_duration":5,"subscriber_mode":false,"emote_mode":true,"unique_chat_mode":false}]}"#,
        )
        .unwrap();
        let modes = settings.to_chat_modes();
        assert!(modes.slow_mode);
        assert_eq!(modes.slow_mode_seconds, 10);
        assert!(modes.followers_only);
        assert_eq!(modes.followers_only_minutes, 5);
        assert!(modes.emote_only);

        let chatters = parse_chatters_page(
            br#"{"data":[{"user_id":"1","user_login":"a","user_name":"A"}],"total":1,"pagination":{}}"#,
        )
        .unwrap();
        assert_eq!(chatters.total, 1);
        assert_eq!(chatters.chatters[0].user_login, "a");

        let followers = parse_channel_followers_page(
            br#"{"data":[{"user_id":"1","user_login":"a","user_name":"A","followed_at":"2024-01-01T00:00:00Z"}],"total":1}"#,
        )
        .unwrap();
        assert_eq!(followers.total, 1);
        assert_eq!(followers.followers[0].followed_at, "2024-01-01T00:00:00Z");
    }

    #[test]
    fn parses_badges_chat_color_roles_blocks_channels_and_commercial() {
        let sets = parse_badge_sets_response(
            br#"{"data":[{"set_id":"partner","versions":[{"id":"1","title":"Verified","description":" ","image_url_1x":"1x","image_url_2x":"2x","image_url_4x":"4x","click_url":"https://twitch.tv"}]}]}"#,
        )
        .unwrap();
        let resolved = sets[0].versions[0].to_resolved_badge(&sets[0].set_id);
        assert_eq!(resolved.description, None);
        assert_eq!(resolved.click_url.as_deref(), Some("https://twitch.tv"));

        assert_eq!(
            parse_chat_color_response(br##"{"data":[{"color":" #9146FF "}]}"##).unwrap(),
            Some("#9146FF".to_string())
        );
        assert_eq!(
            parse_chat_color_response(br#"{"data":[{"color":"  "}]}"#).unwrap(),
            None
        );

        assert_eq!(
            parse_moderator_status_response(br#"{"data":[]}"#).unwrap(),
            None
        );
        assert_eq!(
            parse_vip_status_response(
                br#"{"data":[{"user_id":"7","user_login":"vip","user_name":"VIP"}]}"#,
            )
            .unwrap()
            .unwrap()
            .user_id,
            "7"
        );

        let (blocked, cursor) = parse_blocked_users_page(
            br#"{"data":[{"user_id":"9","user_login":"troll","user_name":"Troll"}],"pagination":{"cursor":"b1"}}"#,
        )
        .unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].user_name, "Troll");
        assert_eq!(cursor.as_deref(), Some("b1"));

        let (blocked, cursor) = parse_blocked_users_page(
            br#"{"data":[{"user_id":"135093069","user_login":"bluelava","display_name":"BlueLava"},{"user_id":"","user_login":""}],"pagination":{}}"#,
        )
        .unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].user_id, "135093069");
        assert_eq!(blocked[0].user_login, "bluelava");
        assert_eq!(blocked[0].user_name, "BlueLava");
        assert_eq!(cursor, None);

        let channels = parse_channels_info_response(
            br#"{"data":[{"broadcaster_id":"1","broadcaster_login":"Forsen","title":"Hi","game_name":"Minecraft","game_id":"27471"}]}"#,
        )
        .unwrap();
        assert_eq!(channels[0].broadcaster_login, "forsen");

        let commercial = parse_commercial_response(
            br#"{"data":[{"length":60,"message":"ok","retry_after":480}]}"#,
            60,
        )
        .unwrap();
        assert_eq!(commercial.length, 60);
        assert_eq!(commercial.retry_after, 480);

        let fallback_commercial = parse_commercial_response(br#"{"data":[]}"#, 30).unwrap();
        assert_eq!(fallback_commercial.length, 30);
        assert_eq!(fallback_commercial.retry_after, 0);
    }

    #[test]
    fn builds_and_parses_eventsub_and_automod_bodies() {
        let condition = BTreeMap::from([
            ("broadcaster_user_id".to_string(), "100".to_string()),
            ("moderator_user_id".to_string(), "200".to_string()),
        ]);
        assert_eq!(
            build_create_eventsub_subscription_body(
                "automod.message.hold",
                "2",
                &condition,
                "sess-1"
            ),
            json!({
                "type": "automod.message.hold",
                "version": "2",
                "condition": {
                    "broadcaster_user_id": "100",
                    "moderator_user_id": "200",
                },
                "transport": {
                    "method": "websocket",
                    "session_id": "sess-1",
                },
            })
        );

        assert_eq!(
            parse_create_eventsub_subscription_response(
                br#"{"data":[{"id":" sub-123 ","status":"enabled"}]}"#,
                "automod.message.hold",
            )
            .unwrap(),
            "sub-123"
        );
        assert_eq!(
            parse_create_eventsub_subscription_response(br#"{"data":[]}"#, "automod.message.hold",)
                .unwrap_err()
                .status_code(),
            Some(500)
        );
        assert_eq!(
            parse_create_eventsub_subscription_response(
                br#"{"data":[{"id":"   "}]}"#,
                "automod.message.hold",
            )
            .unwrap_err()
            .status_code(),
            Some(500)
        );
        assert!(matches!(
            parse_create_eventsub_subscription_response(b"invalid", "automod.message.hold"),
            Err(HelixError::Decode(_))
        ));

        assert_eq!(
            build_manage_held_automod_message_body("mod-1", "msg-1", true),
            json!({
                "user_id": "mod-1",
                "msg_id": "msg-1",
                "action": "ALLOW",
            })
        );
        assert_eq!(
            build_manage_held_automod_message_body("mod-1", "msg-2", false),
            json!({
                "user_id": "mod-1",
                "msg_id": "msg-2",
                "action": "DENY",
            })
        );
    }
}
