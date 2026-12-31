use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use peepochat_model::TwitchUser;
use serde::{Deserialize, Serialize};

use crate::channel::normalize_channel_login;
use crate::helix::HelixClient;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcasterProfileHint {
    pub login: String,
    pub display_name: Option<String>,
    pub profile_image_url: Option<String>,
    pub room_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BroadcasterProfileCache {
    by_id: HashMap<String, Arc<TwitchUser>>,
    by_login: HashMap<String, Arc<TwitchUser>>,
}

impl BroadcasterProfileCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.by_id.clear();
        self.by_login.clear();
    }

    pub fn clear_for_room(&mut self, room_id: Option<&str>, login: Option<&str>) {
        if let Some(id) = room_id.map(str::trim).filter(|s| !s.is_empty())
            && let Some(existing) = self.by_id.remove(id)
        {
            self.by_login.remove(&existing.login.to_lowercase());
        }
        if let Some(raw_login) = login {
            let normalized = normalize_channel_login(raw_login);
            if !normalized.is_empty()
                && let Some(existing) = self.by_login.remove(&normalized)
            {
                self.by_id.remove(&existing.id);
            }
        }
    }

    pub fn remember_user(&mut self, user: TwitchUser) {
        let login_key = user.login.to_lowercase();
        let id_key = user.id.clone();
        let shared = Arc::new(user);
        self.by_login.insert(login_key, Arc::clone(&shared));
        self.by_id.insert(id_key, shared);
    }

    pub fn get_by_id(&self, id: &str) -> Option<&TwitchUser> {
        self.by_id.get(id).map(Arc::as_ref)
    }

    pub fn get_by_login(&self, login: &str) -> Option<&TwitchUser> {
        let normalized = normalize_channel_login(login);
        self.by_login.get(&normalized).map(Arc::as_ref)
    }

    pub fn seed_hints(&mut self, hints: &[BroadcasterProfileHint]) {
        for hint in hints {
            let Some(synthetic) = user_from_hint(hint, hint.room_id.as_deref()) else {
                continue;
            };

            if let Some(existing) = self.by_login.get(&synthetic.login).cloned() {
                if existing.profile_image_url.trim().is_empty() {
                    let mut updated = (*existing).clone();
                    updated.profile_image_url = synthetic.profile_image_url;
                    self.remember_user(updated);
                }
                continue;
            }

            if let Some(room_id) = hint
                .room_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && self
                    .by_id
                    .get(room_id)
                    .is_some_and(|existing| !existing.profile_image_url.trim().is_empty())
            {
                continue;
            }

            self.remember_user(synthetic);
        }
    }

    pub fn missing_lookups(&self, logins: &[&str], ids: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut seen_logins = HashSet::new();
        let mut missing_logins = Vec::new();
        for login in logins {
            let normalized = normalize_channel_login(login);
            if normalized.is_empty() {
                continue;
            }
            if self
                .by_login
                .get(&normalized)
                .is_some_and(|cached| !cached.profile_image_url.trim().is_empty())
            {
                continue;
            }
            if seen_logins.insert(normalized.clone()) {
                missing_logins.push(normalized);
            }
        }

        let mut seen_ids = HashSet::new();
        let mut missing_ids = Vec::new();
        for id in ids {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                continue;
            }
            if self
                .by_id
                .get(trimmed)
                .is_some_and(|cached| !cached.profile_image_url.trim().is_empty())
            {
                continue;
            }
            if seen_ids.insert(trimmed.to_string()) {
                missing_ids.push(trimmed.to_string());
            }
        }

        (missing_logins, missing_ids)
    }

    pub fn build_profiles_map(
        &mut self,
        room_id: &str,
        channel_login: &str,
        hints: &[BroadcasterProfileHint],
    ) -> HashMap<String, TwitchUser> {
        let mut profiles: HashMap<String, TwitchUser> = self
            .by_id
            .iter()
            .map(|(k, v)| (k.clone(), (**v).clone()))
            .collect();

        let normalized_login = normalize_channel_login(channel_login);
        let mut current = self
            .by_login
            .get(&normalized_login)
            .map(|u| (**u).clone())
            .or_else(|| {
                profiles
                    .values()
                    .find(|user| user.login.eq_ignore_ascii_case(&normalized_login))
                    .cloned()
            });

        if !current
            .as_ref()
            .is_some_and(|u| !u.profile_image_url.trim().is_empty())
            && let Some(hint) = hints
                .iter()
                .find(|h| normalize_channel_login(&h.login) == normalized_login)
            && let Some(from_hint) = user_from_hint(hint, Some(room_id))
        {
            self.remember_user(from_hint.clone());
            current = Some(from_hint);
        }

        if let Some(user) = current {
            profiles.insert(room_id.to_string(), user);
        }

        profiles
    }

    pub async fn resolve_broadcaster_profiles(
        &mut self,
        client: &HelixClient,
        room_id: &str,
        channel_login: &str,
        hints: &[BroadcasterProfileHint],
        owner_ids: &[&str],
    ) -> HashMap<String, TwitchUser> {
        self.seed_hints(hints);

        let mut logins = Vec::with_capacity(1 + hints.len());
        logins.push(channel_login);
        for hint in hints {
            logins.push(hint.login.as_str());
        }

        let (missing_logins, missing_ids) = self.missing_lookups(&logins, owner_ids);
        if client.access_token().is_some()
            && (!missing_logins.is_empty() || !missing_ids.is_empty())
        {
            let login_refs: Vec<&str> = missing_logins.iter().map(String::as_str).collect();
            let id_refs: Vec<&str> = missing_ids.iter().map(String::as_str).collect();
            let login_fut = async {
                if login_refs.is_empty() {
                    Vec::new()
                } else {
                    client
                        .get_users_by_login(&login_refs)
                        .await
                        .unwrap_or_default()
                }
            };
            let id_fut = async {
                if id_refs.is_empty() {
                    Vec::new()
                } else {
                    client.get_users_by_id(&id_refs).await.unwrap_or_default()
                }
            };
            let (login_users, id_users) = tokio::join!(login_fut, id_fut);
            for user in login_users.into_iter().chain(id_users) {
                self.remember_user(user);
            }
        }

        self.build_profiles_map(room_id, channel_login, hints)
    }
}

