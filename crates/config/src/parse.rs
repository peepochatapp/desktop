use std::collections::HashSet;

use peepochat_model::normalize_login;
use serde_json::{Map, Value};

use crate::fonts::migrate_chat_font_family_input;
use crate::nicknames::{NICKNAME_MAX_LENGTH, is_valid_nickname, is_valid_twitch_login};
use crate::quick_actions::normalize_message_quick_action_order_value;
use crate::sidebar_order::normalize_sidebar_order;
use crate::split_layout::{
    ChatSplitLayoutChild, ChatSplitLayoutNode, SplitLayoutDirection, normalize_split_layout,
};
use crate::{
    AppConfig, CHAT_EMOTE_SCALE_MAX, CHAT_EMOTE_SCALE_MIN, CHAT_FONT_FAMILY_MAX_LENGTH,
    CHAT_FONT_SIZE_MAX, CHAT_FONT_SIZE_MIN, ChatBadgesConfig, ChatConfig, ChatEmotesConfig,
    ChatLayoutConfig, ChatModesVisibility, ChatSplit, ChatStreamInfoConfig, ConfigError,
    DeletedMessagesBehavior, GifMessageAppearance, HIGHLIGHT_PING_PATTERN_MAX_LENGTH,
    HighlightPingRule, HighlightsConfig, LIVE_MESSAGES_PER_CHANNEL_MAX,
    LIVE_MESSAGES_PER_CHANNEL_MIN, MessageQuickActionsConfig, MessageTimestampFormat,
    NicknameEntry, NicknamesConfig, PEEPOCHAT_SCHEMA_VERSION, PLAYER_DESKTOP_SIZE_MAX,
    PLAYER_DESKTOP_SIZE_MIN, PlayerConfig, PlayerMode, PlayerMultiAudio, TwitchAccount,
    TwitchChannel, TwitchConfig, UserCardConfig, create_default_config, create_twitch_channel,
    normalize_split_channels, now_iso_string,
};

pub(crate) struct ParsedEnvelope<'a> {
    pub app_version: &'a str,
    pub exported_at: &'a str,
    pub data: &'a Value,
    pub embedded_sounds: Option<&'a [Value]>,
    pub tts: Option<&'a Value>,
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn json_as_i64_exact(value: &Value) -> Option<i64> {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    let n = value.as_number()?;
    if let Some(i) = n.as_i64() {
        return Some(i);
    }
    if let Some(u) = n.as_u64() {
        return i64::try_from(u).ok();
    }
    let f = n.as_f64()?;
    if f.is_finite() && f.fract() == 0.0 && f >= (i64::MIN as f64) && f < TWO_POW_63 {
        return Some(f as i64);
    }
    None
}

fn parse_bool(obj: &Map<String, Value>, key: &str, default: bool) -> bool {
    obj.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn parse_u32_range(obj: &Map<String, Value>, key: &str, min: u32, max: u32, default: u32) -> u32 {
    obj.get(key)
        .and_then(json_as_i64_exact)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v >= min && v <= max)
        .unwrap_or(default)
}

fn parse_optional_string_strict(obj: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    match obj.get(key) {
        None => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        Some(_) => None,
    }
}

fn parse_nullable_bool_strict(obj: &Map<String, Value>, key: &str) -> Option<Option<bool>> {
    match obj.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(_) => None,
    }
}

