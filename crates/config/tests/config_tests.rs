use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tempfile::tempdir;

use chrono::TimeZone;
use peepochat_config::{
    AppConfig, BackupExtras, BackupPreview, BackupPreviewSidebarItem, BackupSound,
    ChatModesVisibility, ChatSplit, ChatSplitLayoutChild, ChatSplitLayoutNode, ClockFormat,
    ConfigError, ConfigStore, HighlightPingRule, MessageQuickActionId, MessageTimestampFormat,
    MessageUrlMatch, NicknameEntry, PEEPOCHAT_SCHEMA_VERSION, PlayerMode, PlayerMultiAudio,
    SplitLayoutDirection, TwitchAccount, TwitchChannel, active_channel_login, active_split,
    active_split_channels, channels_used_in_splits, create_chat_split, create_default_config,
    create_split_id, create_twitch_channel, export_config_backup, find_message_urls,
    find_split_by_channels, find_split_containing_channel, format_backup_date, format_backup_meta,
    has_account, import_config_backup, is_live_notifications_enabled_for_channel,
    is_live_notifications_enabled_for_split, is_logged_out_with_saved_setup, is_split_view_active,
    is_unread_indicator_enabled_for_channel, is_unread_indicator_enabled_for_split,
    merge_restored_config, needs_onboarding_for_config, parse_backup_payload, parse_backup_preview,
    parse_config_value, parse_stored_config, serialize_config, split_channels_key,
};

fn sample_account() -> TwitchAccount {
    TwitchAccount {
        id: "1001".into(),
        login: "viewer".into(),
        display_name: "Viewer".into(),
        profile_image_url: "https://example.com/p.png".into(),
        banner_image_url: String::new(),
        access_token: "token-abc".into(),
        client_id: "client-xyz".into(),
        scopes: vec!["chat:read".into(), "chat:edit".into()],
        access_token_expires_at: None,
    }
}

fn load(input: Value) -> AppConfig {
    import_config_backup(&serde_json::to_string(&input).unwrap()).expect("valid config")
}

fn custom_config() -> AppConfig {
    load(json!({
        "updatedAt": "2026-02-01T00:00:00.000Z",
        "twitch": {
            "account": sample_account(),
            "channels": [
                {
                    "login": "alpha",
                    "displayName": "Alpha",
                    "liveNotificationsEnabled": true,
                },
                { "login": "beta" },
                { "login": "gamma", "unreadIndicatorEnabled": false },
            ],
            "activeChannelLogin": "alpha",
        },
        "chat": {
            "messageTimestampFormat": "12-hour",
            "fontFamily": "Inter",
            "fontSizePx": 16,
            "linkEmoteScaleToFontSize": false,
            "emoteScale": 20,
            "maxLiveMessagesPerChannel": 200,
            "deletedMessagesBehavior": "remove",
            "emotes": { "bttvEnabled": false },
            "badges": { "owoMemberEnabled": false },
            "messageQuickActions": {
                "banEnabled": true,
                "order": ["ban", "copy", "reply", "delete", "timeout"],
            },
            "userCard": { "moderationActionsEnabled": false },
            "streamInfo": { "categoryEnabled": true },
        },
        "layout": {
            "activeSplitId": "split-1",
            "splits": [{ "id": "split-1", "channels": ["beta", "gamma"] }],
            "sidebarOrder": ["channel:alpha", "split:split-1"],
        },
        "nicknames": { "entries": [{ "login": "someone", "nickname": "Buddy" }] },
        "highlights": {
            "doNotDisturbEnabled": true,
            "useDefaultSounds": false,
            "pings": [{ "id": "ping-1", "pattern": "hello", "notify": false }],
        },
        "player": { "mode": "sidebar", "multiAudio": "all", "desktopSizePercent": 60 },
        "tts": {
            "textTemplate": "{user}: {message}",
            "maxQueueSize": 25,
            "blockedUsers": ["nightbot"],
        },
    }))
}

#[test]
fn empty_object_loads_as_defaults() {
    let loaded = load(json!({}));
    let mut defaults = create_default_config();
    defaults.updated_at = loaded.updated_at.clone();
    assert_eq!(loaded, defaults);
}

#[test]
fn fills_missing_sections_and_fields_with_defaults_while_keeping_saved_values() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "alpha" }],
            "activeChannelLogin": "alpha",
        },
        "chat": { "fontSizePx": 18, "emotes": { "ffzEnabled": false } },
    }));
    let defaults = create_default_config();

    assert_eq!(config.schema_version, PEEPOCHAT_SCHEMA_VERSION);
    assert!(config.updated_at.ends_with('Z'));
    assert_eq!(config.chat.font_size_px, 18);
    assert_eq!(config.chat.emote_scale, 18);
    let mut expected_emotes = defaults.chat.emotes.clone();
    expected_emotes.ffz_enabled = false;
    assert_eq!(config.chat.emotes, expected_emotes);
    assert_eq!(config.chat.stream_info, defaults.chat.stream_info);
    assert_eq!(config.highlights, defaults.highlights);
    assert_eq!(config.player, defaults.player);
    assert_eq!(config.nicknames.entries, Vec::new());
    assert_eq!(config.tts, json!({}));
    assert_eq!(
        config.twitch.channels,
        vec![TwitchChannel {
            login: "alpha".into(),
            display_name: None,
            profile_image_url: None,
            unread_indicator_enabled: None,
            live_notifications_enabled: None,
        }]
    );
}

#[test]
fn repairs_invalid_values_field_by_field_without_discarding_rest() {
    let config = load(json!({
        "twitch": {
            "account": sample_account(),
            "channels": [{ "login": "alpha" }],
            "activeChannelLogin": "alpha",
        },
        "chat": {
            "fontSizePx": 999,
            "maxLiveMessagesPerChannel": "lots",
            "messageTimestampFormat": "sundial",
            "emotes": { "bttvEnabled": "no", "seventvEnabled": false },
            "recentMessagesEnabled": false,
        },
        "highlights": {
            "doNotDisturbEnabled": "yes",
            "livePushNotificationsEnabled": true,
        },
        "player": { "mode": "theatre", "multiAudio": "muted" },
    }));
    let defaults = create_default_config();

    assert_eq!(config.twitch.account, Some(sample_account()));
    assert_eq!(config.chat.font_size_px, defaults.chat.font_size_px);
    assert_eq!(
        config.chat.max_live_messages_per_channel,
        defaults.chat.max_live_messages_per_channel
    );
    assert_eq!(
        config.chat.message_timestamp_format,
        MessageTimestampFormat::System
    );
    assert!(config.chat.emotes.bttv_enabled);
    assert!(!config.chat.emotes.seventv_enabled);
    assert!(!config.chat.recent_messages_enabled);
    assert!(!config.highlights.do_not_disturb_enabled);
    assert!(config.highlights.live_push_notifications_enabled);
    assert_eq!(config.player.mode, PlayerMode::Multi);
    assert_eq!(config.player.multi_audio, PlayerMultiAudio::Muted);
}

