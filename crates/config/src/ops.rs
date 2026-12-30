use peepochat_model::normalize_login;

use crate::sidebar_order::{
    append_channel_to_sidebar_order, apply_sidebar_order, channel_order_key,
    normalize_sidebar_order, remove_keys_from_sidebar_order, reorder_sidebar_item_ids,
    replace_channels_with_split_in_order, resolve_focus_after_channel_removal, split_order_key,
};
use crate::split_layout::{
    SplitLayoutEdge, move_split_layout_pane, normalize_split_layout, resize_split_layout_children,
};
use crate::{
    AppConfig, ChatSplit, TwitchChannel, active_channel_login, create_chat_split, create_split_id,
    create_twitch_channel, find_split_by_channels, normalize_split_channels,
};

fn prune_splits(splits: Vec<ChatSplit>) -> Vec<ChatSplit> {
    splits
        .into_iter()
        .filter_map(|split| {
            let channels = normalize_split_channels(&split.channels);
            let layout = normalize_split_layout(split.layout.as_ref(), &channels);
            (channels.len() >= 2).then_some(ChatSplit {
                channels,
                layout,
                ..split
            })
        })
        .collect()
}

fn commit_layout(
    mut config: AppConfig,
    active_split_id: Option<String>,
    splits: Vec<ChatSplit>,
    order: Option<Vec<String>>,
) -> AppConfig {
    config.layout.active_split_id = active_split_id;
    config.layout.splits = splits;
    if let Some(order) = order {
        config.layout.sidebar_order = order;
    }
    let normalized = normalize_sidebar_order(&config);
    let applied = apply_sidebar_order(&config, &normalized);
    config.twitch.channels = applied.channels;
    config.layout = applied.layout;
    config
}

fn ensure_channel(config: &mut AppConfig, login: &str) {
    if !config
        .twitch
        .channels
        .iter()
        .any(|channel| channel.login == login)
    {
        config
            .twitch
            .channels
            .push(create_twitch_channel(login, None, None));
    }
}

pub fn reset_preferences(config: &AppConfig) -> AppConfig {
    AppConfig {
        twitch: config.twitch.clone(),
        layout: config.layout.clone(),
        tts: config.tts.clone(),
        ..AppConfig::default()
    }
}

pub fn set_active_channel(config: &AppConfig, login: &str) -> AppConfig {
    let normalized = normalize_login(login);
    let mut next = config.clone();
    if normalized.is_empty() {
        return next;
    }
    ensure_channel(&mut next, &normalized);
    next.twitch.active_channel_login = normalized;
    next.layout.active_split_id = None;
    next
}

pub fn add_channel(config: &AppConfig, profile: TwitchChannel) -> AppConfig {
    let normalized = normalize_login(&profile.login);
    let mut next = config.clone();
    if normalized.is_empty() {
        return next;
    }
    let profile = TwitchChannel {
        login: normalized.clone(),
        ..profile
    };
    if let Some(existing) = next
        .twitch
        .channels
        .iter_mut()
        .find(|channel| channel.login == normalized)
    {
        if profile.display_name.is_some() {
            existing.display_name = profile.display_name;
        }
        if profile.profile_image_url.is_some() {
            existing.profile_image_url = profile.profile_image_url;
        }
    } else {
        next.twitch.channels.push(profile);
    }
    let order = append_channel_to_sidebar_order(&normalize_sidebar_order(config), &normalized);
    next.twitch.active_channel_login = normalized;
    next.layout.active_split_id = None;
    let applied = apply_sidebar_order(&next, &order);
    next.twitch.channels = applied.channels;
    next.layout = applied.layout;
    next.layout.active_split_id = None;
    next
}

pub fn remove_channel(config: &AppConfig, login: &str) -> AppConfig {
    let normalized = normalize_login(login);
    let mut next = config.clone();
    next.twitch
        .channels
        .retain(|channel| channel.login != normalized);

    let splits = prune_splits(
        config
            .layout
            .splits
            .iter()
            .map(|split| ChatSplit {
                channels: split
                    .channels
                    .iter()
                    .filter(|channel| normalize_login(channel) != normalized)
                    .cloned()
                    .collect(),
                ..split.clone()
            })
            .collect(),
    );
    let active_split_id = config
        .layout
        .active_split_id
        .clone()
        .filter(|id| splits.iter().any(|split| &split.id == id));

    let mut removed_keys = vec![channel_order_key(&normalized)];
    removed_keys.extend(
        config
            .layout
            .splits
            .iter()
            .filter(|split| !splits.iter().any(|entry| entry.id == split.id))
            .map(|split| split_order_key(&split.id)),
    );
    let order = remove_keys_from_sidebar_order(&normalize_sidebar_order(config), &removed_keys);
    next.layout.active_split_id = active_split_id;
    next.layout.splits = splits;
    let applied = apply_sidebar_order(&next, &order);
    let focus = resolve_focus_after_channel_removal(
        config,
        &normalized,
        &applied.channels,
        &applied.layout.splits,
        &applied.layout.sidebar_order,
    );
    next.twitch.channels = applied.channels;
    next.layout = applied.layout;
    next.twitch.active_channel_login = focus.active_channel_login;
    next.layout.active_split_id = focus.active_split_id;
    next
}

