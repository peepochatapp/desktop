use std::collections::HashMap;
use std::time::Duration;

use futures::future::join_all;
use peepochat_model::TwitchUser;
use serde::{Deserialize, Serialize};

use crate::channel::normalize_channel_login;
use crate::helix::{HelixClient, HelixError};
use crate::ivr;

pub const PROFILE_BATCH_SIZE: usize = 100;
pub const BANNER_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRefresh {
    pub account: Option<TwitchUser>,
    pub channels: Vec<TwitchUser>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRefreshOutcome {
    pub refresh: ProfileRefresh,
    pub retry_account: bool,
    pub retry_logins: Vec<String>,
    pub unauthorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfileSnapshot {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
    pub banner_image_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelProfileSnapshot {
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
}

pub fn chunk_logins(logins: &[&str], size: usize) -> Vec<Vec<String>> {
    let chunk_size = size.max(1);
    let mut seen = std::collections::HashSet::new();
    let mut unique = Vec::new();
    for login in logins {
        let normalized = normalize_channel_login(login);
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            unique.push(normalized);
        }
    }
    unique
        .chunks(chunk_size)
        .map(|chunk| chunk.to_vec())
        .collect()
}

pub fn is_retryable_profile_error(error: &HelixError) -> bool {
    error.is_retryable()
}

pub struct ChannelBatchOutcome {
    pub logins: Vec<String>,
    pub result: Result<Vec<TwitchUser>, HelixError>,
}

pub fn fold_profile_refresh_results(
    account_result: Option<Result<TwitchUser, HelixError>>,
    channel_results: Vec<ChannelBatchOutcome>,
) -> ProfileRefreshOutcome {
    let mut outcome = ProfileRefreshOutcome::default();

    if let Some(res) = account_result {
        match res {
            Ok(user) => outcome.refresh.account = Some(user),
            Err(err) => {
                if matches!(err, HelixError::Unauthorized { .. }) {
                    outcome.unauthorized = true;
                }
                outcome.retry_account = is_retryable_profile_error(&err);
            }
        }
    }

    for batch in channel_results {
        match batch.result {
            Ok(users) => outcome.refresh.channels.extend(users),
            Err(err) => {
                if matches!(err, HelixError::Unauthorized { .. }) {
                    outcome.unauthorized = true;
                }
                if is_retryable_profile_error(&err) {
                    outcome.retry_logins.extend(batch.logins);
                }
            }
        }
    }

    outcome
}

pub async fn fetch_profile_refresh(
    client: &HelixClient,
    include_account: bool,
    channel_logins: &[&str],
) -> ProfileRefreshOutcome {
    let chunks = chunk_logins(channel_logins, PROFILE_BATCH_SIZE);

    let account_future = async {
        if include_account {
            Some(client.get_current_user().await)
        } else {
            None
        }
    };

    let channels_future = join_all(chunks.into_iter().map(|chunk| async move {
        let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let result = client.get_users_by_login(&refs).await;
        ChannelBatchOutcome {
            logins: chunk,
            result,
        }
    }));

    let (account_result, channel_results) = tokio::join!(account_future, channels_future);
    fold_profile_refresh_results(account_result, channel_results)
}

pub async fn fetch_account_banner_image_url(
    http: &reqwest::Client,
    login: &str,
    timeout: Duration,
) -> Option<String> {
    let fut = ivr::fetch_user_profile(http, login);
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(Some(profile))) => Some(profile.banner_image_url),
        _ => None,
    }
}

pub fn apply_profile_refresh_to_account(
    current: &AccountProfileSnapshot,
    refresh: &ProfileRefresh,
) -> Option<AccountProfileSnapshot> {
    let user = refresh.account.as_ref()?;
    if user.id != current.id {
        return None;
    }
    if current.login == user.login
        && current.display_name == user.display_name
        && current.profile_image_url == user.profile_image_url
    {
        return None;
    }
    Some(AccountProfileSnapshot {
        id: current.id.clone(),
        login: user.login.clone(),
        display_name: user.display_name.clone(),
        profile_image_url: user.profile_image_url.clone(),
        banner_image_url: current.banner_image_url.clone(),
    })
}

pub fn apply_profile_refresh_to_channels(
    channels: &[ChannelProfileSnapshot],
    refresh: &ProfileRefresh,
) -> Option<Vec<ChannelProfileSnapshot>> {
    let by_login: HashMap<String, &TwitchUser> = refresh
        .channels
        .iter()
        .map(|user| (user.login.to_lowercase(), user))
        .collect();

    let mut changed = false;
    let next: Vec<ChannelProfileSnapshot> = channels
        .iter()
        .map(|channel| {
            let Some(user) = by_login.get(&channel.login.to_lowercase()) else {
                return channel.clone();
            };
            if channel.display_name == user.display_name
                && channel.profile_image_url == user.profile_image_url
            {
                return channel.clone();
            }
            changed = true;
            ChannelProfileSnapshot {
                login: channel.login.clone(),
                display_name: user.display_name.clone(),
                profile_image_url: user.profile_image_url.clone(),
            }
        })
        .collect();

    if changed { Some(next) } else { None }
}