#[test]
fn rejects_non_integer_and_out_of_range_numbers_falling_back_to_defaults() {
    let defaults = create_default_config();
    let config = load(json!({
        "chat": {
            "fontSizePx": 15.5,
            "emoteScale": 12.25,
            "linkEmoteScaleToFontSize": false,
            "maxLiveMessagesPerChannel": 19,
        },
        "player": {
            "desktopSizePercent": 0.5,
        },
    }));

    assert_eq!(config.chat.font_size_px, defaults.chat.font_size_px);
    assert_eq!(config.chat.emote_scale, defaults.chat.emote_scale);
    assert_eq!(
        config.chat.max_live_messages_per_channel,
        defaults.chat.max_live_messages_per_channel
    );
    assert_eq!(
        config.player.desktop_size_percent,
        defaults.player.desktop_size_percent
    );

    let fractional_player = load(json!({
        "chat": { "fontSizePx": 16.0 },
        "player": { "desktopSizePercent": 42.5 },
    }));
    assert_eq!(fractional_player.chat.font_size_px, 16);
    assert_eq!(fractional_player.player.desktop_size_percent, 42.5);
}

#[test]
fn replaces_wrongly_typed_sections_with_defaults() {
    let config = load(json!({
        "twitch": "nope",
        "chat": [],
        "layout": 42,
        "highlights": null,
        "player": "classic",
        "nicknames": "x",
        "tts": "garbage",
    }));
    let mut defaults = create_default_config();
    defaults.updated_at = config.updated_at.clone();
    assert_eq!(config, defaults);
}

#[test]
fn strips_unknown_fields_and_forces_current_schema_version() {
    let config = load(json!({
        "schemaVersion": 99,
        "somethingNew": { "nested": true },
        "chat": { "futureSetting": true },
    }));

    assert_eq!(config.schema_version, PEEPOCHAT_SCHEMA_VERSION);
    let serialized: Value = serde_json::from_str(&serialize_config(&config)).unwrap();
    assert!(serialized.get("somethingNew").is_none());
    assert!(serialized["chat"].get("futureSetting").is_none());
}

#[test]
fn migrates_legacy_default_font_family() {
    assert_eq!(
        load(json!({ "chat": { "fontFamily": "default" } }))
            .chat
            .font_family,
        ""
    );
    assert_eq!(
        load(json!({ "chat": { "fontFamily": "Comic Neue" } }))
            .chat
            .font_family,
        "Comic Neue"
    );
    assert_eq!(
        load(json!({ "chat": { "fontFamily": "a".repeat(201) } }))
            .chat
            .font_family,
        ""
    );
}

#[test]
fn only_links_emote_scale_to_font_size_when_enabled() {
    let linked = load(json!({ "chat": { "fontSizePx": 20, "emoteScale": 11 } }));
    assert_eq!(linked.chat.emote_scale, 20);

    let unlinked = load(json!({
        "chat": { "fontSizePx": 20, "emoteScale": 11, "linkEmoteScaleToFontSize": false }
    }));
    assert_eq!(unlinked.chat.emote_scale, 11);
}

#[test]
fn normalizes_channel_logins_drops_invalid_entries_and_adds_active_channel() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [
                { "login": " #Alpha " },
                { "login": 5 },
                "beta",
                { "login": "gamma", "unreadIndicatorEnabled": "yes" },
                { "login": "delta", "liveNotificationsEnabled": false },
            ],
            "activeChannelLogin": "#Omega",
        },
    }));

    assert_eq!(config.twitch.active_channel_login, "omega");
    assert_eq!(
        config.twitch.channels,
        vec![
            TwitchChannel {
                login: "alpha".into(),
                display_name: None,
                profile_image_url: None,
                unread_indicator_enabled: None,
                live_notifications_enabled: None,
            },
            TwitchChannel {
                login: "delta".into(),
                display_name: None,
                profile_image_url: None,
                unread_indicator_enabled: None,
                live_notifications_enabled: Some(false),
            },
            TwitchChannel {
                login: "omega".into(),
                display_name: None,
                profile_image_url: None,
                unread_indicator_enabled: None,
                live_notifications_enabled: None,
            },
        ]
    );
}

#[test]
fn coerces_malformed_account_credentials_instead_of_dropping_account() {
    let mut acc = serde_json::to_value(sample_account()).unwrap();
    acc["accessToken"] = json!(12345);
    acc["clientId"] = json!(null);
    acc["scopes"] = json!(["chat:read", 7, null, "chat:edit"]);
    acc["accessTokenExpiresAt"] = json!("tomorrow");

    let config = load(json!({
        "twitch": {
            "account": acc,
            "channels": [],
            "activeChannelLogin": "",
        },
    }));

    let mut expected = sample_account();
    expected.access_token = String::new();
    expected.client_id = String::new();
    expected.scopes = vec!["chat:read".into(), "chat:edit".into()];
    expected.access_token_expires_at = None;
    assert_eq!(config.twitch.account, Some(expected));
}

#[test]
fn tolerates_missing_or_malformed_account_image_urls() {
    let mut acc = serde_json::to_value(sample_account()).unwrap();
    acc.as_object_mut().unwrap().remove("bannerImageUrl");
    acc["profileImageUrl"] = Value::Null;

    let config = load(json!({
        "twitch": {
            "account": acc,
            "channels": [],
            "activeChannelLogin": "",
        },
    }));

    let mut expected = sample_account();
    expected.profile_image_url = String::new();
    expected.banner_image_url = String::new();
    assert_eq!(config.twitch.account, Some(expected));
}

