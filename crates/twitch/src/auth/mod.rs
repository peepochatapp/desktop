pub mod scopes;

use std::time::Duration;

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::helix::{
    DEFAULT_HELIX_BASE_RETRY_DELAY, DEFAULT_HELIX_MAX_RETRIES, DEFAULT_HELIX_MAX_RETRY_DELAY,
    DEFAULT_REQUEST_TIMEOUT, RetryDecision, decide_retry, parse_retry_after,
};

pub use scopes::{
    ScopeGroup, ScopeInfo, TWITCH_OAUTH_SCOPE_GROUPS, TWITCH_OAUTH_SCOPES, has_required_scopes,
    missing_required_scopes,
};

const TWITCH_DEVICE_AUTH_URL: &str = "https://id.twitch.tv/oauth2/device";
const TWITCH_TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
const TWITCH_VALIDATE_URL: &str = "https://id.twitch.tv/oauth2/validate";
const TWITCH_REVOKE_URL: &str = "https://id.twitch.tv/oauth2/revoke";
const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("Twitch token is invalid or expired.")]
    InvalidToken,
    #[error("refresh token is invalid or expired: {message}")]
    InvalidRefreshToken { message: String },
    #[error("rate limited ({status}): {message}")]
    RateLimited {
        status: u16,
        retry_after: Option<Duration>,
        message: String,
    },
    #[error("Twitch auth server error ({status}): {message}")]
    Server { status: u16, message: String },
    #[error("Twitch auth request failed ({status}): {message}")]
    Status { status: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("decode error: {0}")]
    Decode(String),
}

