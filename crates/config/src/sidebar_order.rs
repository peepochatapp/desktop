use std::collections::{HashMap, HashSet};

use peepochat_model::normalize_login;

use crate::{
    AppConfig, ChatLayoutConfig, ChatSplit, TwitchChannel, active_channel_login,
    active_split_channels, channels_used_in_splits, is_split_view_active, normalize_split_channels,
};

pub const SPLIT_ORDER_PREFIX: &str = "split:";
pub const CHANNEL_ORDER_PREFIX: &str = "channel:";

pub fn split_order_key(split_id: &str) -> String {
    format!("{SPLIT_ORDER_PREFIX}{split_id}")
}

pub fn channel_order_key(login: &str) -> String {
    format!("{CHANNEL_ORDER_PREFIX}{}", normalize_login(login))
}

pub fn build_sidebar_order(config: &AppConfig) -> Vec<String> {
    let in_splits = channels_used_in_splits(&config.layout.splits);
    let mut order = Vec::new();

    for split in &config.layout.splits {
        if split.channels.len() >= 2 {
            order.push(split_order_key(&split.id));
        }
    }

    for channel in &config.twitch.channels {
        if !in_splits.contains(&channel.login) {
            order.push(channel_order_key(&channel.login));
        }
    }

    order
}

pub fn normalize_sidebar_order(config: &AppConfig) -> Vec<String> {
    let default_order = build_sidebar_order(config);
    let valid_keys: HashSet<&str> = default_order.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(default_order.len());

    for key in &config.layout.sidebar_order {
        if valid_keys.contains(key.as_str()) && seen.insert(key.clone()) {
            result.push(key.clone());
        }
    }

    for key in default_order {
        if seen.insert(key.clone()) {
            result.push(key);
        }
    }

    result
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppliedSidebarOrder {
    pub channels: Vec<TwitchChannel>,
    pub layout: ChatLayoutConfig,
}

pub fn apply_sidebar_order<S: AsRef<str>>(config: &AppConfig, order: &[S]) -> AppliedSidebarOrder {
    let channel_map: HashMap<&str, &TwitchChannel> = config
        .twitch
        .channels
        .iter()
        .map(|channel| (channel.login.as_str(), channel))
        .collect();
    let split_map: HashMap<&str, &ChatSplit> = config
        .layout
        .splits
        .iter()
        .map(|split| (split.id.as_str(), split))
        .collect();

    let mut splits: Vec<ChatSplit> = Vec::new();
    let mut solo_channels: Vec<TwitchChannel> = Vec::new();
    let mut seen_splits = HashSet::new();
    let mut seen_solo = HashSet::new();

    for key_ref in order {
        let key = key_ref.as_ref();
        if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
            if let Some(&split) = split_map.get(split_id)
                && split.channels.len() >= 2
                && seen_splits.insert(split.id.clone())
            {
                splits.push(split.clone());
            }
            continue;
        }

        if let Some(login) = key.strip_prefix(CHANNEL_ORDER_PREFIX)
            && let Some(&channel) = channel_map.get(login)
            && seen_solo.insert(login.to_string())
        {
            solo_channels.push(channel.clone());
        }
    }

    for split in &config.layout.splits {
        if split.channels.len() >= 2 && seen_splits.insert(split.id.clone()) {
            splits.push(split.clone());
        }
    }

    let in_splits = channels_used_in_splits(&splits);
    for channel in &config.twitch.channels {
        if !in_splits.contains(&channel.login) && seen_solo.insert(channel.login.clone()) {
            solo_channels.push(channel.clone());
        }
    }

    let mut channels: Vec<TwitchChannel> = Vec::with_capacity(config.twitch.channels.len());
    let mut seen_channels = HashSet::new();

    for split in &splits {
        for login in normalize_split_channels(&split.channels) {
            if let Some(&channel) = channel_map.get(login.as_str())
                && seen_channels.insert(login)
            {
                channels.push(channel.clone());
            }
        }
    }

    for channel in solo_channels {
        if seen_channels.insert(channel.login.clone()) {
            channels.push(channel);
        }
    }

    for channel in &config.twitch.channels {
        if seen_channels.insert(channel.login.clone()) {
            channels.push(channel.clone());
        }
    }

    let mut next_config = config.clone();
    next_config.twitch.channels = channels.clone();
    next_config.layout.splits = splits;
    next_config.layout.sidebar_order = order.iter().map(|s| s.as_ref().to_string()).collect();

    let normalized_order = normalize_sidebar_order(&next_config);
    next_config.layout.sidebar_order = normalized_order;

    AppliedSidebarOrder {
        channels,
        layout: next_config.layout,
    }
}