#[test]
fn drops_unusable_account_and_keeps_everything_else() {
    for overrides in [
        json!({ "id": 1001 }),
        json!({ "login": null }),
        json!({ "displayName": ["Viewer"] }),
    ] {
        let mut acc = serde_json::to_value(sample_account()).unwrap();
        for (k, v) in overrides.as_object().unwrap() {
            if v.is_null() && k == "login" {
                acc.as_object_mut().unwrap().remove("login");
            } else {
                acc[k] = v.clone();
            }
        }
        let config = load(json!({
            "twitch": {
                "account": acc,
                "channels": [{ "login": "alpha" }],
                "activeChannelLogin": "alpha",
            },
            "chat": { "fontSizePx": 18 },
            "highlights": { "doNotDisturbEnabled": true },
        }));

        assert_eq!(config.twitch.account, None);
        let logins: Vec<&str> = config
            .twitch
            .channels
            .iter()
            .map(|c| c.login.as_str())
            .collect();
        assert_eq!(logins, vec!["alpha"]);
        assert_eq!(config.twitch.active_channel_login, "alpha");
        assert_eq!(config.chat.font_size_px, 18);
        assert!(config.highlights.do_not_disturb_enabled);
    }

    let non_object = load(json!({
        "twitch": {
            "account": "viewer",
            "channels": [{ "login": "alpha" }],
            "activeChannelLogin": "",
        },
    }));
    assert_eq!(non_object.twitch.account, None);
    assert_eq!(non_object.twitch.channels.len(), 1);
}

#[test]
fn keeps_finite_token_expiry_and_serializes_whole_numbers_as_integers() {
    let mut acc = sample_account();
    acc.access_token_expires_at = Some(1_800_000_000_000.0);
    let config = load(json!({
        "twitch": {
            "account": acc,
            "channels": [],
            "activeChannelLogin": "",
        },
    }));

    assert_eq!(
        config
            .twitch
            .account
            .as_ref()
            .and_then(|a| a.access_token_expires_at),
        Some(1_800_000_000_000.0)
    );
    let raw = serialize_config(&config);
    assert!(raw.contains("\"accessTokenExpiresAt\":1800000000000"));
    assert!(!raw.contains("1800000000000.0"));
}

#[test]
fn cleans_up_splits_and_active_split() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "x" }, { "login": "y" }, { "login": "z" }],
            "activeChannelLogin": "",
        },
        "layout": {
            "activeSplitId": "gone",
            "splits": [
                { "id": " keep ", "channels": ["#X", "y", "x", " "] },
                { "id": "solo", "channels": ["z"] },
                { "id": "", "channels": ["p", "q"] },
                { "channels": ["m", "n"] },
                5,
            ],
            "sidebarOrder": ["bogus", "channel:z", "channel:z", "split:solo"],
        },
    }));

    assert_eq!(config.layout.active_split_id, None);
    assert_eq!(config.layout.splits.len(), 1);
    assert_eq!(
        config.layout.splits[0],
        ChatSplit {
            id: "keep".into(),
            channels: vec!["x".into(), "y".into()],
            unread_indicator_enabled: None,
            live_notifications_enabled: None,
            layout: Some(ChatSplitLayoutNode::Split {
                direction: SplitLayoutDirection::Row,
                children: vec![
                    ChatSplitLayoutChild {
                        node: ChatSplitLayoutNode::Pane {
                            channel: "x".into(),
                        },
                        size: 50.0,
                    },
                    ChatSplitLayoutChild {
                        node: ChatSplitLayoutNode::Pane {
                            channel: "y".into(),
                        },
                        size: 50.0,
                    },
                ],
            }),
        }
    );
    assert_eq!(config.layout.sidebar_order, vec!["channel:z", "split:keep"]);
}

#[test]
fn keeps_split_with_invalid_layout_and_rebuilds_layout() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "x" }, { "login": "y" }],
            "activeChannelLogin": "",
        },
        "layout": {
            "activeSplitId": "a",
            "splits": [
                {
                    "id": "a",
                    "channels": ["x", "y"],
                    "liveNotificationsEnabled": true,
                    "layout": { "type": "bogus" },
                },
                {
                    "id": "b",
                    "channels": ["x", "y"],
                    "layout": {
                        "type": "split",
                        "direction": "column",
                        "children": [{ "node": { "type": "pane", "channel": "x" }, "size": "50" }],
                    },
                },
            ],
        },
    }));

    let rebuilt = ChatSplitLayoutNode::Split {
        direction: SplitLayoutDirection::Row,
        children: vec![
            ChatSplitLayoutChild {
                node: ChatSplitLayoutNode::Pane {
                    channel: "x".into(),
                },
                size: 50.0,
            },
            ChatSplitLayoutChild {
                node: ChatSplitLayoutNode::Pane {
                    channel: "y".into(),
                },
                size: 50.0,
            },
        ],
    };

    assert_eq!(config.layout.active_split_id.as_deref(), Some("a"));
    assert_eq!(
        config.layout.splits,
        vec![
            ChatSplit {
                id: "a".into(),
                channels: vec!["x".into(), "y".into()],
                unread_indicator_enabled: None,
                live_notifications_enabled: Some(true),
                layout: Some(rebuilt.clone()),
            },
            ChatSplit {
                id: "b".into(),
                channels: vec!["x".into(), "y".into()],
                unread_indicator_enabled: None,
                live_notifications_enabled: None,
                layout: Some(rebuilt),
            },
        ]
    );
}

#[test]
fn preserves_valid_active_split_and_custom_sidebar_order() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "a" }, { "login": "b" }, { "login": "c" }],
            "activeChannelLogin": "",
        },
        "layout": {
            "activeSplitId": "s1",
            "splits": [{ "id": "s1", "channels": ["b", "c"] }],
            "sidebarOrder": ["split:s1", "channel:a"],
        },
    }));

    assert_eq!(config.layout.active_split_id.as_deref(), Some("s1"));
    assert_eq!(config.layout.sidebar_order, vec!["split:s1", "channel:a"]);
}

#[test]
fn falls_back_to_default_layout_when_layout_not_object_with_splits() {
    let defaults = create_default_config();
    assert_eq!(
        load(json!({ "layout": { "splits": "nope" } })).layout,
        defaults.layout
    );
    assert_eq!(load(json!({ "layout": [] })).layout, defaults.layout);
}

#[test]
fn drops_invalid_and_duplicate_nicknames() {
    let config = load(json!({
        "nicknames": {
            "entries": [
                { "login": "Abc_user", "nickname": "First" },
                { "login": "abc_user", "nickname": "Second" },
                { "login": "other_user", "nickname": "first" },
                { "login": "x", "nickname": "TooShortLogin" },
                { "login": "valid_one", "nickname": "has space" },
                { "login": "valid_two", "nickname": "Okay_2" },
                "junk",
            ],
        },
    }));

    assert_eq!(
        config.nicknames.entries,
        vec![
            NicknameEntry {
                login: "abc_user".into(),
                nickname: "First".into(),
            },
            NicknameEntry {
                login: "valid_two".into(),
                nickname: "Okay_2".into(),
            },
        ]
    );
}