fn parse_bool_strict_with_default(
    obj: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Option<bool> {
    match obj.get(key) {
        None => Some(default),
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => None,
    }
}

fn is_valid_envelope_tts(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if let Some(assignments) = obj.get("assignments")
        && !assignments.is_array()
    {
        return false;
    }
    if let Some(sound_effects) = obj.get("soundEffects")
        && !sound_effects.is_array()
    {
        return false;
    }
    true
}

pub(crate) fn parse_envelope(value: &Value) -> Option<ParsedEnvelope<'_>> {
    let obj = value.as_object()?;
    if obj.get("app")?.as_str()? != "peepochat" {
        return None;
    }
    let app_version = obj.get("appVersion")?.as_str()?;
    if app_version.is_empty() {
        return None;
    }
    let exported_at = obj.get("exportedAt")?.as_str()?;
    if exported_at.is_empty() {
        return None;
    }
    let schema_version = json_as_i64_exact(obj.get("schemaVersion")?)?;
    if schema_version <= 0 {
        return None;
    }

    let embedded_sounds = match obj.get("embeddedSounds") {
        None => None,
        Some(Value::Array(arr)) => Some(arr.as_slice()),
        Some(_) => return None,
    };

    let tts = obj.get("tts").filter(|v| is_valid_envelope_tts(v));
    let data = obj.get("data").unwrap_or(&Value::Null);

    Some(ParsedEnvelope {
        app_version,
        exported_at,
        data,
        embedded_sounds,
        tts,
    })
}

fn parse_split_layout_node(value: &Value) -> Option<ChatSplitLayoutNode> {
    let obj = value.as_object()?;
    match obj.get("type")?.as_str()? {
        "pane" => {
            let channel = obj.get("channel")?.as_str()?;
            Some(ChatSplitLayoutNode::Pane {
                channel: channel.to_string(),
            })
        }
        "split" => {
            let direction = match obj.get("direction")?.as_str()? {
                "row" => SplitLayoutDirection::Row,
                "column" => SplitLayoutDirection::Column,
                _ => return None,
            };
            let arr = obj.get("children")?.as_array()?;
            let mut children = Vec::with_capacity(arr.len());
            for item in arr {
                let item_obj = item.as_object()?;
                let node = parse_split_layout_node(item_obj.get("node")?)?;
                let size = item_obj.get("size")?.as_f64().filter(|n| n.is_finite())?;
                children.push(ChatSplitLayoutChild { node, size });
            }
            Some(ChatSplitLayoutNode::Split {
                direction,
                children,
            })
        }
        _ => None,
    }
}

fn parse_twitch_account(value: Option<&Value>) -> Option<TwitchAccount> {
    let obj = value?.as_object()?;
    let id = obj.get("id")?.as_str()?.to_string();
    let login = obj.get("login")?.as_str()?.to_string();
    let display_name = obj.get("displayName")?.as_str()?.to_string();
    let profile_image_url = obj
        .get("profileImageUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let banner_image_url = obj
        .get("bannerImageUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let access_token = obj
        .get("accessToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let client_id = obj
        .get("clientId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let scopes = obj
        .get("scopes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let access_token_expires_at = obj
        .get("accessTokenExpiresAt")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite());

    Some(TwitchAccount {
        id,
        login,
        display_name,
        profile_image_url,
        banner_image_url,
        access_token,
        client_id,
        scopes,
        access_token_expires_at,
    })
}

fn parse_twitch_channel(value: &Value) -> Option<TwitchChannel> {
    let obj = value.as_object()?;
    let login = obj.get("login")?.as_str()?.to_string();
    let display_name = parse_optional_string_strict(obj, "displayName")?;
    let profile_image_url = parse_optional_string_strict(obj, "profileImageUrl")?;
    let unread_indicator_enabled = parse_nullable_bool_strict(obj, "unreadIndicatorEnabled")?;
    let live_notifications_enabled = parse_nullable_bool_strict(obj, "liveNotificationsEnabled")?;

    Some(TwitchChannel {
        login,
        display_name,
        profile_image_url,
        unread_indicator_enabled,
        live_notifications_enabled,
    })
}

fn parse_twitch(value: Option<&Value>, defaults: TwitchConfig) -> TwitchConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    let account = parse_twitch_account(obj.get("account"));
    let channels = obj
        .get("channels")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_twitch_channel).collect())
        .unwrap_or(defaults.channels);
    let active_channel_login = obj
        .get("activeChannelLogin")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or(defaults.active_channel_login);

    TwitchConfig {
        account,
        channels,
        active_channel_login,
    }
}

fn parse_chat_emotes(value: Option<&Value>, defaults: ChatEmotesConfig) -> ChatEmotesConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    ChatEmotesConfig {
        bttv_enabled: parse_bool(obj, "bttvEnabled", defaults.bttv_enabled),
        ffz_enabled: parse_bool(obj, "ffzEnabled", defaults.ffz_enabled),
        seventv_enabled: parse_bool(obj, "seventvEnabled", defaults.seventv_enabled),
        show_unlisted_emotes: parse_bool(obj, "showUnlistedEmotes", defaults.show_unlisted_emotes),
        zero_width_emotes_enabled: parse_bool(
            obj,
            "zeroWidthEmotesEnabled",
            defaults.zero_width_emotes_enabled,
        ),
        live_emote_updates_enabled: parse_bool(
            obj,
            "liveEmoteUpdatesEnabled",
            defaults.live_emote_updates_enabled,
        ),
    }
}