pub fn remove_keys_from_sidebar_order<S1: AsRef<str>, S2: AsRef<str>>(
    order: &[S1],
    keys: &[S2],
) -> Vec<String> {
    let remove: HashSet<&str> = keys.iter().map(AsRef::as_ref).collect();
    order
        .iter()
        .map(AsRef::as_ref)
        .filter(|key| !remove.contains(key))
        .map(ToString::to_string)
        .collect()
}

pub fn reorder_sidebar_item_ids<S: AsRef<str>>(
    order: &[S],
    active_id: &str,
    over_id: &str,
) -> Vec<String> {
    let mut result: Vec<String> = order.iter().map(|s| s.as_ref().to_string()).collect();
    let old_index = result.iter().position(|id| id == active_id);
    let new_index = result.iter().position(|id| id == over_id);
    let (Some(old_index), Some(new_index)) = (old_index, new_index) else {
        return result;
    };
    let item = result.remove(old_index);
    result.insert(new_index, item);
    result
}

pub fn append_channel_to_sidebar_order<S: AsRef<str>>(order: &[S], login: &str) -> Vec<String> {
    let key = channel_order_key(login);
    let mut result: Vec<String> = order.iter().map(|s| s.as_ref().to_string()).collect();
    if result.iter().any(|entry| entry == &key) {
        return result;
    }
    result.push(key);
    result
}

pub fn replace_channels_with_split_in_order<S1: AsRef<str>, S2: AsRef<str>>(
    order: &[S1],
    split_id: &str,
    channel_logins: &[S2],
) -> Vec<String> {
    let split_key = split_order_key(split_id);
    let channel_keys: Vec<String> = channel_logins
        .iter()
        .map(|login| channel_order_key(login.as_ref()))
        .collect();
    let mut remove_keys: HashSet<&str> = HashSet::with_capacity(channel_keys.len() + 1);
    remove_keys.insert(&split_key);
    for key in &channel_keys {
        remove_keys.insert(key.as_str());
    }

    let min_channel_index = channel_keys
        .iter()
        .filter_map(|key| order.iter().position(|entry| entry.as_ref() == key))
        .min();
    let existing_split_index = order.iter().position(|entry| entry.as_ref() == split_key);
    let insert_index = min_channel_index
        .or(existing_split_index)
        .unwrap_or(order.len());

    let mut next: Vec<String> = order
        .iter()
        .map(AsRef::as_ref)
        .filter(|key| !remove_keys.contains(key))
        .map(ToString::to_string)
        .collect();
    let clamped_index = insert_index.min(next.len());
    next.insert(clamped_index, split_key);
    next
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarFocusTarget {
    pub active_channel_login: String,
    pub active_split_id: Option<String>,
}

pub fn was_removed_channel_in_view(config: &AppConfig, removed_login: &str) -> bool {
    if is_split_view_active(config) {
        return active_split_channels(config)
            .iter()
            .any(|login| login == removed_login);
    }

    active_channel_login(config) == removed_login
}

fn focus_target_from_sidebar_key(
    key: &str,
    splits: &[ChatSplit],
    channels: &[TwitchChannel],
) -> Option<SidebarFocusTarget> {
    if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
        let split = splits.iter().find(|entry| entry.id == split_id)?;
        let normalized = normalize_split_channels(&split.channels);
        if normalized.len() >= 2 {
            return Some(SidebarFocusTarget {
                active_channel_login: normalized[0].clone(),
                active_split_id: Some(split_id.to_string()),
            });
        }
        return None;
    }

    if let Some(login) = key.strip_prefix(CHANNEL_ORDER_PREFIX)
        && channels.iter().any(|channel| channel.login == login)
    {
        return Some(SidebarFocusTarget {
            active_channel_login: login.to_string(),
            active_split_id: None,
        });
    }

    None
}

