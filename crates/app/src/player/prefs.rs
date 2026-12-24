use std::collections::BTreeMap;
use std::io;

use peepochat_stream::ProxyConfig;
use serde::{Deserialize, Serialize};

use crate::session::secrets::{AccountSecrets, SecretStore, WEB_PLAYER_TOKEN_KEY};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlayerProxyMode {
    #[default]
    Direct,
    HttpProxy,
    PlaylistRelay,
}

impl PlayerProxyMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct (no proxy)",
            Self::HttpProxy => "HTTP / SOCKS5 proxy (playlist only)",
            Self::PlaylistRelay => "Custom playlist relay URL",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptionSize {
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

impl CaptionSize {
    pub const OPTIONS: [(Self, &str); 4] = [
        (Self::Small, "Small"),
        (Self::Medium, "Medium"),
        (Self::Large, "Large"),
        (Self::ExtraLarge, "Extra large"),
    ];

    pub fn height_ratio(self) -> f32 {
        match self {
            Self::Small => 0.035,
            Self::Medium => 0.048,
            Self::Large => 0.065,
            Self::ExtraLarge => 0.085,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptionColor {
    #[default]
    White,
    Yellow,
    Green,
    Cyan,
}

impl CaptionColor {
    pub const OPTIONS: [(Self, &str); 4] = [
        (Self::White, "White"),
        (Self::Yellow, "Yellow"),
        (Self::Green, "Green"),
        (Self::Cyan, "Cyan"),
    ];

    pub fn rgb(self) -> u32 {
        match self {
            Self::White => 0xffffff,
            Self::Yellow => 0xffe14d,
            Self::Green => 0x6ee787,
            Self::Cyan => 0x67e8f9,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptionBackground {
    Outline,
    #[default]
    Translucent,
    Solid,
}

impl CaptionBackground {
    pub const OPTIONS: [(Self, &str); 3] = [
        (Self::Outline, "None (outlined text)"),
        (Self::Translucent, "Translucent"),
        (Self::Solid, "Solid"),
    ];

    pub fn opacity(self) -> f32 {
        match self {
            Self::Outline => 0.0,
            Self::Translucent => 0.7,
            Self::Solid => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptionPosition {
    #[default]
    Bottom,
    Top,
}

impl CaptionPosition {
    pub const OPTIONS: [(Self, &str); 2] = [(Self::Bottom, "Bottom"), (Self::Top, "Top")];
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CaptionPrefs {
    pub enabled: bool,
    pub size: CaptionSize,
    pub color: CaptionColor,
    pub background: CaptionBackground,
    pub position: CaptionPosition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerPrefs {
    pub open_in_popout: bool,
    pub captions: CaptionPrefs,
    pub low_latency: bool,
    pub preferred_quality: String,
    pub unfocused_quality: Option<String>,
    pub default_volume: f64,
    pub channel_volumes: BTreeMap<String, f64>,
    pub loudness_normalization: bool,
    pub hardware_decoding: bool,
    pub ad_filtering_enabled: bool,
    pub proxy_mode: PlayerProxyMode,
    pub proxy_url: String,
    pub show_stats_overlay: bool,
    pub web_auth_token_configured: bool,
}

impl Default for PlayerPrefs {
    fn default() -> Self {
        Self {
            open_in_popout: true,
            captions: CaptionPrefs::default(),
            low_latency: true,
            preferred_quality: "auto".to_owned(),
            unfocused_quality: Some("360p".to_owned()),
            default_volume: 100.0,
            channel_volumes: BTreeMap::new(),
            loudness_normalization: false,
            hardware_decoding: true,
            ad_filtering_enabled: true,
            proxy_mode: PlayerProxyMode::Direct,
            proxy_url: String::new(),
            show_stats_overlay: false,
            web_auth_token_configured: false,
        }
    }
}

impl PlayerPrefs {
    pub fn volume_for(&self, login: &str) -> f64 {
        self.channel_volumes
            .get(login)
            .copied()
            .unwrap_or(self.default_volume)
            .clamp(0.0, 100.0)
    }

    pub fn set_volume_for(&mut self, login: &str, volume: f64) {
        let clamped = volume.clamp(0.0, 100.0).round();
        self.default_volume = clamped;
        self.channel_volumes.insert(login.to_owned(), clamped);
    }

    pub fn proxy_config(&self) -> ProxyConfig {
        let url = self.proxy_url.trim().to_owned();
        if url.is_empty() {
            return ProxyConfig::Direct;
        }
        match self.proxy_mode {
            PlayerProxyMode::Direct => ProxyConfig::Direct,
            PlayerProxyMode::HttpProxy => ProxyConfig::HttpProxy { url },
            PlayerProxyMode::PlaylistRelay => ProxyConfig::PlaylistRelay { url_template: url },
        }
    }
}

pub async fn load_web_auth_token(secrets: &SecretStore) -> Option<String> {
    match secrets.get(WEB_PLAYER_TOKEN_KEY.to_owned()).await {
        Ok(stored) => stored
            .map(|stored| stored.access_token)
            .filter(|token| !token.trim().is_empty()),
        Err(error) => {
            tracing::warn!(%error, "could not read the player web auth token");
            None
        }
    }
}

pub async fn save_web_auth_token(secrets: &SecretStore, token: String) -> io::Result<()> {
    secrets
        .run(move |backend| {
            backend.set(
                WEB_PLAYER_TOKEN_KEY,
                &AccountSecrets {
                    access_token: token,
                    refresh_token: None,
                },
            )
        })
        .await
        .map_err(io::Error::other)?
}

pub async fn clear_web_auth_token(secrets: &SecretStore) -> io::Result<()> {
    secrets
        .run(|backend| backend.delete(WEB_PLAYER_TOKEN_KEY))
        .await
        .map_err(io::Error::other)?
}