fn parse_chat_badges(value: Option<&Value>, defaults: ChatBadgesConfig) -> ChatBadgesConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    ChatBadgesConfig {
        twitch_enabled: parse_bool(obj, "twitchEnabled", defaults.twitch_enabled),
        owo_member_enabled: parse_bool(obj, "owoMemberEnabled", defaults.owo_member_enabled),
    }
}

fn parse_message_quick_actions(
    value: Option<&Value>,
    defaults: MessageQuickActionsConfig,
) -> MessageQuickActionsConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    MessageQuickActionsConfig {
        copy_enabled: parse_bool(obj, "copyEnabled", defaults.copy_enabled),
        reply_enabled: parse_bool(obj, "replyEnabled", defaults.reply_enabled),
        delete_enabled: parse_bool(obj, "deleteEnabled", defaults.delete_enabled),
        timeout_enabled: parse_bool(obj, "timeoutEnabled", defaults.timeout_enabled),
        ban_enabled: parse_bool(obj, "banEnabled", defaults.ban_enabled),
        order: normalize_message_quick_action_order_value(obj.get("order")),
    }
}

fn parse_user_card(value: Option<&Value>, defaults: UserCardConfig) -> UserCardConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    UserCardConfig {
        info_cards_enabled: parse_bool(obj, "infoCardsEnabled", defaults.info_cards_enabled),
        recent_messages_enabled: parse_bool(
            obj,
            "recentMessagesEnabled",
            defaults.recent_messages_enabled,
        ),
        moderation_actions_enabled: parse_bool(
            obj,
            "moderationActionsEnabled",
            defaults.moderation_actions_enabled,
        ),
    }
}

fn parse_stream_info(
    value: Option<&Value>,
    defaults: ChatStreamInfoConfig,
) -> ChatStreamInfoConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    ChatStreamInfoConfig {
        viewer_count_enabled: parse_bool(obj, "viewerCountEnabled", defaults.viewer_count_enabled),
        title_enabled: parse_bool(obj, "titleEnabled", defaults.title_enabled),
        category_enabled: parse_bool(obj, "categoryEnabled", defaults.category_enabled),
        uptime_enabled: parse_bool(obj, "uptimeEnabled", defaults.uptime_enabled),
    }
}

