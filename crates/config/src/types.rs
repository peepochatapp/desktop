use chrono::{NaiveTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::quick_actions::{MessageQuickActionId, create_default_message_quick_action_order};
use crate::split_layout::ChatSplitLayoutNode;

pub const PEEPOCHAT_SCHEMA_VERSION: u32 = 1;

pub const LIVE_MESSAGES_PER_CHANNEL_MIN: u32 = 20;
pub const LIVE_MESSAGES_PER_CHANNEL_MAX: u32 = 500;
pub const LIVE_MESSAGES_PER_CHANNEL_DEFAULT: u32 = 60;
pub const CHAT_FONT_SIZE_MIN: u32 = 10;
pub const CHAT_FONT_SIZE_MAX: u32 = 24;
pub const CHAT_FONT_SIZE_DEFAULT: u32 = 13;
pub const CHAT_EMOTE_SCALE_MIN: u32 = 10;
pub const CHAT_EMOTE_SCALE_MAX: u32 = 24;
pub const CHAT_EMOTE_SCALE_DEFAULT: u32 = 13;
pub const PLAYER_DESKTOP_SIZE_MIN: f64 = 1.0;
pub const PLAYER_DESKTOP_SIZE_MAX: f64 = 99.0;
pub const PLAYER_DESKTOP_SIZE_DEFAULT: f64 = PLAYER_DESKTOP_SIZE_MAX;
pub const PLAYER_CHAT_MIN_WIDTH_PX: u32 = 340;
pub const CHAT_FONT_FAMILY_MAX_LENGTH: usize = 200;
pub const HIGHLIGHT_PING_PATTERN_MAX_LENGTH: usize = 500;

pub(crate) fn now_iso_string() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) mod js_f64 {
    use serde::Serializer;

    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        if !value.is_finite() {
            return serializer.serialize_none();
        }
        if *value == 0.0 {
            return serializer.serialize_i64(0);
        }
        if value.fract() == 0.0 && *value >= (i64::MIN as f64) && *value < TWO_POW_63 {
            return serializer.serialize_i64(*value as i64);
        }
        serializer.serialize_f64(*value)
    }

    pub mod option {
        use serde::Serializer;

        pub fn serialize<S: Serializer>(
            value: &Option<f64>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(v) => super::serialize(v, serializer),
                None => serializer.serialize_none(),
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Failed to parse JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("This file isn't a Peepochat backup.")]
    InvalidBackupSource,
    #[error("Failed to parse saved config")]
    InvalidConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClockFormat {
    #[default]
    TwentyFourHour,
    TwelveHour,
    TwelveHourMeridiem,
}

impl ClockFormat {
    pub fn format(self, time: NaiveTime) -> String {
        let pattern = match self {
            Self::TwentyFourHour => "%H:%M",
            Self::TwelveHour => "%-I:%M",
            Self::TwelveHourMeridiem => "%-I:%M %p",
        };
        time.format(pattern).to_string()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MessageTimestampFormat {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "24-hour")]
    TwentyFourHour,
    #[serde(rename = "12-hour")]
    TwelveHour,
    #[serde(rename = "12-hour-meridiem")]
    TwelveHourMeridiem,
    #[serde(rename = "none")]
    None,
}

impl MessageTimestampFormat {
    pub fn for_messages(self, system: ClockFormat) -> Option<ClockFormat> {
        match self {
            Self::System => Some(system),
            Self::TwentyFourHour => Some(ClockFormat::TwentyFourHour),
            Self::TwelveHour => Some(ClockFormat::TwelveHour),
            Self::TwelveHourMeridiem => Some(ClockFormat::TwelveHourMeridiem),
            Self::None => None,
        }
    }

    pub fn or_system(self, system: ClockFormat) -> ClockFormat {
        self.for_messages(system).unwrap_or(system)
    }

    pub(crate) fn without_system(self, system: ClockFormat) -> Self {
        match self.for_messages(system) {
            Some(ClockFormat::TwentyFourHour) => Self::TwentyFourHour,
            Some(ClockFormat::TwelveHour) => Self::TwelveHour,
            Some(ClockFormat::TwelveHourMeridiem) => Self::TwelveHourMeridiem,
            None => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEmotesConfig {
    pub bttv_enabled: bool,
    pub ffz_enabled: bool,
    pub seventv_enabled: bool,
    pub show_unlisted_emotes: bool,
    pub zero_width_emotes_enabled: bool,
    pub live_emote_updates_enabled: bool,
}

impl Default for ChatEmotesConfig {
    fn default() -> Self {
        Self {
            bttv_enabled: true,
            ffz_enabled: true,
            seventv_enabled: true,
            show_unlisted_emotes: true,
            zero_width_emotes_enabled: true,
            live_emote_updates_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBadgesConfig {
    pub twitch_enabled: bool,
    pub owo_member_enabled: bool,
}

impl Default for ChatBadgesConfig {
    fn default() -> Self {
        Self {
            twitch_enabled: true,
            owo_member_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageQuickActionsConfig {
    pub copy_enabled: bool,
    pub reply_enabled: bool,
    pub delete_enabled: bool,
    pub timeout_enabled: bool,
    pub ban_enabled: bool,
    pub order: Vec<MessageQuickActionId>,
}

impl Default for MessageQuickActionsConfig {
    fn default() -> Self {
        Self {
            copy_enabled: true,
            reply_enabled: true,
            delete_enabled: true,
            timeout_enabled: false,
            ban_enabled: false,
            order: create_default_message_quick_action_order(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCardConfig {
    pub info_cards_enabled: bool,
    pub recent_messages_enabled: bool,
    pub moderation_actions_enabled: bool,
}

impl Default for UserCardConfig {
    fn default() -> Self {
        Self {
            info_cards_enabled: true,
            recent_messages_enabled: true,
            moderation_actions_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeletedMessagesBehavior {
    Remove,
    #[default]
    Strikethrough,
    ShowOnHover,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GifMessageAppearance {
    #[default]
    Display,
    Links,
    Disabled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatModesVisibility {
    Always,
    #[default]
    WhenPermitted,
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamInfoConfig {
    pub viewer_count_enabled: bool,
    pub title_enabled: bool,
    pub category_enabled: bool,
    pub uptime_enabled: bool,
}

impl Default for ChatStreamInfoConfig {
    fn default() -> Self {
        Self {
            viewer_count_enabled: true,
            title_enabled: true,
            category_enabled: false,
            uptime_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatConfig {
    pub message_timestamp_format: MessageTimestampFormat,
    pub recent_messages_enabled: bool,
    pub keep_chat_views_mounted: bool,
    pub alternating_row_backgrounds: bool,
    pub message_separators: bool,
    pub font_family: String,
    pub font_size_px: u32,
    pub emote_scale: u32,
    pub link_emote_scale_to_font_size: bool,
    pub max_live_messages_per_channel: u32,
    pub message_quick_actions: MessageQuickActionsConfig,
    pub user_card: UserCardConfig,
    pub deleted_messages_behavior: DeletedMessagesBehavior,
    pub gif_message_appearance: GifMessageAppearance,
    pub chat_modes_visibility: ChatModesVisibility,
    pub clear_chat_when_instructed: bool,
    pub hide_blocked_users: bool,
    pub show_suspicious_activity: bool,
    pub emotes: ChatEmotesConfig,
    pub badges: ChatBadgesConfig,
    pub stream_info: ChatStreamInfoConfig,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            message_timestamp_format: MessageTimestampFormat::System,
            recent_messages_enabled: true,
            keep_chat_views_mounted: true,
            alternating_row_backgrounds: false,
            message_separators: false,
            font_family: String::new(),
            font_size_px: CHAT_FONT_SIZE_DEFAULT,
            emote_scale: CHAT_EMOTE_SCALE_DEFAULT,
            link_emote_scale_to_font_size: true,
            max_live_messages_per_channel: LIVE_MESSAGES_PER_CHANNEL_DEFAULT,
            message_quick_actions: MessageQuickActionsConfig::default(),
            user_card: UserCardConfig::default(),
            deleted_messages_behavior: DeletedMessagesBehavior::Strikethrough,
            gif_message_appearance: GifMessageAppearance::Display,
            chat_modes_visibility: ChatModesVisibility::WhenPermitted,
            clear_chat_when_instructed: true,
            hide_blocked_users: true,
            show_suspicious_activity: true,
            emotes: ChatEmotesConfig::default(),
            badges: ChatBadgesConfig::default(),
            stream_info: ChatStreamInfoConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightPingRule {
    pub id: String,
    pub pattern: String,
    pub enabled: bool,
    pub notify: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightsConfig {
    pub unread_indicators_enabled: bool,
    pub live_indicators_enabled: bool,
    pub live_push_notifications_enabled: bool,
    pub ping_push_notifications_enabled: bool,
    pub do_not_disturb_enabled: bool,
    pub ping_on_username_mention: bool,
    pub highlight_pinged_messages: bool,
    pub use_default_sounds: bool,
    pub ping_sound_custom_id: Option<String>,
    pub live_sound_custom_id: Option<String>,
    pub pings: Vec<HighlightPingRule>,
}

impl Default for HighlightsConfig {
    fn default() -> Self {
        Self {
            unread_indicators_enabled: true,
            live_indicators_enabled: true,
            live_push_notifications_enabled: false,
            ping_push_notifications_enabled: true,
            do_not_disturb_enabled: false,
            ping_on_username_mention: true,
            highlight_pinged_messages: true,
            use_default_sounds: true,
            ping_sound_custom_id: None,
            live_sound_custom_id: None,
            pings: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerMode {
    #[default]
    Multi,
    Sidebar,
    Classic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerMultiAudio {
    #[default]
    First,
    All,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerConfig {
    pub mode: PlayerMode,
    pub multi_audio: PlayerMultiAudio,
    pub background_playback_enabled: bool,
    pub hide_stream_info_enabled: bool,
    #[serde(serialize_with = "crate::js_f64::serialize")]
    pub desktop_size_percent: f64,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            mode: PlayerMode::Multi,
            multi_audio: PlayerMultiAudio::First,
            background_playback_enabled: true,
            hide_stream_info_enabled: false,
            desktop_size_percent: PLAYER_DESKTOP_SIZE_DEFAULT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NicknameEntry {
    pub login: String,
    pub nickname: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NicknamesConfig {
    pub entries: Vec<NicknameEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSplit {
    pub id: String,
    pub channels: Vec<String>,
    pub unread_indicator_enabled: Option<bool>,
    pub live_notifications_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<ChatSplitLayoutNode>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLayoutConfig {
    pub active_split_id: Option<String>,
    pub splits: Vec<ChatSplit>,
    pub sidebar_order: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitchAccount {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
    pub banner_image_url: String,
    pub access_token: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::js_f64::option::serialize"
    )]
    pub access_token_expires_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitchChannel {
    pub login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_image_url: Option<String>,
    pub unread_indicator_enabled: Option<bool>,
    pub live_notifications_enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitchConfig {
    pub account: Option<TwitchAccount>,
    pub channels: Vec<TwitchChannel>,
    pub active_channel_login: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub schema_version: u32,
    pub updated_at: String,
    pub twitch: TwitchConfig,
    pub chat: ChatConfig,
    pub layout: ChatLayoutConfig,
    pub nicknames: NicknamesConfig,
    pub highlights: HighlightsConfig,
    pub player: PlayerConfig,
    pub tts: Value,
}

impl Default for AppConfig {
    fn default() -> Self {
        create_default_config()
    }
}

pub fn create_default_config() -> AppConfig {
    AppConfig {
        schema_version: PEEPOCHAT_SCHEMA_VERSION,
        updated_at: now_iso_string(),
        twitch: TwitchConfig::default(),
        chat: ChatConfig::default(),
        layout: ChatLayoutConfig::default(),
        nicknames: NicknamesConfig::default(),
        highlights: HighlightsConfig::default(),
        player: PlayerConfig::default(),
        tts: Value::Object(Map::new()),
    }
}
