use rand::RngExt;
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::StreamError;

pub const TWITCH_WEB_CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const GQL_ENDPOINT: &str = "https://gql.twitch.tv/gql";
const USHER_BASE: &str = "https://usher.ttvnw.net/api/channel/hls";

const PLAYBACK_TOKEN_QUERY: &str = "query PlaybackAccessToken_Template($login: String!, $isLive: Boolean!, $vodID: ID!, $isVod: Boolean!, $playerType: String!) { streamPlaybackAccessToken(channelName: $login, params: {platform: \"web\", playerBackend: \"mediaplayer\", playerType: $playerType}) @include(if: $isLive) { value signature __typename } videoPlaybackAccessToken(id: $vodID, params: {platform: \"web\", playerBackend: \"mediaplayer\", playerType: $playerType}) @include(if: $isVod) { value signature __typename } }";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerType {
    Site,
    Embed,
    Frontpage,
    Autoplay,
    Popout,
}

impl PlayerType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Site => "site",
            Self::Embed => "embed",
            Self::Frontpage => "frontpage",
            Self::Autoplay => "autoplay",
            Self::Popout => "popout",
        }
    }

    pub const BACKUP_CHAIN: [Self; 3] = [Self::Embed, Self::Popout, Self::Frontpage];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackAccessToken {
    pub value: String,
    pub signature: String,
}

#[derive(Deserialize)]
struct GqlResponse {
    data: Option<GqlData>,
    errors: Option<Vec<GqlError>>,
}

#[derive(Deserialize)]
struct GqlData {
    #[serde(rename = "streamPlaybackAccessToken")]
    stream_playback_access_token: Option<GqlToken>,
}

#[derive(Deserialize)]
struct GqlToken {
    value: String,
    signature: String,
}

#[derive(Deserialize)]
struct GqlError {
    message: String,
}

pub async fn fetch_playback_access_token(
    client: &Client,
    channel: &str,
    player_type: PlayerType,
    web_auth_token: Option<&str>,
) -> Result<PlaybackAccessToken, StreamError> {
    fetch_playback_access_token_at(client, GQL_ENDPOINT, channel, player_type, web_auth_token).await
}

pub async fn fetch_playback_access_token_at(
    client: &Client,
    endpoint: &str,
    channel: &str,
    player_type: PlayerType,
    web_auth_token: Option<&str>,
) -> Result<PlaybackAccessToken, StreamError> {
    let login = normalize_channel(channel)?;
    let body = json!({
        "operationName": "PlaybackAccessToken_Template",
        "query": PLAYBACK_TOKEN_QUERY,
        "variables": {
            "isLive": true,
            "login": login,
            "isVod": false,
            "vodID": "",
            "playerType": player_type.as_str(),
        }
    });

    let mut request = client
        .post(endpoint)
        .header("Client-ID", TWITCH_WEB_CLIENT_ID)
        .header("Accept", "*/*")
        .header("Origin", "https://www.twitch.tv")
        .header("Referer", format!("https://www.twitch.tv/{login}"))
        .json(&body);

    if let Some(token) = web_auth_token.map(str::trim).filter(|t| !t.is_empty()) {
        let bare = token
            .strip_prefix("OAuth ")
            .or_else(|| token.strip_prefix("oauth:"))
            .unwrap_or(token);
        request = request.header("Authorization", format!("OAuth {bare}"));
    }

    let response = request.send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(StreamError::TokenUnavailable(format!(
            "GQL returned HTTP {status}"
        )));
    }

    let payload: GqlResponse = response.json().await?;
    if let Some(token) = payload.data.and_then(|d| d.stream_playback_access_token) {
        if token.value.is_empty() || token.signature.is_empty() {
            return Err(StreamError::TokenUnavailable(
                "empty playback token returned".into(),
            ));
        }
        return Ok(PlaybackAccessToken {
            value: token.value,
            signature: token.signature,
        });
    }

    if let Some(errors) = payload.errors
        && let Some(first) = errors.first()
    {
        return Err(StreamError::TokenUnavailable(first.message.clone()));
    }

    Err(StreamError::Offline)
}

pub fn build_usher_url(
    channel: &str,
    token: &PlaybackAccessToken,
    low_latency: bool,
) -> Result<Url, StreamError> {
    build_usher_url_at(USHER_BASE, channel, token, low_latency)
}

pub fn build_usher_url_at(
    usher_base: &str,
    channel: &str,
    token: &PlaybackAccessToken,
    low_latency: bool,
) -> Result<Url, StreamError> {
    let login = normalize_channel(channel)?;
    let base = usher_base.trim_end_matches('/');
    let mut url = Url::parse(&format!("{base}/{login}.m3u8"))
        .map_err(|err| StreamError::PlaylistParse(err.to_string()))?;
    let cache_bust: u32 = rand::rng().random_range(100_000..9_999_999);
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("acmb", "e30=");
        pairs.append_pair("allow_source", "true");
        pairs.append_pair("allow_audio_only", "true");
        pairs.append_pair("allow_spectre", "true");
        pairs.append_pair("cdm", "wv");
        pairs.append_pair("fast_bread", if low_latency { "true" } else { "false" });
        pairs.append_pair("p", &cache_bust.to_string());
        pairs.append_pair("platform", "web");
        pairs.append_pair("player_backend", "mediaplayer");
        pairs.append_pair("playlist_include_framerate", "true");
        pairs.append_pair("reassignments_supported", "true");
        pairs.append_pair("sig", &token.signature);
        pairs.append_pair("supported_codecs", "av1,h265,h264");
        pairs.append_pair("token", &token.value);
        pairs.append_pair("transcode_mode", "cbr_v1");
    }
    Ok(url)
}

pub fn normalize_channel(channel: &str) -> Result<String, StreamError> {
    let login = channel.trim().trim_start_matches('#').to_ascii_lowercase();
    if login.is_empty()
        || !login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(StreamError::InvalidChannel(channel.to_owned()));
    }
    Ok(login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_usher_url_with_fast_bread_and_token_params() {
        let token = PlaybackAccessToken {
            value: r#"{"channel":"lirik","adblock":false}"#.into(),
            signature: "abcdef1234".into(),
        };
        let url = build_usher_url("LIRIK", &token, true).unwrap();
        assert_eq!(url.host_str(), Some("usher.ttvnw.net"));
        assert_eq!(url.path(), "/api/channel/hls/lirik.m3u8");
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query.get("fast_bread").map(String::as_str), Some("true"));
        assert_eq!(query.get("allow_source").map(String::as_str), Some("true"));
        assert_eq!(query.get("sig").map(String::as_str), Some("abcdef1234"));
        assert_eq!(
            query.get("token").map(String::as_str),
            Some(r#"{"channel":"lirik","adblock":false}"#)
        );
    }

    #[test]
    fn rejects_invalid_channel_names() {
        assert!(normalize_channel("").is_err());
        assert!(normalize_channel("bad/channel").is_err());
        assert_eq!(normalize_channel(" #Shroud ").unwrap(), "shroud");
    }
}