fn parse_chat(value: Option<&Value>, defaults: ChatConfig) -> ChatConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    let message_timestamp_format = obj
        .get("messageTimestampFormat")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "system" => Some(MessageTimestampFormat::System),
            "24-hour" => Some(MessageTimestampFormat::TwentyFourHour),
            "12-hour" => Some(MessageTimestampFormat::TwelveHour),
            "12-hour-meridiem" => Some(MessageTimestampFormat::TwelveHourMeridiem),
            "none" => Some(MessageTimestampFormat::None),
            _ => None,
        })
        .unwrap_or(defaults.message_timestamp_format);

    let font_family = obj
        .get("fontFamily")
        .and_then(Value::as_str)
        .filter(|s| utf16_len(s) <= CHAT_FONT_FAMILY_MAX_LENGTH)
        .map(ToString::to_string)
        .unwrap_or(defaults.font_family);

    let deleted_messages_behavior = obj
        .get("deletedMessagesBehavior")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "remove" => Some(DeletedMessagesBehavior::Remove),
            "strikethrough" => Some(DeletedMessagesBehavior::Strikethrough),
            "show-on-hover" => Some(DeletedMessagesBehavior::ShowOnHover),
            _ => None,
        })
        .unwrap_or(defaults.deleted_messages_behavior);

    let gif_message_appearance = obj
        .get("gifMessageAppearance")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "display" => Some(GifMessageAppearance::Display),
            "links" => Some(GifMessageAppearance::Links),
            "disabled" => Some(GifMessageAppearance::Disabled),
            _ => None,
        })
        .unwrap_or(defaults.gif_message_appearance);

    let chat_modes_visibility = obj
        .get("chatModesVisibility")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "always" => Some(ChatModesVisibility::Always),
            "when-permitted" => Some(ChatModesVisibility::WhenPermitted),
            "hidden" => Some(ChatModesVisibility::Hidden),
            _ => None,
        })
        .unwrap_or(defaults.chat_modes_visibility);

    ChatConfig {
        message_timestamp_format,
        recent_messages_enabled: parse_bool(
            obj,
            "recentMessagesEnabled",
            defaults.recent_messages_enabled,
        ),
        keep_chat_views_mounted: parse_bool(
            obj,
            "keepChatViewsMounted",
            defaults.keep_chat_views_mounted,
        ),
        alternating_row_backgrounds: parse_bool(
            obj,
            "alternatingRowBackgrounds",
            defaults.alternating_row_backgrounds,
        ),
        message_separators: parse_bool(obj, "messageSeparators", defaults.message_separators),
        font_family,
        font_size_px: parse_u32_range(
            obj,
            "fontSizePx",
            CHAT_FONT_SIZE_MIN,
            CHAT_FONT_SIZE_MAX,
            defaults.font_size_px,
        ),
        emote_scale: parse_u32_range(
            obj,
            "emoteScale",
            CHAT_EMOTE_SCALE_MIN,
            CHAT_EMOTE_SCALE_MAX,
            defaults.emote_scale,
        ),
        link_emote_scale_to_font_size: parse_bool(
            obj,
            "linkEmoteScaleToFontSize",
            defaults.link_emote_scale_to_font_size,
        ),
        max_live_messages_per_channel: parse_u32_range(
            obj,
            "maxLiveMessagesPerChannel",
            LIVE_MESSAGES_PER_CHANNEL_MIN,
            LIVE_MESSAGES_PER_CHANNEL_MAX,
            defaults.max_live_messages_per_channel,
        ),
        message_quick_actions: parse_message_quick_actions(
            obj.get("messageQuickActions"),
            defaults.message_quick_actions,
        ),
        user_card: parse_user_card(obj.get("userCard"), defaults.user_card),
        deleted_messages_behavior,
        gif_message_appearance,
        chat_modes_visibility,
        clear_chat_when_instructed: parse_bool(
            obj,
            "clearChatWhenInstructed",
            defaults.clear_chat_when_instructed,
        ),
        hide_blocked_users: parse_bool(obj, "hideBlockedUsers", defaults.hide_blocked_users),
        show_suspicious_activity: parse_bool(
            obj,
            "showSuspiciousActivity",
            defaults.show_suspicious_activity,
        ),
        emotes: parse_chat_emotes(obj.get("emotes"), defaults.emotes),
        badges: parse_chat_badges(obj.get("badges"), defaults.badges),
        stream_info: parse_stream_info(obj.get("streamInfo"), defaults.stream_info),
    }
}