fn user_from_hint(hint: &BroadcasterProfileHint, id: Option<&str>) -> Option<TwitchUser> {
    let login = normalize_channel_login(&hint.login);
    if login.is_empty() {
        return None;
    }
    let profile_image_url = hint
        .profile_image_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let resolved_id = id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            hint.room_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
        .unwrap_or_else(|| format!("hint:{login}"));
    let display_name = hint
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&login)
        .to_string();

    Some(TwitchUser {
        id: resolved_id,
        login,
        display_name,
        profile_image_url,
        offline_image_url: String::new(),
        description: String::new(),
        created_at: None,
        broadcaster_type: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn seeds_hints_tracks_missing_and_resolves_room_profile() {
        let mut cache = BroadcasterProfileCache::new();
        let hints = vec![BroadcasterProfileHint {
            login: "#Forsen".to_string(),
            display_name: Some("forsen".to_string()),
            profile_image_url: Some("https://cdn/forsen.png".to_string()),
            room_id: Some("22484632".to_string()),
        }];

        cache.seed_hints(&hints);
        let (missing_logins, missing_ids) =
            cache.missing_lookups(&["forsen", "xqc"], &["22484632", "71092938"]);
        assert_eq!(missing_logins, vec!["xqc".to_string()]);
        assert_eq!(missing_ids, vec!["71092938".to_string()]);

        let profiles = cache.build_profiles_map("22484632", "forsen", &hints);
        assert_eq!(
            profiles
                .get("22484632")
                .map(|u| u.profile_image_url.as_str()),
            Some("https://cdn/forsen.png")
        );

        cache.clear_for_room(Some("22484632"), None);
        assert!(cache.get_by_id("22484632").is_none());
        assert!(cache.get_by_login("forsen").is_none());
    }
}