fn resolve_sidebar_navigation_target<'a>(
    order_before: &[String],
    order_after: &'a [String],
    removed_key: &str,
) -> Option<&'a str> {
    if order_after.is_empty() {
        return None;
    }

    let removed_index = order_before.iter().position(|key| key == removed_key);
    let order_after_set: HashSet<&str> = order_after.iter().map(String::as_str).collect();

    if removed_index == Some(0) {
        return Some(order_after[0].as_str());
    }

    if let Some(idx) = removed_index {
        for index in (0..idx).rev() {
            let key = order_before[index].as_str();
            if let Some(&matched) = order_after_set.get(key) {
                return Some(matched);
            }
        }
    }

    Some(order_after[0].as_str())
}

fn first_available_sidebar_focus(
    order_after: &[String],
    splits: &[ChatSplit],
    channels: &[TwitchChannel],
) -> SidebarFocusTarget {
    for key in order_after {
        if let Some(target) = focus_target_from_sidebar_key(key, splits, channels) {
            return target;
        }
    }

    SidebarFocusTarget {
        active_channel_login: String::new(),
        active_split_id: None,
    }
}

fn resolve_focus_within_active_split(
    config: &AppConfig,
    removed_login: &str,
    next_channels: &[TwitchChannel],
    next_splits: &[ChatSplit],
) -> Option<SidebarFocusTarget> {
    let split_id = config.layout.active_split_id.as_deref()?;
    if split_id.is_empty() || !is_split_view_active(config) {
        return None;
    }

    let current_active = active_channel_login(config);
    if let Some(next_split) = next_splits.iter().find(|entry| entry.id == split_id) {
        let split_channels = normalize_split_channels(&next_split.channels);
        if split_channels.len() >= 2 {
            let active_channel_login = if current_active != removed_login
                && split_channels.iter().any(|login| login == &current_active)
            {
                current_active
            } else {
                split_channels[0].clone()
            };
            return Some(SidebarFocusTarget {
                active_channel_login,
                active_split_id: Some(split_id.to_string()),
            });
        }
    }

    let remaining: Vec<String> = active_split_channels(config)
        .into_iter()
        .filter(|login| {
            login != removed_login && next_channels.iter().any(|channel| channel.login == *login)
        })
        .collect();
    if remaining.len() == 1 {
        return Some(SidebarFocusTarget {
            active_channel_login: remaining[0].clone(),
            active_split_id: None,
        });
    }

    None
}