#[test]
fn drops_invalid_ping_rules_and_normalizes_rest() {
    let config = load(json!({
        "highlights": {
            "pings": [
                { "id": "", "pattern": "x" },
                { "id": " p1 ", "pattern": "hi" },
                null,
                { "id": "p2", "pattern": "a".repeat(501) },
                { "id": "p3", "pattern": "yo", "enabled": false, "notify": false },
            ],
        },
    }));

    assert_eq!(
        config.highlights.pings,
        vec![
            HighlightPingRule {
                id: "p1".into(),
                pattern: "hi".into(),
                enabled: true,
                notify: true,
            },
            HighlightPingRule {
                id: "p3".into(),
                pattern: "yo".into(),
                enabled: false,
                notify: false,
            },
        ]
    );
}

#[test]
fn trims_custom_sound_ids_and_treats_blank_as_unset() {
    let config = load(json!({
        "highlights": {
            "useDefaultSounds": false,
            "pingSoundCustomId": "  sound-1  ",
            "liveSoundCustomId": "   ",
        },
    }));

    assert!(!config.highlights.use_default_sounds);
    assert_eq!(
        config.highlights.ping_sound_custom_id.as_deref(),
        Some("sound-1")
    );
    assert_eq!(config.highlights.live_sound_custom_id, None);
}

#[test]
fn migrates_legacy_notification_sound_to_live_sound() {
    let config = load(json!({
        "highlights": { "notificationSoundCustomId": " s2 " },
    }));

    assert_eq!(
        config.highlights.live_sound_custom_id.as_deref(),
        Some("s2")
    );
    assert!(!config.highlights.use_default_sounds);
    let serialized: Value = serde_json::from_str(&serialize_config(&config)).unwrap();
    assert!(
        serialized["highlights"]
            .get("notificationSoundCustomId")
            .is_none()
    );
}

#[test]
fn prefers_current_live_sound_over_legacy_notification_sound() {
    let config = load(json!({
        "highlights": {
            "useDefaultSounds": false,
            "liveSoundCustomId": "live",
            "notificationSoundCustomId": "legacy",
        },
    }));

    assert_eq!(
        config.highlights.live_sound_custom_id.as_deref(),
        Some("live")
    );
}

#[test]
fn derives_use_default_sounds_from_legacy_sound_settings() {
    let cases = [
        (json!({ "pingSoundCustomId": "s1" }), false),
        (json!({ "liveSoundCustomId": "s1" }), false),
        (json!({ "pingSoundUseDefault": false }), false),
        (json!({ "liveSoundUseDefault": false }), false),
        (json!({ "notificationSoundUseDefault": false }), false),
        (
            json!({ "pingSoundUseDefault": true, "pingSoundCustomId": "  " }),
            true,
        ),
        (
            json!({ "useDefaultSounds": true, "pingSoundCustomId": "s1" }),
            true,
        ),
    ];

    for (highlights, expected) in cases {
        assert_eq!(
            load(json!({ "highlights": highlights }))
                .highlights
                .use_default_sounds,
            expected
        );
    }
}

#[test]
fn migrated_legacy_sound_settings_survive_save_and_reload() {
    let dir = tempdir().unwrap();
    let store = ConfigStore::new(dir.path().to_path_buf());
    std::fs::write(
        store.primary_path(),
        serde_json::to_string(&json!({
            "highlights": {
                "pingSoundCustomId": "s1",
                "notificationSoundCustomId": "s2",
            },
        }))
        .unwrap(),
    )
    .unwrap();

    let loaded = store.load();
    store.save(&loaded).unwrap();
    let reloaded = store.load();
    assert!(!reloaded.highlights.use_default_sounds);
    assert_eq!(
        reloaded.highlights.ping_sound_custom_id.as_deref(),
        Some("s1")
    );
    assert_eq!(
        reloaded.highlights.live_sound_custom_id.as_deref(),
        Some("s2")
    );
}

#[test]
fn chat_modes_visibility_default_for_new_and_partial_configs() {
    assert_eq!(
        create_default_config().chat.chat_modes_visibility,
        ChatModesVisibility::WhenPermitted
    );
    assert_eq!(
        load(json!({ "chat": {} })).chat.chat_modes_visibility,
        ChatModesVisibility::WhenPermitted
    );
    assert_eq!(
        load(json!({ "chat": { "chatModesVisibility": "sometimes" } }))
            .chat
            .chat_modes_visibility,
        ChatModesVisibility::WhenPermitted
    );
    assert_eq!(
        load(json!({ "chat": { "chatModesVisibility": "always" } }))
            .chat
            .chat_modes_visibility,
        ChatModesVisibility::Always
    );
}

#[test]
fn keeps_saved_quick_action_order_and_repairs_malformed_one() {
    let defaults = create_default_config();
    assert_eq!(
        load(json!({ "chat": {} })).chat.message_quick_actions.order,
        defaults.chat.message_quick_actions.order
    );

    let mut expected = defaults.chat.message_quick_actions.clone();
    expected.copy_enabled = false;
    assert_eq!(
        load(json!({ "chat": { "messageQuickActions": { "copyEnabled": false } } }))
            .chat
            .message_quick_actions,
        expected
    );

    assert_eq!(
        load(json!({
            "chat": {
                "messageQuickActions": {
                    "order": ["ban", "timeout", "delete", "reply", "copy"],
                },
            },
        }))
        .chat
        .message_quick_actions
        .order,
        vec![
            MessageQuickActionId::Ban,
            MessageQuickActionId::Timeout,
            MessageQuickActionId::Delete,
            MessageQuickActionId::Reply,
            MessageQuickActionId::Copy,
        ]
    );

    assert_eq!(
        load(json!({
            "chat": {
                "messageQuickActions": { "order": ["reply", "pin", "reply", 7] },
            },
        }))
        .chat
        .message_quick_actions
        .order,
        vec![
            MessageQuickActionId::Reply,
            MessageQuickActionId::Copy,
            MessageQuickActionId::Delete,
            MessageQuickActionId::Timeout,
            MessageQuickActionId::Ban,
        ]
    );

    assert_eq!(
        load(json!({ "chat": { "messageQuickActions": { "order": "copy" } } }))
            .chat
            .message_quick_actions
            .order,
        defaults.chat.message_quick_actions.order
    );
}

#[test]
fn fills_and_repairs_user_card_section_settings() {
    let defaults = create_default_config();
    assert_eq!(
        load(json!({ "chat": {} })).chat.user_card,
        defaults.chat.user_card
    );
    let repaired = load(json!({
        "chat": {
            "userCard": { "recentMessagesEnabled": false, "infoCardsEnabled": "no" },
        },
    }))
    .chat
    .user_card;
    assert!(repaired.info_cards_enabled);
    assert!(!repaired.recent_messages_enabled);
    assert!(repaired.moderation_actions_enabled);

    assert_eq!(
        load(json!({ "chat": { "userCard": [] } })).chat.user_card,
        defaults.chat.user_card
    );
}

