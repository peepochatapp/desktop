use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use peepochat_model::LiveStream;
use serde::{Deserialize, Serialize};

use crate::channel::normalize_channel_login;
use crate::helix::FollowedChannel;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedChannelRow {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub live: bool,
    pub viewer_count: u64,
    pub title: String,
    pub game_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowedSectionId {
    Live,
    Offline,
}

impl FollowedSectionId {
    pub fn as_str(self) -> &'static str {
        match self {
            FollowedSectionId::Live => "live",
            FollowedSectionId::Offline => "offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowedChannelListRow {
    Header {
        id: FollowedSectionId,
        label: &'static str,
        count: usize,
    },
    Channel(FollowedChannelRow),
    Add {
        login: String,
    },
}

fn compare_str_case_insensitive(left: &str, right: &str) -> Ordering {
    if left.is_ascii() && right.is_ascii() {
        for (l, r) in left.bytes().zip(right.bytes()) {
            let ord = l.to_ascii_lowercase().cmp(&r.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return left.len().cmp(&right.len()).then_with(|| left.cmp(right));
    }

    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| left.cmp(right))
}

fn ascii_contains_ignore_case(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.len() < needle_lower.len() {
        return false;
    }
    haystack
        .windows(needle_lower.len())
        .any(|window| window.eq_ignore_ascii_case(needle_lower))
}

fn compare_followed_channel_rows(
    left: &FollowedChannelRow,
    right: &FollowedChannelRow,
) -> Ordering {
    if left.live != right.live {
        return if left.live {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }

    if left.live && right.live && left.viewer_count != right.viewer_count {
        return right.viewer_count.cmp(&left.viewer_count);
    }

    compare_str_case_insensitive(&left.display_name, &right.display_name)
}

pub fn build_followed_channel_rows(
    channels: &[FollowedChannel],
    streams: &[LiveStream],
) -> Vec<FollowedChannelRow> {
    let channel_by_id: HashMap<&str, &FollowedChannel> =
        channels.iter().map(|c| (c.id.as_str(), c)).collect();
    let channel_by_login: HashMap<&str, &FollowedChannel> =
        channels.iter().map(|c| (c.login.as_str(), c)).collect();

    let mut live_ids = HashSet::new();
    let mut live_logins = HashSet::new();
    let mut rows = Vec::with_capacity(channels.len().max(streams.len()));

    for stream in streams {
        let login = stream.user_login.to_lowercase();
        let channel = channel_by_id
            .get(stream.user_id.as_str())
            .or_else(|| channel_by_login.get(login.as_str()))
            .copied();
        live_ids.insert(stream.user_id.clone());
        live_logins.insert(login.clone());
        let display_name = channel
            .filter(|c| !c.display_name.is_empty())
            .map(|c| c.display_name.clone())
            .unwrap_or_else(|| stream.user_name.clone());
        rows.push(FollowedChannelRow {
            id: stream.user_id.clone(),
            login,
            display_name,
            live: true,
            viewer_count: stream.viewer_count,
            title: stream.title.clone(),
            game_name: stream.game_name.clone(),
        });
    }

    for channel in channels {
        let login = channel.login.to_lowercase();
        if live_ids.contains(&channel.id) || live_logins.contains(&login) {
            continue;
        }
        rows.push(FollowedChannelRow {
            id: channel.id.clone(),
            login,
            display_name: channel.display_name.clone(),
            live: false,
            viewer_count: 0,
            title: String::new(),
            game_name: String::new(),
        });
    }

    rows.sort_by(compare_followed_channel_rows);
    rows
}

fn matches_normalized_query(row: &FollowedChannelRow, needle: &str, needle_is_ascii: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    if row.login.contains(needle) {
        return true;
    }
    if needle_is_ascii && row.display_name.is_ascii() {
        return ascii_contains_ignore_case(row.display_name.as_bytes(), needle.as_bytes());
    }
    row.display_name.to_lowercase().contains(needle)
}

pub fn matches_followed_channel_query(row: &FollowedChannelRow, query: &str) -> bool {
    let needle = normalize_channel_login(query);
    let needle_is_ascii = needle.is_ascii();
    matches_normalized_query(row, &needle, needle_is_ascii)
}

pub fn filter_followed_channel_rows(
    rows: &[FollowedChannelRow],
    query: &str,
) -> Vec<FollowedChannelRow> {
    let needle = normalize_channel_login(query);
    if needle.is_empty() {
        return rows.to_vec();
    }
    let needle_is_ascii = needle.is_ascii();
    rows.iter()
        .filter(|row| matches_normalized_query(row, &needle, needle_is_ascii))
        .cloned()
        .collect()
}

pub fn followed_channel_list_row_key(row: &FollowedChannelListRow) -> String {
    match row {
        FollowedChannelListRow::Header { id, .. } => format!("header:{}", id.as_str()),
        FollowedChannelListRow::Add { login } => format!("add:{login}"),
        FollowedChannelListRow::Channel(channel) => format!("channel:{}", channel.login),
    }
}

pub fn is_selectable_followed_channel_list_row(row: &FollowedChannelListRow) -> bool {
    matches!(
        row,
        FollowedChannelListRow::Channel(_) | FollowedChannelListRow::Add { .. }
    )
}

pub fn build_followed_channel_list_rows(
    rows: &[FollowedChannelRow],
    query: &str,
) -> Vec<FollowedChannelListRow> {
    let needle = normalize_channel_login(query);
    let needle_is_ascii = needle.is_ascii();
    let mut live: Vec<&FollowedChannelRow> = Vec::new();
    let mut offline: Vec<&FollowedChannelRow> = Vec::new();
    let mut has_exact_login = false;

    for row in rows {
        if !matches_normalized_query(row, &needle, needle_is_ascii) {
            continue;
        }
        if !needle.is_empty() && row.login == needle {
            has_exact_login = true;
        }
        if row.live {
            live.push(row);
        } else {
            offline.push(row);
        }
    }

    let add_row = if !needle.is_empty() && !has_exact_login {
        Some(FollowedChannelListRow::Add { login: needle })
    } else {
        None
    };

    let mut list = Vec::with_capacity(
        live.len()
            + offline.len()
            + usize::from(!live.is_empty())
            + usize::from(!offline.is_empty())
            + usize::from(add_row.is_some()),
    );

    if live.is_empty()
        && offline.is_empty()
        && let Some(add) = add_row
    {
        list.push(add);
        return list;
    }

    if !live.is_empty() {
        list.push(FollowedChannelListRow::Header {
            id: FollowedSectionId::Live,
            label: "Live",
            count: live.len(),
        });
        for channel in live {
            list.push(FollowedChannelListRow::Channel(channel.clone()));
        }
    }

    if !offline.is_empty() {
        list.push(FollowedChannelListRow::Header {
            id: FollowedSectionId::Offline,
            label: "Offline",
            count: offline.len(),
        });
        for channel in offline {
            list.push(FollowedChannelListRow::Channel(channel.clone()));
        }
    }

    if let Some(add) = add_row {
        list.push(add);
    }

    list
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn builds_sorts_and_filters_followed_channel_list() {
        let channels = vec![
            FollowedChannel {
                id: "1".to_string(),
                login: "zebra".to_string(),
                display_name: "Zebra".to_string(),
                followed_at: String::new(),
            },
            FollowedChannel {
                id: "2".to_string(),
                login: "alpha".to_string(),
                display_name: "Alpha".to_string(),
                followed_at: String::new(),
            },
            FollowedChannel {
                id: "3".to_string(),
                login: "beta".to_string(),
                display_name: "Beta".to_string(),
                followed_at: String::new(),
            },
        ];
        let streams = vec![
            LiveStream {
                user_id: "1".to_string(),
                user_login: "zebra".to_string(),
                user_name: "Zebra".to_string(),
                title: "Hi".to_string(),
                game_name: "Game".to_string(),
                viewer_count: 100,
                started_at: chrono::DateTime::UNIX_EPOCH,
                thumbnail_url: String::new(),
            },
            LiveStream {
                user_id: "3".to_string(),
                user_login: "beta".to_string(),
                user_name: "Beta".to_string(),
                title: "Live".to_string(),
                game_name: "Game".to_string(),
                viewer_count: 500,
                started_at: chrono::DateTime::UNIX_EPOCH,
                thumbnail_url: String::new(),
            },
        ];

        let rows = build_followed_channel_rows(&channels, &streams);
        let logins: Vec<&str> = rows.iter().map(|r| r.login.as_str()).collect();
        assert_eq!(logins, vec!["beta", "zebra", "alpha"]);

        let list = build_followed_channel_list_rows(&rows, "alp");
        let keys: Vec<String> = list.iter().map(followed_channel_list_row_key).collect();
        assert_eq!(keys, vec!["header:offline", "channel:alpha", "add:alp"]);
        assert!(!is_selectable_followed_channel_list_row(&list[0]));
        assert!(is_selectable_followed_channel_list_row(&list[1]));
        assert!(is_selectable_followed_channel_list_row(&list[2]));

        let exact = build_followed_channel_list_rows(&rows, "#Alpha");
        let exact_keys: Vec<String> = exact.iter().map(followed_channel_list_row_key).collect();
        assert_eq!(exact_keys, vec!["header:offline", "channel:alpha"]);

        let unknown = build_followed_channel_list_rows(&rows, "newchan");
        assert_eq!(
            unknown,
            vec![FollowedChannelListRow::Add {
                login: "newchan".to_string()
            }]
        );
    }
}