pub fn select_split(config: &AppConfig, split_id: &str) -> AppConfig {
    let mut next = config.clone();
    let Some(split) = config
        .layout
        .splits
        .iter()
        .find(|split| split.id == split_id)
    else {
        return next;
    };
    if split.channels.len() < 2 {
        return next;
    }
    next.twitch.active_channel_login = split.channels[0].clone();
    next.layout.active_split_id = Some(split_id.to_string());
    next
}

pub fn open_split_view<S: AsRef<str>>(config: &AppConfig, channels: &[S]) -> AppConfig {
    let normalized = normalize_split_channels(channels);
    if normalized.len() < 2 {
        return config.clone();
    }
    let mut next = config.clone();
    for login in &normalized {
        ensure_channel(&mut next, login);
    }
    let existing = find_split_by_channels(&config.layout.splits, &normalized).cloned();
    let split_id = existing
        .as_ref()
        .map_or_else(create_split_id, |split| split.id.clone());
    let mut splits = config.layout.splits.clone();
    if existing.is_none() {
        splits.push(create_chat_split(&normalized, Some(split_id.clone())));
    }
    let pruned = prune_splits(splits);
    let order = if existing.is_some() {
        let mut draft = next.clone();
        draft.layout.splits = pruned.clone();
        normalize_sidebar_order(&draft)
    } else {
        replace_channels_with_split_in_order(
            &normalize_sidebar_order(config),
            &split_id,
            &normalized,
        )
    };
    next.twitch.active_channel_login = normalized[0].clone();
    commit_layout(next, Some(split_id), pruned, Some(order))
}

pub fn add_split_channel(config: &AppConfig, login: &str) -> AppConfig {
    let normalized = normalize_login(login);
    if normalized.is_empty() {
        return config.clone();
    }
    let mut next = config.clone();
    ensure_channel(&mut next, &normalized);

    let active_id = config.layout.active_split_id.clone();
    let active_split = active_id
        .as_ref()
        .and_then(|id| config.layout.splits.iter().find(|split| &split.id == id));

    if let Some(active_split) = active_split {
        if active_split.channels.contains(&normalized) {
            return next;
        }
        let mut channels = active_split.channels.clone();
        channels.push(normalized.clone());
        let channels = normalize_split_channels(&channels);
        let splits = prune_splits(
            config
                .layout
                .splits
                .iter()
                .map(|split| {
                    if Some(&split.id) == active_id.as_ref() {
                        ChatSplit {
                            channels: channels.clone(),
                            ..split.clone()
                        }
                    } else {
                        split.clone()
                    }
                })
                .collect(),
        );
        let mut draft = next;
        draft.layout.sidebar_order = normalize_sidebar_order(config)
            .into_iter()
            .filter(|key| *key != channel_order_key(&normalized))
            .collect();
        return commit_layout(draft, active_id, splits, None);
    }

    let base = active_channel_login(config);
    if base.is_empty() || base == normalized {
        return next;
    }
    let channels = normalize_split_channels(&[base, normalized]);
    let existing = find_split_by_channels(&config.layout.splits, &channels).cloned();
    let split_id = existing
        .as_ref()
        .map_or_else(create_split_id, |split| split.id.clone());
    let mut splits = config.layout.splits.clone();
    if existing.is_none() {
        splits.push(create_chat_split(&channels, Some(split_id.clone())));
    }
    let pruned = prune_splits(splits);
    let order = if existing.is_some() {
        let mut draft = next.clone();
        draft.layout.splits = pruned.clone();
        normalize_sidebar_order(&draft)
    } else {
        let current_order =
            append_channel_to_sidebar_order(&normalize_sidebar_order(config), &channels[1]);
        replace_channels_with_split_in_order(&current_order, &split_id, &channels)
    };
    commit_layout(next, Some(split_id), pruned, Some(order))
}