impl AuthError {
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            AuthError::Network(_) | AuthError::RateLimited { .. } | AuthError::Server { .. }
        )
    }

    pub fn is_invalid_grant(&self) -> bool {
        matches!(
            self,
            AuthError::InvalidToken | AuthError::InvalidRefreshToken { .. }
        )
    }

    pub fn status_code(&self) -> Option<u16> {
        match self {
            AuthError::InvalidToken => Some(401),
            AuthError::InvalidRefreshToken { .. } => Some(400),
            AuthError::RateLimited { status, .. }
            | AuthError::Server { status, .. }
            | AuthError::Status { status, .. } => Some(*status),
            AuthError::Network(_) | AuthError::Decode(_) => None,
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            AuthError::RateLimited { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DevicePoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Authorized(TokenSet),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatedToken {
    pub client_id: String,
    pub login: String,
    pub user_id: String,
    pub expires_in: u64,
    pub scopes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct DeviceAuthorizationPayload {
    device_code: Option<String>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ScopeField {
    List(Vec<String>),
    SpaceSeparated(String),
}

impl ScopeField {
    fn into_vec(self) -> Vec<String> {
        match self {
            ScopeField::List(list) => list
                .into_iter()
                .filter_map(|item| {
                    let trimmed = item.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                })
                .collect(),
            ScopeField::SpaceSeparated(raw) => raw.split_whitespace().map(str::to_string).collect(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct TokenResponsePayload {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    scope: Option<ScopeField>,
    scopes: Option<ScopeField>,
}

#[derive(Debug, Deserialize)]
struct ValidateResponsePayload {
    client_id: Option<String>,
    login: Option<String>,
    user_id: Option<String>,
    expires_in: Option<u64>,
    scopes: Option<ScopeField>,
}

#[derive(Debug, Deserialize)]
struct OAuthErrorPayload {
    message: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub fn build_device_authorization_form(
    client_id: &str,
    scopes: &[&str],
) -> Vec<(&'static str, String)> {
    vec![
        ("client_id", client_id.trim().to_string()),
        ("scopes", scopes.join(" ")),
    ]
}

pub fn build_device_token_poll_form(
    client_id: &str,
    scopes: &[&str],
    device_code: &str,
) -> Vec<(&'static str, String)> {
    vec![
        ("client_id", client_id.trim().to_string()),
        ("scopes", scopes.join(" ")),
        ("device_code", device_code.trim().to_string()),
        ("grant_type", DEVICE_CODE_GRANT_TYPE.to_string()),
    ]
}

pub fn build_refresh_token_form(
    client_id: &str,
    refresh_token: &str,
) -> Vec<(&'static str, String)> {
    vec![
        ("client_id", client_id.trim().to_string()),
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh_token.trim().to_string()),
    ]
}

pub fn build_revoke_token_form(client_id: &str, access_token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("client_id", client_id.trim().to_string()),
        ("token", access_token.trim().to_string()),
    ]
}

pub fn parse_device_authorization_response(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
) -> Result<DeviceAuthorization, AuthError> {
    if !(200..300).contains(&status) {
        return Err(classify_auth_http_error(
            status,
            headers,
            body,
            now_ms,
            "Could not start Twitch device authorization.",
        ));
    }

    let payload: DeviceAuthorizationPayload =
        serde_json::from_slice(body).map_err(|err| AuthError::Decode(err.to_string()))?;
    let device_code = payload
        .device_code
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::Decode("missing device_code".to_string()))?;
    let user_code = payload
        .user_code
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::Decode("missing user_code".to_string()))?;
    let verification_uri = payload
        .verification_uri
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::Decode("missing verification_uri".to_string()))?;

    Ok(DeviceAuthorization {
        device_code,
        user_code,
        verification_uri,
        expires_in: payload.expires_in.unwrap_or(1800),
        interval: payload.interval.unwrap_or(5).max(1),
    })
}

pub fn parse_device_poll_response(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
) -> Result<DevicePoll, AuthError> {
    if (200..300).contains(&status) {
        return Ok(DevicePoll::Authorized(parse_token_set(body)?));
    }

    if status == 400
        && let Some(state) = classify_device_poll_400(body)
    {
        return Ok(state);
    }

    Err(classify_auth_http_error(
        status,
        headers,
        body,
        now_ms,
        "Could not poll Twitch device token.",
    ))
}

pub fn parse_refresh_token_response(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
) -> Result<TokenSet, AuthError> {
    if (200..300).contains(&status) {
        return parse_token_set(body);
    }

    if status == 400 || status == 401 {
        let message = extract_oauth_error_message(body)
            .unwrap_or_else(|| "Invalid refresh token.".to_string());
        return Err(AuthError::InvalidRefreshToken { message });
    }

    Err(classify_auth_http_error(
        status,
        headers,
        body,
        now_ms,
        "Could not refresh Twitch access token.",
    ))
}

pub fn parse_validate_token_response(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
) -> Result<ValidatedToken, AuthError> {
    if status == 401 {
        return Err(AuthError::InvalidToken);
    }

    if !(200..300).contains(&status) {
        let fallback = format!("Twitch token validation failed ({status}).");
        return Err(classify_auth_http_error(
            status, headers, body, now_ms, &fallback,
        ));
    }

    let payload: ValidateResponsePayload =
        serde_json::from_slice(body).map_err(|err| AuthError::Decode(err.to_string()))?;
    let client_id = payload
        .client_id
        .ok_or_else(|| AuthError::Decode("missing client_id".to_string()))?;
    let login = payload
        .login
        .ok_or_else(|| AuthError::Decode("missing login".to_string()))?;
    let user_id = payload
        .user_id
        .ok_or_else(|| AuthError::Decode("missing user_id".to_string()))?;
    let expires_in = payload
        .expires_in
        .ok_or_else(|| AuthError::Decode("missing expires_in".to_string()))?;

    Ok(ValidatedToken {
        client_id,
        login,
        user_id,
        expires_in,
        scopes: payload.scopes.map(ScopeField::into_vec).unwrap_or_default(),
    })
}

fn parse_token_set(body: &[u8]) -> Result<TokenSet, AuthError> {
    let payload: TokenResponsePayload =
        serde_json::from_slice(body).map_err(|err| AuthError::Decode(err.to_string()))?;
    let access_token = payload
        .access_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::Decode("missing access_token".to_string()))?;
    let refresh_token = payload
        .refresh_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let scopes = payload
        .scope
        .or(payload.scopes)
        .map(ScopeField::into_vec)
        .unwrap_or_default();

    Ok(TokenSet {
        access_token,
        refresh_token,
        expires_in: payload.expires_in,
        scopes,
    })
}

fn classify_device_poll_400(body: &[u8]) -> Option<DevicePoll> {
    let payload: OAuthErrorPayload = serde_json::from_slice(body).ok()?;
    let candidates = [
        payload.message.as_deref(),
        payload.error.as_deref(),
        payload.error_description.as_deref(),
    ];

    for raw in candidates.into_iter().flatten() {
        let normalized = raw.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        if normalized == "authorization_pending" || normalized.contains("authorization_pending") {
            return Some(DevicePoll::Pending);
        }
        if normalized == "slow_down" || normalized.contains("slow_down") {
            return Some(DevicePoll::SlowDown);
        }
        if normalized == "access_denied"
            || normalized == "authorization_declined"
            || normalized.contains("access_denied")
            || normalized.contains("denied")
            || normalized.contains("declined")
        {
            return Some(DevicePoll::Denied);
        }
        if normalized == "expired_token"
            || normalized == "invalid device code"
            || normalized == "device_code_expired"
            || normalized.contains("expired")
            || normalized.contains("invalid device code")
        {
            return Some(DevicePoll::Expired);
        }
    }

    None
}

fn extract_oauth_error_message(body: &[u8]) -> Option<String> {
    let payload: OAuthErrorPayload = serde_json::from_slice(body).ok()?;
    for text in [payload.message, payload.error_description, payload.error]
        .into_iter()
        .flatten()
    {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn classify_auth_http_error(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
    fallback: &str,
) -> AuthError {
    let message = extract_oauth_error_message(body).unwrap_or_else(|| fallback.to_string());
    if status == 401 {
        return AuthError::InvalidToken;
    }
    if status == 429 {
        return AuthError::RateLimited {
            status,
            retry_after: parse_retry_after(status, headers, now_ms),
            message,
        };
    }
    if (500..600).contains(&status) {
        return AuthError::Server { status, message };
    }
    AuthError::Status { status, message }
}

pub async fn start_device_authorization(
    http: &reqwest::Client,
    client_id: &str,
    scopes: &[&str],
) -> Result<DeviceAuthorization, AuthError> {
    let form = build_device_authorization_form(client_id, scopes);
    let response = http
        .post(TWITCH_DEVICE_AUTH_URL)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    parse_device_authorization_response(status, &headers, &body, now_ms)
}

pub async fn poll_device_token(
    http: &reqwest::Client,
    client_id: &str,
    scopes: &[&str],
    device_code: &str,
) -> Result<DevicePoll, AuthError> {
    let form = build_device_token_poll_form(client_id, scopes, device_code);
    let response = http
        .post(TWITCH_TOKEN_URL)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    parse_device_poll_response(status, &headers, &body, now_ms)
}

pub async fn refresh_access_token(
    http: &reqwest::Client,
    client_id: &str,
    refresh_token: &str,
) -> Result<TokenSet, AuthError> {
    let form = build_refresh_token_form(client_id, refresh_token);
    let response = http
        .post(TWITCH_TOKEN_URL)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    parse_refresh_token_response(status, &headers, &body, now_ms)
}

pub async fn validate_token(
    http: &reqwest::Client,
    access_token: &str,
) -> Result<ValidatedToken, AuthError> {
    validate_token_with_timeout(http, access_token, DEFAULT_REQUEST_TIMEOUT).await
}

pub async fn validate_token_with_timeout(
    http: &reqwest::Client,
    access_token: &str,
    timeout: Duration,
) -> Result<ValidatedToken, AuthError> {
    let max_retries = DEFAULT_HELIX_MAX_RETRIES;
    for attempt in 0..=max_retries {
        let send_result = http
            .get(TWITCH_VALIDATE_URL)
            .header("Authorization", format!("OAuth {access_token}"))
            .timeout(timeout)
            .send()
            .await;

        match send_result {
            Ok(response) => {
                let status = response.status().as_u16();
                let headers = response.headers().clone();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let retry_after = parse_retry_after(status, &headers, now_ms);

                if let RetryDecision::RetryAfter(delay) = decide_retry(
                    &reqwest::Method::GET,
                    attempt,
                    max_retries,
                    Some(status),
                    retry_after,
                    DEFAULT_HELIX_BASE_RETRY_DELAY,
                    DEFAULT_HELIX_MAX_RETRY_DELAY,
                ) {
                    tokio::time::sleep(delay).await;
                    continue;
                }

                let body = response.bytes().await?;
                return parse_validate_token_response(status, &headers, &body, now_ms);
            }
            Err(err) => {
                if let RetryDecision::RetryAfter(delay) = decide_retry(
                    &reqwest::Method::GET,
                    attempt,
                    max_retries,
                    None,
                    None,
                    DEFAULT_HELIX_BASE_RETRY_DELAY,
                    DEFAULT_HELIX_MAX_RETRY_DELAY,
                ) {
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(AuthError::Network(err));
            }
        }
    }

    Err(AuthError::Status {
        status: 500,
        message: "Twitch token validation failed after retries.".to_string(),
    })
}

pub async fn revoke_token(http: &reqwest::Client, client_id: &str, access_token: &str) -> bool {
    let form = build_revoke_token_form(client_id, access_token);
    match http
        .post(TWITCH_REVOKE_URL)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await
    {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::header::{HeaderMap, HeaderValue};

    use super::*;

    #[test]
    fn builds_device_auth_and_poll_and_refresh_forms() {
        assert_eq!(
            build_device_authorization_form(" cid ", &["chat:read", "chat:edit"]),
            vec![
                ("client_id", "cid".to_string()),
                ("scopes", "chat:read chat:edit".to_string()),
            ]
        );
        assert_eq!(
            build_device_token_poll_form("cid", &["chat:read"], "dev-code"),
            vec![
                ("client_id", "cid".to_string()),
                ("scopes", "chat:read".to_string()),
                ("device_code", "dev-code".to_string()),
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:device_code".to_string()
                ),
            ]
        );
        assert_eq!(
            build_refresh_token_form("cid", "ref-tok"),
            vec![
                ("client_id", "cid".to_string()),
                ("grant_type", "refresh_token".to_string()),
                ("refresh_token", "ref-tok".to_string()),
            ]
        );
        assert_eq!(
            build_revoke_token_form("cid", "acc-tok"),
            vec![
                ("client_id", "cid".to_string()),
                ("token", "acc-tok".to_string()),
            ]
        );
    }

    #[test]
    fn parses_device_authorization_success_and_malformed() {
        let body = br#"{
            "device_code": "dc-123",
            "user_code": "ABCD-EFGH",
            "verification_uri": "https://www.twitch.tv/activate?device-code=ABCD-EFGH",
            "expires_in": 1800,
            "interval": 5
        }"#;
        let auth = parse_device_authorization_response(200, &HeaderMap::new(), body, 0).unwrap();
        assert_eq!(
            auth,
            DeviceAuthorization {
                device_code: "dc-123".to_string(),
                user_code: "ABCD-EFGH".to_string(),
                verification_uri: "https://www.twitch.tv/activate?device-code=ABCD-EFGH"
                    .to_string(),
                expires_in: 1800,
                interval: 5,
            }
        );

        assert!(matches!(
            parse_device_authorization_response(200, &HeaderMap::new(), b"{}", 0),
            Err(AuthError::Decode(_))
        ));
        assert!(matches!(
            parse_device_authorization_response(200, &HeaderMap::new(), b"not json", 0),
            Err(AuthError::Decode(_))
        ));
    }

    #[test]
    fn parses_device_poll_states_and_authorized_tokens() {
        let headers = HeaderMap::new();
        assert_eq!(
            parse_device_poll_response(
                400,
                &headers,
                br#"{"status":400,"message":"authorization_pending"}"#,
                0
            )
            .unwrap(),
            DevicePoll::Pending
        );
        assert_eq!(
            parse_device_poll_response(
                400,
                &headers,
                br#"{"status":400,"message":"slow_down"}"#,
                0
            )
            .unwrap(),
            DevicePoll::SlowDown
        );
        assert_eq!(
            parse_device_poll_response(
                400,
                &headers,
                br#"{"status":400,"message":"authorization_declined"}"#,
                0
            )
            .unwrap(),
            DevicePoll::Denied
        );
        assert_eq!(
            parse_device_poll_response(400, &headers, br#"{"error":"access_denied"}"#, 0).unwrap(),
            DevicePoll::Denied
        );
        assert_eq!(
            parse_device_poll_response(
                400,
                &headers,
                br#"{"status":400,"message":"invalid device code"}"#,
                0
            )
            .unwrap(),
            DevicePoll::Expired
        );
        assert_eq!(
            parse_device_poll_response(
                400,
                &headers,
                br#"{"status":400,"message":"expired_token"}"#,
                0
            )
            .unwrap(),
            DevicePoll::Expired
        );

        let token_body = br#"{
            "access_token": "tok-1",
            "refresh_token": "ref-1",
            "expires_in": 14400,
            "scope": ["chat:read", "chat:edit"],
            "token_type": "bearer"
        }"#;
        assert_eq!(
            parse_device_poll_response(200, &headers, token_body, 0).unwrap(),
            DevicePoll::Authorized(TokenSet {
                access_token: "tok-1".to_string(),
                refresh_token: Some("ref-1".to_string()),
                expires_in: Some(14400),
                scopes: vec!["chat:read".to_string(), "chat:edit".to_string()],
            })
        );

        let string_scope_body = br#"{
            "access_token": "tok-2",
            "scope": "chat:read chat:edit"
        }"#;
        assert_eq!(
            parse_device_poll_response(200, &headers, string_scope_body, 0).unwrap(),
            DevicePoll::Authorized(TokenSet {
                access_token: "tok-2".to_string(),
                refresh_token: None,
                expires_in: None,
                scopes: vec!["chat:read".to_string(), "chat:edit".to_string()],
            })
        );
    }

    #[test]
    fn distinguishes_invalid_refresh_token_from_transient_errors() {
        let headers = HeaderMap::new();
        let invalid = parse_refresh_token_response(
            400,
            &headers,
            br#"{"status":400,"message":"Invalid refresh token"}"#,
            0,
        )
        .unwrap_err();
        assert!(matches!(invalid, AuthError::InvalidRefreshToken { .. }));
        assert!(invalid.is_invalid_grant());
        assert!(!invalid.is_transient());

        let server = parse_refresh_token_response(503, &headers, b"unavailable", 0).unwrap_err();
        assert!(matches!(server, AuthError::Server { status: 503, .. }));
        assert!(server.is_transient());
        assert!(!server.is_invalid_grant());

        let mut rl_headers = HeaderMap::new();
        rl_headers.insert("Retry-After", HeaderValue::from_static("12"));
        let rl = parse_refresh_token_response(429, &rl_headers, b"{}", 0).unwrap_err();
        assert!(matches!(rl, AuthError::RateLimited { .. }));
        assert_eq!(rl.retry_after(), Some(Duration::from_secs(12)));
        assert!(rl.is_transient());
    }

    #[test]
    fn parses_validate_token_responses() {
        let headers = HeaderMap::new();
        let valid = parse_validate_token_response(
            200,
            &headers,
            br#"{"client_id":"cid","login":"viewer","user_id":"1","expires_in":3600,"scopes":["chat:read"]}"#,
            0,
        )
        .unwrap();
        assert_eq!(
            valid,
            ValidatedToken {
                client_id: "cid".to_string(),
                login: "viewer".to_string(),
                user_id: "1".to_string(),
                expires_in: 3600,
                scopes: vec!["chat:read".to_string()],
            }
        );

        let no_scopes = parse_validate_token_response(
            200,
            &headers,
            br#"{"client_id":"c","login":"l","user_id":"1","expires_in":1}"#,
            0,
        )
        .unwrap();
        assert!(no_scopes.scopes.is_empty());

        let invalid = parse_validate_token_response(
            401,
            &headers,
            br#"{"status":401,"message":"invalid access token"}"#,
            0,
        )
        .unwrap_err();
        assert!(matches!(invalid, AuthError::InvalidToken));
        assert_eq!(invalid.status_code(), Some(401));

        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let reset = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:01:00Z")
            .unwrap()
            .timestamp();
        let mut rl_headers = HeaderMap::new();
        rl_headers.insert(
            "Ratelimit-Reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );
        let rate_limited =
            parse_validate_token_response(429, &rl_headers, br#"{"message":"rate limited"}"#, now)
                .unwrap_err();
        assert_eq!(rate_limited.status_code(), Some(429));
        assert_eq!(rate_limited.retry_after(), Some(Duration::from_secs(60)));
    }
}