fn parse_chat_split(value: &Value) -> Option<ChatSplit> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    if id.is_empty() {
        return None;
    }
    let channels_arr = obj.get("channels")?.as_array()?;
    let channels: Vec<String> = channels_arr
        .iter()
        .filter_map(|item| item.as_str().map(ToString::to_string))
        .collect();
    let unread_indicator_enabled = parse_nullable_bool_strict(obj, "unreadIndicatorEnabled")?;
    let live_notifications_enabled = parse_nullable_bool_strict(obj, "liveNotificationsEnabled")?;
    let layout = obj.get("layout").and_then(parse_split_layout_node);

    Some(ChatSplit {
        id: id.to_string(),
        channels,
        unread_indicator_enabled,
        live_notifications_enabled,
        layout,
    })
}

fn parse_layout(value: Option<&Value>, defaults: ChatLayoutConfig) -> ChatLayoutConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };
    let Some(splits_arr) = obj.get("splits").and_then(Value::as_array) else {
        return defaults;
    };

    let active_split_id = obj
        .get("activeSplitId")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let splits = splits_arr.iter().filter_map(parse_chat_split).collect();
    let sidebar_order = obj
        .get("sidebarOrder")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    ChatLayoutConfig {
        active_split_id,
        splits,
        sidebar_order,
    }
}

fn parse_nickname_entry(value: &Value) -> Option<NicknameEntry> {
    let obj = value.as_object()?;
    let login = obj.get("login")?.as_str()?;
    if login.is_empty() || !is_valid_twitch_login(login) {
        return None;
    }
    let nickname = obj.get("nickname")?.as_str()?;
    if utf16_len(nickname) > NICKNAME_MAX_LENGTH || !is_valid_nickname(nickname) {
        return None;
    }
    Some(NicknameEntry {
        login: login.to_string(),
        nickname: nickname.to_string(),
    })
}

fn parse_nicknames(value: Option<&Value>, defaults: NicknamesConfig) -> NicknamesConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    let entries = obj
        .get("entries")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_nickname_entry).collect())
        .unwrap_or(defaults.entries);

    NicknamesConfig { entries }
}

fn resolve_use_default_sounds(highlights: &Map<String, Value>) -> bool {
    if let Some(use_default) = highlights.get("useDefaultSounds").and_then(Value::as_bool) {
        return use_default;
    }

    let uses_custom_sounds = highlights.get("pingSoundUseDefault") == Some(&Value::Bool(false))
        || highlights.get("liveSoundUseDefault") == Some(&Value::Bool(false))
        || highlights.get("notificationSoundUseDefault") == Some(&Value::Bool(false))
        || highlights
            .get("pingSoundCustomId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        || highlights
            .get("liveSoundCustomId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        || highlights
            .get("notificationSoundCustomId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());

    !uses_custom_sounds
}

fn parse_highlight_ping_rule(value: &Value) -> Option<HighlightPingRule> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    if id.is_empty() {
        return None;
    }
    let pattern = obj.get("pattern")?.as_str()?;
    if utf16_len(pattern) > HIGHLIGHT_PING_PATTERN_MAX_LENGTH {
        return None;
    }
    let enabled = parse_bool_strict_with_default(obj, "enabled", true)?;
    let notify = parse_bool_strict_with_default(obj, "notify", true)?;

    Some(HighlightPingRule {
        id: id.to_string(),
        pattern: pattern.to_string(),
        enabled,
        notify,
    })
}

fn parse_highlights(value: Option<&Value>, defaults: HighlightsConfig) -> HighlightsConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    let use_default_sounds = resolve_use_default_sounds(obj);
    let ping_sound_custom_id = obj
        .get("pingSoundCustomId")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let live_sound_custom_id = obj
        .get("liveSoundCustomId")
        .and_then(Value::as_str)
        .or_else(|| obj.get("notificationSoundCustomId").and_then(Value::as_str))
        .map(ToString::to_string);
    let pings = obj
        .get("pings")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_highlight_ping_rule).collect())
        .unwrap_or(defaults.pings);

    HighlightsConfig {
        unread_indicators_enabled: parse_bool(
            obj,
            "unreadIndicatorsEnabled",
            defaults.unread_indicators_enabled,
        ),
        live_indicators_enabled: parse_bool(
            obj,
            "liveIndicatorsEnabled",
            defaults.live_indicators_enabled,
        ),
        live_push_notifications_enabled: parse_bool(
            obj,
            "livePushNotificationsEnabled",
            defaults.live_push_notifications_enabled,
        ),
        ping_push_notifications_enabled: parse_bool(
            obj,
            "pingPushNotificationsEnabled",
            defaults.ping_push_notifications_enabled,
        ),
        do_not_disturb_enabled: parse_bool(
            obj,
            "doNotDisturbEnabled",
            defaults.do_not_disturb_enabled,
        ),
        ping_on_username_mention: parse_bool(
            obj,
            "pingOnUsernameMention",
            defaults.ping_on_username_mention,
        ),
        highlight_pinged_messages: parse_bool(
            obj,
            "highlightPingedMessages",
            defaults.highlight_pinged_messages,
        ),
        use_default_sounds,
        ping_sound_custom_id,
        live_sound_custom_id,
        pings,
    }
}

