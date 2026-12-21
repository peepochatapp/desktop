use std::collections::BTreeMap;
use std::io;

use peepochat_stream::ProxyConfig;
use serde::{Deserialize, Serialize};

use crate::session::secrets::{AccountSecrets, SecretBackend, default_keychain};

const WEB_AUTH_TOKEN_KEY: &str = "player-web-auth-token";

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerPrefs {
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
            .clamp(0.0, 150.0)
    }

    pub fn set_volume_for(&mut self, login: &str, volume: f64) {
        let clamped = volume.clamp(0.0, 150.0).round();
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

fn secret_backend() -> SecretBackend {
    SecretBackend::new(default_keychain(), crate::runtime::config_dir())
}

pub fn load_web_auth_token() -> Option<String> {
    secret_backend()
        .get(WEB_AUTH_TOKEN_KEY)
        .ok()
        .flatten()
        .map(|s| s.access_token)
        .filter(|t| !t.trim().is_empty())
}

pub fn save_web_auth_token(token: &str) -> io::Result<()> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return clear_web_auth_token();
    }
    secret_backend().set(
        WEB_AUTH_TOKEN_KEY,
        &AccountSecrets {
            access_token: trimmed.to_owned(),
            refresh_token: None,
        },
    )
}

pub fn clear_web_auth_token() -> io::Result<()> {
    secret_backend().delete(WEB_AUTH_TOKEN_KEY)
}