pub fn resolve_focus_after_channel_removal(
    config: &AppConfig,
    removed_login: &str,
    next_channels: &[TwitchChannel],
    next_splits: &[ChatSplit],
    next_sidebar_order: &[String],
) -> SidebarFocusTarget {
    let order_before = normalize_sidebar_order(config);
    let order_after = next_sidebar_order;
    let removed_key = channel_order_key(removed_login);

    if !was_removed_channel_in_view(config, removed_login) {
        let current_active = active_channel_login(config);
        let current_split_id = config.layout.active_split_id.as_deref();

        if let Some(split_id) = current_split_id.filter(|id| !id.is_empty()) {
            if let Some(split) = next_splits.iter().find(|entry| entry.id == split_id) {
                let split_channels = normalize_split_channels(&split.channels);
                if split_channels.len() >= 2 {
                    let next_active = if split_channels.iter().any(|login| login == &current_active)
                    {
                        current_active
                    } else {
                        split_channels[0].clone()
                    };

                    return SidebarFocusTarget {
                        active_channel_login: next_active,
                        active_split_id: Some(split_id.to_string()),
                    };
                }
            }
        } else if !current_active.is_empty()
            && current_active != removed_login
            && next_channels
                .iter()
                .any(|channel| channel.login == current_active)
        {
            return SidebarFocusTarget {
                active_channel_login: current_active,
                active_split_id: None,
            };
        }

        return first_available_sidebar_focus(order_after, next_splits, next_channels);
    }

    if let Some(target) =
        resolve_focus_within_active_split(config, removed_login, next_channels, next_splits)
    {
        return target;
    }

    let nav_removed_key = if is_split_view_active(config)
        && let Some(split_id) = config
            .layout
            .active_split_id
            .as_deref()
            .filter(|id| !id.is_empty())
    {
        split_order_key(split_id)
    } else {
        removed_key
    };

    let Some(target_key) =
        resolve_sidebar_navigation_target(&order_before, order_after, &nav_removed_key)
    else {
        return SidebarFocusTarget {
            active_channel_login: String::new(),
            active_split_id: None,
        };
    };

    focus_target_from_sidebar_key(target_key, next_splits, next_channels)
        .unwrap_or_else(|| first_available_sidebar_focus(order_after, next_splits, next_channels))
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::{
        AppConfig, ChatSplit, TwitchChannel, create_chat_split, create_default_config,
        create_twitch_channel,
    };

    use super::{
        SidebarFocusTarget, append_channel_to_sidebar_order, apply_sidebar_order,
        build_sidebar_order, channel_order_key, normalize_sidebar_order,
        remove_keys_from_sidebar_order, reorder_sidebar_item_ids,
        replace_channels_with_split_in_order, resolve_focus_after_channel_removal, split_order_key,
        was_removed_channel_in_view,
    };

    fn make_config(
        channels: &[&str],
        splits: Vec<ChatSplit>,
        sidebar_order: Vec<String>,
        active_channel_login: &str,
        active_split_id: Option<&str>,
    ) -> AppConfig {
        let mut base = create_default_config();
        base.twitch.channels = channels
            .iter()
            .map(|login| create_twitch_channel(login, None, None))
            .collect();
        base.twitch.active_channel_login = active_channel_login.to_string();
        base.layout.active_split_id = active_split_id.map(ToString::to_string);
        base.layout.splits = splits;
        base.layout.sidebar_order = sidebar_order;
        base
    }

    fn logins(channels: &[TwitchChannel]) -> Vec<&str> {
        channels.iter().map(|c| c.login.as_str()).collect()
    }

    #[test]
    fn order_keys_normalize_channel_logins() {
        assert_eq!(channel_order_key(" #Foo "), "channel:foo");
        assert_eq!(split_order_key("s1"), "split:s1");
    }

    #[test]
    fn build_sidebar_order_lists_splits_then_solo_channels() {
        let config = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["b", "c"], Some("s1".into()))],
            Vec::new(),
            "",
            None,
        );
        assert_eq!(
            build_sidebar_order(&config),
            vec!["split:s1", "channel:a", "channel:d"]
        );
    }

    #[test]
    fn normalize_sidebar_order_drops_stale_duplicates_and_appends_new() {
        let config = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["b", "c"], Some("s1".into()))],
            vec![
                "channel:d".into(),
                "channel:gone".into(),
                "split:s1".into(),
                "channel:d".into(),
                "channel:b".into(),
                "bogus".into(),
            ],
            "",
            None,
        );
        assert_eq!(
            normalize_sidebar_order(&config),
            vec!["channel:d", "split:s1", "channel:a"]
        );

        let empty_order = make_config(&["a", "b"], Vec::new(), Vec::new(), "", None);
        assert_eq!(
            normalize_sidebar_order(&empty_order),
            vec!["channel:a", "channel:b"]
        );
    }

    #[test]
    fn apply_sidebar_order_reorders_and_preserves_all_entries() {
        let config = make_config(
            &["a", "b", "c", "d", "e"],
            vec![
                create_chat_split(&["b", "c"], Some("s1".into())),
                create_chat_split(&["d", "e"], Some("s2".into())),
            ],
            Vec::new(),
            "",
            None,
        );
        let result = apply_sidebar_order(&config, &["channel:a", "split:s2", "split:s1"]);
        let split_ids: Vec<&str> = result.layout.splits.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(split_ids, vec!["s2", "s1"]);
        assert_eq!(logins(&result.channels), vec!["d", "e", "b", "c", "a"]);
        assert_eq!(
            result.layout.sidebar_order,
            vec!["channel:a", "split:s2", "split:s1"]
        );

        let partial = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["c", "d"], Some("s1".into()))],
            Vec::new(),
            "",
            None,
        );
        let partial_result = apply_sidebar_order(&partial, &["channel:b", "channel:zzz"]);
        let mut sorted_logins = logins(&partial_result.channels);
        sorted_logins.sort();
        assert_eq!(sorted_logins, vec!["a", "b", "c", "d"]);
        let partial_split_ids: Vec<&str> = partial_result
            .layout
            .splits
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(partial_split_ids, vec!["s1"]);
        assert_eq!(
            partial_result.layout.sidebar_order,
            vec!["channel:b", "split:s1", "channel:a"]
        );

        let dupes = make_config(&["a", "b"], Vec::new(), Vec::new(), "", None);
        let dupes_result = apply_sidebar_order(&dupes, &["channel:b", "channel:b", "channel:a"]);
        assert_eq!(logins(&dupes_result.channels), vec!["b", "a"]);
        assert_eq!(
            dupes_result.layout.sidebar_order,
            vec!["channel:b", "channel:a"]
        );
    }

    #[test]
    fn order_list_helpers() {
        assert_eq!(
            remove_keys_from_sidebar_order(&["a", "b", "c", "b"], &["b", "zzz"]),
            vec!["a", "c"]
        );

        let order = ["a", "b", "c", "d"];
        assert_eq!(
            reorder_sidebar_item_ids(&order, "a", "c"),
            vec!["b", "c", "a", "d"]
        );
        assert_eq!(
            reorder_sidebar_item_ids(&order, "d", "b"),
            vec!["a", "d", "b", "c"]
        );
        assert_eq!(
            reorder_sidebar_item_ids(&order, "x", "b"),
            vec!["a", "b", "c", "d"]
        );

        assert_eq!(
            append_channel_to_sidebar_order(&["channel:a"], "#B"),
            vec!["channel:a", "channel:b"]
        );
        assert_eq!(
            append_channel_to_sidebar_order(&["channel:a"], "A"),
            vec!["channel:a"]
        );

        assert_eq!(
            replace_channels_with_split_in_order(
                &["channel:a", "channel:b", "channel:c", "channel:d"],
                "s1",
                &["d", "b"],
            ),
            vec!["channel:a", "split:s1", "channel:c"]
        );
        assert_eq!(
            replace_channels_with_split_in_order(
                &["channel:a", "split:s1", "channel:b"],
                "s1",
                &["x"],
            ),
            vec!["channel:a", "split:s1", "channel:b"]
        );
        assert_eq!(
            replace_channels_with_split_in_order(&["channel:a"], "s1", &["x"]),
            vec!["channel:a", "split:s1"]
        );
        assert_eq!(
            replace_channels_with_split_in_order(
                &["split:s1", "channel:a", "channel:b"],
                "s1",
                &["b"],
            ),
            vec!["channel:a", "split:s1"]
        );
    }

    #[test]
    fn was_removed_channel_in_view_checks_split_or_channel() {
        let split_config = make_config(
            &["a", "b", "c"],
            vec![create_chat_split(&["a", "b"], Some("s1".into()))],
            Vec::new(),
            "a",
            Some("s1"),
        );
        assert!(was_removed_channel_in_view(&split_config, "b"));
        assert!(!was_removed_channel_in_view(&split_config, "c"));

        let solo_config = make_config(&["a", "b"], Vec::new(), Vec::new(), "#A", None);
        assert!(was_removed_channel_in_view(&solo_config, "a"));
        assert!(!was_removed_channel_in_view(&solo_config, "b"));
    }

    fn remove_channel(config: &AppConfig, login: &str) -> SidebarFocusTarget {
        let remaining: Vec<TwitchChannel> = config
            .twitch
            .channels
            .iter()
            .filter(|c| c.login != login)
            .cloned()
            .collect();
        let splits: Vec<ChatSplit> = config
            .layout
            .splits
            .iter()
            .map(|split| {
                let mut next = split.clone();
                next.channels.retain(|entry| entry != login);
                next
            })
            .filter(|split| split.channels.len() >= 2)
            .collect();
        let mut next_config = config.clone();
        next_config.twitch.channels = remaining.clone();
        next_config.layout.splits = splits.clone();
        let next_order = normalize_sidebar_order(&next_config);
        resolve_focus_after_channel_removal(config, login, &remaining, &splits, &next_order)
    }

    #[test]
    fn resolve_focus_after_channel_removal_cases() {
        let prev = make_config(&["a", "b", "c"], Vec::new(), Vec::new(), "b", None);
        assert_eq!(
            remove_channel(&prev, "b"),
            SidebarFocusTarget {
                active_channel_login: "a".into(),
                active_split_id: None,
            }
        );

        let first = make_config(&["a", "b", "c"], Vec::new(), Vec::new(), "a", None);
        assert_eq!(
            remove_channel(&first, "a"),
            SidebarFocusTarget {
                active_channel_login: "b".into(),
                active_split_id: None,
            }
        );

        let preceding_split = make_config(
            &["a", "b", "c"],
            vec![create_chat_split(&["a", "b"], Some("s1".into()))],
            Vec::new(),
            "c",
            None,
        );
        assert_eq!(
            remove_channel(&preceding_split, "c"),
            SidebarFocusTarget {
                active_channel_login: "a".into(),
                active_split_id: Some("s1".into()),
            }
        );

        let last = make_config(&["a"], Vec::new(), Vec::new(), "a", None);
        assert_eq!(
            remove_channel(&last, "a"),
            SidebarFocusTarget {
                active_channel_login: String::new(),
                active_split_id: None,
            }
        );

        let background = make_config(&["a", "b", "c"], Vec::new(), Vec::new(), "c", None);
        assert_eq!(
            remove_channel(&background, "a"),
            SidebarFocusTarget {
                active_channel_login: "c".into(),
                active_split_id: None,
            }
        );

        let unrelated_split = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["a", "b", "c"], Some("s1".into()))],
            Vec::new(),
            "b",
            Some("s1"),
        );
        assert_eq!(
            remove_channel(&unrelated_split, "d"),
            SidebarFocusTarget {
                active_channel_login: "b".into(),
                active_split_id: Some("s1".into()),
            }
        );

        let active_split_first_removed = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["a", "b", "c"], Some("s1".into()))],
            vec![channel_order_key("d"), split_order_key("s1")],
            "a",
            Some("s1"),
        );
        assert_eq!(
            remove_channel(&active_split_first_removed, "a"),
            SidebarFocusTarget {
                active_channel_login: "b".into(),
                active_split_id: Some("s1".into()),
            }
        );

        let active_split_other_removed = make_config(
            &["a", "b", "c", "d"],
            vec![create_chat_split(&["a", "b", "c"], Some("s1".into()))],
            vec![channel_order_key("d"), split_order_key("s1")],
            "c",
            Some("s1"),
        );
        assert_eq!(
            remove_channel(&active_split_other_removed, "a"),
            SidebarFocusTarget {
                active_channel_login: "c".into(),
                active_split_id: Some("s1".into()),
            }
        );

        let active_split_collapses = make_config(
            &["a", "b", "d"],
            vec![create_chat_split(&["a", "b"], Some("s1".into()))],
            vec![channel_order_key("d"), split_order_key("s1")],
            "a",
            Some("s1"),
        );
        assert_eq!(
            remove_channel(&active_split_collapses, "a"),
            SidebarFocusTarget {
                active_channel_login: "b".into(),
                active_split_id: None,
            }
        );

        let outside_active_split = make_config(
            &["a", "b", "c", "d"],
            vec![
                create_chat_split(&["a", "b"], Some("s1".into())),
                create_chat_split(&["c", "d"], Some("s2".into())),
            ],
            vec![split_order_key("s2"), split_order_key("s1")],
            "b",
            Some("s1"),
        );
        assert_eq!(
            remove_channel(&outside_active_split, "c"),
            SidebarFocusTarget {
                active_channel_login: "b".into(),
                active_split_id: Some("s1".into()),
            }
        );
    }
}