#[test]
fn preserves_opaque_tts_object_verbatim() {
    let tts_obj = json!({
        "textTemplate": "{user}: {message}",
        "maxQueueSize": 25,
        "blockedUsers": ["nightbot"],
        "customFutureField": { "enabled": true },
    });
    let config = load(json!({ "tts": tts_obj }));
    assert_eq!(config.tts, tts_obj);
}

#[test]
fn loading_is_idempotent() {
    let once = custom_config();
    let again = parse_config_value(&serde_json::to_value(&once).unwrap()).unwrap();
    assert_eq!(again, once);
}

#[test]
fn rejects_non_json_and_non_object_payloads() {
    assert!(matches!(
        import_config_backup("{nope"),
        Err(ConfigError::Json(_))
    ));
    for payload in ["5", "[]", "null", "\"text\""] {
        assert!(matches!(
            import_config_backup(payload),
            Err(ConfigError::InvalidConfig)
        ));
    }
    assert!(parse_stored_config("").is_none());
    assert!(parse_stored_config("{nope").is_none());
    assert!(parse_stored_config("[]").is_none());
}

#[test]
fn backup_export_envelope_carries_metadata_key_order_and_omits_credentials() {
    let mut config = custom_config();
    let mut acc = sample_account();
    acc.access_token = "super-secret-token".into();
    acc.client_id = "secret-client".into();
    acc.access_token_expires_at = Some(123.0);
    config.twitch.account = Some(acc);

    let payload = export_config_backup(
        &config,
        ClockFormat::TwentyFourHour,
        "1.2.3",
        &BackupExtras::default(),
    );

    assert!(!payload.contains("super-secret-token"));
    assert!(!payload.contains("secret-client"));
    assert!(!payload.contains("accessTokenExpiresAt"));

    let envelope: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(envelope["app"], "peepochat");
    assert_eq!(envelope["appVersion"], "1.2.3");
    assert!(envelope["exportedAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(envelope["schemaVersion"], PEEPOCHAT_SCHEMA_VERSION);
    assert!(envelope.get("embeddedSounds").is_none());
    assert_eq!(
        envelope["tts"],
        json!({ "assignments": [], "soundEffects": [] })
    );

    let top_keys: Vec<&str> = envelope
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        top_keys,
        vec![
            "app",
            "appVersion",
            "exportedAt",
            "schemaVersion",
            "data",
            "tts"
        ]
    );

    let data_keys: Vec<&str> = envelope["data"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        data_keys,
        vec![
            "schemaVersion",
            "updatedAt",
            "twitch",
            "chat",
            "layout",
            "nicknames",
            "highlights",
            "player",
            "tts",
        ]
    );
}

#[test]
fn backup_export_then_import_round_trips_every_setting_except_credentials() {
    let config = custom_config();
    let payload = export_config_backup(
        &config,
        ClockFormat::TwentyFourHour,
        "0.9.0",
        &BackupExtras::default(),
    );
    let result = parse_backup_payload(&payload).unwrap();

    assert!(result.exported_at.as_deref().unwrap().ends_with('Z'));
    assert_eq!(result.app_version.as_deref(), Some("0.9.0"));

    let mut expected = config;
    if let Some(acc) = &mut expected.twitch.account {
        acc.access_token = String::new();
        acc.client_id = String::new();
    }
    assert_eq!(result.config, expected);
}

#[test]
fn backup_round_trips_embedded_sounds_and_tts_extras() {
    let extras = BackupExtras {
        embedded_sounds: vec![json!({
            "id": "sound-ping",
            "name": "Ping",
            "mimeType": "audio/ogg",
            "data": "AQIDBA==",
        })],
        tts: Some(json!({
            "assignments": [{
                "userName": "chatter",
                "displayName": "Chatter",
                "voiceProfileId": "voice-2",
                "createdAt": "2026-01-01T00:00:00.000Z",
                "lastSeenAt": "2026-01-02T00:00:00.000Z",
            }],
            "soundEffects": [],
        })),
    };
    let mut config = custom_config();
    config.highlights.ping_sound_custom_id = Some("sound-ping".into());

    let exported = export_config_backup(&config, ClockFormat::TwentyFourHour, "1.0.0", &extras);
    let envelope: Value = serde_json::from_str(&exported).unwrap();
    let top_keys: Vec<&str> = envelope
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        top_keys,
        vec![
            "app",
            "appVersion",
            "exportedAt",
            "schemaVersion",
            "data",
            "embeddedSounds",
            "tts",
        ]
    );

    let parsed = parse_backup_payload(&exported).unwrap();
    assert_eq!(
        parsed.embedded_sounds,
        vec![BackupSound {
            id: "sound-ping".into(),
            name: "Ping".into(),
            mime_type: "audio/ogg".into(),
            data: "AQIDBA==".into(),
        }]
    );
    assert_eq!(parsed.extras, extras);
    assert_eq!(
        parsed.config.highlights.ping_sound_custom_id.as_deref(),
        Some("sound-ping")
    );
}

