use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use peepochat_model::TwitchUser;

use crate::channel::normalize_channel_login;
use crate::helix::{HelixClient, HelixError};

pub const AVATAR_NEGATIVE_TTL: Duration = Duration::from_secs(60);
pub const AVATAR_NEGATIVE_TTL_MS: i64 = 60_000;
pub const AVATAR_CACHE_CAP: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarCacheLookup {
    Hit(Option<String>),
    Miss,
}

#[derive(Debug, Clone)]
pub struct UserAvatarCache {
    cap: usize,
    cached: HashMap<Arc<str>, Option<String>>,
    order: VecDeque<Arc<str>>,
    failed_at_ms: HashMap<String, i64>,
}

impl Default for UserAvatarCache {
    fn default() -> Self {
        Self::with_cap(AVATAR_CACHE_CAP)
    }
}

impl UserAvatarCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cap(cap: usize) -> Self {
        Self {
            cap,
            cached: HashMap::new(),
            order: VecDeque::new(),
            failed_at_ms: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.cached.clear();
        self.order.clear();
        self.failed_at_ms.clear();
    }

    pub fn get_cached(&mut self, login: &str, now_ms: i64) -> AvatarCacheLookup {
        let key = normalize_channel_login(login);
        if key.is_empty() {
            return AvatarCacheLookup::Hit(None);
        }
        if let Some(url) = self.cached.get(key.as_str()) {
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
        if self.cap == 0 {
            return;
        }
        let mut found = HashMap::with_capacity(users.len());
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
            if let Some(slot) = self.cached.get_mut(key.as_str()) {
                *slot = url;
                continue;
            }
            let shared_key: Arc<str> = Arc::from(key);
            self.cached.insert(Arc::clone(&shared_key), url);
            self.order.push_back(shared_key);
            while self.cached.len() > self.cap {
                if let Some(oldest) = self.order.pop_front() {
                    self.cached.remove(&oldest);
                } else {
                    break;
                }
            }
        }
    }

    pub fn record_failure(&mut self, requested_logins: &[String], now_ms: i64) {
        if self.failed_at_ms.len() >= self.cap.max(1) {
            self.failed_at_ms
                .retain(|_, failed_at| now_ms - *failed_at < AVATAR_NEGATIVE_TTL_MS);
        }
        for login in requested_logins {
            let key = normalize_channel_login(login);
            if !key.is_empty() {
                self.failed_at_ms.insert(key, now_ms);
            }
        }
        if self.cap > 0 && self.failed_at_ms.len() > self.cap {
            let overflow = self.failed_at_ms.len() - self.cap;
            let keys: Vec<String> = self.failed_at_ms.keys().take(overflow).cloned().collect();
            for key in keys {
                self.failed_at_ms.remove(&key);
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
                offline_image_url: String::new(),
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

    #[test]
    fn evicts_oldest_entries_past_cap_and_prunes_expired_failures() {
        let mut cache = UserAvatarCache::with_cap(3);
        let start = 1_700_000_000_000i64;

        for i in 0..5 {
            let login = format!("user{i}");
            cache.record_users(
                std::slice::from_ref(&login),
                &[TwitchUser {
                    id: i.to_string(),
                    login: login.clone(),
                    display_name: login.clone(),
                    profile_image_url: format!("https://cdn.example/u{i}.png"),
                    offline_image_url: String::new(),
                    description: String::new(),
                    created_at: None,
                    broadcaster_type: String::new(),
                }],
            );
        }

        assert_eq!(cache.cached.len(), 3);
        assert_eq!(cache.get_cached("user0", start), AvatarCacheLookup::Miss);
        assert_eq!(cache.get_cached("user1", start), AvatarCacheLookup::Miss);
        assert_eq!(
            cache.get_cached("user4", start),
            AvatarCacheLookup::Hit(Some("https://cdn.example/u4.png".to_string()))
        );

        cache.record_failure(
            &["f1".to_string(), "f2".to_string(), "f3".to_string()],
            start,
        );
        assert_eq!(cache.failed_at_ms.len(), 3);
        cache.record_failure(&["f4".to_string()], start + AVATAR_NEGATIVE_TTL_MS + 10);
        assert_eq!(cache.failed_at_ms.len(), 1);
        assert!(cache.failed_at_ms.contains_key("f4"));
    }
}
