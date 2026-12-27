use std::collections::HashMap;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::parse::parse_envelope;
use crate::sidebar_order::{CHANNEL_ORDER_PREFIX, SPLIT_ORDER_PREFIX, normalize_sidebar_order};
use crate::{
    AppConfig, ChatConfig, ChatLayoutConfig, ChatSplit, ClockFormat, ConfigError, HighlightsConfig,
    NicknamesConfig, PEEPOCHAT_SCHEMA_VERSION, PlayerConfig, TwitchAccount, TwitchChannel,
    normalize_config, normalize_split_channels, now_iso_string, parse_config_value,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackupExtras {
    pub embedded_sounds: Vec<Value>,
    pub tts: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSound {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedBackup {
    pub config: AppConfig,
    pub embedded_sounds: Vec<BackupSound>,
    pub extras: BackupExtras,
    pub exported_at: Option<String>,
    pub app_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BackupPreviewSidebarItem {
    Channel { name: String },
    Split { names: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPreview {
    pub exported_at: Option<String>,
    pub app_version: Option<String>,
    pub account_display_name: Option<String>,
    pub account_login: Option<String>,
    pub channel_count: usize,
    pub sidebar_items: Vec<BackupPreviewSidebarItem>,
    pub ping_rule_count: usize,
    pub embedded_sounds: Vec<BackupSound>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TwitchAccountBackup<'a> {
    id: &'a str,
    login: &'a str,
    display_name: &'a str,
    profile_image_url: &'a str,
    banner_image_url: &'a str,
    scopes: &'a [String],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TwitchConfigBackup<'a> {
    account: Option<TwitchAccountBackup<'a>>,
    channels: &'a [TwitchChannel],
    active_channel_login: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppConfigBackup<'a> {
    schema_version: u32,
    updated_at: &'a str,
    twitch: TwitchConfigBackup<'a>,
    chat: &'a ChatConfig,
    layout: &'a ChatLayoutConfig,
    nicknames: &'a NicknamesConfig,
    highlights: &'a HighlightsConfig,
    player: &'a PlayerConfig,
    tts: &'a Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupEnvelopeExport<'a> {
    app: &'static str,
    app_version: &'a str,
    exported_at: String,
    schema_version: u32,
    data: AppConfigBackup<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    embedded_sounds: Option<&'a [Value]>,
    tts: Value,
}

fn sanitize_config_for_export(config: &AppConfig) -> AppConfigBackup<'_> {
    let account = config
        .twitch
        .account
        .as_ref()
        .map(|acc| TwitchAccountBackup {
            id: &acc.id,
            login: &acc.login,
            display_name: &acc.display_name,
            profile_image_url: &acc.profile_image_url,
            banner_image_url: &acc.banner_image_url,
            scopes: &acc.scopes,
        });

    AppConfigBackup {
        schema_version: config.schema_version,
        updated_at: &config.updated_at,
        twitch: TwitchConfigBackup {
            account,
            channels: &config.twitch.channels,
            active_channel_login: &config.twitch.active_channel_login,
        },
        chat: &config.chat,
        layout: &config.layout,
        nicknames: &config.nicknames,
        highlights: &config.highlights,
        player: &config.player,
        tts: &config.tts,
    }
}

pub fn export_config_backup(
    config: &AppConfig,
    system_clock: ClockFormat,
    app_version: &str,
    extras: &BackupExtras,
) -> String {
    let mut normalized = normalize_config(config.clone());
    normalized.chat.message_timestamp_format = normalized
        .chat
        .message_timestamp_format
        .without_system(system_clock);
    let embedded_sounds = if extras.embedded_sounds.is_empty() {
        None
    } else {
        Some(extras.embedded_sounds.as_slice())
    };
    let tts = extras
        .tts
        .clone()
        .unwrap_or_else(|| json!({ "assignments": [], "soundEffects": [] }));

    let envelope = BackupEnvelopeExport {
        app: "peepochat",
        app_version,
        exported_at: now_iso_string(),
        schema_version: PEEPOCHAT_SCHEMA_VERSION,
        data: sanitize_config_for_export(&normalized),
        embedded_sounds,
        tts,
    };

    serde_json::to_string_pretty(&envelope).unwrap_or_default()
}

fn assert_peepochat_backup_source(parsed: &Value) -> Result<(), ConfigError> {
    if let Some(obj) = parsed.as_object()
        && let Some(app) = obj.get("app")
        && app.as_str() != Some("peepochat")
    {
        return Err(ConfigError::InvalidBackupSource);
    }
    Ok(())
}

fn parse_backup_sound(value: &Value) -> Option<BackupSound> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    let name = obj.get("name")?.as_str()?;
    let mime_type = obj.get("mimeType")?.as_str()?;
    let data = obj.get("data")?.as_str()?;
    Some(BackupSound {
        id: id.to_string(),
        name: name.to_string(),
        mime_type: mime_type.to_string(),
        data: data.to_string(),
    })
}

pub fn parse_backup_payload(payload: &str) -> Result<ParsedBackup, ConfigError> {
    let parsed: Value = serde_json::from_str(payload)?;
    assert_peepochat_backup_source(&parsed)?;

    if let Some(envelope) = parse_envelope(&parsed) {
        let config = parse_config_value(envelope.data)?;
        let mut embedded_sounds = Vec::new();
        let mut raw_sounds = Vec::new();
        if let Some(sounds) = envelope.embedded_sounds {
            for sound in sounds {
                if let Some(parsed_sound) = parse_backup_sound(sound) {
                    embedded_sounds.push(parsed_sound);
                    raw_sounds.push(sound.clone());
                }
            }
        }
        let extras = BackupExtras {
            embedded_sounds: raw_sounds,
            tts: envelope.tts.cloned(),
        };
        return Ok(ParsedBackup {
            config,
            embedded_sounds,
            extras,
            exported_at: Some(envelope.exported_at.to_string()),
            app_version: Some(envelope.app_version.to_string()),
        });
    }

    if parsed
        .as_object()
        .is_some_and(|obj| obj.contains_key("app"))
    {
        return Err(ConfigError::InvalidConfig);
    }

    let config = parse_config_value(&parsed)?;
    Ok(ParsedBackup {
        config,
        embedded_sounds: Vec::new(),
        extras: BackupExtras::default(),
        exported_at: None,
        app_version: None,
    })
}

pub fn import_config_backup(payload: &str) -> Result<AppConfig, ConfigError> {
    parse_backup_payload(payload).map(|backup| backup.config)
}

fn build_backup_preview_sidebar_items(config: &AppConfig) -> Vec<BackupPreviewSidebarItem> {
    let channel_names: HashMap<&str, String> = config
        .twitch
        .channels
        .iter()
        .map(|channel| {
            let name = channel
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&channel.login)
                .to_string();
            (channel.login.as_str(), name)
        })
        .collect();
    let splits: HashMap<&str, &ChatSplit> = config
        .layout
        .splits
        .iter()
        .map(|split| (split.id.as_str(), split))
        .collect();

    let mut items = Vec::new();
    for key in normalize_sidebar_order(config) {
        if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
            let Some(&split) = splits.get(split_id) else {
                continue;
            };
            let names: Vec<String> = normalize_split_channels(&split.channels)
                .into_iter()
                .map(|login| channel_names.get(login.as_str()).cloned().unwrap_or(login))
                .collect();
            if names.len() >= 2 {
                items.push(BackupPreviewSidebarItem::Split { names });
            }
            continue;
        }

        if let Some(login) = key.strip_prefix(CHANNEL_ORDER_PREFIX)
            && let Some(name) = channel_names.get(login)
        {
            items.push(BackupPreviewSidebarItem::Channel { name: name.clone() });
        }
    }

    items
}

pub fn parse_backup_preview(payload: &str) -> Result<BackupPreview, ConfigError> {
    let parsed = parse_backup_payload(payload)?;
    let config = &parsed.config;

    Ok(BackupPreview {
        exported_at: parsed.exported_at,
        app_version: parsed.app_version,
        account_display_name: config
            .twitch
            .account
            .as_ref()
            .map(|account| account.display_name.clone()),
        account_login: config
            .twitch
            .account
            .as_ref()
            .map(|account| account.login.clone()),
        channel_count: config.twitch.channels.len(),
        sidebar_items: build_backup_preview_sidebar_items(config),
        ping_rule_count: config.highlights.pings.len(),
        embedded_sounds: parsed.embedded_sounds,
    })
}

pub fn merge_restored_config(
    mut restored: AppConfig,
    existing: &AppConfig,
    env_client_id: &str,
) -> AppConfig {
    let Some(restored_account) = restored.twitch.account.take() else {
        return restored;
    };

    let existing_account = existing.twitch.account.as_ref();
    let same_account = existing_account.is_some_and(|acc| acc.id == restored_account.id);

    let restored_access_token = restored_account.access_token.trim();
    let session_account = if restored_access_token.is_empty() && same_account {
        existing_account.filter(|acc| !acc.access_token.trim().is_empty())
    } else {
        None
    };

    let access_token = match session_account {
        Some(acc) => acc.access_token.clone(),
        None => restored_access_token.to_string(),
    };

    let client_id = session_account
        .map(|acc| acc.client_id.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = restored_account.client_id.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
        .or_else(|| {
            if same_account {
                existing_account
                    .map(|acc| acc.client_id.as_str())
                    .filter(|s| !s.is_empty())
            } else {
                None
            }
        })
        .unwrap_or(env_client_id)
        .to_string();

    if access_token.is_empty() {
        restored.twitch.account = None;
        return normalize_config(restored);
    }

    let (scopes, access_token_expires_at) = match session_account {
        Some(acc) => (acc.scopes.clone(), acc.access_token_expires_at),
        None => (
            restored_account.scopes,
            restored_account.access_token_expires_at,
        ),
    };

    restored.twitch.account = Some(TwitchAccount {
        id: restored_account.id,
        login: restored_account.login,
        display_name: restored_account.display_name,
        profile_image_url: restored_account.profile_image_url,
        banner_image_url: restored_account.banner_image_url,
        access_token,
        client_id,
        scopes,
        access_token_expires_at,
    });

    normalize_config(restored)
}

pub fn format_backup_date(value: Option<&str>, clock: ClockFormat) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let dt = DateTime::parse_from_rfc3339(raw).ok()?;
    let local = dt.with_timezone(&Local);
    Some(format!(
        "{}, {}",
        local.format("%b %-d, %Y"),
        clock.format(local.time())
    ))
}

pub fn format_backup_meta(
    exported_at: Option<&str>,
    app_version: Option<&str>,
    clock: ClockFormat,
) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(date) = format_backup_date(exported_at, clock) {
        parts.push(date);
    }
    if let Some(version) = app_version.filter(|v| !v.is_empty()) {
        parts.push(format!("v{version}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}
