use std::collections::HashSet;
use std::sync::LazyLock;

use peepochat_model::normalize_login;
use regex::Regex;
use uuid::Uuid;

use crate::split_layout::{SplitLayoutDirection, create_default_split_layout};
use crate::{AppConfig, ChatLayoutConfig, ChatSplit, TwitchAccount, TwitchChannel};

pub fn truncate_utf16(value: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (index, ch) in value.char_indices() {
        units += ch.len_utf16();
        if units > max_units {
            return &value[..index];
        }
    }
    value
}

pub fn is_unread_indicator_enabled_for_channel(config: &AppConfig, login: &str) -> bool {
    if let Some(channel) = config.twitch.channels.iter().find(|c| c.login == login)
        && let Some(enabled) = channel.unread_indicator_enabled
    {
        return enabled;
    }
    config.highlights.unread_indicators_enabled
}

pub fn is_unread_indicator_enabled_for_split(config: &AppConfig, split_id: &str) -> bool {
    if let Some(split) = config.layout.splits.iter().find(|s| s.id == split_id)
        && let Some(enabled) = split.unread_indicator_enabled
    {
        return enabled;
    }
    config.highlights.unread_indicators_enabled
}

pub fn is_live_notifications_enabled_for_channel(config: &AppConfig, login: &str) -> bool {
    if let Some(channel) = config.twitch.channels.iter().find(|c| c.login == login)
        && let Some(enabled) = channel.live_notifications_enabled
    {
        return enabled;
    }

    if let Some(split) = config
        .layout
        .splits
        .iter()
        .find(|entry| entry.channels.iter().any(|ch| ch == login))
        && let Some(enabled) = split.live_notifications_enabled
    {
        return enabled;
    }

    config.highlights.live_push_notifications_enabled
}

pub fn is_live_notifications_enabled_for_split(config: &AppConfig, split_id: &str) -> bool {
    if let Some(split) = config.layout.splits.iter().find(|s| s.id == split_id)
        && let Some(enabled) = split.live_notifications_enabled
    {
        return enabled;
    }
    config.highlights.live_push_notifications_enabled
}

pub fn chat_layout(config: &AppConfig) -> &ChatLayoutConfig {
    &config.layout
}

pub fn normalize_split_channels<S: AsRef<str>>(channels: &[S]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for channel in channels {
        let login = normalize_login(channel.as_ref());
        if !login.is_empty() && seen.insert(login.clone()) {
            normalized.push(login);
        }
    }
    normalized
}

pub fn create_split_id() -> String {
    format!("split-{}", Uuid::new_v4())
}

pub fn create_twitch_channel(
    login: &str,
    display_name: Option<String>,
    profile_image_url: Option<String>,
) -> TwitchChannel {
    TwitchChannel {
        login: normalize_login(login),
        display_name,
        profile_image_url,
        unread_indicator_enabled: None,
        live_notifications_enabled: None,
    }
}

pub fn create_chat_split<S: AsRef<str>>(channels: &[S], id: Option<String>) -> ChatSplit {
    let normalized_channels = normalize_split_channels(channels);
    let layout = create_default_split_layout(&normalized_channels, SplitLayoutDirection::Row);
    ChatSplit {
        id: id.unwrap_or_else(create_split_id),
        channels: normalized_channels,
        unread_indicator_enabled: None,
        live_notifications_enabled: None,
        layout: Some(layout),
    }
}

pub fn split_channels_key<S: AsRef<str>>(channels: &[S]) -> String {
    let mut normalized = normalize_split_channels(channels);
    normalized.sort();
    normalized.join("\0")
}

pub fn find_split_by_channels<'a, S: AsRef<str>>(
    splits: &'a [ChatSplit],
    channels: &[S],
) -> Option<&'a ChatSplit> {
    let key = split_channels_key(channels);
    splits
        .iter()
        .find(|split| split_channels_key(&split.channels) == key)
}

pub fn find_split_containing_channel<'a>(
    splits: &'a [ChatSplit],
    login: &str,
) -> Option<&'a ChatSplit> {
    let normalized = normalize_login(login);
    splits
        .iter()
        .find(|split| normalize_split_channels(&split.channels).contains(&normalized))
}

pub fn channels_used_in_splits(splits: &[ChatSplit]) -> HashSet<String> {
    let mut used = HashSet::new();
    for split in splits {
        for login in normalize_split_channels(&split.channels) {
            used.insert(login);
        }
    }
    used
}

pub fn active_split(config: &AppConfig) -> Option<&ChatSplit> {
    let active_id = config.layout.active_split_id.as_deref()?;
    if active_id.is_empty() {
        return None;
    }
    config
        .layout
        .splits
        .iter()
        .find(|split| split.id == active_id)
}

pub fn active_split_channels(config: &AppConfig) -> Vec<String> {
    let Some(split) = active_split(config) else {
        return Vec::new();
    };
    normalize_split_channels(&split.channels)
}

pub fn is_split_view_active(config: &AppConfig) -> bool {
    active_split_channels(config).len() >= 2
}

pub fn account(config: &AppConfig) -> Option<&TwitchAccount> {
    config.twitch.account.as_ref()
}

pub fn active_channel_login(config: &AppConfig) -> String {
    normalize_login(&config.twitch.active_channel_login)
}

pub fn has_account(config: &AppConfig) -> bool {
    config
        .twitch
        .account
        .as_ref()
        .is_some_and(|account| !account.access_token.trim().is_empty())
}

pub fn is_logged_out_with_saved_setup(config: &AppConfig, has_stored_config: bool) -> bool {
    has_stored_config && !has_account(config) && !config.twitch.channels.is_empty()
}

pub fn needs_onboarding_for_config(config: &AppConfig) -> bool {
    !has_account(config) || config.twitch.channels.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageUrlMatch {
    pub url: String,
    pub start: usize,
    pub end: usize,
}

static MESSAGE_URL_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://\S+").expect("static message URL regex must compile"));

pub fn find_message_urls(text: &str) -> Vec<MessageUrlMatch> {
    if !text.contains("://") {
        return Vec::new();
    }
    MESSAGE_URL_PATTERN
        .find_iter(text)
        .map(|mat| MessageUrlMatch {
            url: mat.as_str().to_string(),
            start: mat.start(),
            end: mat.end(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::truncate_utf16;

    #[test]
    fn truncate_utf16_counts_surrogate_pairs() {
        assert_eq!(truncate_utf16("ab😀c", 3), "ab");
        assert_eq!(truncate_utf16("ab😀c", 4), "ab😀");
        assert_eq!(truncate_utf16("abc", 10), "abc");
    }
}
