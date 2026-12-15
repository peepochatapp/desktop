use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::helix::DEFAULT_REQUEST_TIMEOUT;
use crate::util::encode_uri_component;

pub const IVR_BASE_URL: &str = "https://api.ivr.fi/v2/twitch";
pub const IVR_SUBAGE_CACHE_TTL: Duration = Duration::from_secs(60);
pub const IVR_MODVIP_DEFAULT_TTL: Duration = Duration::from_secs(60);
pub const IVR_MODVIP_MIN_TTL: Duration = Duration::from_secs(30);
pub const IVR_MODVIP_MAX_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Error)]
pub enum IvrError {
    #[error("{message}")]
    InvalidRequest { status: u16, message: String },
    #[error("{message} ({status})")]
    Status { status: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("decode error: {0}")]
    Decode(String),
}

impl IvrError {
    pub fn status_code(&self) -> Option<u16> {
        match self {
            IvrError::InvalidRequest { status, .. } | IvrError::Status { status, .. } => {
                Some(*status)
            }
            IvrError::Network(_) | IvrError::Decode(_) => None,
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            IvrError::InvalidRequest { message, .. }
            | IvrError::Status { message, .. }
            | IvrError::Decode(message) => message.clone(),
            IvrError::Network(err) => err.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IvrIdentity {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub login: String,
    #[serde(default)]
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IvrSubagePeriod {
    #[serde(default)]
    pub elapsed_days: i64,
    #[serde(default)]
    pub days_remaining: i64,
    #[serde(default)]
    pub months: i64,
    #[serde(default)]
    pub end: String,
    #[serde(default)]
    pub start: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IvrSubage {
    #[serde(default)]
    pub user: Option<IvrIdentity>,
    #[serde(default)]
    pub channel: Option<IvrIdentity>,
    #[serde(default)]
    pub status_hidden: bool,
    #[serde(default)]
    pub streak: Option<IvrSubagePeriod>,
    #[serde(default)]
    pub cumulative: Option<IvrSubagePeriod>,
    #[serde(default)]
    pub followed_at: Option<String>,
    #[serde(default)]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IvrUserProfile {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub banner_image_url: String,
    pub profile_image_url: String,
    pub bio: String,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub broadcaster_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IvrModVipEntry {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub granted_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IvrModVip {
    pub mods: Vec<IvrModVipEntry>,
    pub vips: Vec<IvrModVipEntry>,
    pub ttl: Option<u64>,
}

pub fn normalize_ivr_login(input: &str) -> String {
    let trimmed = input.trim();
    let without_hash = trimmed.strip_prefix('#').unwrap_or(trimmed);
    without_hash.replace('@', "").trim().to_lowercase()
}

pub fn compute_mod_vip_cache_ttl(ttl_seconds: Option<u64>) -> Duration {
    match ttl_seconds {
        Some(secs) if secs > 0 => {
            Duration::from_secs(secs).clamp(IVR_MODVIP_MIN_TTL, IVR_MODVIP_MAX_TTL)
        }
        _ => IVR_MODVIP_DEFAULT_TTL,
    }
}

pub fn build_subage_url(user_login: &str, channel_login: &str) -> Option<String> {
    let user = normalize_ivr_login(user_login);
    let channel = normalize_ivr_login(channel_login);
    if user.is_empty() || channel.is_empty() {
        return None;
    }
    Some(format!(
        "{IVR_BASE_URL}/subage/{}/{}",
        encode_uri_component(&user),
        encode_uri_component(&channel)
    ))
}

pub fn build_user_profile_url(user_login: &str) -> Option<(String, String)> {
    let login = normalize_ivr_login(user_login);
    if login.is_empty() {
        return None;
    }
    let url = format!("{IVR_BASE_URL}/user?login={}", encode_uri_component(&login));
    Some((url, login))
}

pub fn build_mod_vip_url(channel_login: &str) -> Result<String, IvrError> {
    let channel = normalize_ivr_login(channel_login);
    if channel.is_empty() {
        return Err(IvrError::InvalidRequest {
            status: 400,
            message: "Channel login is required.".to_string(),
        });
    }
    Ok(format!(
        "{IVR_BASE_URL}/modvip/{}",
        encode_uri_component(&channel)
    ))
}

pub fn parse_subage_response(body: &[u8]) -> Result<IvrSubage, IvrError> {
    serde_json::from_slice(body).map_err(|err| IvrError::Decode(err.to_string()))
}

pub fn parse_user_profile_response(
    body: &[u8],
    requested_login: &str,
) -> Result<Option<IvrUserProfile>, IvrError> {
    let payload: Value =
        serde_json::from_slice(body).map_err(|err| IvrError::Decode(err.to_string()))?;
    let entry = match payload {
        Value::Array(mut list) => list.drain(..).next(),
        other => Some(other),
    };
    let Some(Value::Object(record)) = entry else {
        return Ok(None);
    };

    let login = read_string(&record, &["login"]).unwrap_or_else(|| requested_login.to_string());
    let display_name = read_string(&record, &["displayName", "display_name"])
        .unwrap_or_else(|| requested_login.to_string());
    let banner_image_url = read_string(
        &record,
        &[
            "banner",
            "profileBanner",
            "profileBannerUrl",
            "profile_banner",
            "profile_banner_url",
            "bannerImageUrl",
        ],
    )
    .unwrap_or_default();

    let roles = record.get("roles");
    let broadcaster_type = [
        ("isStaff", "Staff"),
        ("isPartner", "Partner"),
        ("isAffiliate", "Affiliate"),
    ]
    .into_iter()
    .find(|(key, _)| {
        roles
            .and_then(|roles| roles.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    })
    .map_or("", |(_, label)| label);
    Ok(Some(IvrUserProfile {
        id: read_string(&record, &["id"]).unwrap_or_default(),
        login,
        display_name,
        banner_image_url,
        profile_image_url: read_string(&record, &["logo", "profileImageUrl", "profile_image_url"])
            .unwrap_or_default(),
        bio: read_string(&record, &["bio", "description"]).unwrap_or_default(),
        created_at: read_string(&record, &["createdAt", "created_at"])
            .and_then(|value| value.parse().ok()),
        broadcaster_type: broadcaster_type.to_owned(),
    }))
}

pub fn parse_mod_vip_response(body: &[u8]) -> Result<IvrModVip, IvrError> {
    let payload: Value =
        serde_json::from_slice(body).map_err(|err| IvrError::Decode(err.to_string()))?;
    let Some(record) = payload.as_object() else {
        return Ok(IvrModVip {
            mods: Vec::new(),
            vips: Vec::new(),
            ttl: None,
        });
    };

    let ttl = record.get("ttl").and_then(Value::as_u64);
    Ok(IvrModVip {
        mods: parse_mod_vip_entries(record.get("mods")),
        vips: parse_mod_vip_entries(record.get("vips")),
        ttl,
    })
}

fn parse_mod_vip_entries(value: Option<&Value>) -> Vec<IvrModVipEntry> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in items {
        let Some(record) = item.as_object() else {
            continue;
        };
        let Some(login) = read_string(record, &["login"]).filter(|s| !s.is_empty()) else {
            continue;
        };
        let display_name =
            read_string(record, &["displayName", "display_name"]).unwrap_or_else(|| login.clone());
        let granted_at = read_string(record, &["grantedAt", "granted_at"]).unwrap_or_default();
        entries.push(IvrModVipEntry {
            id: read_string(record, &["id"]).unwrap_or_default(),
            login,
            display_name,
            granted_at,
        });
    }
    entries
}

fn read_string(record: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(Value::String(value)) = record.get(*key) {
            return Some(value.clone());
        }
    }
    None
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IvrEmote {
    pub emote_code: Option<String>,
    pub channel_login: Option<String>,
    pub artist: Option<IvrIdentity>,
}

pub async fn fetch_emote(http: &reqwest::Client, id: &str) -> Result<Option<IvrEmote>, IvrError> {
    let url = format!("{IVR_BASE_URL}/emotes/{}?id=true", encode_uri_component(id));
    let response = http
        .get(url)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    if response.status() == 404 {
        return Ok(None);
    }
    Ok(Some(response.error_for_status()?.json().await?))
}

pub async fn fetch_subage(
    http: &reqwest::Client,
    user_login: &str,
    channel_login: &str,
) -> Result<Option<IvrSubage>, IvrError> {
    let Some(url) = build_subage_url(user_login, channel_login) else {
        return Ok(None);
    };
    let response = http
        .get(url)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(IvrError::Status {
            status,
            message: "Could not load subage from IVR.".to_string(),
        });
    }
    let body = response.bytes().await?;
    Ok(Some(parse_subage_response(&body)?))
}

pub async fn fetch_user_profile(
    http: &reqwest::Client,
    user_login: &str,
) -> Result<Option<IvrUserProfile>, IvrError> {
    let Some((url, login)) = build_user_profile_url(user_login) else {
        return Ok(None);
    };
    let response = http
        .get(url)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(IvrError::Status {
            status,
            message: "Could not load Twitch user profile from IVR.".to_string(),
        });
    }
    let body = response.bytes().await?;
    parse_user_profile_response(&body, &login)
}

pub async fn fetch_mod_vip(
    http: &reqwest::Client,
    channel_login: &str,
) -> Result<IvrModVip, IvrError> {
    let url = build_mod_vip_url(channel_login)?;
    let response = http
        .get(url)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(IvrModVip {
            mods: Vec::new(),
            vips: Vec::new(),
            ttl: None,
        });
    }
    if !(200..300).contains(&status) {
        return Err(IvrError::Status {
            status,
            message: "Could not load moderators and VIPs from IVR.".to_string(),
        });
    }
    let body = response.bytes().await?;
    parse_mod_vip_response(&body)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn normalizes_and_builds_ivr_urls() {
        assert_eq!(
            build_subage_url(" @SomeUser ", "#Streamer").as_deref(),
            Some("https://api.ivr.fi/v2/twitch/subage/someuser/streamer")
        );
        assert_eq!(build_subage_url(" @ ", "x"), None);
        assert_eq!(
            build_user_profile_url("@SomeOne"),
            Some((
                "https://api.ivr.fi/v2/twitch/user?login=someone".to_string(),
                "someone".to_string()
            ))
        );
        assert_eq!(
            build_mod_vip_url("Channel").unwrap(),
            "https://api.ivr.fi/v2/twitch/modvip/channel"
        );
        assert_eq!(
            build_mod_vip_url("  ").unwrap_err().status_code(),
            Some(400)
        );
    }

    #[test]
    fn parses_subage_payload_including_followage() {
        let minimal =
            parse_subage_response(br#"{"statusHidden":false,"streak":null,"cumulative":null}"#)
                .unwrap();
        assert!(!minimal.status_hidden);
        assert!(minimal.streak.is_none());
        assert!(minimal.followed_at.is_none());

        let with_follow = parse_subage_response(
            br#"{"statusHidden":false,"followedAt":"2022-01-01T00:00:00Z","cumulative":{"elapsedDays":10,"daysRemaining":20,"months":12,"start":"2023-01-01","end":"2024-01-01"}}"#,
        )
        .unwrap();
        assert_eq!(
            with_follow.followed_at.as_deref(),
            Some("2022-01-01T00:00:00Z")
        );
        assert_eq!(with_follow.cumulative.unwrap().months, 12);
    }

    #[test]
    fn parses_user_profile_array_and_fallbacks() {
        let body = br#"[
            {
                "id": "42",
                "login": "someone",
                "display_name": "SomeOne",
                "logo": "https://example.com/avatar.png",
                "bio": "Hello!",
                "roles": {"isAffiliate": true, "isPartner": true, "isStaff": null},
                "createdAt": "2018-02-04T21:28:03.562729Z",
                "profile_banner_url": "https://example.com/banner.png"
            },
            {"id": "43"}
        ]"#;
        assert_eq!(
            parse_user_profile_response(body, "someone").unwrap(),
            Some(IvrUserProfile {
                id: "42".to_string(),
                login: "someone".to_string(),
                display_name: "SomeOne".to_string(),
                banner_image_url: "https://example.com/banner.png".to_string(),
                profile_image_url: "https://example.com/avatar.png".into(),
                bio: "Hello!".into(),
                created_at: Some("2018-02-04T21:28:03.562729Z".parse().unwrap()),
                broadcaster_type: "Partner".into(),
            })
        );

        assert_eq!(
            parse_user_profile_response(br#"{"id":42,"displayName":null,"banner":5}"#, "target")
                .unwrap(),
            Some(IvrUserProfile {
                id: String::new(),
                login: "target".to_string(),
                display_name: "target".to_string(),
                ..Default::default()
            })
        );

        for raw in [b"[]" as &[u8], b"null", br#""text""#] {
            assert_eq!(parse_user_profile_response(raw, "x").unwrap(), None);
        }
        assert!(matches!(
            parse_user_profile_response(b"<html>oops</html>", "x"),
            Err(IvrError::Decode(_))
        ));
    }

    #[test]
    fn parses_mod_vip_and_skips_invalid_entries() {
        let body = br#"{
            "mods": [
                {"id":"1","login":"mod_one","displayName":"Mod_One","grantedAt":"2024-01-01"},
                {"id":"2","login":"mod_two","display_name":"ModTwo","granted_at":"2024-02-02"},
                {"id":"3","displayName":"NoLogin"},
                null,
                "junk"
            ],
            "vips": [{"login":"vip_one"}],
            "ttl": 120
        }"#;
        assert_eq!(
            parse_mod_vip_response(body).unwrap(),
            IvrModVip {
                mods: vec![
                    IvrModVipEntry {
                        id: "1".to_string(),
                        login: "mod_one".to_string(),
                        display_name: "Mod_One".to_string(),
                        granted_at: "2024-01-01".to_string(),
                    },
                    IvrModVipEntry {
                        id: "2".to_string(),
                        login: "mod_two".to_string(),
                        display_name: "ModTwo".to_string(),
                        granted_at: "2024-02-02".to_string(),
                    },
                ],
                vips: vec![IvrModVipEntry {
                    id: String::new(),
                    login: "vip_one".to_string(),
                    display_name: "vip_one".to_string(),
                    granted_at: String::new(),
                }],
                ttl: Some(120),
            }
        );

        assert_eq!(
            parse_mod_vip_response(br#"{"mods":"nope","ttl":"60"}"#).unwrap(),
            IvrModVip {
                mods: vec![],
                vips: vec![],
                ttl: None,
            }
        );

        assert_eq!(compute_mod_vip_cache_ttl(Some(5)), Duration::from_secs(30));
        assert_eq!(
            compute_mod_vip_cache_ttl(Some(120)),
            Duration::from_secs(120)
        );
        assert_eq!(
            compute_mod_vip_cache_ttl(Some(999)),
            Duration::from_secs(300)
        );
        assert_eq!(compute_mod_vip_cache_ttl(None), Duration::from_secs(60));
    }
}