pub fn remove_split_channel(config: &AppConfig, login: &str) -> AppConfig {
    let normalized = normalize_login(login);
    let mut next = config.clone();
    let Some(active_id) = config.layout.active_split_id.clone() else {
        return next;
    };
    let Some(active_split) = config
        .layout
        .splits
        .iter()
        .find(|split| split.id == active_id)
    else {
        next.layout.active_split_id = None;
        return next;
    };

    let remaining: Vec<String> = active_split
        .channels
        .iter()
        .filter(|channel| normalize_login(channel) != normalized)
        .cloned()
        .collect();
    let next_channels = normalize_split_channels(&remaining);
    let current_order = normalize_sidebar_order(config);
    let split_key = split_order_key(&active_id);
    let removed_key = channel_order_key(&normalized);

    if next_channels.len() >= 2 {
        let split_index = current_order.iter().position(|key| *key == split_key);
        let mut order: Vec<String> = current_order
            .iter()
            .filter(|key| **key != removed_key)
            .cloned()
            .collect();
        match split_index.and_then(|_| order.iter().position(|key| *key == split_key)) {
            Some(index) => order.insert(index + 1, removed_key),
            None => order.push(removed_key),
        }
        if active_channel_login(config) == normalized {
            next.twitch.active_channel_login = next_channels[0].clone();
        }
        let splits = prune_splits(
            config
                .layout
                .splits
                .iter()
                .map(|split| {
                    if split.id == active_id {
                        ChatSplit {
                            channels: next_channels.clone(),
                            ..split.clone()
                        }
                    } else {
                        split.clone()
                    }
                })
                .collect(),
        );
        return commit_layout(next, Some(active_id), splits, Some(order));
    }

    let remaining_login = next_channels
        .first()
        .cloned()
        .unwrap_or_else(|| active_channel_login(config));
    let splits: Vec<ChatSplit> = config
        .layout
        .splits
        .iter()
        .filter(|split| split.id != active_id)
        .cloned()
        .collect();
    let split_index = current_order.iter().position(|key| *key == split_key);
    let remaining_key = (!remaining_login.is_empty()).then(|| channel_order_key(&remaining_login));
    let mut keys_to_remove = vec![split_key, removed_key.clone()];
    if let Some(key) = &remaining_key {
        keys_to_remove.push(key.clone());
    }
    let mut order = remove_keys_from_sidebar_order(&current_order, &keys_to_remove);
    let insert_at = split_index.map_or(order.len(), |index| index.min(order.len()));
    if let Some(key) = remaining_key {
        order.insert(insert_at, key);
        order.insert(insert_at + 1, removed_key);
    } else {
        order.insert(insert_at, removed_key);
    }
    if !remaining_login.is_empty() {
        next.twitch.active_channel_login = remaining_login;
    }
    commit_layout(next, None, splits, Some(order))
}

pub fn unsplit(config: &AppConfig, split_id: &str) -> AppConfig {
    let Some(split) = config
        .layout
        .splits
        .iter()
        .find(|split| split.id == split_id)
    else {
        return config.clone();
    };
    let split_key = split_order_key(split_id);
    let current_order = normalize_sidebar_order(config);
    let split_index = current_order.iter().position(|key| *key == split_key);
    let channels = normalize_split_channels(&split.channels);
    let channel_keys: Vec<String> = channels
        .iter()
        .map(|login| channel_order_key(login))
        .collect();
    let splits: Vec<ChatSplit> = config
        .layout
        .splits
        .iter()
        .filter(|entry| entry.id != split_id)
        .cloned()
        .collect();
    let was_active = config.layout.active_split_id.as_deref() == Some(split_id);
    let next_active_split_id = if was_active {
        None
    } else {
        config.layout.active_split_id.clone()
    };
    let mut keys_to_remove = vec![split_key];
    keys_to_remove.extend(channel_keys.iter().cloned());
    let mut order = remove_keys_from_sidebar_order(&current_order, &keys_to_remove);
    let insert_at = split_index.map_or(order.len(), |index| index.min(order.len()));
    let inserts: Vec<String> = channel_keys
        .into_iter()
        .filter(|key| !order.contains(key))
        .collect();
    for (offset, key) in inserts.into_iter().enumerate() {
        order.insert(insert_at + offset, key);
    }
    let mut next = config.clone();
    if was_active && let Some(first) = channels.first() {
        next.twitch.active_channel_login = first.clone();
    }
    commit_layout(next, next_active_split_id, splits, Some(order))
}

