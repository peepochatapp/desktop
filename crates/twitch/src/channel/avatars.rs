use std::collections::HashMap;
use std::time::Duration;

use peepochat_model::TwitchUser;

use crate::channel::normalize_channel_login;
use crate::helix::{HelixClient, HelixError};

pub const AVATAR_NEGATIVE_TTL: Duration = Duration::from_secs(60);
pub const AVATAR_NEGATIVE_TTL_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarCacheLookup {
    Hit(Option<String>),
    Miss,
}

#[derive(Debug, Clone, Default)]
pub struct UserAvatarCache {
    cached: HashMap<String, Option<String>>,
    failed_at_ms: HashMap<String, i64>,
}

impl UserAvatarCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.cached.clear();
        self.failed_at_ms.clear();
    }

    pub fn get_cached(&mut self, login: &str, now_ms: i64) -> AvatarCacheLookup {
        let key = normalize_channel_login(login);
        if key.is_empty() {
            return AvatarCacheLookup::Hit(None);
        }
        if let Some(url) = self.cached.get(&key) {
            return AvatarCacheLookup::Hit(url.clone());
        }
        if let Some(&failed_at) = self.failed_at_ms.get(&key) {
            if now_ms - failed_at < AVATAR_NEGATIVE_TTL_MS {
                return AvatarCacheLookup::Hit(None);
            }
            self.failed_at_ms.remove(&key);
        }
        AvatarCacheLookup::Miss
    }

    pub fn record_users(&mut self, requested_logins: &[String], users: &[TwitchUser]) {
        let mut found = HashMap::new();
        for user in users {
            let trimmed = user.profile_image_url.trim();
            if !trimmed.is_empty() {
                found.insert(user.login.to_lowercase(), trimmed.to_string());
            }
        }
        for login in requested_logins {
            let key = normalize_channel_login(login);
            if key.is_empty() {
                continue;
            }
            self.failed_at_ms.remove(&key);
            let url = found.get(&key).cloned();
            self.cached.insert(key, url);
        }
    }

    pub fn record_failure(&mut self, requested_logins: &[String], now_ms: i64) {
        for login in requested_logins {
            let key = normalize_channel_login(login);
            if !key.is_empty() {
                self.failed_at_ms.insert(key, now_ms);
            }
        }
    }
}

pub async fn fetch_user_avatar_urls(
    client: &HelixClient,
    logins: &[&str],
) -> Result<HashMap<String, Option<String>>, HelixError> {
    let normalized = crate::util::normalize_login_list(logins);
    if normalized.is_empty() {
        return Ok(HashMap::new());
    }
    let refs: Vec<&str> = normalized.iter().map(String::as_str).collect();
    let users = client.get_users_by_login(&refs).await?;
    let mut found = HashMap::new();
    for user in users {
        let trimmed = user.profile_image_url.trim();
        if !trimmed.is_empty() {
            found.insert(user.login.to_lowercase(), trimmed.to_string());
        }
    }
    Ok(normalized
        .into_iter()
        .map(|login| {
            let url = found.get(&login).cloned();
            (login, url)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn negative_caches_failures_for_ttl_and_expires_cleanly() {
        let mut cache = UserAvatarCache::new();
        let start = 1_700_000_000_000i64;

        assert_eq!(cache.get_cached("alice", start), AvatarCacheLookup::Miss);
        cache.record_failure(&["alice".to_string()], start);
        assert_eq!(
            cache.get_cached("alice", start),
            AvatarCacheLookup::Hit(None)
        );
        assert_eq!(
            cache.get_cached("#Alice", start + AVATAR_NEGATIVE_TTL_MS - 1),
            AvatarCacheLookup::Hit(None)
        );
        assert_eq!(
            cache.get_cached("alice", start + AVATAR_NEGATIVE_TTL_MS + 1),
            AvatarCacheLookup::Miss
        );

        cache.record_users(
            &["alice".to_string(), "ghost".to_string()],
            &[TwitchUser {
                id: "1".to_string(),
                login: "alice".to_string(),
                display_name: "Alice".to_string(),
                profile_image_url: "https://cdn.example/alice.png".to_string(),
                description: String::new(),
                created_at: None,
                broadcaster_type: String::new(),
            }],
        );
        assert_eq!(
            cache.get_cached("alice", start + AVATAR_NEGATIVE_TTL_MS + 2),
            AvatarCacheLookup::Hit(Some("https://cdn.example/alice.png".to_string()))
        );
        assert_eq!(
            cache.get_cached("ghost", start + AVATAR_NEGATIVE_TTL_MS + 2),
            AvatarCacheLookup::Hit(None)
        );

        cache.clear();
        assert_eq!(cache.get_cached("alice", start), AvatarCacheLookup::Miss);
    }
}