pub fn apply_account_banner(
    current: &AccountProfileSnapshot,
    account_id: &str,
    banner_image_url: Option<&str>,
) -> Option<AccountProfileSnapshot> {
    let banner = banner_image_url?;
    if current.id != account_id || current.banner_image_url == banner {
        return None;
    }
    let mut next = current.clone();
    next.banner_image_url = banner.to_string();
    Some(next)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn user(id: &str, login: &str, display_name: &str, profile_image_url: &str) -> TwitchUser {
        TwitchUser {
            id: id.to_string(),
            login: login.to_string(),
            display_name: display_name.to_string(),
            profile_image_url: profile_image_url.to_string(),
            offline_image_url: String::new(),
            description: String::new(),
            created_at: None,
            broadcaster_type: String::new(),
        }
    }

    #[test]
    fn chunks_logins_normalized_and_deduped() {
        assert_eq!(
            chunk_logins(&["#Forsen", "forsen", " xQc ", "", "a", "b"], 2),
            vec![
                vec!["forsen".to_string(), "xqc".to_string()],
                vec!["a".to_string(), "b".to_string()],
            ]
        );
        assert!(chunk_logins(&[], 100).is_empty());
    }

    #[test]
    fn classifies_retryable_profile_errors() {
        assert!(is_retryable_profile_error(&HelixError::RateLimited {
            retry_after: None,
            message: "x".to_string(),
        }));
        assert!(is_retryable_profile_error(&HelixError::Status {
            code: 503,
            message: "x".to_string(),
        }));
        assert!(!is_retryable_profile_error(&HelixError::Status {
            code: 400,
            message: "x".to_string(),
        }));
        assert!(!is_retryable_profile_error(&HelixError::Unauthorized {
            message: "x".to_string(),
        }));
    }

    #[test]
    fn folds_partial_success_retryable_failures_and_unauthorized() {
        let outcome = fold_profile_refresh_results(
            Some(Ok(user("1", "viewer", "Viewer", ""))),
            vec![
                ChannelBatchOutcome {
                    logins: vec!["a".to_string()],
                    result: Ok(vec![user("2", "a", "A", "")]),
                },
                ChannelBatchOutcome {
                    logins: vec!["b".to_string()],
                    result: Err(HelixError::Status {
                        code: 400,
                        message: "bad".to_string(),
                    }),
                },
                ChannelBatchOutcome {
                    logins: vec!["c".to_string()],
                    result: Err(HelixError::Status {
                        code: 503,
                        message: "down".to_string(),
                    }),
                },
            ],
        );
        assert_eq!(outcome.refresh.account.as_ref().unwrap().id, "1");
        assert_eq!(outcome.refresh.channels.len(), 1);
        assert!(!outcome.retry_account);
        assert_eq!(outcome.retry_logins, vec!["c".to_string()]);
        assert!(!outcome.unauthorized);

        let unauth = fold_profile_refresh_results(
            Some(Err(HelixError::Unauthorized {
                message: "nope".to_string(),
            })),
            vec![ChannelBatchOutcome {
                logins: vec!["forsen".to_string()],
                result: Err(HelixError::Unauthorized {
                    message: "nope".to_string(),
                }),
            }],
        );
        assert!(unauth.unauthorized);
        assert!(!unauth.retry_account);
        assert!(unauth.retry_logins.is_empty());
    }

    #[test]
    fn applies_account_channel_and_banner_refreshes() {
        let account = AccountProfileSnapshot {
            id: "1".to_string(),
            login: "viewer".to_string(),
            display_name: "Viewer".to_string(),
            profile_image_url: "https://example.com/old.png".to_string(),
            banner_image_url: "https://example.com/old-banner.png".to_string(),
        };

        let same_refresh = ProfileRefresh {
            account: Some(user("1", "viewer", "Viewer", "https://example.com/old.png")),
            channels: vec![],
        };
        assert_eq!(
            apply_profile_refresh_to_account(&account, &same_refresh),
            None
        );

        let other_refresh = ProfileRefresh {
            account: Some(user("2", "other", "Other", "https://example.com/other.png")),
            channels: vec![],
        };
        assert_eq!(
            apply_profile_refresh_to_account(&account, &other_refresh),
            None
        );

        let updated_refresh = ProfileRefresh {
            account: Some(user("1", "viewer", "VIEWER", "https://example.com/new.png")),
            channels: vec![user("10", "forsen", "Forsen", "https://example.com/f.png")],
        };
        let next_account = apply_profile_refresh_to_account(&account, &updated_refresh).unwrap();
        assert_eq!(next_account.display_name, "VIEWER");
        assert_eq!(
            next_account.profile_image_url,
            "https://example.com/new.png"
        );

        let channels = vec![ChannelProfileSnapshot {
            login: "forsen".to_string(),
            display_name: "forsen".to_string(),
            profile_image_url: String::new(),
        }];
        let next_channels = apply_profile_refresh_to_channels(&channels, &updated_refresh).unwrap();
        assert_eq!(next_channels[0].display_name, "Forsen");
        assert_eq!(
            next_channels[0].profile_image_url,
            "https://example.com/f.png"
        );

        assert_eq!(apply_account_banner(&account, "1", None), None);
        assert_eq!(
            apply_account_banner(&account, "1", Some("https://example.com/old-banner.png")),
            None
        );
        assert_eq!(
            apply_account_banner(&account, "2", Some("https://example.com/new-banner.png")),
            None
        );
        assert_eq!(
            apply_account_banner(&account, "1", Some("https://example.com/new-banner.png"))
                .unwrap()
                .banner_image_url,
            "https://example.com/new-banner.png"
        );
    }
}
