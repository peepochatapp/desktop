use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use peepochat_model::{
    CatalogEmote, EmoteImage, EmoteOwner, EmoteProvider, ImageSize, normalize_login,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

pub const THIRD_PARTY_NEGATIVE_TTL_MS: u64 = 30_000;
pub const THIRD_PARTY_NEGATIVE_TTL: Duration = Duration::from_millis(THIRD_PARTY_NEGATIVE_TTL_MS);
const SEVENTV_REFRESH_ATTEMPTS: usize = 3;
pub const THIRD_PARTY_EMOTE_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
pub const SEVENTV_EMOTE_FLAG_ZERO_WIDTH: u32 = 1 << 8;

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("HTTP request to {url} failed with status {status}")]
    HttpStatus { url: String, status: u16 },
    #[error("transport error: {0}")]
    Transport(String),
    #[error("failed to parse provider response: {0}")]
    Parse(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThirdPartyEmoteFetchOptions {
    pub bttv_enabled: bool,
    pub ffz_enabled: bool,
    pub seventv_enabled: bool,
    pub show_unlisted_emotes: bool,
}

impl Default for ThirdPartyEmoteFetchOptions {
    fn default() -> Self {
        Self {
            bttv_enabled: true,
            ffz_enabled: true,
            seventv_enabled: true,
            show_unlisted_emotes: true,
        }
    }
}

impl ThirdPartyEmoteFetchOptions {
    pub fn is_provider_enabled(&self, provider: EmoteProvider) -> bool {
        match provider {
            EmoteProvider::Twitch => true,
            EmoteProvider::Bttv => self.bttv_enabled,
            EmoteProvider::Ffz => self.ffz_enabled,
            EmoteProvider::SevenTv => self.seventv_enabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeventvEmoteRenderOptions {
    pub zero_width_enabled: bool,
    pub show_unlisted_emotes: bool,
}

impl Default for SeventvEmoteRenderOptions {
    fn default() -> Self {
        Self {
            zero_width_enabled: true,
            show_unlisted_emotes: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ProviderLoadStatus {
    Ok,
    Failed,
    #[default]
    Disabled,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderEmotes {
    pub status: ProviderLoadStatus,
    pub emotes: Vec<Arc<CatalogEmote>>,
}

impl ProviderEmotes {
    pub fn ok(emotes: Vec<Arc<CatalogEmote>>) -> Self {
        Self {
            status: ProviderLoadStatus::Ok,
            emotes,
        }
    }

    pub fn failed() -> Self {
        Self {
            status: ProviderLoadStatus::Failed,
            emotes: Vec::new(),
        }
    }

    pub fn disabled() -> Self {
        Self {
            status: ProviderLoadStatus::Disabled,
            emotes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlobalEmotes {
    pub bttv: ProviderEmotes,
    pub ffz: ProviderEmotes,
    pub seventv: ProviderEmotes,
}

impl GlobalEmotes {
    pub fn is_complete(&self) -> bool {
        self.bttv.status != ProviderLoadStatus::Failed
            && self.ffz.status != ProviderLoadStatus::Failed
            && self.seventv.status != ProviderLoadStatus::Failed
    }

    pub fn for_provider(&self, provider: EmoteProvider) -> Option<&ProviderEmotes> {
        match provider {
            EmoteProvider::Bttv => Some(&self.bttv),
            EmoteProvider::Ffz => Some(&self.ffz),
            EmoteProvider::SevenTv => Some(&self.seventv),
            EmoteProvider::Twitch => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomEmotes {
    pub bttv: ProviderEmotes,
    pub ffz: ProviderEmotes,
    pub seventv: ProviderEmotes,
    pub seventv_binding: Option<SevenTvRoomBinding>,
}

impl RoomEmotes {
    pub fn is_complete(&self) -> bool {
        self.bttv.status != ProviderLoadStatus::Failed
            && self.ffz.status != ProviderLoadStatus::Failed
            && self.seventv.status != ProviderLoadStatus::Failed
    }

    pub fn for_provider(&self, provider: EmoteProvider) -> Option<&ProviderEmotes> {
        match provider {
            EmoteProvider::Bttv => Some(&self.bttv),
            EmoteProvider::Ffz => Some(&self.ffz),
            EmoteProvider::SevenTv => Some(&self.seventv),
            EmoteProvider::Twitch => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvRoomBinding {
    pub emote_set_id: String,
    pub seventv_user_id: String,
    pub twitch_connection_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedSevenTvSet {
    pub emotes: Vec<Arc<CatalogEmote>>,
    pub set_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvFile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvHost {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub files: Vec<SevenTvFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvOwnerConnection {
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvOwner {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub connections: Vec<SevenTvOwnerConnection>,
}

impl SevenTvOwner {
    pub fn twitch_login(&self) -> Option<String> {
        self.connections
            .iter()
            .filter(|connection| {
                connection
                    .platform
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case("TWITCH"))
            })
            .find_map(|connection| non_empty_trimmed(connection.username.as_deref()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvEmoteData {
    #[serde(default)]
    pub host: Option<SevenTvHost>,
    #[serde(default)]
    pub alias: Vec<String>,
    #[serde(default)]
    pub flags: Option<u32>,
    #[serde(default)]
    pub listed: Option<bool>,
    #[serde(default)]
    pub animated: Option<bool>,
    #[serde(default)]
    pub owner: Option<SevenTvOwner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SevenTvActiveEmote {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub data: Option<SevenTvEmoteData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SevenTvEmoteSetPayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    emotes: Vec<SevenTvActiveEmote>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SevenTvUserPayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    connections: Vec<SevenTvOwnerConnection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SevenTvUserResponsePayload {
    #[serde(default)]
    emote_set: Option<SevenTvEmoteSetPayload>,
    #[serde(default)]
    user: Option<SevenTvUserPayload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct BetterTtvOwnerPayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct BetterTtvEmotePayload {
    #[serde(default)]
    id: String,
    #[serde(default)]
    code: String,
    #[serde(default, rename = "imageType")]
    image_type: Option<String>,
    #[serde(default)]
    animated: Option<bool>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default, rename = "userId")]
    user_id: Option<String>,
    #[serde(default)]
    user: Option<BetterTtvOwnerPayload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct BetterTtvUserResponsePayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default, rename = "channelEmotes")]
    channel_emotes: Vec<BetterTtvEmotePayload>,
    #[serde(default, rename = "sharedEmotes")]
    shared_emotes: Vec<BetterTtvEmotePayload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FfzOwnerPayload {
    #[serde(default, rename = "_id")]
    id: Option<serde_json::Value>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FfzEmotePayload {
    #[serde(default)]
    id: Option<serde_json::Value>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    urls: BTreeMap<String, String>,
    #[serde(default)]
    animated: Option<BTreeMap<String, String>>,
    #[serde(default)]
    owner: Option<FfzOwnerPayload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FfzSetPayload {
    #[serde(default)]
    emoticons: Vec<FfzEmotePayload>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FfzGlobalResponsePayload {
    #[serde(default)]
    default_sets: Vec<serde_json::Value>,
    #[serde(default)]
    sets: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FfzRoomResponsePayload {
    #[serde(default)]
    sets: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSevenTvEmoteSet {
    pub id: Option<String>,
    pub name: String,
    pub emotes: Vec<Arc<CatalogEmote>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSevenTvRoom {
    pub binding: Option<SevenTvRoomBinding>,
    pub emotes: Vec<Arc<CatalogEmote>>,
}

fn build_url_with_segment(base: &str, segment: &str) -> String {
    if let Ok(mut parsed) = Url::parse(base) {
        if let Ok(mut segments) = parsed.path_segments_mut() {
            segments.push(segment);
        }
        return parsed.to_string();
    }
    format!("{base}/{segment}")
}

pub fn bttv_global_url() -> String {
    "https://api.betterttv.net/3/cached/emotes/global".to_string()
}

pub fn bttv_room_url(room_id: &str) -> String {
    build_url_with_segment("https://api.betterttv.net/3/cached/users/twitch", room_id)
}

pub fn ffz_global_url() -> String {
    "https://api.frankerfacez.com/v1/set/global".to_string()
}

pub fn ffz_room_url(room_id: &str) -> String {
    build_url_with_segment("https://api.frankerfacez.com/v1/room/id", room_id)
}

pub fn emote_page_url(provider: EmoteProvider, id: &str) -> Option<String> {
    let base = match provider {
        EmoteProvider::SevenTv => "https://7tv.app/emotes",
        EmoteProvider::Bttv => "https://betterttv.com/emotes",
        EmoteProvider::Ffz => "https://www.frankerfacez.com/emoticon",
        EmoteProvider::Twitch => return None,
    };
    (!id.trim().is_empty() && !matches!(id, "." | "..")).then(|| build_url_with_segment(base, id))
}

#[derive(Debug, Deserialize)]
pub struct SevenTvDetails {
    pub name: Option<String>,
    pub owner: Option<SevenTvOwner>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SevenTvDetailsResponse {
    Active { data: SevenTvDetails },
    Direct(SevenTvDetails),
}

pub async fn fetch_seventv_details(
    http: &reqwest::Client,
    id: &str,
) -> Result<SevenTvDetails, reqwest::Error> {
    let url = build_url_with_segment("https://7tv.io/v3/emotes", id);
    let response = http.get(url).send().await?.error_for_status()?;
    let (SevenTvDetailsResponse::Active { data } | SevenTvDetailsResponse::Direct(data)) =
        response.json().await?;
    Ok(data)
}

pub fn seventv_global_url() -> String {
    "https://7tv.io/v3/emote-sets/global".to_string()
}

pub fn seventv_room_url(room_id: &str) -> String {
    build_url_with_segment("https://7tv.io/v3/users/twitch", room_id)
}

pub fn seventv_emote_set_url(emote_set_id: &str) -> String {
    build_url_with_segment("https://7tv.io/v3/emote-sets", emote_set_id)
}

fn non_empty_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn json_id_to_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => non_empty_trimmed(Some(s.as_str())),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn normalize_protocol_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("//") {
        Some(format!("https:{trimmed}"))
    } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_string())
    } else {
        Some(format!("https://{trimmed}"))
    }
}

fn size_if_positive(width: Option<u32>, height: Option<u32>) -> Option<ImageSize> {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(ImageSize {
            width: w,
            height: h,
        }),
        _ => None,
    }
}

struct BttvChannelOwner<'a> {
    bttv_user_id: &'a str,
    login: &'a str,
}

fn bttv_cdn_url(emote_id: &str, scale: &str) -> String {
    if !emote_id.is_empty()
        && emote_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return format!("https://cdn.betterttv.net/emote/{emote_id}/{scale}.webp");
    }
    if let Ok(mut parsed) = Url::parse("https://cdn.betterttv.net/emote") {
        if let Ok(mut segments) = parsed.path_segments_mut() {
            segments.push(emote_id);
            segments.push(&format!("{scale}.webp"));
        }
        return parsed.to_string();
    }
    format!("https://cdn.betterttv.net/emote/{emote_id}/{scale}.webp")
}

fn map_bttv_emote(
    emote: &BetterTtvEmotePayload,
    channel_owner: Option<&BttvChannelOwner<'_>>,
) -> Option<CatalogEmote> {
    let id = emote.id.trim();
    let code = emote.code.trim();
    if id.is_empty() || code.is_empty() {
        return None;
    }

    let owner = resolve_bttv_owner(emote, channel_owner);
    let animated = emote.animated.or_else(|| {
        emote
            .image_type
            .as_deref()
            .map(|t| t.eq_ignore_ascii_case("gif"))
    });

    Some(CatalogEmote {
        id: id.to_string(),
        code: code.to_string(),
        provider: EmoteProvider::Bttv,
        image: EmoteImage {
            url_1x: bttv_cdn_url(id, "1x").into(),
            url_2x: Some(bttv_cdn_url(id, "2x").into()),
            url_4x: Some(bttv_cdn_url(id, "3x").into()),
            size_1x: size_if_positive(emote.width, emote.height),
        },
        zero_width: false,
        listed: true,
        animated,
        owner,
        aliases: Vec::new(),
    })
}

fn resolve_bttv_owner(
    emote: &BetterTtvEmotePayload,
    channel_owner: Option<&BttvChannelOwner<'_>>,
) -> Option<EmoteOwner> {
    let login = emote
        .user
        .as_ref()
        .and_then(|u| non_empty_trimmed(u.name.as_deref()));
    let display_name = emote
        .user
        .as_ref()
        .and_then(|u| non_empty_trimmed(u.display_name.as_deref()))
        .or_else(|| login.clone());
    let owner_id = emote
        .user
        .as_ref()
        .and_then(|u| non_empty_trimmed(u.id.as_deref()))
        .or_else(|| non_empty_trimmed(emote.user_id.as_deref()));

    if display_name.is_some() {
        return Some(EmoteOwner {
            id: owner_id,
            login,
            display_name,
        });
    }

    if let Some(channel) = channel_owner
        && emote.user_id.as_deref() == Some(channel.bttv_user_id)
    {
        return Some(EmoteOwner {
            id: Some(channel.bttv_user_id.to_string()),
            login: Some(channel.login.to_string()),
            display_name: Some(channel.login.to_string()),
        });
    }

    None
}

pub fn parse_bttv_global_response(body: &str) -> Result<Vec<Arc<CatalogEmote>>, serde_json::Error> {
    let payload: Vec<BetterTtvEmotePayload> = serde_json::from_str(body)?;
    let mut emotes: Vec<Arc<CatalogEmote>> = payload
        .iter()
        .filter_map(|emote| map_bttv_emote(emote, None).map(Arc::new))
        .collect();
    emotes.shrink_to_fit();
    Ok(emotes)
}

pub fn parse_bttv_room_response(
    body: &str,
    channel_login: Option<&str>,
) -> Result<Vec<Arc<CatalogEmote>>, serde_json::Error> {
    let payload: BetterTtvUserResponsePayload = serde_json::from_str(body)?;
    let normalized_login = channel_login
        .map(normalize_login)
        .filter(|login| !login.is_empty());
    let channel_owner = match (
        non_empty_trimmed(payload.id.as_deref()),
        normalized_login.as_deref(),
    ) {
        (Some(ref bttv_user_id), Some(login)) => Some((bttv_user_id.clone(), login.to_string())),
        _ => None,
    };

    let owner_ref = channel_owner.as_ref().map(|(id, login)| BttvChannelOwner {
        bttv_user_id: id.as_str(),
        login: login.as_str(),
    });

    let mut emotes: Vec<Arc<CatalogEmote>> = payload
        .channel_emotes
        .iter()
        .chain(payload.shared_emotes.iter())
        .filter_map(|emote| map_bttv_emote(emote, owner_ref.as_ref()).map(Arc::new))
        .collect();
    emotes.shrink_to_fit();
    Ok(emotes)
}

fn pick_ffz_scale(
    animated: Option<&BTreeMap<String, String>>,
    urls: &BTreeMap<String, String>,
    scale: &str,
) -> Option<String> {
    animated
        .and_then(|map| map.get(scale))
        .and_then(|raw| normalize_protocol_url(raw))
        .or_else(|| urls.get(scale).and_then(|raw| normalize_protocol_url(raw)))
}

fn map_ffz_emote(emote: &FfzEmotePayload) -> Option<CatalogEmote> {
    let id = emote.id.as_ref().and_then(json_id_to_string)?;
    let code = emote.name.trim();
    if code.is_empty() {
        return None;
    }

    let url_1x = pick_ffz_scale(emote.animated.as_ref(), &emote.urls, "1")?;
    let url_2x = pick_ffz_scale(emote.animated.as_ref(), &emote.urls, "2");
    let url_4x = pick_ffz_scale(emote.animated.as_ref(), &emote.urls, "4");

    let has_animated = emote
        .animated
        .as_ref()
        .is_some_and(|map| map.values().any(|url| !url.trim().is_empty()));

    let owner = emote.owner.as_ref().and_then(|owner| {
        let owner_id = owner.id.as_ref().and_then(json_id_to_string);
        let login = non_empty_trimmed(owner.name.as_deref());
        let display_name =
            non_empty_trimmed(owner.display_name.as_deref()).or_else(|| login.clone());
        if owner_id.is_none() && login.is_none() && display_name.is_none() {
            None
        } else {
            Some(EmoteOwner {
                id: owner_id,
                login,
                display_name,
            })
        }
    });

    Some(CatalogEmote {
        id,
        code: code.to_string(),
        provider: EmoteProvider::Ffz,
        image: EmoteImage {
            url_1x: url_1x.into(),
            url_2x: url_2x.map(Into::into),
            url_4x: url_4x.map(Into::into),
            size_1x: size_if_positive(emote.width, emote.height),
        },
        zero_width: false,
        listed: !emote.hidden.unwrap_or(false),
        animated: Some(has_animated),
        owner,
        aliases: Vec::new(),
    })
}

pub fn parse_ffz_global_response(body: &str) -> Result<Vec<Arc<CatalogEmote>>, serde_json::Error> {
    let payload: FfzGlobalResponsePayload = serde_json::from_str(body)?;
    let default_sets: HashSet<String> = payload
        .default_sets
        .iter()
        .filter_map(json_id_to_string)
        .collect();

    let mut emotes = Vec::new();
    for (set_id, value) in payload.sets {
        if !default_sets.is_empty() && !default_sets.contains(&set_id) {
            continue;
        }
        let Ok(set) = serde_json::from_value::<FfzSetPayload>(value) else {
            continue;
        };
        for emote in &set.emoticons {
            if let Some(mapped) = map_ffz_emote(emote) {
                emotes.push(Arc::new(mapped));
            }
        }
    }

    emotes.shrink_to_fit();
    Ok(emotes)
}

pub fn parse_ffz_room_response(body: &str) -> Result<Vec<Arc<CatalogEmote>>, serde_json::Error> {
    let payload: FfzRoomResponsePayload = serde_json::from_str(body)?;
    let mut emotes = Vec::new();
    for value in payload.sets.into_values() {
        let Ok(set) = serde_json::from_value::<FfzSetPayload>(value) else {
            continue;
        };
        for emote in &set.emoticons {
            if let Some(mapped) = map_ffz_emote(emote) {
                emotes.push(Arc::new(mapped));
            }
        }
    }
    emotes.shrink_to_fit();
    Ok(emotes)
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack.len() >= prefix.len()
        && haystack.is_char_boundary(prefix.len())
        && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn ends_with_ignore_ascii_case(haystack: &str, suffix: &str) -> bool {
    if haystack.len() < suffix.len() {
        return false;
    }
    let start = haystack.len() - suffix.len();
    haystack.is_char_boundary(start) && haystack[start..].eq_ignore_ascii_case(suffix)
}

fn is_avif_file(file: &SevenTvFile) -> bool {
    ends_with_ignore_ascii_case(&file.name, ".avif")
        || file
            .format
            .as_deref()
            .is_some_and(|fmt| fmt.eq_ignore_ascii_case("avif"))
}

fn is_supported_seventv_file(file: &SevenTvFile) -> bool {
    if file.name.trim().is_empty() || is_avif_file(file) {
        return false;
    }
    ends_with_ignore_ascii_case(&file.name, ".webp")
        || ends_with_ignore_ascii_case(&file.name, ".gif")
        || ends_with_ignore_ascii_case(&file.name, ".png")
}

fn pick_seventv_scale_file<'a>(
    files: &'a [SevenTvFile],
    scale_prefix: &str,
) -> Option<&'a SevenTvFile> {
    if let Some(file) = files.iter().find(|f| {
        f.name.len() == scale_prefix.len() + 4
            && starts_with_ignore_ascii_case(&f.name, scale_prefix)
            && ends_with_ignore_ascii_case(&f.name, "webp")
    }) {
        return Some(file);
    }

    files.iter().find(|f| {
        is_supported_seventv_file(f) && starts_with_ignore_ascii_case(&f.name, scale_prefix)
    })
}

fn build_seventv_image(host: &SevenTvHost) -> Option<EmoteImage> {
    let base_url = normalize_protocol_url(&host.url)?;
    let base_url = base_url.trim_end_matches('/');
    if host.files.is_empty() {
        return None;
    }

    let file_1x = pick_seventv_scale_file(&host.files, "1x.")
        .or_else(|| host.files.iter().find(|f| is_supported_seventv_file(f)));

    let url_1x = match file_1x {
        Some(file) => format!("{base_url}/{}", file.name.trim()),
        None => format!("{base_url}/1x.webp"),
    };

    let url_2x = pick_seventv_scale_file(&host.files, "2x.")
        .map(|file| format!("{base_url}/{}", file.name.trim()));
    let url_4x = pick_seventv_scale_file(&host.files, "4x.")
        .or_else(|| pick_seventv_scale_file(&host.files, "3x."))
        .map(|file| format!("{base_url}/{}", file.name.trim()));

    let size_1x = file_1x
        .and_then(|f| size_if_positive(f.width, f.height))
        .or_else(|| {
            host.files
                .iter()
                .find(|f| starts_with_ignore_ascii_case(&f.name, "1x."))
                .and_then(|f| size_if_positive(f.width, f.height))
        });

    Some(EmoteImage {
        url_1x: url_1x.into(),
        url_2x: url_2x.map(Into::into),
        url_4x: url_4x.map(Into::into),
        size_1x,
    })
}

pub fn map_seventv_active_emote(emote: &SevenTvActiveEmote) -> Option<CatalogEmote> {
    let id = emote.id.trim();
    let code = emote.name.trim();
    if id.is_empty() || code.is_empty() {
        return None;
    }

    let data = emote.data.as_ref()?;
    let host = data.host.as_ref()?;
    let image = build_seventv_image(host)?;

    let owner = data.owner.as_ref().and_then(|owner| {
        let owner_id = non_empty_trimmed(owner.id.as_deref());
        let display_name = non_empty_trimmed(owner.display_name.as_deref())
            .or_else(|| non_empty_trimmed(owner.username.as_deref()));
        let login = owner.twitch_login();
        if owner_id.is_none() && login.is_none() && display_name.is_none() {
            None
        } else {
            Some(EmoteOwner {
                id: owner_id,
                login,
                display_name,
            })
        }
    });

    let flags = data.flags.unwrap_or(0);
    let zero_width = (flags & SEVENTV_EMOTE_FLAG_ZERO_WIDTH) != 0;
    let listed = data.listed.unwrap_or(true);
    let aliases = data
        .alias
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    Some(CatalogEmote {
        id: id.to_string(),
        code: code.to_string(),
        provider: EmoteProvider::SevenTv,
        image,
        zero_width,
        listed,
        animated: data.animated,
        owner,
        aliases,
    })
}

pub fn parse_seventv_emote_set_response(
    body: &str,
) -> Result<ParsedSevenTvEmoteSet, serde_json::Error> {
    let payload: SevenTvEmoteSetPayload = serde_json::from_str(body)?;
    let mut emotes: Vec<Arc<CatalogEmote>> = payload
        .emotes
        .iter()
        .filter_map(|e| map_seventv_active_emote(e).map(Arc::new))
        .collect();
    emotes.shrink_to_fit();
    let name =
        non_empty_trimmed(payload.name.as_deref()).unwrap_or_else(|| "emote set".to_string());

    Ok(ParsedSevenTvEmoteSet {
        id: non_empty_trimmed(payload.id.as_deref()),
        name,
        emotes,
    })
}

pub fn parse_seventv_room_response(body: &str) -> Result<ParsedSevenTvRoom, serde_json::Error> {
    let payload: SevenTvUserResponsePayload = serde_json::from_str(body)?;
    let emote_set_id = payload
        .emote_set
        .as_ref()
        .and_then(|s| non_empty_trimmed(s.id.as_deref()))
        .unwrap_or_default();
    let seventv_user_id = payload
        .user
        .as_ref()
        .and_then(|u| non_empty_trimmed(u.id.as_deref()))
        .unwrap_or_default();
    let twitch_connection_index = payload
        .user
        .as_ref()
        .and_then(|u| {
            u.connections.iter().position(|c| {
                c.platform
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case("TWITCH"))
            })
        })
        .unwrap_or(0);

    let binding = if !emote_set_id.is_empty() || !seventv_user_id.is_empty() {
        Some(SevenTvRoomBinding {
            emote_set_id,
            seventv_user_id,
            twitch_connection_index,
        })
    } else {
        None
    };

    let mut emotes: Vec<Arc<CatalogEmote>> = payload
        .emote_set
        .as_ref()
        .map(|set| {
            set.emotes
                .iter()
                .filter_map(|e| map_seventv_active_emote(e).map(Arc::new))
                .collect()
        })
        .unwrap_or_default();
    emotes.shrink_to_fit();

    Ok(ParsedSevenTvRoom { binding, emotes })
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait HttpTransport: Send + Sync {
    fn get(&self, url: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>>;
}

struct ReqwestTransport {
    client: reqwest::Client,
}

impl HttpTransport for ReqwestTransport {
    fn get(&self, url: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let client = self.client.clone();
        Box::pin(async move {
            let response = client
                .get(&url)
                .timeout(THIRD_PARTY_EMOTE_FETCH_TIMEOUT)
                .send()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let status = response.status().as_u16();
            let body = response
                .text()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            Ok(HttpResponse { status, body })
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ThirdPartyProvider {
    Bttv,
    Ffz,
    SevenTv,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CacheKey {
    Global(ThirdPartyProvider),
    Room(String, ThirdPartyProvider),
}

#[derive(Debug, Clone)]
enum CacheEntry {
    Ok(Vec<Arc<CatalogEmote>>),
    Failed(Instant),
}

#[derive(Debug, Clone)]
struct ProviderOutcome {
    ok: bool,
    emotes: Vec<Arc<CatalogEmote>>,
}

struct InflightRequest {
    id: u64,
    tx: watch::Sender<Option<ProviderOutcome>>,
}

#[derive(Default)]
struct ServiceState {
    next_request_id: u64,
    cache: HashMap<CacheKey, CacheEntry>,
    inflight: HashMap<CacheKey, InflightRequest>,
    room_seventv_bindings: HashMap<String, SevenTvRoomBinding>,
    room_seventv_set_request_seq: HashMap<String, u64>,
    room_seventv_revisions: HashMap<String, u64>,
    seventv_emote_set_rooms: HashMap<String, HashSet<String>>,
    seventv_user_rooms: HashMap<String, HashSet<String>>,
}

impl ServiceState {
    fn next_id(&mut self) -> u64 {
        self.next_request_id += 1;
        self.next_request_id
    }

    fn bump_seventv_room_revision(&mut self, room_id: &str) {
        let revision = self.next_id();
        self.room_seventv_revisions
            .insert(room_id.to_string(), revision);
    }

    fn apply_seventv_room_binding(&mut self, room_id: &str, binding: Option<SevenTvRoomBinding>) {
        match binding {
            Some(binding) => self.set_seventv_room_binding(room_id, binding),
            None => self.clear_seventv_room_binding(room_id),
        }
    }

    fn set_seventv_room_binding(&mut self, room_id: &str, binding: SevenTvRoomBinding) {
        if let Some(previous) = self.room_seventv_bindings.get(room_id).cloned() {
            remove_room_from_index(
                &mut self.seventv_emote_set_rooms,
                &previous.emote_set_id,
                room_id,
            );
            remove_room_from_index(
                &mut self.seventv_user_rooms,
                &previous.seventv_user_id,
                room_id,
            );
        }
        add_room_to_index(
            &mut self.seventv_emote_set_rooms,
            &binding.emote_set_id,
            room_id,
        );
        add_room_to_index(
            &mut self.seventv_user_rooms,
            &binding.seventv_user_id,
            room_id,
        );
        self.room_seventv_bindings
            .insert(room_id.to_string(), binding);
    }

    fn clear_seventv_room_binding(&mut self, room_id: &str) {
        if let Some(previous) = self.room_seventv_bindings.remove(room_id) {
            remove_room_from_index(
                &mut self.seventv_emote_set_rooms,
                &previous.emote_set_id,
                room_id,
            );
            remove_room_from_index(
                &mut self.seventv_user_rooms,
                &previous.seventv_user_id,
                room_id,
            );
        }
    }

    fn get_room_seventv_emotes(&self, room_id: &str) -> Option<&Vec<Arc<CatalogEmote>>> {
        match self.cache.get(&CacheKey::Room(
            room_id.to_string(),
            ThirdPartyProvider::SevenTv,
        )) {
            Some(CacheEntry::Ok(emotes)) => Some(emotes),
            _ => None,
        }
    }

    fn get_room_seventv_emotes_mut(
        &mut self,
        room_id: &str,
    ) -> Option<&mut Vec<Arc<CatalogEmote>>> {
        match self.cache.get_mut(&CacheKey::Room(
            room_id.to_string(),
            ThirdPartyProvider::SevenTv,
        )) {
            Some(CacheEntry::Ok(emotes)) => Some(emotes),
            _ => None,
        }
    }

    fn set_room_seventv_emotes(&mut self, room_id: &str, emotes: Vec<Arc<CatalogEmote>>) {
        self.cache.insert(
            CacheKey::Room(room_id.to_string(), ThirdPartyProvider::SevenTv),
            CacheEntry::Ok(emotes),
        );
        self.bump_seventv_room_revision(room_id);
    }
}

fn add_room_to_index(index: &mut HashMap<String, HashSet<String>>, key: &str, room_id: &str) {
    let normalized = key.trim();
    if normalized.is_empty() {
        return;
    }
    index
        .entry(normalized.to_string())
        .or_default()
        .insert(room_id.to_string());
}

fn remove_room_from_index(index: &mut HashMap<String, HashSet<String>>, key: &str, room_id: &str) {
    let normalized = key.trim();
    if normalized.is_empty() {
        return;
    }
    if let Some(rooms) = index.get_mut(normalized) {
        rooms.remove(room_id);
        if rooms.is_empty() {
            index.remove(normalized);
        }
    }
}

struct InflightGuard {
    state: Arc<Mutex<ServiceState>>,
    key: CacheKey,
    req_id: u64,
    completed: bool,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .inflight
            .get(&self.key)
            .is_some_and(|e| e.id == self.req_id)
        {
            guard.inflight.remove(&self.key);
        }
    }
}

struct ServiceInner {
    transport: Arc<dyn HttpTransport>,
    state: Arc<Mutex<ServiceState>>,
    negative_ttl: Duration,
}

#[derive(Clone)]
pub struct ThirdPartyEmoteService {
    inner: Arc<ServiceInner>,
}

impl Default for ThirdPartyEmoteService {
    fn default() -> Self {
        Self::new()
    }
}

impl ThirdPartyEmoteService {
    pub fn new() -> Self {
        Self::with_client(reqwest::Client::new())
    }

    pub fn with_client(client: reqwest::Client) -> Self {
        Self::with_transport(Arc::new(ReqwestTransport { client }))
    }

    pub fn with_transport(transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            inner: Arc::new(ServiceInner {
                transport,
                state: Arc::new(Mutex::new(ServiceState::default())),
                negative_ttl: THIRD_PARTY_NEGATIVE_TTL,
            }),
        }
    }

    pub async fn load_global(&self, options: &ThirdPartyEmoteFetchOptions) -> GlobalEmotes {
        let (bttv, ffz, seventv) = tokio::join!(
            async {
                if !options.bttv_enabled {
                    return ProviderEmotes::disabled();
                }
                self.load_provider(CacheKey::Global(ThirdPartyProvider::Bttv), None, false)
                    .await
            },
            async {
                if !options.ffz_enabled {
                    return ProviderEmotes::disabled();
                }
                self.load_provider(CacheKey::Global(ThirdPartyProvider::Ffz), None, false)
                    .await
            },
            async {
                if !options.seventv_enabled {
                    return ProviderEmotes::disabled();
                }
                let mut loaded = self
                    .load_provider(CacheKey::Global(ThirdPartyProvider::SevenTv), None, false)
                    .await;
                filter_seventv_unlisted(&mut loaded.emotes, options.show_unlisted_emotes);
                loaded
            },
        );

        GlobalEmotes { bttv, ffz, seventv }
    }

    pub async fn load_room(
        &self,
        room_id: &str,
        options: &ThirdPartyEmoteFetchOptions,
    ) -> RoomEmotes {
        self.load_room_with_login(room_id, None, options).await
    }

    pub async fn load_room_with_login(
        &self,
        room_id: &str,
        channel_login: Option<&str>,
        options: &ThirdPartyEmoteFetchOptions,
    ) -> RoomEmotes {
        let room_key_bttv = CacheKey::Room(room_id.to_string(), ThirdPartyProvider::Bttv);
        let room_key_ffz = CacheKey::Room(room_id.to_string(), ThirdPartyProvider::Ffz);
        let room_key_7tv = CacheKey::Room(room_id.to_string(), ThirdPartyProvider::SevenTv);

        let (bttv, ffz, seventv) = tokio::join!(
            async {
                if !options.bttv_enabled {
                    return ProviderEmotes::disabled();
                }
                self.load_provider(room_key_bttv, channel_login, true).await
            },
            async {
                if !options.ffz_enabled {
                    return ProviderEmotes::disabled();
                }
                self.load_provider(room_key_ffz, None, true).await
            },
            async {
                if !options.seventv_enabled {
                    return ProviderEmotes::disabled();
                }
                let mut loaded = self.load_provider(room_key_7tv, None, true).await;
                filter_seventv_unlisted(&mut loaded.emotes, options.show_unlisted_emotes);
                loaded
            },
        );

        let seventv_binding = if options.seventv_enabled {
            self.get_seventv_room_binding(room_id)
        } else {
            None
        };

        RoomEmotes {
            bttv,
            ffz,
            seventv,
            seventv_binding,
        }
    }

    async fn load_provider(
        &self,
        key: CacheKey,
        channel_login: Option<&str>,
        _is_room: bool,
    ) -> ProviderEmotes {
        enum Action {
            Cached(ProviderEmotes),
            Wait(watch::Receiver<Option<ProviderOutcome>>),
            Fetch {
                req_id: u64,
                tx: watch::Sender<Option<ProviderOutcome>>,
            },
        }

        let action = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = state.cache.get(&key) {
                match entry {
                    CacheEntry::Ok(emotes) => Action::Cached(ProviderEmotes::ok(emotes.clone())),
                    CacheEntry::Failed(failed_at)
                        if Instant::now().saturating_duration_since(*failed_at)
                            < self.inner.negative_ttl =>
                    {
                        Action::Cached(ProviderEmotes::failed())
                    }
                    CacheEntry::Failed(_) => {
                        if let Some(pending) = state.inflight.get(&key) {
                            Action::Wait(pending.tx.subscribe())
                        } else {
                            state.next_request_id += 1;
                            let req_id = state.next_request_id;
                            let (tx, _) = watch::channel(None);
                            state.inflight.insert(
                                key.clone(),
                                InflightRequest {
                                    id: req_id,
                                    tx: tx.clone(),
                                },
                            );
                            Action::Fetch { req_id, tx }
                        }
                    }
                }
            } else if let Some(pending) = state.inflight.get(&key) {
                Action::Wait(pending.tx.subscribe())
            } else {
                state.next_request_id += 1;
                let req_id = state.next_request_id;
                let (tx, _) = watch::channel(None);
                state.inflight.insert(
                    key.clone(),
                    InflightRequest {
                        id: req_id,
                        tx: tx.clone(),
                    },
                );
                Action::Fetch { req_id, tx }
            }
        };

        match action {
            Action::Cached(result) => result,
            Action::Wait(mut rx) => match rx.wait_for(|v| v.is_some()).await {
                Ok(guard) => match guard.as_ref() {
                    Some(outcome) if outcome.ok => ProviderEmotes::ok(outcome.emotes.clone()),
                    _ => ProviderEmotes::failed(),
                },
                Err(_) => ProviderEmotes::failed(),
            },
            Action::Fetch { req_id, tx } => {
                let mut drop_guard = InflightGuard {
                    state: self.inner.state.clone(),
                    key: key.clone(),
                    req_id,
                    completed: false,
                };

                let fetch_result = self.fetch_for_key(&key, channel_login).await;

                let outcome = {
                    let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                    let is_current = state
                        .inflight
                        .get(&key)
                        .is_some_and(|entry| entry.id == req_id);
                    if is_current {
                        state.inflight.remove(&key);
                    }
                    drop_guard.completed = true;

                    match fetch_result {
                        Ok((emotes, seventv_binding)) => {
                            if is_current {
                                state
                                    .cache
                                    .insert(key.clone(), CacheEntry::Ok(emotes.clone()));
                                if let CacheKey::Room(ref room_id, ThirdPartyProvider::SevenTv) =
                                    key
                                {
                                    state.apply_seventv_room_binding(room_id, seventv_binding);
                                    state.bump_seventv_room_revision(room_id);
                                }
                            }
                            ProviderOutcome { ok: true, emotes }
                        }
                        Err(_) => {
                            if is_current
                                && !matches!(state.cache.get(&key), Some(CacheEntry::Ok(_)))
                            {
                                state
                                    .cache
                                    .insert(key.clone(), CacheEntry::Failed(Instant::now()));
                            }
                            ProviderOutcome {
                                ok: false,
                                emotes: Vec::new(),
                            }
                        }
                    }
                };

                let _ = tx.send(Some(outcome.clone()));

                if outcome.ok {
                    ProviderEmotes::ok(outcome.emotes)
                } else {
                    ProviderEmotes::failed()
                }
            }
        }
    }

    async fn fetch_for_key(
        &self,
        key: &CacheKey,
        channel_login: Option<&str>,
    ) -> Result<(Vec<Arc<CatalogEmote>>, Option<SevenTvRoomBinding>), ProviderError> {
        match key {
            CacheKey::Global(ThirdPartyProvider::Bttv) => {
                let body = self.get_ok_body(bttv_global_url()).await?;
                Ok((parse_bttv_global_response(&body)?, None))
            }
            CacheKey::Global(ThirdPartyProvider::Ffz) => {
                let body = self.get_ok_body(ffz_global_url()).await?;
                Ok((parse_ffz_global_response(&body)?, None))
            }
            CacheKey::Global(ThirdPartyProvider::SevenTv) => {
                let body = self.get_ok_body(seventv_global_url()).await?;
                let parsed = parse_seventv_emote_set_response(&body)?;
                Ok((parsed.emotes, None))
            }
            CacheKey::Room(room_id, ThirdPartyProvider::Bttv) => {
                match self.get_room_body(bttv_room_url(room_id)).await? {
                    Some(body) => Ok((parse_bttv_room_response(&body, channel_login)?, None)),
                    None => Ok((Vec::new(), None)),
                }
            }
            CacheKey::Room(room_id, ThirdPartyProvider::Ffz) => {
                match self.get_room_body(ffz_room_url(room_id)).await? {
                    Some(body) => Ok((parse_ffz_room_response(&body)?, None)),
                    None => Ok((Vec::new(), None)),
                }
            }
            CacheKey::Room(room_id, ThirdPartyProvider::SevenTv) => {
                match self.get_room_body(seventv_room_url(room_id)).await? {
                    Some(body) => {
                        let parsed = parse_seventv_room_response(&body)?;
                        Ok((parsed.emotes, parsed.binding))
                    }
                    None => Ok((Vec::new(), None)),
                }
            }
        }
    }

    async fn get_ok_body(&self, url: String) -> Result<String, ProviderError> {
        let response = self.inner.transport.get(url.clone()).await?;
        if (200..300).contains(&response.status) {
            Ok(response.body)
        } else {
            Err(ProviderError::HttpStatus {
                url,
                status: response.status,
            })
        }
    }

    async fn get_room_body(&self, url: String) -> Result<Option<String>, ProviderError> {
        let response = self.inner.transport.get(url.clone()).await?;
        if response.status == 404 {
            return Ok(None);
        }
        if (200..300).contains(&response.status) {
            Ok(Some(response.body))
        } else {
            Err(ProviderError::HttpStatus {
                url,
                status: response.status,
            })
        }
    }

    pub fn clear_room_cache(&self, room_id: &str) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        for provider in [
            ThirdPartyProvider::Bttv,
            ThirdPartyProvider::Ffz,
            ThirdPartyProvider::SevenTv,
        ] {
            let key = CacheKey::Room(room_id.to_string(), provider);
            state.cache.remove(&key);
            state.inflight.remove(&key);
        }
        state.room_seventv_set_request_seq.remove(room_id);
        state.room_seventv_revisions.remove(room_id);
        state.clear_seventv_room_binding(room_id);
    }

    pub fn clear_all_cache(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cache.clear();
        state.inflight.clear();
        state.room_seventv_set_request_seq.clear();
        state.room_seventv_revisions.clear();
        state.room_seventv_bindings.clear();
        state.seventv_emote_set_rooms.clear();
        state.seventv_user_rooms.clear();
    }

    pub fn get_seventv_room_binding(&self, room_id: &str) -> Option<SevenTvRoomBinding> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.room_seventv_bindings.get(room_id).cloned()
    }

    pub fn room_seventv_emotes(
        &self,
        room_id: &str,
        show_unlisted_emotes: bool,
    ) -> Option<Vec<Arc<CatalogEmote>>> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut emotes = state.get_room_seventv_emotes(room_id)?.clone();
        filter_seventv_unlisted(&mut emotes, show_unlisted_emotes);
        Some(emotes)
    }

    pub fn room_ids_for_seventv_emote_set(&self, emote_set_id: &str) -> Vec<String> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut rooms: Vec<String> = state
            .seventv_emote_set_rooms
            .get(emote_set_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        rooms.sort();
        rooms
    }

    pub fn room_ids_for_seventv_user(&self, user_id: &str) -> Vec<String> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut rooms: Vec<String> = state
            .seventv_user_rooms
            .get(user_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        rooms.sort();
        rooms
    }

    pub fn apply_seventv_channel_emote_add(
        &self,
        room_id: &str,
        raw: &SevenTvActiveEmote,
        show_unlisted_emotes: bool,
    ) -> Option<Arc<CatalogEmote>> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let current = state.get_room_seventv_emotes_mut(room_id)?;

        let entry = Arc::new(map_seventv_active_emote(raw)?);
        current.retain(|emote| emote.id != entry.id);
        current.push(entry.clone());
        state.bump_seventv_room_revision(room_id);

        if !show_unlisted_emotes && !entry.listed {
            return None;
        }
        Some(entry)
    }

    pub fn apply_seventv_channel_emote_remove(
        &self,
        room_id: &str,
        emote_id: &str,
    ) -> Option<Arc<CatalogEmote>> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let current = state.get_room_seventv_emotes_mut(room_id)?;

        let index = current.iter().position(|emote| emote.id == emote_id)?;
        let existing = current.remove(index);
        current.retain(|emote| emote.id != emote_id);
        state.bump_seventv_room_revision(room_id);
        Some(existing)
    }

    pub fn apply_seventv_channel_emote_rename(
        &self,
        room_id: &str,
        emote_id: &str,
        new_name: &str,
    ) -> Option<(Arc<CatalogEmote>, Arc<CatalogEmote>)> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let current = state.get_room_seventv_emotes_mut(room_id)?;

        let index = current.iter().position(|emote| emote.id == emote_id)?;
        let previous = current[index].clone();
        if previous.code == new_name {
            return None;
        }

        let mut updated = (*previous).clone();
        updated.code = new_name.to_string();
        let next = Arc::new(updated);
        current[index] = next.clone();
        state.bump_seventv_room_revision(room_id);
        Some((previous, next))
    }

    pub fn clear_seventv_channel_set(&self, room_id: &str) -> bool {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.get_room_seventv_emotes(room_id).is_none() {
            return false;
        }
        state.room_seventv_set_request_seq.remove(room_id);
        state.set_room_seventv_emotes(room_id, Vec::new());
        if let Some(mut binding) = state.room_seventv_bindings.get(room_id).cloned() {
            binding.emote_set_id.clear();
            state.set_seventv_room_binding(room_id, binding);
        }
        true
    }

    pub async fn refresh_seventv_room(&self, room_id: &str) -> Result<bool, ProviderError> {
        for _ in 0..SEVENTV_REFRESH_ATTEMPTS {
            let revision = {
                let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.get_room_seventv_emotes(room_id).is_none() {
                    return Ok(false);
                }
                state.room_seventv_revisions.get(room_id).copied()
            };

            let (emotes, binding) = self
                .fetch_for_key(
                    &CacheKey::Room(room_id.to_string(), ThirdPartyProvider::SevenTv),
                    None,
                )
                .await?;

            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(current) = state.get_room_seventv_emotes(room_id) else {
                return Ok(false);
            };
            if state.room_seventv_revisions.get(room_id).copied() != revision {
                continue;
            }
            if *current == emotes && state.room_seventv_bindings.get(room_id) == binding.as_ref() {
                return Ok(false);
            }
            state.set_room_seventv_emotes(room_id, emotes);
            state.apply_seventv_room_binding(room_id, binding);
            return Ok(true);
        }
        Ok(false)
    }

    pub async fn replace_seventv_channel_emotes_from_set(
        &self,
        room_id: &str,
        emote_set_id: &str,
        show_unlisted_emotes: bool,
    ) -> Result<Option<ReplacedSevenTvSet>, ProviderError> {
        let request_seq = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.get_room_seventv_emotes(room_id).is_none() {
                return Ok(None);
            }
            let next_seq = state.next_id();
            state
                .room_seventv_set_request_seq
                .insert(room_id.to_string(), next_seq);
            next_seq
        };

        let body = self
            .get_ok_body(seventv_emote_set_url(emote_set_id))
            .await?;
        let parsed = parse_seventv_emote_set_response(&body)?;

        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.room_seventv_set_request_seq.get(room_id).copied() != Some(request_seq)
            || state.get_room_seventv_emotes(room_id).is_none()
        {
            return Ok(None);
        }

        state.set_room_seventv_emotes(room_id, parsed.emotes.clone());
        if let Some(mut binding) = state.room_seventv_bindings.get(room_id).cloned() {
            binding.emote_set_id = emote_set_id.to_string();
            state.set_seventv_room_binding(room_id, binding);
        }

        let mut visible = parsed.emotes;
        filter_seventv_unlisted(&mut visible, show_unlisted_emotes);

        Ok(Some(ReplacedSevenTvSet {
            emotes: visible,
            set_name: parsed.name,
        }))
    }
}

fn filter_seventv_unlisted(emotes: &mut Vec<Arc<CatalogEmote>>, show_unlisted_emotes: bool) {
    if !show_unlisted_emotes {
        emotes.retain(|emote| emote.listed);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use pretty_assertions::assert_eq;
    use tokio::sync::oneshot;

    use super::*;

    type MockHandler =
        dyn Fn(String) -> BoxFuture<'static, Result<HttpResponse, ProviderError>> + Send + Sync;

    struct MockTransport {
        handler: Arc<MockHandler>,
    }

    impl MockTransport {
        fn new<F, Fut>(f: F) -> Arc<Self>
        where
            F: Fn(String) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<HttpResponse, ProviderError>> + Send + 'static,
        {
            Arc::new(Self {
                handler: Arc::new(move |url| Box::pin(f(url))),
            })
        }
    }

    impl HttpTransport for MockTransport {
        fn get(&self, url: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            (self.handler)(url)
        }
    }

    fn json_ok(body: impl Into<String>) -> Result<HttpResponse, ProviderError> {
        Ok(HttpResponse {
            status: 200,
            body: body.into(),
        })
    }

    fn status_resp(status: u16) -> Result<HttpResponse, ProviderError> {
        Ok(HttpResponse {
            status,
            body: String::new(),
        })
    }

    #[test]
    fn emote_pages_use_provider_paths_and_escape_ids() {
        assert_eq!(
            emote_page_url(EmoteProvider::SevenTv, "a/b").as_deref(),
            Some("https://7tv.app/emotes/a%2Fb")
        );
        assert_eq!(
            emote_page_url(EmoteProvider::Ffz, "123").as_deref(),
            Some("https://www.frankerfacez.com/emoticon/123")
        );
        assert_eq!(
            emote_page_url(EmoteProvider::Bttv, "123").as_deref(),
            Some("https://betterttv.com/emotes/123")
        );
        assert!(emote_page_url(EmoteProvider::Twitch, "25").is_none());
        assert!(emote_page_url(EmoteProvider::Bttv, "").is_none());
    }

    #[test]
    fn parses_bttv_urls_metadata_and_channel_owner_fallback() {
        let body = r#"{
            "id": "bttv-u1",
            "channelEmotes": [
                {
                    "id": "55028cd2135896936880fdd7",
                    "code": "SourPls",
                    "imageType": "gif",
                    "width": 28,
                    "height": 28,
                    "userId": "bttv-u1"
                }
            ],
            "sharedEmotes": [
                {
                    "id": "5f1b0186cf6d2144653d2970",
                    "code": "catJAM",
                    "imageType": "gif",
                    "animated": true,
                    "user": {
                        "id": "u2",
                        "name": "authorlogin",
                        "displayName": "AuthorDisplay"
                    }
                }
            ]
        }"#;

        let emotes = parse_bttv_room_response(body, Some("#Streamer")).unwrap();
        assert_eq!(emotes.len(), 2);

        assert_eq!(emotes[0].code, "SourPls");
        assert_eq!(
            &*emotes[0].image.url_1x,
            "https://cdn.betterttv.net/emote/55028cd2135896936880fdd7/1x.webp"
        );
        assert_eq!(
            emotes[0].image.url_2x.as_deref(),
            Some("https://cdn.betterttv.net/emote/55028cd2135896936880fdd7/2x.webp")
        );
        assert_eq!(
            emotes[0].image.url_4x.as_deref(),
            Some("https://cdn.betterttv.net/emote/55028cd2135896936880fdd7/3x.webp")
        );
        assert_eq!(
            emotes[0].image.size_1x,
            Some(ImageSize {
                width: 28,
                height: 28
            })
        );
        assert_eq!(emotes[0].animated, Some(true));
        assert_eq!(
            emotes[0].owner,
            Some(EmoteOwner {
                id: Some("bttv-u1".to_string()),
                login: Some("streamer".to_string()),
                display_name: Some("streamer".to_string()),
            })
        );

        assert_eq!(emotes[1].code, "catJAM");
        assert_eq!(
            emotes[1].owner,
            Some(EmoteOwner {
                id: Some("u2".to_string()),
                login: Some("authorlogin".to_string()),
                display_name: Some("AuthorDisplay".to_string()),
            })
        );
    }

    #[test]
    fn parses_ffz_preferring_animated_webp_with_dimensions_and_default_sets() {
        let body = r#"{
            "default_sets": [3],
            "sets": {
                "3": {
                    "emoticons": [
                        {
                            "id": 25927,
                            "name": "CatBag",
                            "width": 32,
                            "height": 24,
                            "urls": {
                                "1": "//cdn.frankerfacez.com/emote/25927/1",
                                "2": "//cdn.frankerfacez.com/emote/25927/2",
                                "4": "//cdn.frankerfacez.com/emote/25927/4"
                            },
                            "animated": {
                                "1": "https://cdn.frankerfacez.com/emote/25927/animated/1.webp",
                                "2": "https://cdn.frankerfacez.com/emote/25927/animated/2.webp"
                            },
                            "owner": {
                                "_id": 99,
                                "name": "ffzuser",
                                "display_name": "FFZUser"
                            }
                        }
                    ]
                },
                "9": {
                    "emoticons": [
                        {
                            "id": 100,
                            "name": "SkippedSetEmote",
                            "urls": { "1": "https://cdn.frankerfacez.com/emote/100/1" }
                        }
                    ]
                }
            }
        }"#;

        let emotes = parse_ffz_global_response(body).unwrap();
        assert_eq!(emotes.len(), 1);
        assert_eq!(emotes[0].code, "CatBag");
        assert_eq!(
            &*emotes[0].image.url_1x,
            "https://cdn.frankerfacez.com/emote/25927/animated/1.webp"
        );
        assert_eq!(
            emotes[0].image.url_2x.as_deref(),
            Some("https://cdn.frankerfacez.com/emote/25927/animated/2.webp")
        );
        assert_eq!(
            emotes[0].image.url_4x.as_deref(),
            Some("https://cdn.frankerfacez.com/emote/25927/4")
        );
        assert_eq!(
            emotes[0].image.size_1x,
            Some(ImageSize {
                width: 32,
                height: 24
            })
        );
        assert_eq!(emotes[0].animated, Some(true));
        assert_eq!(
            emotes[0].owner,
            Some(EmoteOwner {
                id: Some("99".to_string()),
                login: Some("ffzuser".to_string()),
                display_name: Some("FFZUser".to_string()),
            })
        );
    }

    #[test]
    fn unrelated_seventv_usernames_are_not_twitch_logins() {
        let owner: SevenTvOwner = serde_json::from_str(
            r#"{"username":"creator","connections":[{"platform":"YOUTUBE","username":"video"}]}"#,
        )
        .unwrap();
        assert_eq!(owner.twitch_login(), None);
    }

    #[test]
    fn parses_seventv_skipping_avif_with_sizes_flags_aliases_and_owner() {
        let body = r#"{
            "user": {
                "id": "u7",
                "connections": [
                    { "platform": "YOUTUBE", "id": "yt1" },
                    { "platform": "TWITCH", "id": "123" }
                ]
            },
            "emote_set": {
                "id": "set-1",
                "name": "Main",
                "emotes": [
                    {
                        "id": "e1",
                        "name": "cvHazmat",
                        "data": {
                            "flags": 256,
                            "listed": false,
                            "animated": true,
                            "alias": ["hazmat"],
                            "host": {
                                "url": "//cdn.7tv.app/emote/e1",
                                "files": [
                                    { "name": "1x.avif", "format": "AVIF", "width": 32, "height": 32 },
                                    { "name": "1x.webp", "format": "WEBP", "width": 32, "height": 32 },
                                    { "name": "2x.webp", "format": "WEBP", "width": 64, "height": 64 },
                                    { "name": "4x.webp", "format": "WEBP", "width": 128, "height": 128 }
                                ]
                            },
                            "owner": {
                                "id": "o1",
                                "username": "seven_author",
                                "display_name": "SevenAuthor",
                                "connections": [
                                    { "platform": "TWITCH", "username": "twitch_author" }
                                ]
                            }
                        }
                    }
                ]
            }
        }"#;

        let parsed = parse_seventv_room_response(body).unwrap();
        assert_eq!(
            parsed.binding,
            Some(SevenTvRoomBinding {
                emote_set_id: "set-1".to_string(),
                seventv_user_id: "u7".to_string(),
                twitch_connection_index: 1,
            })
        );
        assert_eq!(parsed.emotes.len(), 1);
        let emote = &parsed.emotes[0];
        assert_eq!(emote.code, "cvHazmat");
        assert!(emote.zero_width);
        assert!(!emote.listed);
        assert_eq!(emote.animated, Some(true));
        assert_eq!(emote.aliases, vec!["hazmat"]);
        assert_eq!(&*emote.image.url_1x, "https://cdn.7tv.app/emote/e1/1x.webp");
        assert_eq!(
            emote.image.url_2x.as_deref(),
            Some("https://cdn.7tv.app/emote/e1/2x.webp")
        );
        assert_eq!(
            emote.image.url_4x.as_deref(),
            Some("https://cdn.7tv.app/emote/e1/4x.webp")
        );
        assert_eq!(
            emote.image.size_1x,
            Some(ImageSize {
                width: 32,
                height: 32
            })
        );
        assert_eq!(
            emote.owner,
            Some(EmoteOwner {
                id: Some("o1".to_string()),
                login: Some("twitch_author".to_string()),
                display_name: Some("SevenAuthor".to_string()),
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn negative_caching_keeps_successful_providers_and_retries_only_failed_after_ttl() {
        let seven_tv_room_fail = Arc::new(AtomicBool::new(true));
        let requested_urls = Arc::new(Mutex::new(Vec::<String>::new()));

        let fail_flag = seven_tv_room_fail.clone();
        let urls = requested_urls.clone();
        let transport = MockTransport::new(move |url| {
            let fail_flag = fail_flag.clone();
            let urls = urls.clone();
            async move {
                urls.lock().unwrap().push(url.clone());
                if url.contains("betterttv.net/3/cached/emotes/global") {
                    return json_ok(r#"[{"id":"bg1","code":"BttvGlobal"}]"#);
                }
                if url.contains("betterttv.net/3/cached/users/twitch/123") {
                    return json_ok(
                        r#"{"id":"u1","channelEmotes":[{"id":"bc1","code":"BttvChan"}],"sharedEmotes":[]}"#,
                    );
                }
                if url.contains("frankerfacez.com/v1/set/global") {
                    return json_ok(r#"{"default_sets":[1],"sets":{"1":{"emoticons":[]}}}"#);
                }
                if url.contains("frankerfacez.com/v1/room/id/123") {
                    return json_ok(r#"{"sets":{}}"#);
                }
                if url.contains("7tv.io/v3/emote-sets/global") {
                    return json_ok(r#"{"emotes":[]}"#);
                }
                if url.contains("7tv.io/v3/users/twitch/123") {
                    if fail_flag.load(Ordering::SeqCst) {
                        return status_resp(503);
                    }
                    return json_ok(
                        r#"{"emote_set":{"id":"set1","emotes":[{"id":"s1","name":"SevenTvChan","data":{"host":{"url":"//cdn.7tv.app/emote/s1","files":[{"name":"1x.webp"}]}}}]}}"#,
                    );
                }
                status_resp(404)
            }
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions::default();

        let (global1, room1) = tokio::join!(
            service.load_global(&options),
            service.load_room_with_login("123", Some("streamer"), &options)
        );
        assert!(global1.is_complete());
        assert!(!room1.is_complete());
        assert_eq!(room1.bttv.status, ProviderLoadStatus::Ok);
        assert_eq!(room1.seventv.status, ProviderLoadStatus::Failed);
        assert_eq!(
            room1
                .bttv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["BttvChan"]
        );
        assert_eq!(
            global1
                .bttv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["BttvGlobal"]
        );
        assert!(room1.seventv.emotes.is_empty());
        assert_eq!(requested_urls.lock().unwrap().len(), 6);

        requested_urls.lock().unwrap().clear();
        seven_tv_room_fail.store(false, Ordering::SeqCst);

        let (global_cd, room_cd) = tokio::join!(
            service.load_global(&options),
            service.load_room_with_login("123", Some("streamer"), &options)
        );
        assert!(global_cd.is_complete());
        assert!(!room_cd.is_complete());
        assert_eq!(
            room_cd
                .bttv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["BttvChan"]
        );
        assert!(requested_urls.lock().unwrap().is_empty());

        tokio::time::advance(THIRD_PARTY_NEGATIVE_TTL + Duration::from_millis(1)).await;

        let (global_retry, room_retry) = tokio::join!(
            service.load_global(&options),
            service.load_room_with_login("123", Some("streamer"), &options)
        );
        assert!(global_retry.is_complete());
        assert!(room_retry.is_complete());
        assert_eq!(
            room_retry
                .bttv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["BttvChan"]
        );
        assert_eq!(
            room_retry
                .seventv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["SevenTvChan"]
        );
        assert_eq!(
            *requested_urls.lock().unwrap(),
            vec!["https://7tv.io/v3/users/twitch/123".to_string()]
        );
    }

    #[tokio::test]
    async fn treats_404_on_room_endpoints_as_empty_success() {
        let requested_urls = Arc::new(Mutex::new(Vec::<String>::new()));
        let urls = requested_urls.clone();
        let transport = MockTransport::new(move |url| {
            let urls = urls.clone();
            async move {
                urls.lock().unwrap().push(url.clone());
                if url.contains("betterttv.net/3/cached/emotes/global") {
                    return json_ok("[]");
                }
                if url.contains("frankerfacez.com/v1/set/global") {
                    return json_ok(r#"{"default_sets":[],"sets":{}}"#);
                }
                if url.contains("7tv.io/v3/emote-sets/global") {
                    return json_ok(r#"{"emotes":[]}"#);
                }
                status_resp(404)
            }
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions::default();

        let (g1, r1) = tokio::join!(
            service.load_global(&options),
            service.load_room("999", &options)
        );
        assert!(g1.is_complete());
        assert!(r1.is_complete());
        assert_eq!(requested_urls.lock().unwrap().len(), 6);

        requested_urls.lock().unwrap().clear();
        let (g2, r2) = tokio::join!(
            service.load_global(&options),
            service.load_room("999", &options)
        );
        assert!(g2.is_complete());
        assert!(r2.is_complete());
        assert!(requested_urls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn deduplicates_concurrent_inflight_requests() {
        let requested_urls = Arc::new(Mutex::new(Vec::<String>::new()));
        let tx_slot = Arc::new(Mutex::new(None::<oneshot::Sender<HttpResponse>>));
        let (started_tx, started_rx) = oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));

        let urls = requested_urls.clone();
        let slot = tx_slot.clone();
        let transport = MockTransport::new(move |url| {
            let urls = urls.clone();
            let slot = slot.clone();
            let started_tx = started_tx.clone();
            async move {
                urls.lock().unwrap().push(url.clone());
                if url.contains("betterttv.net/3/cached/emotes/global") {
                    let (tx, rx) = oneshot::channel();
                    *slot.lock().unwrap() = Some(tx);
                    if let Some(s) = started_tx.lock().unwrap().take() {
                        let _ = s.send(());
                    }
                    return Ok(rx.await.unwrap());
                }
                json_ok("{}")
            }
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: true,
            ffz_enabled: false,
            seventv_enabled: false,
            show_unlisted_emotes: true,
        };

        let s1 = service.clone();
        let s2 = service.clone();
        let f1 = tokio::spawn(async move { s1.load_global(&options).await });
        started_rx.await.unwrap();
        let f2 = tokio::spawn(async move { s2.load_global(&options).await });
        tokio::task::yield_now().await;

        tx_slot
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(HttpResponse {
                status: 200,
                body: r#"[{"id":"bg1","code":"Shared"}]"#.to_string(),
            })
            .unwrap();

        let r1 = f1.await.unwrap();
        let r2 = f2.await.unwrap();
        assert_eq!(r1.bttv.emotes.len(), 1);
        assert_eq!(r2.bttv.emotes.len(), 1);
        assert_eq!(requested_urls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn replace_seventv_set_drops_earlier_slower_response_when_newer_finishes_first() {
        let tx_a = Arc::new(Mutex::new(None::<oneshot::Sender<HttpResponse>>));
        let tx_b = Arc::new(Mutex::new(None::<oneshot::Sender<HttpResponse>>));
        let (a_ready_tx, a_ready_rx) = oneshot::channel::<()>();
        let (b_ready_tx, b_ready_rx) = oneshot::channel::<()>();
        let a_ready_tx = Arc::new(Mutex::new(Some(a_ready_tx)));
        let b_ready_tx = Arc::new(Mutex::new(Some(b_ready_tx)));

        let slot_a = tx_a.clone();
        let slot_b = tx_b.clone();
        let transport = MockTransport::new(move |url| {
            let slot_a = slot_a.clone();
            let slot_b = slot_b.clone();
            let a_ready = a_ready_tx.clone();
            let b_ready = b_ready_tx.clone();
            async move {
                if url.contains("betterttv.net/3/cached/users/twitch/123") {
                    return json_ok(r#"{"channelEmotes":[],"sharedEmotes":[]}"#);
                }
                if url.contains("frankerfacez.com/v1/room/id/123") {
                    return json_ok(r#"{"sets":{}}"#);
                }
                if url.contains("7tv.io/v3/users/twitch/123") {
                    return json_ok(
                        r#"{"user":{"id":"u7","connections":[{"platform":"TWITCH","id":"123"}]},"emote_set":{"id":"set-initial","emotes":[]}}"#,
                    );
                }
                if url.contains("7tv.io/v3/emote-sets/set-a") {
                    let (tx, rx) = oneshot::channel();
                    *slot_a.lock().unwrap() = Some(tx);
                    if let Some(s) = a_ready.lock().unwrap().take() {
                        let _ = s.send(());
                    }
                    return Ok(rx.await.unwrap());
                }
                if url.contains("7tv.io/v3/emote-sets/set-b") {
                    let (tx, rx) = oneshot::channel();
                    *slot_b.lock().unwrap() = Some(tx);
                    if let Some(s) = b_ready.lock().unwrap().take() {
                        let _ = s.send(());
                    }
                    return Ok(rx.await.unwrap());
                }
                status_resp(404)
            }
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions::default();

        service.load_room("123", &options).await;
        assert_eq!(
            service
                .get_seventv_room_binding("123")
                .unwrap()
                .emote_set_id,
            "set-initial"
        );

        let s_a = service.clone();
        let s_b = service.clone();
        let req_a = tokio::spawn(async move {
            s_a.replace_seventv_channel_emotes_from_set("123", "set-a", true)
                .await
                .unwrap()
        });
        a_ready_rx.await.unwrap();

        let req_b = tokio::spawn(async move {
            s_b.replace_seventv_channel_emotes_from_set("123", "set-b", true)
                .await
                .unwrap()
        });
        b_ready_rx.await.unwrap();

        tx_b.lock()
            .unwrap()
            .take()
            .unwrap()
            .send(HttpResponse {
                status: 200,
                body: r#"{"id":"set-b","name":"Set B","emotes":[{"id":"eb","name":"EmoteB","data":{"host":{"url":"//cdn.7tv.app/emote/eb","files":[{"name":"1x.webp"}]}}}]}"#.to_string(),
            })
            .unwrap();

        let res_b = req_b.await.unwrap().unwrap();
        assert_eq!(res_b.set_name, "Set B");
        assert_eq!(
            res_b
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["EmoteB"]
        );
        assert_eq!(
            service
                .get_seventv_room_binding("123")
                .unwrap()
                .emote_set_id,
            "set-b"
        );

        tx_a.lock()
            .unwrap()
            .take()
            .unwrap()
            .send(HttpResponse {
                status: 200,
                body: r#"{"id":"set-a","name":"Set A","emotes":[{"id":"ea","name":"EmoteA","data":{"host":{"url":"//cdn.7tv.app/emote/ea","files":[{"name":"1x.webp"}]}}}]}"#.to_string(),
            })
            .unwrap();

        let res_a = req_a.await.unwrap();
        assert!(res_a.is_none());
        assert_eq!(
            service
                .get_seventv_room_binding("123")
                .unwrap()
                .emote_set_id,
            "set-b"
        );

        let after = service.load_room("123", &options).await;
        assert_eq!(
            after
                .seventv
                .emotes
                .iter()
                .map(|e| e.code.as_str())
                .collect::<Vec<_>>(),
            vec!["EmoteB"]
        );
    }

    #[tokio::test]
    async fn live_add_remove_rename_updates_cached_seventv_emotes() {
        let transport = MockTransport::new(|url| async move {
            if url.contains("7tv.io/v3/users/twitch/123") {
                return json_ok(
                    r#"{"user":{"id":"u7","connections":[{"platform":"TWITCH","id":"123"}]},"emote_set":{"id":"set1","emotes":[]}}"#,
                );
            }
            json_ok("{}")
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: false,
            seventv_enabled: true,
            show_unlisted_emotes: true,
        };
        service.load_room("123", &options).await;
        assert_eq!(service.room_ids_for_seventv_emote_set("set1"), vec!["123"]);
        assert_eq!(service.room_ids_for_seventv_user("u7"), vec!["123"]);

        let raw = SevenTvActiveEmote {
            id: "e1".to_string(),
            name: "PeepoHey".to_string(),
            data: Some(SevenTvEmoteData {
                host: Some(SevenTvHost {
                    url: "//cdn.7tv.app/emote/e1".to_string(),
                    files: vec![SevenTvFile {
                        name: "1x.webp".to_string(),
                        format: Some("WEBP".to_string()),
                        width: Some(32),
                        height: Some(32),
                    }],
                }),
                listed: Some(true),
                ..Default::default()
            }),
        };

        let added = service
            .apply_seventv_channel_emote_add("123", &raw, true)
            .unwrap();
        assert_eq!(added.code, "PeepoHey");

        let (prev, next) = service
            .apply_seventv_channel_emote_rename("123", "e1", "PeepoWave")
            .unwrap();
        assert_eq!(prev.code, "PeepoHey");
        assert_eq!(next.code, "PeepoWave");

        assert!(
            service
                .apply_seventv_channel_emote_rename("123", "e1", "PeepoWave")
                .is_none()
        );

        let removed = service
            .apply_seventv_channel_emote_remove("123", "e1")
            .unwrap();
        assert_eq!(removed.code, "PeepoWave");
        assert!(
            service
                .apply_seventv_channel_emote_remove("123", "e1")
                .is_none()
        );
    }

    #[tokio::test]
    async fn refresh_keeps_live_changes_that_arrive_while_it_is_fetching() {
        use std::sync::OnceLock;
        use std::sync::atomic::AtomicUsize;

        fn room(emotes: &[&str]) -> String {
            let emotes: Vec<String> = emotes
                .iter()
                .map(|id| {
                    format!(
                        r#"{{"id":"{id}","name":"{id}","data":{{"host":{{"url":"//cdn.7tv.app/emote/{id}","files":[{{"name":"1x.webp"}}]}}}}}}"#
                    )
                })
                .collect();
            format!(
                r#"{{"user":{{"id":"u7","connections":[]}},"emote_set":{{"id":"set1","emotes":[{}]}}}}"#,
                emotes.join(",")
            )
        }

        let service: Arc<OnceLock<ThirdPartyEmoteService>> = Arc::default();
        let requests = Arc::new(AtomicUsize::new(0));
        let transport = MockTransport::new({
            let (service, requests) = (service.clone(), requests.clone());
            move |_| {
                let body = match requests.fetch_add(1, Ordering::SeqCst) {
                    0 => room(&["a", "b"]),
                    1 => {
                        service
                            .get()
                            .unwrap()
                            .apply_seventv_channel_emote_remove("123", "a");
                        room(&["a", "b", "c"])
                    }
                    _ => room(&["b", "c"]),
                };
                async move { Ok(HttpResponse { status: 200, body }) }
            }
        });
        let service = service.get_or_init(|| ThirdPartyEmoteService::with_transport(transport));
        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: false,
            ..Default::default()
        };
        service.load_room("123", &options).await;

        assert!(service.refresh_seventv_room("123").await.unwrap());
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        let codes: Vec<String> = service
            .room_seventv_emotes("123", true)
            .unwrap()
            .iter()
            .map(|emote| emote.code.clone())
            .collect();
        assert_eq!(codes, vec!["b", "c"]);
        assert!(!service.refresh_seventv_room("123").await.unwrap());
        assert!(!service.refresh_seventv_room("unknown").await.unwrap());
    }

    #[test]
    fn seventv_avif_only_falls_back_to_webp_and_malformed_json_errors_cleanly() {
        let avif_only = r#"{
            "emotes": [
                {
                    "id": "a1",
                    "name": "AvifOnly",
                    "data": {
                        "host": {
                            "url": "//cdn.7tv.app/emote/a1",
                            "files": [
                                { "name": "1x.avif", "format": "AVIF", "width": 32, "height": 32 }
                            ]
                        }
                    }
                }
            ]
        }"#;

        let parsed = parse_seventv_emote_set_response(avif_only).unwrap();
        assert_eq!(parsed.emotes.len(), 1);
        assert_eq!(
            &*parsed.emotes[0].image.url_1x,
            "https://cdn.7tv.app/emote/a1/1x.webp"
        );
        assert_eq!(
            parsed.emotes[0].image.size_1x,
            Some(ImageSize {
                width: 32,
                height: 32
            })
        );

        assert!(parse_bttv_global_response("not json").is_err());
        assert!(parse_ffz_global_response("not json").is_err());
        assert!(parse_seventv_room_response("not json").is_err());
    }

    #[tokio::test]
    async fn disabled_providers_return_disabled_status_and_make_no_requests() {
        let requested_urls = Arc::new(Mutex::new(Vec::<String>::new()));
        let urls = requested_urls.clone();
        let transport = MockTransport::new(move |url| {
            let urls = urls.clone();
            async move {
                urls.lock().unwrap().push(url);
                json_ok("[]")
            }
        });

        let service = ThirdPartyEmoteService::with_transport(transport);
        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: false,
            seventv_enabled: false,
            show_unlisted_emotes: true,
        };

        let global = service.load_global(&options).await;
        let room = service.load_room("123", &options).await;
        assert!(global.is_complete());
        assert!(room.is_complete());
        assert_eq!(global.bttv.status, ProviderLoadStatus::Disabled);
        assert_eq!(room.seventv.status, ProviderLoadStatus::Disabled);
        assert!(requested_urls.lock().unwrap().is_empty());
    }
}
