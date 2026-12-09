pub mod endpoints;
pub mod types;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use reqwest::Method;
use reqwest::header::HeaderMap;
use serde::Deserialize;
use thiserror::Error;
use tokio::sync::broadcast;

pub use endpoints::*;
pub use types::*;

pub const DEFAULT_HELIX_BASE_URL: &str = "https://api.twitch.tv/helix";
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_HELIX_MAX_RETRIES: usize = 2;
pub const DEFAULT_HELIX_BASE_RETRY_DELAY: Duration = Duration::from_millis(300);
pub const DEFAULT_HELIX_MAX_RETRY_DELAY: Duration = Duration::from_secs(5);
pub const MAX_FOLLOWED_CHANNELS_PAGES: usize = 20;

#[derive(Debug, Error)]
pub enum HelixError {
    #[error("unauthorized: {message}")]
    Unauthorized { message: String },
    #[error("forbidden: {message}")]
    Forbidden { message: String },
    #[error("rate limited: {message}")]
    RateLimited {
        retry_after: Option<Duration>,
        message: String,
    },
    #[error("not found: {message}")]
    NotFound { message: String },
    #[error("helix request failed ({code}): {message}")]
    Status { code: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("decode error: {0}")]
    Decode(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

impl HelixError {
    pub fn status_code(&self) -> Option<u16> {
        match self {
            HelixError::Unauthorized { .. } => Some(401),
            HelixError::Forbidden { .. } => Some(403),
            HelixError::RateLimited { .. } => Some(429),
            HelixError::NotFound { .. } => Some(404),
            HelixError::Status { code, .. } => Some(*code),
            HelixError::Network(_) | HelixError::Decode(_) | HelixError::InvalidRequest(_) => None,
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            HelixError::RateLimited { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub fn is_retryable(&self) -> bool {
        match self {
            HelixError::Network(_) | HelixError::RateLimited { .. } => true,
            HelixError::Status { code, .. } => *code >= 500,
            _ => false,
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            HelixError::Unauthorized { message }
            | HelixError::Forbidden { message }
            | HelixError::RateLimited { message, .. }
            | HelixError::NotFound { message }
            | HelixError::Status { message, .. }
            | HelixError::Decode(message)
            | HelixError::InvalidRequest(message) => message.clone(),
            HelixError::Network(err) => err.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitInfo {
    pub remaining: Option<u64>,
    pub reset_at_ms: Option<i64>,
    pub retry_after: Option<Duration>,
}

pub fn parse_rate_limit(status: u16, headers: &HeaderMap, now_ms: i64) -> RateLimitInfo {
    let remaining = parse_header_u64(headers, "Ratelimit-Remaining");
    let reset_at_ms = parse_header_f64(headers, "Ratelimit-Reset")
        .filter(|secs| *secs > 0.0)
        .map(|secs| (secs * 1000.0).round() as i64);
    let retry_after =
        parse_retry_after_with_rate_limit(status, headers, now_ms, remaining, reset_at_ms);
    RateLimitInfo {
        remaining,
        reset_at_ms,
        retry_after,
    }
}

pub fn parse_retry_after(status: u16, headers: &HeaderMap, now_ms: i64) -> Option<Duration> {
    parse_rate_limit(status, headers, now_ms).retry_after
}

fn parse_retry_after_with_rate_limit(
    status: u16,
    headers: &HeaderMap,
    now_ms: i64,
    remaining: Option<u64>,
    reset_at_ms: Option<i64>,
) -> Option<Duration> {
    if let Some(raw_retry_after) = headers
        .get("Retry-After")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Ok(seconds) = raw_retry_after.parse::<f64>()
            && seconds.is_finite()
            && seconds >= 0.0
        {
            return Some(Duration::from_millis((seconds * 1000.0).round() as u64));
        }
        if let Ok(parsed_date) = chrono::DateTime::parse_from_rfc2822(raw_retry_after) {
            let delta = (parsed_date.timestamp_millis() - now_ms).max(0) as u64;
            return Some(Duration::from_millis(delta));
        }
    }

    if let Some(reset_ms) = reset_at_ms
        && (status == 429 || remaining == Some(0))
    {
        let delta = (reset_ms - now_ms).max(0) as u64;
        return Some(Duration::from_millis(delta));
    }

    None
}

fn parse_header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    let raw = headers.get(name)?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse::<u64>().ok()
}

fn parse_header_f64(headers: &HeaderMap, name: &str) -> Option<f64> {
    let raw = headers.get(name)?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = raw.parse::<f64>().ok()?;
    if parsed.is_finite() {
        Some(parsed)
    } else {
        None
    }
}

pub fn is_idempotent_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    DoNotRetry,
    RetryAfter(Duration),
}

pub fn decide_retry(
    method: &Method,
    attempt: usize,
    max_retries: usize,
    status: Option<u16>,
    retry_after: Option<Duration>,
    base_delay: Duration,
    max_delay: Duration,
) -> RetryDecision {
    if !is_idempotent_method(method) || attempt >= max_retries {
        return RetryDecision::DoNotRetry;
    }

    let exp_backoff = || {
        let factor = 1u32.checked_shl(attempt as u32).unwrap_or(u32::MAX);
        base_delay.saturating_mul(factor).min(max_delay)
    };

    match status {
        Some(401) => RetryDecision::DoNotRetry,
        Some(429) => {
            if let Some(wait) = retry_after {
                if wait > max_delay {
                    return RetryDecision::DoNotRetry;
                }
                RetryDecision::RetryAfter(wait)
            } else {
                RetryDecision::RetryAfter(exp_backoff())
            }
        }
        Some(code) if (500..600).contains(&code) => {
            let delay = retry_after
                .map(|wait| wait.min(max_delay))
                .unwrap_or_else(exp_backoff);
            RetryDecision::RetryAfter(delay)
        }
        Some(_) => RetryDecision::DoNotRetry,
        None => RetryDecision::RetryAfter(exp_backoff()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelixRequestConfig {
    pub timeout: Duration,
    pub max_retries: usize,
    pub base_retry_delay: Duration,
    pub max_retry_delay: Duration,
}

impl Default for HelixRequestConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_REQUEST_TIMEOUT,
            max_retries: DEFAULT_HELIX_MAX_RETRIES,
            base_retry_delay: DEFAULT_HELIX_BASE_RETRY_DELAY,
            max_retry_delay: DEFAULT_HELIX_MAX_RETRY_DELAY,
        }
    }
}

#[derive(Debug)]
pub struct AuthInvalidationTracker {
    notified: Mutex<HashSet<String>>,
    sender: broadcast::Sender<String>,
}

impl Default for AuthInvalidationTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthInvalidationTracker {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(16);
        Self {
            notified: Mutex::new(HashSet::new()),
            sender,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.sender.subscribe()
    }

    pub fn notify(&self, access_token: &str) -> bool {
        let trimmed = access_token.trim();
        if trimmed.is_empty() {
            return false;
        }
        let inserted = {
            let mut guard = self
                .notified
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.insert(trimmed.to_string())
        };
        if inserted {
            let _ = self.sender.send(trimmed.to_string());
        }
        inserted
    }

    pub fn reset(&self, access_token: Option<&str>) {
        let mut guard = self
            .notified
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match access_token {
            Some(token) => {
                guard.remove(token.trim());
            }
            None => guard.clear(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct HelixErrorBody {
    message: Option<String>,
}

pub fn classify_helix_http_error(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
    now_ms: i64,
    fallback: &str,
) -> HelixError {
    let api_message = serde_json::from_slice::<HelixErrorBody>(body)
        .ok()
        .and_then(|parsed| parsed.message)
        .map(|msg| msg.trim().to_string())
        .filter(|msg| !msg.is_empty());
    let message = api_message.unwrap_or_else(|| fallback.to_string());

    match status {
        401 => HelixError::Unauthorized { message },
        403 => HelixError::Forbidden { message },
        404 => HelixError::NotFound { message },
        429 => HelixError::RateLimited {
            retry_after: parse_retry_after(status, headers, now_ms),
            message,
        },
        code => HelixError::Status { code, message },
    }
}

#[derive(Clone)]
pub struct HelixClient {
    inner: Arc<HelixClientInner>,
}

struct HelixClientInner {
    http: reqwest::Client,
    client_id: String,
    base_url: String,
    access_token: RwLock<Option<String>>,
    config: HelixRequestConfig,
    auth_invalidation: AuthInvalidationTracker,
}

impl std::fmt::Debug for HelixClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelixClient")
            .field("client_id", &self.inner.client_id)
            .field("base_url", &self.inner.base_url)
            .field("has_token", &self.access_token().is_some())
            .finish()
    }
}

impl HelixClient {
    pub fn new(
        http: reqwest::Client,
        client_id: impl Into<String>,
        access_token: Option<String>,
    ) -> Self {
        Self::with_options(
            http,
            client_id,
            access_token,
            DEFAULT_HELIX_BASE_URL,
            HelixRequestConfig::default(),
        )
    }

    pub fn with_options(
        http: reqwest::Client,
        client_id: impl Into<String>,
        access_token: Option<String>,
        base_url: impl Into<String>,
        config: HelixRequestConfig,
    ) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        Self {
            inner: Arc::new(HelixClientInner {
                http,
                client_id: client_id.into(),
                base_url,
                access_token: RwLock::new(access_token),
                config,
                auth_invalidation: AuthInvalidationTracker::new(),
            }),
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    pub fn client_id(&self) -> &str {
        &self.inner.client_id
    }

    pub fn base_url(&self) -> &str {
        &self.inner.base_url
    }

    pub fn access_token(&self) -> Option<String> {
        self.inner
            .access_token
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_access_token(&self, token: Option<String>) {
        let mut guard = self
            .inner
            .access_token
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = token;
    }

    pub fn subscribe_auth_invalidation(&self) -> broadcast::Receiver<String> {
        self.inner.auth_invalidation.subscribe()
    }

    pub fn reset_auth_invalidation(&self, access_token: Option<&str>) {
        self.inner.auth_invalidation.reset(access_token);
    }

    pub(crate) async fn send_json_request(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        json_body: Option<&serde_json::Value>,
        fallback_error: &str,
    ) -> Result<(u16, HeaderMap, Vec<u8>), HelixError> {
        let token = self
            .access_token()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| HelixError::Unauthorized {
                message: "Missing Twitch access token.".to_string(),
            })?;

        let url = format!("{}{}", self.inner.base_url, path);
        let config = self.inner.config;
        let max_retries = if is_idempotent_method(&method) {
            config.max_retries
        } else {
            0
        };

        for attempt in 0..=max_retries {
            let mut req = self
                .inner
                .http
                .request(method.clone(), &url)
                .header("Authorization", format!("Bearer {token}"))
                .header("Client-Id", &self.inner.client_id)
                .timeout(config.timeout);

            if !query.is_empty() {
                req = req.query(query);
            }
            if let Some(body) = json_body {
                req = req.json(body);
            }

            match req.send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let headers = response.headers().clone();
                    let now_ms = chrono::Utc::now().timestamp_millis();

                    if status == 401 {
                        tracing::warn!(path, "Helix request returned 401; invalidating token");
                        self.inner.auth_invalidation.notify(&token);
                        let body = response.bytes().await.unwrap_or_default();
                        return Err(classify_helix_http_error(
                            status,
                            &headers,
                            &body,
                            now_ms,
                            fallback_error,
                        ));
                    }

                    let retry_after = parse_retry_after(status, &headers, now_ms);
                    if let RetryDecision::RetryAfter(delay) = decide_retry(
                        &method,
                        attempt,
                        max_retries,
                        Some(status),
                        retry_after,
                        config.base_retry_delay,
                        config.max_retry_delay,
                    ) {
                        tracing::debug!(path, status, attempt, ?delay, "Retrying Helix request");
                        tokio::time::sleep(delay).await;
                        continue;
                    }

                    let body = response.bytes().await?.to_vec();
                    if !(200..300).contains(&status) {
                        return Err(classify_helix_http_error(
                            status,
                            &headers,
                            &body,
                            now_ms,
                            fallback_error,
                        ));
                    }

                    return Ok((status, headers, body));
                }
                Err(err) => {
                    if let RetryDecision::RetryAfter(delay) = decide_retry(
                        &method,
                        attempt,
                        max_retries,
                        None,
                        None,
                        config.base_retry_delay,
                        config.max_retry_delay,
                    ) {
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    return Err(HelixError::Network(err));
                }
            }
        }

        Err(HelixError::Status {
            code: 500,
            message: fallback_error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn parses_ratelimit_reset_epoch_seconds_on_429() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let reset = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:08Z")
            .unwrap()
            .timestamp();
        let mut headers = HeaderMap::new();
        headers.insert("Ratelimit-Remaining", HeaderValue::from_static("0"));
        headers.insert(
            "Ratelimit-Reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );

        let info = parse_rate_limit(429, &headers, now);
        assert_eq!(
            info,
            RateLimitInfo {
                remaining: Some(0),
                reset_at_ms: Some(reset * 1000),
                retry_after: Some(Duration::from_secs(8)),
            }
        );
        assert_eq!(
            parse_retry_after(429, &headers, now),
            Some(Duration::from_secs(8))
        );
    }

    #[test]
    fn ignores_ratelimit_reset_on_non_429_when_remaining_positive() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let reset = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:30Z")
            .unwrap()
            .timestamp();
        let mut headers = HeaderMap::new();
        headers.insert("Ratelimit-Remaining", HeaderValue::from_static("799"));
        headers.insert(
            "Ratelimit-Reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );

        assert_eq!(parse_retry_after(502, &headers, now), None);
    }

    #[test]
    fn clamps_past_ratelimit_reset_to_zero() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:01:00Z")
            .unwrap()
            .timestamp_millis();
        let reset = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:30Z")
            .unwrap()
            .timestamp();
        let mut headers = HeaderMap::new();
        headers.insert(
            "Ratelimit-Reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );

        assert_eq!(parse_retry_after(429, &headers, now), Some(Duration::ZERO));
    }

    #[test]
    fn prefers_retry_after_over_ratelimit_reset_and_parses_http_date() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let reset = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:30Z")
            .unwrap()
            .timestamp();
        let mut headers = HeaderMap::new();
        headers.insert("Retry-After", HeaderValue::from_static("4"));
        headers.insert(
            "Ratelimit-Reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );
        assert_eq!(
            parse_retry_after(429, &headers, now),
            Some(Duration::from_secs(4))
        );

        let mut date_headers = HeaderMap::new();
        date_headers.insert(
            "Retry-After",
            HeaderValue::from_static("Thu, 01 Jan 2026 00:00:10 GMT"),
        );
        assert_eq!(
            parse_retry_after(429, &date_headers, now),
            Some(Duration::from_secs(10))
        );
    }

    #[test]
    fn decide_retry_matches_helix_fetch_semantics() {
        let base = Duration::from_millis(100);
        let max = Duration::from_secs(5);

        assert_eq!(
            decide_retry(
                &Method::GET,
                0,
                2,
                Some(429),
                Some(Duration::from_secs(2)),
                base,
                max
            ),
            RetryDecision::RetryAfter(Duration::from_secs(2))
        );
        assert_eq!(
            decide_retry(
                &Method::GET,
                0,
                2,
                Some(429),
                Some(Duration::from_secs(60)),
                base,
                max
            ),
            RetryDecision::DoNotRetry
        );
        assert_eq!(
            decide_retry(&Method::GET, 0, 2, Some(503), None, base, max),
            RetryDecision::RetryAfter(Duration::from_millis(100))
        );
        assert_eq!(
            decide_retry(&Method::GET, 1, 2, Some(502), None, base, max),
            RetryDecision::RetryAfter(Duration::from_millis(200))
        );
        assert_eq!(
            decide_retry(&Method::GET, 2, 2, Some(500), None, base, max),
            RetryDecision::DoNotRetry
        );
        assert_eq!(
            decide_retry(&Method::GET, 0, 2, Some(401), None, base, max),
            RetryDecision::DoNotRetry
        );
        for method in [Method::POST, Method::DELETE, Method::PATCH, Method::PUT] {
            assert_eq!(
                decide_retry(&method, 0, 2, Some(503), None, base, max),
                RetryDecision::DoNotRetry
            );
            assert_eq!(
                decide_retry(
                    &method,
                    0,
                    2,
                    Some(429),
                    Some(Duration::from_secs(1)),
                    base,
                    max
                ),
                RetryDecision::DoNotRetry
            );
        }
        assert_eq!(
            decide_retry(&Method::GET, 0, 1, None, None, base, max),
            RetryDecision::RetryAfter(Duration::from_millis(100))
        );
    }

    #[test]
    fn auth_invalidation_tracker_deduplicates_and_resets() {
        let tracker = AuthInvalidationTracker::new();
        let mut rx = tracker.subscribe();

        assert!(tracker.notify("secret-token"));
        assert!(!tracker.notify("secret-token"));
        assert!(!tracker.notify("   "));
        assert_eq!(rx.try_recv().unwrap(), "secret-token");
        assert!(rx.try_recv().is_err());

        tracker.reset(Some("secret-token"));
        assert!(tracker.notify("secret-token"));
        assert_eq!(rx.try_recv().unwrap(), "secret-token");
    }

    #[test]
    fn classifies_helix_http_errors_with_api_message_and_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert("Retry-After", HeaderValue::from_static("3"));

        let err = classify_helix_http_error(
            429,
            &headers,
            br#"{"message":"  Too many requests  "}"#,
            0,
            "Fallback",
        );
        assert_eq!(err.status_code(), Some(429));
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
        assert_eq!(err.user_message(), "Too many requests");

        let fallback = classify_helix_http_error(
            502,
            &HeaderMap::new(),
            b"<html>bad gateway</html>",
            0,
            "Could not delete message.",
        );
        assert_eq!(fallback.status_code(), Some(502));
        assert_eq!(fallback.retry_after(), None);
        assert_eq!(fallback.user_message(), "Could not delete message.");
    }

    #[test]
    fn helix_client_is_clone_send_sync_and_swaps_token() {
        fn assert_clone_send_sync<T: Clone + Send + Sync>() {}
        assert_clone_send_sync::<HelixClient>();

        let client = HelixClient::new(reqwest::Client::new(), "cid", Some("tok1".to_string()));
        let clone = client.clone();
        assert_eq!(clone.access_token().as_deref(), Some("tok1"));
        client.set_access_token(Some("tok2".to_string()));
        assert_eq!(clone.access_token().as_deref(), Some("tok2"));
        client.set_access_token(None);
        assert_eq!(clone.access_token(), None);
    }
}