pub fn reorder_sidebar(config: &AppConfig, active_id: &str, over_id: &str) -> AppConfig {
    let order = reorder_sidebar_item_ids(&normalize_sidebar_order(config), active_id, over_id);
    commit_layout(
        config.clone(),
        config.layout.active_split_id.clone(),
        config.layout.splits.clone(),
        Some(order),
    )
}

pub fn move_split_pane(
    config: &AppConfig,
    split_id: &str,
    source_channel: &str,
    target_channel: &str,
    edge: SplitLayoutEdge,
) -> AppConfig {
    let splits = config
        .layout
        .splits
        .iter()
        .map(|split| {
            if split.id != split_id {
                return split.clone();
            }
            let channels = normalize_split_channels(&split.channels);
            ChatSplit {
                layout: move_split_layout_pane(
                    split.layout.as_ref(),
                    &channels,
                    source_channel,
                    target_channel,
                    edge,
                ),
                ..split.clone()
            }
        })
        .collect();
    commit_layout(
        config.clone(),
        config.layout.active_split_id.clone(),
        prune_splits(splits),
        None,
    )
}

pub fn resize_split_pane_path(
    config: &AppConfig,
    split_id: &str,
    path: &[usize],
    sizes: &[f64],
) -> AppConfig {
    let splits = config
        .layout
        .splits
        .iter()
        .map(|split| {
            if split.id != split_id {
                return split.clone();
            }
            let channels = normalize_split_channels(&split.channels);
            ChatSplit {
                layout: resize_split_layout_children(split.layout.as_ref(), &channels, path, sizes),
                ..split.clone()
            }
        })
        .collect();
    commit_layout(
        config.clone(),
        config.layout.active_split_id.clone(),
        prune_splits(splits),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_default_config;
    use crate::sidebar_order::normalize_sidebar_order;

    fn with_channels(logins: &[&str]) -> AppConfig {
        let mut config = create_default_config();
        for login in logins {
            config = add_channel(&config, create_twitch_channel(login, None, None));
        }
        config
    }

    #[test]
    fn add_channel_focuses_and_orders() {
        let config = with_channels(&["a", "b"]);
        assert_eq!(config.twitch.active_channel_login, "b");
        assert_eq!(
            normalize_sidebar_order(&config),
            vec!["channel:a".to_string(), "channel:b".to_string()]
        );
    }

    #[test]
    fn add_split_channel_creates_split_in_place() {
        let config = with_channels(&["a", "b", "c"]);
        let config = set_active_channel(&config, "a");
        let config = add_split_channel(&config, "c");
        let split = &config.layout.splits[0];
        assert_eq!(split.channels, vec!["a".to_string(), "c".to_string()]);
        assert_eq!(
            config.layout.active_split_id.as_deref(),
            Some(split.id.as_str())
        );
        assert_eq!(
            normalize_sidebar_order(&config),
            vec![split_order_key(&split.id), "channel:b".to_string()]
        );
    }

    #[test]
    fn remove_split_channel_dissolves_two_way_split() {
        let config = with_channels(&["a", "b"]);
        let config = open_split_view(&config, &["a", "b"]);
        let config = remove_split_channel(&config, "b");
        assert!(config.layout.splits.is_empty());
        assert_eq!(config.layout.active_split_id, None);
        assert_eq!(config.twitch.active_channel_login, "a");
        assert_eq!(
            normalize_sidebar_order(&config),
            vec!["channel:a".to_string(), "channel:b".to_string()]
        );
    }

    #[test]
    fn remove_channel_prunes_splits() {
        let config = with_channels(&["a", "b", "c"]);
        let config = open_split_view(&config, &["a", "b"]);
        let config = remove_channel(&config, "b");
        assert!(config.layout.splits.is_empty());
        assert!(
            config
                .twitch
                .channels
                .iter()
                .all(|channel| channel.login != "b")
        );
        assert_eq!(config.layout.active_split_id, None);
    }

    #[test]
    fn unsplit_restores_channels_at_split_position() {
        let config = with_channels(&["a", "b", "c"]);
        let config = open_split_view(&config, &["b", "c"]);
        let split_id = config.layout.splits[0].id.clone();
        let config = unsplit(&config, &split_id);
        assert!(config.layout.splits.is_empty());
        assert_eq!(
            normalize_sidebar_order(&config),
            vec![
                "channel:a".to_string(),
                "channel:b".to_string(),
                "channel:c".to_string()
            ]
        );
        assert_eq!(config.twitch.active_channel_login, "b");
    }
}
