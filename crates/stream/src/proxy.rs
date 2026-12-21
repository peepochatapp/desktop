use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::StreamError;

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum ProxyConfig {
    #[default]
    Direct,
    HttpProxy {
        url: String,
    },
    PlaylistRelay {
        url_template: String,
    },
}

impl ProxyConfig {
    pub fn is_proxied(&self) -> bool {
        match self {
            Self::Direct => false,
            Self::HttpProxy { url } => !url.trim().is_empty(),
            Self::PlaylistRelay { url_template } => !url_template.trim().is_empty(),
        }
    }

    pub fn validate(&self) -> Result<(), StreamError> {
        match self {
            Self::Direct => Ok(()),
            Self::HttpProxy { url } => {
                let trimmed = url.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let parsed = Url::parse(trimmed).map_err(|err| {
                    StreamError::InvalidProxy(format!("invalid proxy URL: {err}"))
                })?;
                match parsed.scheme() {
                    "http" | "https" | "socks5" | "socks5h" => Ok(()),
                    scheme => Err(StreamError::InvalidProxy(format!(
                        "unsupported proxy scheme '{scheme}' (expected http, https, socks5, or socks5h)"
                    ))),
                }
            }
            Self::PlaylistRelay { url_template } => {
                let trimmed = url_template.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let sample = resolve_relay_url(trimmed, "twitch")?;
                match sample.scheme() {
                    "http" | "https" => Ok(()),
                    scheme => Err(StreamError::InvalidProxy(format!(
                        "unsupported relay scheme '{scheme}' (expected http or https)"
                    ))),
                }
            }
        }
    }

    pub fn relay_url_for(&self, channel: &str) -> Result<Option<Url>, StreamError> {
        match self {
            Self::PlaylistRelay { url_template } => {
                let trimmed = url_template.trim();
                if trimmed.is_empty() {
                    return Ok(None);
                }
                resolve_relay_url(trimmed, channel).map(Some)
            }
            _ => Ok(None),
        }
    }
}

pub fn resolve_relay_url(template: &str, channel: &str) -> Result<Url, StreamError> {
    let trimmed = template.trim();
    let normalized = channel.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(StreamError::InvalidChannel(channel.to_owned()));
    }
    let rendered = if trimmed.contains("{channel}") {
        trimmed.replace("{channel}", &normalized)
    } else if trimmed.contains("[channel]") {
        trimmed.replace("[channel]", &normalized)
    } else {
        let base = trimmed.trim_end_matches('/');
        if base.ends_with(".m3u8") {
            base.to_owned()
        } else {
            format!("{base}/playlist/{normalized}.m3u8")
        }
    };
    Url::parse(&rendered)
        .map_err(|err| StreamError::InvalidProxy(format!("invalid relay URL '{rendered}': {err}")))
}

#[derive(Clone)]
pub struct ProxyClients {
    pub playlist: Client,
    pub direct: Client,
}

impl ProxyClients {
    pub fn build(proxy: &ProxyConfig) -> Result<Self, StreamError> {
        proxy.validate()?;
        let direct = base_client_builder().build().map_err(StreamError::Http)?;

        let playlist = match proxy {
            ProxyConfig::HttpProxy { url } if !url.trim().is_empty() => {
                let reqwest_proxy = reqwest::Proxy::all(url.trim())
                    .map_err(|err| StreamError::InvalidProxy(err.to_string()))?;
                base_client_builder()
                    .proxy(reqwest_proxy)
                    .build()
                    .map_err(StreamError::Http)?
            }
            _ => direct.clone(),
        };

        Ok(Self { playlist, direct })
    }
}

fn base_client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(45))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_template_substitutes_channel_placeholder() {
        let url = resolve_relay_url(
            "https://relay.example.workers.dev/live/{channel}.m3u8?fast=1",
            "HasanAbi",
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://relay.example.workers.dev/live/hasanabi.m3u8?fast=1"
        );
    }

    #[test]
    fn relay_base_url_appends_standard_playlist_path() {
        let url = resolve_relay_url("https://relay.example.workers.dev/", "LIRIK").unwrap();
        assert_eq!(
            url.as_str(),
            "https://relay.example.workers.dev/playlist/lirik.m3u8"
        );
    }

    #[test]
    fn validates_http_and_socks5_proxies() {
        assert!(
            ProxyConfig::HttpProxy {
                url: "socks5h://127.0.0.1:1080".into(),
            }
            .validate()
            .is_ok()
        );
        assert!(
            ProxyConfig::HttpProxy {
                url: "http://user:pass@proxy.example.com:8080".into(),
            }
            .validate()
            .is_ok()
        );
        assert!(
            ProxyConfig::HttpProxy {
                url: "ftp://bad.example.com".into(),
            }
            .validate()
            .is_err()
        );
    }
}