fn parse_player(value: Option<&Value>, defaults: PlayerConfig) -> PlayerConfig {
    let Some(obj) = value.and_then(Value::as_object) else {
        return defaults;
    };

    let mode = obj
        .get("mode")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "multi" => Some(PlayerMode::Multi),
            "sidebar" => Some(PlayerMode::Sidebar),
            "classic" => Some(PlayerMode::Classic),
            _ => None,
        })
        .unwrap_or(defaults.mode);

    let multi_audio = obj
        .get("multiAudio")
        .and_then(Value::as_str)
        .and_then(|s| match s {
            "first" => Some(PlayerMultiAudio::First),
            "all" => Some(PlayerMultiAudio::All),
            "muted" => Some(PlayerMultiAudio::Muted),
            _ => None,
        })
        .unwrap_or(defaults.multi_audio);

    let desktop_size_percent = obj
        .get("desktopSizePercent")
        .and_then(Value::as_f64)
        .filter(|&n| {
            n.is_finite() && (PLAYER_DESKTOP_SIZE_MIN..=PLAYER_DESKTOP_SIZE_MAX).contains(&n)
        })
        .unwrap_or(defaults.desktop_size_percent);

    PlayerConfig {
        mode,
        multi_audio,
        background_playback_enabled: parse_bool(
            obj,
            "backgroundPlaybackEnabled",
            defaults.background_playback_enabled,
        ),
        hide_stream_info_enabled: parse_bool(
            obj,
            "hideStreamInfoEnabled",
            defaults.hide_stream_info_enabled,
        ),
        desktop_size_percent,
    }
}

fn parse_tts(value: Option<&Value>) -> Value {
    match value {
        Some(v) if v.is_object() => v.clone(),
        _ => Value::Object(Map::new()),
    }
}

pub fn parse_config_value(value: &Value) -> Result<AppConfig, ConfigError> {
    let mut current = value;
    while let Some(envelope) = parse_envelope(current) {
        current = envelope.data;
    }

    let Some(root) = current.as_object() else {
        return Err(ConfigError::InvalidConfig);
    };

    let defaults = create_default_config();
    let updated_at = root
        .get("updatedAt")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or(defaults.updated_at);

    let config = AppConfig {
        schema_version: PEEPOCHAT_SCHEMA_VERSION,
        updated_at,
        twitch: parse_twitch(root.get("twitch"), defaults.twitch),
        chat: parse_chat(root.get("chat"), defaults.chat),
        layout: parse_layout(root.get("layout"), defaults.layout),
        nicknames: parse_nicknames(root.get("nicknames"), defaults.nicknames),
        highlights: parse_highlights(root.get("highlights"), defaults.highlights),
        player: parse_player(root.get("player"), defaults.player),
        tts: parse_tts(root.get("tts")),
    };

    Ok(normalize_config(config))
}