#[test]
fn backup_works_without_account_and_accepts_bare_config() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "a" }],
            "activeChannelLogin": "",
        },
    }));
    let restored = import_config_backup(&export_config_backup(
        &config,
        ClockFormat::TwentyFourHour,
        "1.0.0",
        &BackupExtras::default(),
    ))
    .unwrap();
    let mut expected = config.clone();
    expected.chat.message_timestamp_format = MessageTimestampFormat::TwentyFourHour;
    assert_eq!(restored, expected);

    let bare = parse_backup_payload(
        &serde_json::to_string(&json!({
            "twitch": {
                "account": null,
                "channels": [{ "login": "a" }],
                "activeChannelLogin": "",
            },
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(bare.exported_at, None);
    assert_eq!(bare.app_version, None);
    assert_eq!(bare.embedded_sounds, Vec::new());
    assert_eq!(bare.extras, BackupExtras::default());
    assert_eq!(bare.config.twitch.channels.len(), 1);
}

#[test]
fn backup_rejects_malformed_peepochat_envelopes() {
    for envelope in [
        json!({ "app": "peepochat", "appVersion": "", "exportedAt": "x", "schemaVersion": 1, "data": {} }),
        json!({ "app": "peepochat", "appVersion": "1", "exportedAt": "x", "schemaVersion": 0, "data": {} }),
        json!({ "app": "peepochat", "appVersion": "1", "exportedAt": "x", "schemaVersion": 1, "data": {}, "embeddedSounds": null }),
    ] {
        assert!(
            parse_backup_payload(&envelope.to_string()).is_err(),
            "{envelope}"
        );
    }
}

#[test]
fn backup_filters_malformed_embedded_sounds_and_ignores_malformed_tts() {
    let parsed = parse_backup_payload(
        &serde_json::to_string(&json!({
            "app": "peepochat",
            "appVersion": "1.0.0",
            "exportedAt": "2026-01-01T00:00:00.000Z",
            "schemaVersion": 1,
            "data": {},
            "embeddedSounds": [
                { "id": "ok", "name": "Ok", "mimeType": "audio/ogg", "data": "AQ==" },
                { "id": "no-data", "name": "x", "mimeType": "audio/ogg" },
                null,
                "sound",
            ],
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        parsed.embedded_sounds,
        vec![BackupSound {
            id: "ok".into(),
            name: "Ok".into(),
            mime_type: "audio/ogg".into(),
            data: "AQ==".into(),
        }]
    );

    let broken_tts = parse_backup_payload(
        &serde_json::to_string(&json!({
            "app": "peepochat",
            "appVersion": "1.0.0",
            "exportedAt": "2026-01-01T00:00:00.000Z",
            "schemaVersion": 1,
            "data": { "chat": { "fontSizePx": 15 } },
            "tts": "broken",
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(broken_tts.config.chat.font_size_px, 15);
    assert_eq!(broken_tts.extras.tts, None);
    assert_eq!(
        broken_tts.exported_at.as_deref(),
        Some("2026-01-01T00:00:00.000Z")
    );
}

#[test]
fn backup_preview_builds_summary() {
    let payload = export_config_backup(
        &custom_config(),
        ClockFormat::TwentyFourHour,
        "2.0.0",
        &BackupExtras::default(),
    );
    let preview = parse_backup_preview(&payload).unwrap();

    assert_eq!(
        preview,
        BackupPreview {
            exported_at: preview.exported_at.clone(),
            app_version: Some("2.0.0".into()),
            account_display_name: Some("Viewer".into()),
            account_login: Some("viewer".into()),
            channel_count: 3,
            sidebar_items: vec![
                BackupPreviewSidebarItem::Channel {
                    name: "Alpha".into()
                },
                BackupPreviewSidebarItem::Split {
                    names: vec!["beta".into(), "gamma".into()],
                },
            ],
            ping_rule_count: 1,
            embedded_sounds: Vec::new(),
        }
    );
    assert!(preview.exported_at.as_deref().unwrap().ends_with('Z'));
}

#[test]
fn backup_source_check_rejects_other_apps() {
    let err = parse_backup_payload(
        &serde_json::to_string(&json!({
            "app": "something-else",
            "data": {},
        }))
        .unwrap(),
    )
    .unwrap_err();
    assert!(matches!(err, ConfigError::InvalidBackupSource));
    assert_eq!(err.to_string(), "This file isn't a Peepochat backup.");
}

#[test]
fn merge_restored_config_cases() {
    let config = custom_config();
    let restored_from_export = import_config_backup(&export_config_backup(
        &config,
        ClockFormat::TwentyFourHour,
        "1.0.0",
        &BackupExtras::default(),
    ))
    .unwrap();
    assert_eq!(
        merge_restored_config(restored_from_export, &config, ""),
        config
    );

    let restored_no_account = load(json!({
        "twitch": {
            "account": null,
            "channels": [{ "login": "a" }],
            "activeChannelLogin": "",
        },
    }));
    let existing_with_account = load(json!({
        "twitch": { "account": sample_account(), "channels": [], "activeChannelLogin": "" },
    }));
    assert_eq!(
        merge_restored_config(restored_no_account.clone(), &existing_with_account, ""),
        restored_no_account
    );

    let restored_without_creds = || {
        let mut acc = sample_account();
        acc.access_token = String::new();
        acc.client_id = String::new();
        load(json!({
            "twitch": {
                "account": acc,
                "channels": [{ "login": "a" }],
                "activeChannelLogin": "",
            },
        }))
    };

    let merged_same = merge_restored_config(restored_without_creds(), &existing_with_account, "");
    assert_eq!(
        merged_same
            .twitch
            .account
            .as_ref()
            .map(|a| a.access_token.as_str()),
        Some("token-abc")
    );
    assert_eq!(
        merged_same
            .twitch
            .account
            .as_ref()
            .map(|a| a.client_id.as_str()),
        Some("client-xyz")
    );

    let mut other_acc = sample_account();
    other_acc.id = "other".into();
    let existing_other = load(json!({
        "twitch": { "account": other_acc, "channels": [], "activeChannelLogin": "" },
    }));
    let merged_other = merge_restored_config(restored_without_creds(), &existing_other, "");
    assert_eq!(merged_other.twitch.account, None);
    assert_eq!(merged_other.twitch.channels.len(), 1);

    let mut existing_scoped_acc = sample_account();
    existing_scoped_acc.scopes = vec![
        "chat:read".into(),
        "chat:edit".into(),
        "moderator:manage:banned_users".into(),
    ];
    existing_scoped_acc.access_token_expires_at = Some(1_800_000_000_000.0);
    let existing_scoped = load(json!({
        "twitch": { "account": existing_scoped_acc, "channels": [], "activeChannelLogin": "" },
    }));
    let mut restored_empty_scopes_acc = sample_account();
    restored_empty_scopes_acc.access_token = String::new();
    restored_empty_scopes_acc.client_id = String::new();
    restored_empty_scopes_acc.scopes = Vec::new();
    let restored_empty_scopes = load(json!({
        "twitch": {
            "account": restored_empty_scopes_acc,
            "channels": [{ "login": "a" }],
            "activeChannelLogin": "",
        },
    }));
    let merged_scoped = merge_restored_config(restored_empty_scopes, &existing_scoped, "");
    assert_eq!(merged_scoped.twitch.account, existing_scoped.twitch.account);

    let mut restored_token_acc = sample_account();
    restored_token_acc.access_token = "restored-token".into();
    restored_token_acc.client_id = "restored-client".into();
    restored_token_acc.scopes = vec!["chat:read".into()];
    restored_token_acc.access_token_expires_at = Some(1_700_000_000_000.0);
    let restored_with_token = load(json!({
        "twitch": { "account": restored_token_acc.clone(), "channels": [], "activeChannelLogin": "" },
    }));
    let merged_restored_token = merge_restored_config(restored_with_token, &existing_scoped, "");
    assert_eq!(
        merged_restored_token.twitch.account,
        Some(restored_token_acc)
    );

    let mut restored_env_acc = sample_account();
    restored_env_acc.access_token = "restored-token".into();
    restored_env_acc.client_id = String::new();
    let restored_env = load(json!({
        "twitch": { "account": restored_env_acc, "channels": [], "activeChannelLogin": "" },
    }));
    let merged_env = merge_restored_config(restored_env, &create_default_config(), "env-client");
    assert_eq!(
        merged_env
            .twitch
            .account
            .as_ref()
            .map(|a| a.access_token.as_str()),
        Some("restored-token")
    );
    assert_eq!(
        merged_env
            .twitch
            .account
            .as_ref()
            .map(|a| a.client_id.as_str()),
        Some("env-client")
    );
}

#[test]
fn per_channel_and_split_notification_settings() {
    let config = load(json!({
        "twitch": {
            "account": null,
            "channels": [
                {
                    "login": "on",
                    "unreadIndicatorEnabled": true,
                    "liveNotificationsEnabled": true,
                },
                {
                    "login": "off",
                    "unreadIndicatorEnabled": false,
                    "liveNotificationsEnabled": false,
                },
                { "login": "inherit" },
                { "login": "insplit" },
                { "login": "insplit2" },
            ],
            "activeChannelLogin": "",
        },
        "layout": {
            "splits": [
                {
                    "id": "s",
                    "channels": ["insplit", "insplit2"],
                    "unreadIndicatorEnabled": true,
                    "liveNotificationsEnabled": true,
                },
            ],
        },
        "highlights": {
            "unreadIndicatorsEnabled": false,
            "livePushNotificationsEnabled": false,
        },
    }));

    assert!(is_unread_indicator_enabled_for_channel(&config, "on"));
    assert!(!is_unread_indicator_enabled_for_channel(&config, "off"));
    assert!(!is_unread_indicator_enabled_for_channel(&config, "inherit"));
    assert!(!is_unread_indicator_enabled_for_channel(&config, "unknown"));
    assert!(is_unread_indicator_enabled_for_split(&config, "s"));
    assert!(!is_unread_indicator_enabled_for_split(&config, "missing"));

    assert!(is_live_notifications_enabled_for_channel(&config, "on"));
    assert!(!is_live_notifications_enabled_for_channel(&config, "off"));
    assert!(is_live_notifications_enabled_for_channel(
        &config, "insplit"
    ));
    assert!(!is_live_notifications_enabled_for_channel(
        &config, "inherit"
    ));
    assert!(is_live_notifications_enabled_for_split(&config, "s"));
    assert!(!is_live_notifications_enabled_for_split(&config, "missing"));
}

#[test]
fn session_state_and_split_helpers() {
    let mut blank_token_acc = sample_account();
    blank_token_acc.access_token = "  ".into();
    let config = load(json!({
        "twitch": {
            "account": blank_token_acc,
            "channels": [{ "login": "a" }],
            "activeChannelLogin": "",
        },
    }));

    assert!(!has_account(&config));
    assert!(!is_logged_out_with_saved_setup(&config, false));
    assert!(is_logged_out_with_saved_setup(&config, true));
    assert!(needs_onboarding_for_config(&config));

    let mut logged_in = load(json!({
        "twitch": { "account": sample_account(), "channels": [], "activeChannelLogin": "" },
    }));
    assert!(has_account(&logged_in));
    assert!(needs_onboarding_for_config(&logged_in));
    logged_in
        .twitch
        .channels
        .push(create_twitch_channel("#A", None, None));
    assert!(!needs_onboarding_for_config(&logged_in));

    let split_id = create_split_id();
    assert!(split_id.starts_with("split-"));
    assert_eq!(split_id.len(), "split-".len() + 36);

    let split = create_chat_split(&["#Beta", "alpha", "beta"], Some("s1".into()));
    assert_eq!(split.channels, vec!["beta", "alpha"]);
    assert_eq!(split_channels_key(&["beta", "alpha"]), "alpha\0beta");
    assert_eq!(
        find_split_by_channels(std::slice::from_ref(&split), &["ALPHA", "#beta"])
            .map(|s| s.id.as_str()),
        Some("s1")
    );
    assert_eq!(
        find_split_containing_channel(std::slice::from_ref(&split), "#Alpha")
            .map(|s| s.id.as_str()),
        Some("s1")
    );
    let used = channels_used_in_splits(std::slice::from_ref(&split));
    assert!(used.contains("alpha"));
    assert!(used.contains("beta"));
    assert_eq!(used.len(), 2);

    let mut split_cfg = create_default_config();
    split_cfg.twitch.active_channel_login = " #Alpha ".into();
    assert_eq!(active_channel_login(&split_cfg), "alpha");
    assert!(!is_split_view_active(&split_cfg));
    assert_eq!(active_split(&split_cfg), None);
    assert_eq!(active_split_channels(&split_cfg), Vec::<String>::new());

    split_cfg.layout.splits.push(split);
    split_cfg.layout.active_split_id = Some("s1".into());
    assert!(is_split_view_active(&split_cfg));
    assert_eq!(active_split(&split_cfg).map(|s| s.id.as_str()), Some("s1"));
    assert_eq!(active_split_channels(&split_cfg), vec!["beta", "alpha"]);
}

#[test]
fn find_message_urls_returns_http_urls_with_offsets() {
    let text = "see https://a.com/x and http://b.org?q=1 ok";
    assert_eq!(
        find_message_urls(text),
        vec![
            MessageUrlMatch {
                url: "https://a.com/x".into(),
                start: 4,
                end: 19,
            },
            MessageUrlMatch {
                url: "http://b.org?q=1".into(),
                start: 24,
                end: 40,
            },
        ]
    );
    assert_eq!(find_message_urls("ftp://nope www.example.com"), Vec::new());
}

#[test]
fn backup_format_helpers() {
    let clock = ClockFormat::TwentyFourHour;
    assert_eq!(format_backup_date(None, clock), None);
    assert_eq!(format_backup_date(Some(""), clock), None);
    assert_eq!(format_backup_date(Some("not a date"), clock), None);
    let exported_at = chrono::Local
        .with_ymd_and_hms(2026, 11, 22, 17, 5, 0)
        .unwrap()
        .to_rfc3339();
    for (clock, expected) in [
        (ClockFormat::TwentyFourHour, "Nov 22, 2026, 17:05"),
        (ClockFormat::TwelveHour, "Nov 22, 2026, 5:05"),
        (ClockFormat::TwelveHourMeridiem, "Nov 22, 2026, 5:05 PM"),
    ] {
        assert_eq!(
            format_backup_date(Some(&exported_at), clock).as_deref(),
            Some(expected)
        );
        assert_eq!(
            format_backup_meta(Some(&exported_at), Some("1.4.0"), clock),
            Some(format!("{expected} · v1.4.0"))
        );
    }

    assert_eq!(format_backup_meta(None, None, clock), None);
    assert_eq!(format_backup_meta(Some("invalid"), None, clock), None);
    assert_eq!(
        format_backup_meta(None, Some("1.4.0"), clock).as_deref(),
        Some("v1.4.0")
    );
}

#[test]
fn clock_formats_handle_midnight_and_noon() {
    let midnight = chrono::NaiveTime::from_hms_opt(0, 5, 0).unwrap();
    let noon = chrono::NaiveTime::from_hms_opt(12, 5, 0).unwrap();
    for (clock, at_midnight, at_noon) in [
        (ClockFormat::TwentyFourHour, "00:05", "12:05"),
        (ClockFormat::TwelveHour, "12:05", "12:05"),
        (ClockFormat::TwelveHourMeridiem, "12:05 AM", "12:05 PM"),
    ] {
        assert_eq!(clock.format(midnight), at_midnight);
        assert_eq!(clock.format(noon), at_noon);
    }
}

#[test]
fn timestamp_preference_falls_back_to_the_system_clock() {
    let system = ClockFormat::TwelveHourMeridiem;
    for (preference, messages, elsewhere) in [
        (MessageTimestampFormat::System, Some(system), system),
        (
            MessageTimestampFormat::TwentyFourHour,
            Some(ClockFormat::TwentyFourHour),
            ClockFormat::TwentyFourHour,
        ),
        (
            MessageTimestampFormat::TwelveHour,
            Some(ClockFormat::TwelveHour),
            ClockFormat::TwelveHour,
        ),
        (MessageTimestampFormat::None, None, system),
    ] {
        assert_eq!(preference.for_messages(system), messages);
        assert_eq!(preference.or_system(system), elsewhere);
    }
}

#[test]
fn system_timestamps_persist_locally_but_export_as_a_web_compatible_format() {
    let config = create_default_config();
    assert_eq!(
        config.chat.message_timestamp_format,
        MessageTimestampFormat::System
    );
    let stored = parse_stored_config(&serialize_config(&config)).unwrap();
    assert_eq!(
        stored.chat.message_timestamp_format,
        MessageTimestampFormat::System
    );
    for (system, expected) in [
        (ClockFormat::TwentyFourHour, "24-hour"),
        (ClockFormat::TwelveHour, "12-hour"),
        (ClockFormat::TwelveHourMeridiem, "12-hour-meridiem"),
    ] {
        let payload = export_config_backup(&config, system, "1.0.0", &BackupExtras::default());
        let payload: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(
            payload["data"]["chat"]["messageTimestampFormat"],
            json!(expected)
        );
    }
}

#[test]
fn js_compatible_number_serialization_for_player_and_split_sizes() {
    let config = custom_config();
    let raw = serialize_config(&config);
    assert!(raw.contains("\"desktopSizePercent\":60"));
    assert!(!raw.contains("\"desktopSizePercent\":60.0"));
    assert!(raw.contains("\"size\":50"));
    assert!(!raw.contains("\"size\":50.0"));
}

#[test]
fn parse_config_value_unwraps_backup_envelope_and_drops_bad_split_channel_entries() {
    let config = parse_config_value(&json!({
        "app": "peepochat",
        "appVersion": "1.0.0",
        "exportedAt": "2026-01-01T00:00:00.000Z",
        "schemaVersion": 1,
        "data": {
            "twitch": {
                "account": null,
                "channels": [{ "login": "a" }, { "login": "b" }],
                "activeChannelLogin": "",
            },
            "layout": {
                "activeSplitId": "s1",
                "splits": [{ "id": "s1", "channels": ["a", 123, "b"] }],
            },
        },
    }))
    .unwrap();

    assert_eq!(config.layout.splits.len(), 1);
    assert_eq!(config.layout.splits[0].channels, vec!["a", "b"]);
}

#[test]
fn split_layout_nodes_and_nested_config_keys_match_web_schema() {
    let pane = ChatSplitLayoutNode::Pane {
        channel: "x".into(),
    };
    assert_eq!(
        serde_json::to_string(&pane).unwrap(),
        r#"{"type":"pane","channel":"x"}"#
    );

    let split = ChatSplitLayoutNode::Split {
        direction: SplitLayoutDirection::Row,
        children: vec![
            ChatSplitLayoutChild {
                node: ChatSplitLayoutNode::Pane {
                    channel: "x".into(),
                },
                size: 50.0,
            },
            ChatSplitLayoutChild {
                node: ChatSplitLayoutNode::Pane {
                    channel: "y".into(),
                },
                size: 50.0,
            },
        ],
    };
    assert_eq!(
        serde_json::to_string(&split).unwrap(),
        r#"{"type":"split","direction":"row","children":[{"node":{"type":"pane","channel":"x"},"size":50},{"node":{"type":"pane","channel":"y"},"size":50}]}"#
    );

    let config = custom_config();
    let val: Value = serde_json::from_str(&serialize_config(&config)).unwrap();
    let chat_keys: Vec<&str> = val["chat"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        chat_keys,
        vec![
            "messageTimestampFormat",
            "recentMessagesEnabled",
            "keepChatViewsMounted",
            "alternatingRowBackgrounds",
            "messageSeparators",
            "fontFamily",
            "fontSizePx",
            "emoteScale",
            "linkEmoteScaleToFontSize",
            "maxLiveMessagesPerChannel",
            "messageQuickActions",
            "userCard",
            "deletedMessagesBehavior",
            "gifMessageAppearance",
            "chatModesVisibility",
            "clearChatWhenInstructed",
            "hideBlockedUsers",
            "showSuspiciousActivity",
            "emotes",
            "badges",
            "streamInfo",
        ]
    );

    let highlights_keys: Vec<&str> = val["highlights"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        highlights_keys,
        vec![
            "unreadIndicatorsEnabled",
            "liveIndicatorsEnabled",
            "livePushNotificationsEnabled",
            "pingPushNotificationsEnabled",
            "doNotDisturbEnabled",
            "pingOnUsernameMention",
            "highlightPingedMessages",
            "useDefaultSounds",
            "pingSoundCustomId",
            "liveSoundCustomId",
            "pings",
        ]
    );
}

#[test]
fn normalize_config_drops_empty_and_duplicate_channels() {
    let mut config = create_default_config();
    for login in ["Alpha", " # ", "#alpha", "beta"] {
        config
            .twitch
            .channels
            .push(create_twitch_channel(login, None, None));
    }
    let normalized = peepochat_config::normalize_config(config);
    let logins: Vec<&str> = normalized
        .twitch
        .channels
        .iter()
        .map(|channel| channel.login.as_str())
        .collect();
    assert_eq!(logins, vec!["alpha", "beta"]);
}
