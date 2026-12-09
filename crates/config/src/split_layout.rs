use std::collections::HashSet;

use peepochat_model::normalize_login;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitLayoutDirection {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitLayoutEdge {
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ChatSplitLayoutNode {
    Pane {
        channel: String,
    },
    Split {
        direction: SplitLayoutDirection,
        children: Vec<ChatSplitLayoutChild>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatSplitLayoutChild {
    pub node: ChatSplitLayoutNode,
    #[serde(serialize_with = "crate::js_f64::serialize")]
    pub size: f64,
}

pub const DEFAULT_SIZE: f64 = 100.0;
pub const MIN_CHILD_SIZE: f64 = 2.0;

fn even_size(count: usize) -> f64 {
    if count > 0 {
        DEFAULT_SIZE / (count as f64)
    } else {
        DEFAULT_SIZE
    }
}

fn pane(channel: String) -> ChatSplitLayoutNode {
    ChatSplitLayoutNode::Pane { channel }
}

fn child(node: ChatSplitLayoutNode, size: f64) -> ChatSplitLayoutChild {
    ChatSplitLayoutChild { node, size }
}

fn is_finite_positive_size(size: f64) -> bool {
    size.is_finite() && size > 0.0
}

fn rebalance_children(children: Vec<ChatSplitLayoutChild>) -> Vec<ChatSplitLayoutChild> {
    if children.is_empty() {
        return Vec::new();
    }

    let valid_sizes: Vec<f64> = children
        .iter()
        .map(|entry| entry.size)
        .filter(|&size| is_finite_positive_size(size))
        .collect();
    let fallback = even_size(children.len());

    if valid_sizes.is_empty() {
        return children
            .into_iter()
            .map(|entry| child(entry.node, fallback))
            .collect();
    }

    let largest = valid_sizes.iter().copied().fold(0.0_f64, f64::max);
    let minimum = largest * f64::EPSILON;
    let raw_total = valid_sizes
        .iter()
        .fold(0.0_f64, |sum, &size| sum + size.max(minimum));
    let scale = if raw_total.is_finite() { 1.0 } else { largest };
    let weight = |size: f64| size.max(minimum) / scale;
    let total_weight = valid_sizes
        .iter()
        .fold(0.0_f64, |sum, &size| sum + weight(size));
    let invalid_count = children.len() - valid_sizes.len();
    let valid_budget = DEFAULT_SIZE - fallback * (invalid_count as f64);

    children
        .into_iter()
        .map(|entry| {
            let size = if is_finite_positive_size(entry.size) {
                (weight(entry.size) / total_weight) * valid_budget
            } else {
                fallback
            };
            child(entry.node, size)
        })
        .collect()
}

fn append_missing_panes(
    children: Vec<ChatSplitLayoutChild>,
    missing: &[String],
) -> Vec<ChatSplitLayoutChild> {
    if missing.is_empty() {
        return rebalance_children(children);
    }

    let final_count = children.len() + missing.len();
    let missing_size = even_size(final_count);
    let existing_budget = (DEFAULT_SIZE - missing_size * (missing.len() as f64)).max(0.0);
    let mut result: Vec<ChatSplitLayoutChild> = rebalance_children(children)
        .into_iter()
        .map(|entry| child(entry.node, (entry.size / DEFAULT_SIZE) * existing_budget))
        .collect();

    for channel in missing {
        result.push(child(pane(channel.clone()), missing_size));
    }

    result
}

pub fn create_default_split_layout<S: AsRef<str>>(
    channels: &[S],
    direction: SplitLayoutDirection,
) -> ChatSplitLayoutNode {
    let normalized: Vec<String> = channels
        .iter()
        .filter_map(|channel| {
            let login = normalize_login(channel.as_ref());
            if login.is_empty() { None } else { Some(login) }
        })
        .collect();

    if normalized.len() <= 1 {
        return pane(normalized.into_iter().next().unwrap_or_default());
    }

    let size = even_size(normalized.len());
    ChatSplitLayoutNode::Split {
        direction,
        children: normalized
            .into_iter()
            .map(|channel| child(pane(channel), size))
            .collect(),
    }
}

pub fn flatten_split_layout_channels(layout: Option<&ChatSplitLayoutNode>) -> Vec<String> {
    let Some(layout) = layout else {
        return Vec::new();
    };

    match layout {
        ChatSplitLayoutNode::Pane { channel } => {
            if channel.is_empty() {
                Vec::new()
            } else {
                vec![channel.clone()]
            }
        }
        ChatSplitLayoutNode::Split { children, .. } => children
            .iter()
            .flat_map(|entry| flatten_split_layout_channels(Some(&entry.node)))
            .collect(),
    }
}

fn normalize_node(
    node: Option<&ChatSplitLayoutNode>,
    allowed: &HashSet<String>,
    seen: &mut HashSet<String>,
) -> Option<ChatSplitLayoutNode> {
    let node = node?;

    match node {
        ChatSplitLayoutNode::Pane { channel } => {
            let normalized = normalize_login(channel);
            if normalized.is_empty() || !allowed.contains(&normalized) || seen.contains(&normalized)
            {
                return None;
            }
            seen.insert(normalized.clone());
            Some(pane(normalized))
        }
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => {
            let normalized_children: Vec<ChatSplitLayoutChild> = children
                .iter()
                .filter_map(|entry| {
                    normalize_node(Some(&entry.node), allowed, seen)
                        .map(|normalized| child(normalized, entry.size))
                })
                .collect();
            let mut rebalanced = rebalance_children(normalized_children);

            if rebalanced.is_empty() {
                return None;
            }
            if rebalanced.len() == 1 {
                return Some(rebalanced.remove(0).node);
            }

            Some(ChatSplitLayoutNode::Split {
                direction: *direction,
                children: rebalanced,
            })
        }
    }
}

pub fn normalize_split_layout<S: AsRef<str>>(
    layout: Option<&ChatSplitLayoutNode>,
    channels: &[S],
) -> Option<ChatSplitLayoutNode> {
    let mut normalized_channels = Vec::new();
    let mut allowed = HashSet::new();
    for channel in channels {
        let login = normalize_login(channel.as_ref());
        if !login.is_empty() && allowed.insert(login.clone()) {
            normalized_channels.push(login);
        }
    }

    if normalized_channels.is_empty() {
        return None;
    }

    let mut seen = HashSet::new();
    let normalized = normalize_node(layout, &allowed, &mut seen);
    let missing: Vec<String> = normalized_channels
        .iter()
        .filter(|channel| !seen.contains(*channel))
        .cloned()
        .collect();

    let Some(normalized) = normalized else {
        return Some(create_default_split_layout(
            &normalized_channels,
            SplitLayoutDirection::Row,
        ));
    };

    if missing.is_empty() {
        if normalized_channels.len() >= 2 && matches!(normalized, ChatSplitLayoutNode::Pane { .. })
        {
            return Some(create_default_split_layout(
                &normalized_channels,
                SplitLayoutDirection::Row,
            ));
        }
        return Some(normalized);
    }

    match normalized {
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => Some(ChatSplitLayoutNode::Split {
            direction,
            children: append_missing_panes(children, &missing),
        }),
        pane_node => Some(ChatSplitLayoutNode::Split {
            direction: SplitLayoutDirection::Row,
            children: append_missing_panes(vec![child(pane_node, DEFAULT_SIZE)], &missing),
        }),
    }
}

fn collapse_node(node: ChatSplitLayoutNode) -> Option<ChatSplitLayoutNode> {
    match node {
        ChatSplitLayoutNode::Pane { channel } => {
            if channel.is_empty() {
                None
            } else {
                Some(pane(channel))
            }
        }
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => {
            let collapsed: Vec<ChatSplitLayoutChild> = children
                .into_iter()
                .filter_map(|entry| collapse_node(entry.node).map(|next| child(next, entry.size)))
                .collect();
            let mut rebalanced = rebalance_children(collapsed);

            if rebalanced.is_empty() {
                return None;
            }
            if rebalanced.len() == 1 {
                return Some(rebalanced.remove(0).node);
            }

            Some(ChatSplitLayoutNode::Split {
                direction,
                children: rebalanced,
            })
        }
    }
}

fn remove_pane(
    node: ChatSplitLayoutNode,
    channel: &str,
) -> (Option<ChatSplitLayoutNode>, Option<ChatSplitLayoutNode>) {
    match node {
        ChatSplitLayoutNode::Pane { channel: current } => {
            if current == channel {
                (None, Some(pane(current)))
            } else {
                (Some(pane(current)), None)
            }
        }
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => {
            let mut removed = None;
            let mut next_children = Vec::with_capacity(children.len());

            for entry in children {
                let (next_node, entry_removed) = if removed.is_some() {
                    (Some(entry.node), None)
                } else {
                    remove_pane(entry.node, channel)
                };
                if entry_removed.is_some() {
                    removed = entry_removed;
                }
                if let Some(node) = next_node {
                    next_children.push(child(node, entry.size));
                }
            }

            (
                collapse_node(ChatSplitLayoutNode::Split {
                    direction,
                    children: next_children,
                }),
                removed,
            )
        }
    }
}

fn edge_direction(edge: SplitLayoutEdge) -> SplitLayoutDirection {
    match edge {
        SplitLayoutEdge::Left | SplitLayoutEdge::Right => SplitLayoutDirection::Row,
        SplitLayoutEdge::Top | SplitLayoutEdge::Bottom => SplitLayoutDirection::Column,
    }
}

fn should_insert_before(edge: SplitLayoutEdge) -> bool {
    matches!(edge, SplitLayoutEdge::Left | SplitLayoutEdge::Top)
}

fn insert_near_pane(
    node: ChatSplitLayoutNode,
    target_channel: &str,
    inserted: &ChatSplitLayoutNode,
    edge: SplitLayoutEdge,
) -> (ChatSplitLayoutNode, bool) {
    match node {
        ChatSplitLayoutNode::Pane { channel } => {
            if channel != target_channel {
                return (pane(channel), false);
            }

            let before = should_insert_before(edge);
            let direction = edge_direction(edge);
            let current = pane(channel);
            let children = if before {
                vec![
                    child(inserted.clone(), DEFAULT_SIZE),
                    child(current, DEFAULT_SIZE),
                ]
            } else {
                vec![
                    child(current, DEFAULT_SIZE),
                    child(inserted.clone(), DEFAULT_SIZE),
                ]
            };

            (
                ChatSplitLayoutNode::Split {
                    direction,
                    children: rebalance_children(children),
                },
                true,
            )
        }
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => {
            let target_dir = edge_direction(edge);
            let target_index = children.iter().position(|entry| {
                matches!(&entry.node, ChatSplitLayoutNode::Pane { channel } if channel == target_channel)
            });

            if let Some(target_index) = target_index
                && direction == target_dir
            {
                let mut next_children = children;
                let offset = usize::from(!should_insert_before(edge));
                next_children.insert(target_index + offset, child(inserted.clone(), DEFAULT_SIZE));
                let size = even_size(next_children.len());
                return (
                    ChatSplitLayoutNode::Split {
                        direction,
                        children: next_children
                            .into_iter()
                            .map(|entry| child(entry.node, size))
                            .collect(),
                    },
                    true,
                );
            }

            let mut did_insert = false;
            let next_children: Vec<ChatSplitLayoutChild> = children
                .into_iter()
                .map(|entry| {
                    let (next_node, was_inserted) =
                        insert_near_pane(entry.node, target_channel, inserted, edge);
                    if was_inserted {
                        did_insert = true;
                    }
                    child(next_node, entry.size)
                })
                .collect();

            (
                ChatSplitLayoutNode::Split {
                    direction,
                    children: rebalance_children(next_children),
                },
                did_insert,
            )
        }
    }
}

pub fn move_split_layout_pane<S: AsRef<str>>(
    layout: Option<&ChatSplitLayoutNode>,
    channels: &[S],
    source_channel: &str,
    target_channel: &str,
    edge: SplitLayoutEdge,
) -> Option<ChatSplitLayoutNode> {
    let source = normalize_login(source_channel);
    let target = normalize_login(target_channel);
    if source.is_empty() || target.is_empty() || source == target {
        return normalize_split_layout(layout, channels);
    }

    let base = normalize_split_layout(layout, channels)?;
    let (without_source, removed) = remove_pane(base.clone(), &source);
    let (Some(without_source), Some(removed)) = (without_source, removed) else {
        return Some(base);
    };

    let (next_node, did_insert) = insert_near_pane(without_source, &target, &removed, edge);
    normalize_split_layout(Some(if did_insert { &next_node } else { &base }), channels)
}

fn update_sizes_at_path(
    node: ChatSplitLayoutNode,
    path: &[usize],
    sizes: &[f64],
) -> ChatSplitLayoutNode {
    let ChatSplitLayoutNode::Split {
        direction,
        children,
    } = node
    else {
        return node;
    };

    if path.is_empty() {
        if sizes.len() != children.len() {
            return ChatSplitLayoutNode::Split {
                direction,
                children,
            };
        }

        let updated: Vec<ChatSplitLayoutChild> = children
            .into_iter()
            .zip(sizes.iter().copied())
            .map(|(entry, size)| child(entry.node, size))
            .collect();

        return ChatSplitLayoutNode::Split {
            direction,
            children: rebalance_children(updated),
        };
    }

    let index = path[0];
    let rest = &path[1..];
    if index >= children.len() {
        return ChatSplitLayoutNode::Split {
            direction,
            children,
        };
    }

    let updated: Vec<ChatSplitLayoutChild> = children
        .into_iter()
        .enumerate()
        .map(|(child_index, entry)| {
            if child_index == index {
                child(update_sizes_at_path(entry.node, rest, sizes), entry.size)
            } else {
                entry
            }
        })
        .collect();

    ChatSplitLayoutNode::Split {
        direction,
        children: updated,
    }
}

pub fn resize_split_layout_children<S: AsRef<str>>(
    layout: Option<&ChatSplitLayoutNode>,
    channels: &[S],
    path: &[usize],
    sizes: &[f64],
) -> Option<ChatSplitLayoutNode> {
    let base = normalize_split_layout(layout, channels)?;
    let updated = update_sizes_at_path(base, path, sizes);
    normalize_split_layout(Some(&updated), channels)
}

pub fn clamp_adjacent_split_sizes(sizes: &[f64], index: usize, min_size: f64) -> Vec<f64> {
    if index + 1 >= sizes.len() {
        return sizes.to_vec();
    }

    let mut next = sizes.to_vec();
    let pair_total = next[index] + next[index + 1];
    if pair_total <= 0.0 {
        return sizes.to_vec();
    }

    let effective_min = min_size.min(pair_total / 2.0);
    next[index] = next[index]
        .max(effective_min)
        .min(pair_total - effective_min);
    next[index + 1] = pair_total - next[index];
    next
}

pub fn insert_split_layout_pane<S: AsRef<str>>(
    layout: Option<&ChatSplitLayoutNode>,
    channels: &[S],
    channel: &str,
    target_channel: &str,
    edge: SplitLayoutEdge,
) -> Option<ChatSplitLayoutNode> {
    let inserted = normalize_login(channel);
    let target = normalize_login(target_channel);
    let existing: Vec<String> = channels
        .iter()
        .filter(|entry| normalize_login(entry.as_ref()) != inserted)
        .map(|entry| entry.as_ref().to_string())
        .collect();
    let base = normalize_split_layout(layout, &existing);

    let (false, Some(base)) = (inserted.is_empty(), base) else {
        return normalize_split_layout(layout, channels);
    };

    let inserted_pane = pane(inserted);
    let (next_node, did_insert) = insert_near_pane(base.clone(), &target, &inserted_pane, edge);
    normalize_split_layout(Some(if did_insert { &next_node } else { &base }), channels)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};

    use super::{
        ChatSplitLayoutChild, ChatSplitLayoutNode, MIN_CHILD_SIZE, SplitLayoutDirection,
        SplitLayoutEdge, clamp_adjacent_split_sizes, create_default_split_layout,
        flatten_split_layout_channels, insert_split_layout_pane, move_split_layout_pane,
        normalize_split_layout, resize_split_layout_children,
    };

    fn p(channel: &str) -> ChatSplitLayoutNode {
        ChatSplitLayoutNode::Pane {
            channel: channel.to_string(),
        }
    }

    fn s_even(
        direction: SplitLayoutDirection,
        nodes: Vec<ChatSplitLayoutNode>,
    ) -> ChatSplitLayoutNode {
        let size = 100.0 / (nodes.len() as f64);
        ChatSplitLayoutNode::Split {
            direction,
            children: nodes
                .into_iter()
                .map(|node| ChatSplitLayoutChild { node, size })
                .collect(),
        }
    }

    fn s_sized(
        direction: SplitLayoutDirection,
        entries: Vec<(ChatSplitLayoutNode, f64)>,
    ) -> ChatSplitLayoutNode {
        ChatSplitLayoutNode::Split {
            direction,
            children: entries
                .into_iter()
                .map(|(node, size)| ChatSplitLayoutChild { node, size })
                .collect(),
        }
    }

    fn shape(node: Option<&ChatSplitLayoutNode>) -> Value {
        let Some(node) = node else {
            return Value::Null;
        };
        match node {
            ChatSplitLayoutNode::Pane { channel } => json!(channel),
            ChatSplitLayoutNode::Split {
                direction,
                children,
            } => {
                let key = match direction {
                    SplitLayoutDirection::Row => "row",
                    SplitLayoutDirection::Column => "column",
                };
                let items: Vec<Value> = children
                    .iter()
                    .map(|entry| shape(Some(&entry.node)))
                    .collect();
                json!({ key: items })
            }
        }
    }

    fn sizes(node: Option<&ChatSplitLayoutNode>) -> Vec<f64> {
        let Some(ChatSplitLayoutNode::Split { children, .. }) = node else {
            panic!("expected a split");
        };
        children.iter().map(|entry| entry.size).collect()
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    fn expect_valid_layout(node: Option<&ChatSplitLayoutNode>, channels: &[&str]) {
        let node = node.expect("layout should be defined");
        fn visit(current: &ChatSplitLayoutNode) {
            if let ChatSplitLayoutNode::Split { children, .. } = current {
                assert!(children.len() >= 2);
                let total: f64 = children.iter().map(|entry| entry.size).sum();
                assert_close(total, 100.0);
                for entry in children {
                    assert!(entry.size.is_finite());
                    assert!(entry.size > 0.0);
                    visit(&entry.node);
                }
            }
        }
        visit(node);
        let mut actual = flatten_split_layout_channels(Some(node));
        actual.sort();
        let mut expected: Vec<String> = channels.iter().map(|c| (*c).to_string()).collect();
        expected.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn create_default_split_layout_creates_evenly_sized_split() {
        let layout =
            create_default_split_layout(&["#A", " b ", "", "c"], SplitLayoutDirection::Column);
        assert_eq!(shape(Some(&layout)), json!({ "column": ["a", "b", "c"] }));
        assert_eq!(
            sizes(Some(&layout)),
            vec![100.0 / 3.0, 100.0 / 3.0, 100.0 / 3.0]
        );
    }

    #[test]
    fn create_default_split_layout_single_or_empty() {
        assert_eq!(
            create_default_split_layout(&["#Solo"], SplitLayoutDirection::Row),
            p("solo")
        );
        let empty: &[&str] = &[];
        assert_eq!(
            create_default_split_layout(empty, SplitLayoutDirection::Row),
            p("")
        );
    }

    #[test]
    fn flatten_lists_panes_depth_first_and_skips_empty() {
        let tree = s_even(
            SplitLayoutDirection::Row,
            vec![
                p("a"),
                s_even(SplitLayoutDirection::Column, vec![p("b"), p("")]),
                p("c"),
            ],
        );
        assert_eq!(
            flatten_split_layout_channels(Some(&tree)),
            vec!["a", "b", "c"]
        );
        assert_eq!(flatten_split_layout_channels(None), Vec::<String>::new());
    }

    #[test]
    fn normalize_returns_none_without_channels() {
        assert_eq!(normalize_split_layout(Some(&p("a")), &[" ", "#"]), None);
    }

    #[test]
    fn normalize_builds_default_when_none_stored() {
        let layout = normalize_split_layout(None, &["a", "b"]);
        assert_eq!(shape(layout.as_ref()), json!({ "row": ["a", "b"] }));
    }

    #[test]
    fn normalize_drops_unknown_and_duplicates_and_collapses() {
        let input = s_even(
            SplitLayoutDirection::Row,
            vec![
                p("#A"),
                s_even(SplitLayoutDirection::Column, vec![p("gone"), p("b")]),
                p("a"),
            ],
        );
        let layout = normalize_split_layout(Some(&input), &["a", "b"]);
        assert_eq!(shape(layout.as_ref()), json!({ "row": ["a", "b"] }));
        expect_valid_layout(layout.as_ref(), &["a", "b"]);
    }

    #[test]
    fn normalize_appends_missing_channels_with_even_share() {
        let input = s_sized(
            SplitLayoutDirection::Column,
            vec![(p("a"), 75.0), (p("b"), 25.0)],
        );
        let layout = normalize_split_layout(Some(&input), &["a", "b", "c", "d"]);
        assert_eq!(
            shape(layout.as_ref()),
            json!({ "column": ["a", "b", "c", "d"] })
        );
        assert_eq!(sizes(layout.as_ref()), vec![37.5, 12.5, 25.0, 25.0]);
        expect_valid_layout(layout.as_ref(), &["a", "b", "c", "d"]);
    }

    #[test]
    fn normalize_wraps_lone_pane_when_channels_added() {
        let layout = normalize_split_layout(Some(&p("a")), &["a", "b"]);
        assert_eq!(shape(layout.as_ref()), json!({ "row": ["a", "b"] }));
        assert_eq!(sizes(layout.as_ref()), vec![50.0, 50.0]);
    }

    #[test]
    fn normalize_rescales_sizes_proportionally() {
        let input = s_sized(
            SplitLayoutDirection::Row,
            vec![(p("a"), 1.0), (p("b"), 1.0), (p("c"), 2.0)],
        );
        let layout = normalize_split_layout(Some(&input), &["a", "b", "c"]);
        assert_eq!(sizes(layout.as_ref()), vec![25.0, 25.0, 50.0]);
    }

    #[test]
    fn normalize_splits_evenly_when_every_size_is_invalid() {
        for invalid in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            let input = s_sized(
                SplitLayoutDirection::Row,
                vec![(p("a"), invalid), (p("b"), invalid)],
            );
            let layout = normalize_split_layout(Some(&input), &["a", "b"]);
            assert_eq!(sizes(layout.as_ref()), vec![50.0, 50.0]);
        }
    }

    #[test]
    fn normalize_gives_invalid_sizes_even_share_and_keeps_total_100() {
        let channels = ["a", "b", "c", "d"];
        let input = s_sized(
            SplitLayoutDirection::Row,
            vec![
                (p("a"), f64::NAN),
                (p("b"), -10.0),
                (p("c"), 50.0),
                (p("d"), f64::INFINITY),
            ],
        );
        let layout = normalize_split_layout(Some(&input), &channels);
        assert_eq!(sizes(layout.as_ref()), vec![25.0, 25.0, 25.0, 25.0]);
        expect_valid_layout(layout.as_ref(), &channels);

        let zero_input = s_sized(
            SplitLayoutDirection::Row,
            vec![(p("a"), 0.0), (p("b"), 100.0)],
        );
        let zero = normalize_split_layout(Some(&zero_input), &["a", "b"]);
        assert_eq!(sizes(zero.as_ref()), vec![50.0, 50.0]);
    }

    #[test]
    fn normalize_preserves_valid_proportions_alongside_invalid_sizes() {
        let channels = ["a", "b", "c"];
        let input = s_sized(
            SplitLayoutDirection::Row,
            vec![(p("a"), 0.0), (p("b"), 30.0), (p("c"), 90.0)],
        );
        let layout = normalize_split_layout(Some(&input), &channels);
        let s = sizes(layout.as_ref());
        assert_close(s[0], 100.0 / 3.0);
        assert_close(s[2] / s[1], 3.0);
        expect_valid_layout(layout.as_ref(), &channels);
    }

    #[test]
    fn normalize_keeps_sizes_finite_and_positive_for_extreme_magnitudes() {
        let channels = ["a", "b", "c"];
        let js_min_value = f64::from_bits(1);
        for input_sizes in [
            [f64::MAX, f64::MAX, 1.0],
            [js_min_value, f64::MAX, f64::NAN],
        ] {
            let input = s_sized(
                SplitLayoutDirection::Row,
                vec![
                    (p("a"), input_sizes[0]),
                    (p("b"), input_sizes[1]),
                    (p("c"), input_sizes[2]),
                ],
            );
            let layout = normalize_split_layout(Some(&input), &channels);
            for size in sizes(layout.as_ref()) {
                assert!(size.is_finite());
                assert!(size > 0.0);
            }
            expect_valid_layout(layout.as_ref(), &channels);
        }
    }

    #[test]
    fn resize_keeps_total_100_with_invalid_sizes() {
        let channels = ["a", "b", "c"];
        let base = s_even(SplitLayoutDirection::Row, vec![p("a"), p("b"), p("c")]);
        let layout =
            resize_split_layout_children(Some(&base), &channels, &[], &[f64::NAN, 20.0, 60.0]);
        let s = sizes(layout.as_ref());
        assert_close(s[0], 100.0 / 3.0);
        assert_close(s[2] / s[1], 3.0);
        expect_valid_layout(layout.as_ref(), &channels);
    }

    #[test]
    fn normalize_is_idempotent() {
        let channels = ["a", "b", "c"];
        let input = s_sized(
            SplitLayoutDirection::Row,
            vec![
                (p("a"), 3.0),
                (
                    s_sized(
                        SplitLayoutDirection::Column,
                        vec![(p("b"), 1.0), (p("x"), 1.0)],
                    ),
                    1.0,
                ),
            ],
        );
        let once = normalize_split_layout(Some(&input), &channels);
        assert_eq!(normalize_split_layout(once.as_ref(), &channels), once);
    }

    #[test]
    fn move_split_layout_pane_cases() {
        let channels = ["a", "b", "c"];
        let base = s_even(SplitLayoutDirection::Row, vec![p("a"), p("b"), p("c")]);

        let moved_right =
            move_split_layout_pane(Some(&base), &channels, "a", "c", SplitLayoutEdge::Right);
        expect_valid_layout(moved_right.as_ref(), &channels);
        assert_eq!(
            shape(moved_right.as_ref()),
            json!({ "row": ["b", "c", "a"] })
        );

        let moved_left =
            move_split_layout_pane(Some(&base), &channels, "c", "a", SplitLayoutEdge::Left);
        expect_valid_layout(moved_left.as_ref(), &channels);
        assert_eq!(
            shape(moved_left.as_ref()),
            json!({ "row": ["c", "a", "b"] })
        );

        let moved_bottom =
            move_split_layout_pane(Some(&base), &channels, "a", "b", SplitLayoutEdge::Bottom);
        expect_valid_layout(moved_bottom.as_ref(), &channels);
        assert_eq!(
            shape(moved_bottom.as_ref()),
            json!({ "row": [{ "column": ["b", "a"] }, "c"] })
        );

        let moved_top =
            move_split_layout_pane(Some(&base), &channels, "c", "a", SplitLayoutEdge::Top);
        expect_valid_layout(moved_top.as_ref(), &channels);
        assert_eq!(
            shape(moved_top.as_ref()),
            json!({ "row": [{ "column": ["c", "a"] }, "b"] })
        );

        let nested = s_even(
            SplitLayoutDirection::Row,
            vec![
                s_even(SplitLayoutDirection::Column, vec![p("a"), p("b")]),
                p("c"),
            ],
        );
        let collapsed =
            move_split_layout_pane(Some(&nested), &channels, "b", "c", SplitLayoutEdge::Right);
        expect_valid_layout(collapsed.as_ref(), &channels);
        assert_eq!(shape(collapsed.as_ref()), json!({ "row": ["a", "c", "b"] }));

        let two = s_even(SplitLayoutDirection::Row, vec![p("a"), p("b")]);
        let rotated =
            move_split_layout_pane(Some(&two), &["a", "b"], "a", "b", SplitLayoutEdge::Bottom);
        expect_valid_layout(rotated.as_ref(), &["a", "b"]);
        assert_eq!(shape(rotated.as_ref()), json!({ "column": ["b", "a"] }));

        let normalized_move =
            move_split_layout_pane(Some(&base), &channels, "#A", " C ", SplitLayoutEdge::Right);
        expect_valid_layout(normalized_move.as_ref(), &channels);
        assert_eq!(
            shape(normalized_move.as_ref()),
            json!({ "row": ["b", "c", "a"] })
        );

        let sized = s_sized(
            SplitLayoutDirection::Row,
            vec![(p("a"), 60.0), (p("b"), 30.0), (p("c"), 10.0)],
        );
        assert_eq!(
            move_split_layout_pane(Some(&sized), &channels, "a", "a", SplitLayoutEdge::Left),
            Some(sized.clone())
        );
        assert_eq!(
            move_split_layout_pane(Some(&sized), &channels, "zzz", "a", SplitLayoutEdge::Left),
            Some(sized.clone())
        );
        assert_eq!(
            move_split_layout_pane(Some(&sized), &channels, "a", "zzz", SplitLayoutEdge::Left),
            Some(sized)
        );

        let empty: &[&str] = &[];
        assert_eq!(
            move_split_layout_pane(Some(&base), empty, "a", "b", SplitLayoutEdge::Left),
            None
        );
    }

    #[test]
    fn insert_split_layout_pane_cases() {
        let two = s_even(SplitLayoutDirection::Row, vec![p("a"), p("b")]);
        let inserted = insert_split_layout_pane(
            Some(&two),
            &["a", "b", "c"],
            "#C",
            "a",
            SplitLayoutEdge::Bottom,
        );
        assert_eq!(
            shape(inserted.as_ref()),
            json!({ "row": [{ "column": ["a", "c"] }, "b"] })
        );
        expect_valid_layout(inserted.as_ref(), &["a", "b", "c"]);

        let three = s_even(SplitLayoutDirection::Row, vec![p("a"), p("b"), p("c")]);
        let moved = insert_split_layout_pane(
            Some(&three),
            &["a", "b", "c"],
            "a",
            "c",
            SplitLayoutEdge::Left,
        );
        assert_eq!(shape(moved.as_ref()), json!({ "row": ["b", "a", "c"] }));

        let col_two = s_even(SplitLayoutDirection::Column, vec![p("a"), p("b")]);
        let appended = insert_split_layout_pane(
            Some(&col_two),
            &["a", "b", "c"],
            "c",
            "missing",
            SplitLayoutEdge::Left,
        );
        assert_eq!(
            shape(appended.as_ref()),
            json!({ "column": ["a", "b", "c"] })
        );
        expect_valid_layout(appended.as_ref(), &["a", "b", "c"]);

        assert_eq!(
            insert_split_layout_pane(None, &["a"], "a", "", SplitLayoutEdge::Right),
            Some(p("a"))
        );
    }

    #[test]
    fn resize_split_layout_children_cases() {
        let channels = ["a", "b", "c"];
        let nested = s_even(
            SplitLayoutDirection::Row,
            vec![
                p("a"),
                s_even(SplitLayoutDirection::Column, vec![p("b"), p("c")]),
            ],
        );

        let updated = resize_split_layout_children(Some(&nested), &channels, &[1], &[1.0, 3.0]);
        expect_valid_layout(updated.as_ref(), &channels);
        assert_eq!(sizes(updated.as_ref()), vec![50.0, 50.0]);
        let Some(ChatSplitLayoutNode::Split { children, .. }) = updated.as_ref() else {
            panic!("expected split");
        };
        assert_eq!(sizes(Some(&children[1].node)), vec![25.0, 75.0]);

        let root_updated =
            resize_split_layout_children(Some(&nested), &channels, &[], &[70.0, 30.0]);
        assert_eq!(sizes(root_updated.as_ref()), vec![70.0, 30.0]);

        let expected = normalize_split_layout(Some(&nested), &channels);
        assert_eq!(
            resize_split_layout_children(Some(&nested), &channels, &[], &[100.0]),
            expected
        );
        assert_eq!(
            resize_split_layout_children(Some(&nested), &channels, &[5], &[50.0, 50.0]),
            expected
        );
        assert_eq!(
            resize_split_layout_children(Some(&nested), &channels, &[0], &[50.0, 50.0]),
            expected
        );
    }

    #[test]
    fn clamp_adjacent_split_sizes_cases() {
        assert_eq!(
            clamp_adjacent_split_sizes(&[0.5, 49.5, 50.0], 0, MIN_CHILD_SIZE),
            vec![2.0, 48.0, 50.0]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[20.0, 79.0, 1.0], 1, MIN_CHILD_SIZE),
            vec![20.0, 78.0, 2.0]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[30.0, 70.0], 0, MIN_CHILD_SIZE),
            vec![30.0, 70.0]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[0.5, 2.5], 0, MIN_CHILD_SIZE),
            vec![1.5, 1.5]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[50.0, 50.0], 1, MIN_CHILD_SIZE),
            vec![50.0, 50.0]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[0.0, 0.0], 0, MIN_CHILD_SIZE),
            vec![0.0, 0.0]
        );
        assert_eq!(
            clamp_adjacent_split_sizes(&[5.0, 95.0], 0, 10.0),
            vec![10.0, 90.0]
        );
    }
}