pub fn parse_stored_config(raw: &str) -> Option<AppConfig> {
    if raw.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    parse_config_value(&parsed).ok()
}

pub fn normalize_config(mut config: AppConfig) -> AppConfig {
    config.twitch.active_channel_login = normalize_login(&config.twitch.active_channel_login);
    let mut seen_channel_logins = HashSet::new();
    config.twitch.channels.retain_mut(|channel| {
        channel.login = normalize_login(&channel.login);
        !channel.login.is_empty() && seen_channel_logins.insert(channel.login.clone())
    });
    if let Some(account) = &mut config.twitch.account {
        account.access_token_expires_at = account
            .access_token_expires_at
            .filter(|value| value.is_finite());
    }

    if !config.twitch.active_channel_login.is_empty()
        && !config
            .twitch
            .channels
            .iter()
            .any(|channel| channel.login == config.twitch.active_channel_login)
    {
        let active = config.twitch.active_channel_login.clone();
        config
            .twitch
            .channels
            .push(create_twitch_channel(&active, None, None));
    }

    let splits: Vec<ChatSplit> = config
        .layout
        .splits
        .into_iter()
        .filter_map(|split| {
            let id = split.id.trim().to_string();
            let channels = normalize_split_channels(&split.channels);
            if id.is_empty() || channels.len() < 2 {
                return None;
            }
            let layout = normalize_split_layout(split.layout.as_ref(), &channels);
            Some(ChatSplit {
                id,
                channels,
                unread_indicator_enabled: split.unread_indicator_enabled,
                live_notifications_enabled: split.live_notifications_enabled,
                layout,
            })
        })
        .collect();

    let active_split_id = config
        .layout
        .active_split_id
        .filter(|id| !id.is_empty() && splits.iter().any(|split| split.id == *id));

    config.layout.active_split_id = active_split_id;
    config.layout.splits = splits;
    let normalized_sidebar_order = normalize_sidebar_order(&config);
    config.layout.sidebar_order = normalized_sidebar_order;

    config.chat.font_family = migrate_chat_font_family_input(&config.chat.font_family);
    if config.chat.link_emote_scale_to_font_size {
        config.chat.emote_scale = config.chat.font_size_px;
    }

    let mut seen_nickname_logins = HashSet::new();
    let mut seen_nicknames = HashSet::new();
    config.nicknames.entries = config
        .nicknames
        .entries
        .into_iter()
        .filter_map(|entry| {
            let login = entry.login.trim().to_lowercase();
            let nickname = entry.nickname.trim().to_string();
            if login.is_empty() || nickname.is_empty() || seen_nickname_logins.contains(&login) {
                return None;
            }
            let lower_nickname = nickname.to_lowercase();
            if seen_nicknames.contains(&lower_nickname) {
                return None;
            }
            seen_nickname_logins.insert(login.clone());
            seen_nicknames.insert(lower_nickname);
            Some(NicknameEntry { login, nickname })
        })
        .collect();

    config.highlights.ping_sound_custom_id = config
        .highlights
        .ping_sound_custom_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    config.highlights.live_sound_custom_id = config
        .highlights
        .live_sound_custom_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    for rule in &mut config.highlights.pings {
        rule.id = rule.id.trim().to_string();
    }

    if !config.tts.is_object() {
        config.tts = Value::Object(Map::new());
    }

    if config.updated_at.is_empty() {
        config.updated_at = now_iso_string();
    }
    config.schema_version = PEEPOCHAT_SCHEMA_VERSION;

    config
}

pub fn serialize_config(config: &AppConfig) -> String {
    let normalized = normalize_config(config.clone());
    serde_json::to_string(&normalized).unwrap_or_default()
}
