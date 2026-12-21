use peepochat_config::split_layout::{
    ChatSplitLayoutNode, SplitLayoutDirection, SplitLayoutEdge, insert_split_layout_pane,
    move_split_layout_pane, normalize_split_layout, resize_split_layout_children,
};
use peepochat_config::{PlayerMode, PlayerMultiAudio};

const PLACEMENT_WIDTH: f64 = 16.0;
const PLACEMENT_HEIGHT: f64 = 9.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchInstance {
    pub login: String,
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchState {
    pub instances: Vec<WatchInstance>,
    pub layout: Option<ChatSplitLayoutNode>,
    pub chat_login: Option<String>,
    pub focused_login: Option<String>,
    pub view_active: bool,
}

impl WatchState {
    pub fn logins(&self) -> Vec<String> {
        self.instances.iter().map(|i| i.login.clone()).collect()
    }

    pub fn is_watching(&self, login: &str) -> bool {
        self.instances.iter().any(|i| i.login == login)
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

pub enum WatchAction {
    Open {
        login: String,
        mode: PlayerMode,
        multi_audio: PlayerMultiAudio,
    },
    Close {
        login: String,
    },
    CloseAll,
    Collapse {
        login: Option<String>,
    },
    Show {
        login: Option<String>,
    },
    Hide,
    SetChat {
        login: String,
    },
    Move {
        source_login: String,
        target_login: String,
        edge: SplitLayoutEdge,
    },
    Resize {
        path: Vec<usize>,
        sizes: Vec<f64>,
    },
    ReportMuted {
        login: String,
        muted: bool,
    },
}

struct PlacementLeaf {
    login: String,
    width: f64,
    height: f64,
}

fn collect_leaves(
    node: &ChatSplitLayoutNode,
    width: f64,
    height: f64,
    leaves: &mut Vec<PlacementLeaf>,
) {
    match node {
        ChatSplitLayoutNode::Pane { channel } => {
            leaves.push(PlacementLeaf {
                login: channel.clone(),
                width,
                height,
            });
        }
        ChatSplitLayoutNode::Split {
            direction,
            children,
        } => {
            let total: f64 = children.iter().map(|c| c.size).sum();
            let total = if total > 0.0 { total } else { 1.0 };
            for child in children {
                let share = child.size / total;
                if *direction == SplitLayoutDirection::Row {
                    collect_leaves(&child.node, width * share, height, leaves);
                } else {
                    collect_leaves(&child.node, width, height * share, leaves);
                }
            }
        }
    }
}

fn place_new_pane(
    layout: Option<&ChatSplitLayoutNode>,
    logins: &[String],
    login: &str,
) -> Option<ChatSplitLayoutNode> {
    let existing: Vec<String> = logins
        .iter()
        .filter(|entry| entry.as_str() != login)
        .cloned()
        .collect();
    let Some(base) = normalize_split_layout(layout, &existing) else {
        return normalize_split_layout(None, logins);
    };

    let mut leaves = Vec::new();
    collect_leaves(&base, PLACEMENT_WIDTH, PLACEMENT_HEIGHT, &mut leaves);
    let target = leaves
        .into_iter()
        .fold(None::<PlacementLeaf>, |best, leaf| match best {
            None => Some(leaf),
            Some(cur) if leaf.width * leaf.height >= cur.width * cur.height => Some(leaf),
            Some(cur) => Some(cur),
        });
    let Some(target) = target else {
        return normalize_split_layout(Some(&base), logins);
    };

    let edge = if target.width / target.height >= PLACEMENT_WIDTH / PLACEMENT_HEIGHT {
        SplitLayoutEdge::Right
    } else {
        SplitLayoutEdge::Bottom
    };

    insert_split_layout_pane(Some(&base), logins, login, &target.login, edge)
}

fn pick_neighbor(logins: &[String], removed_index: usize) -> Option<String> {
    if logins.is_empty() {
        return None;
    }
    let idx = removed_index.saturating_sub(1).min(logins.len() - 1);
    logins.get(idx).cloned()
}

fn start_muted(state: &WatchState, mode: PlayerMode, multi_audio: PlayerMultiAudio) -> bool {
    if mode != PlayerMode::Multi {
        return false;
    }
    match multi_audio {
        PlayerMultiAudio::All => false,
        PlayerMultiAudio::Muted => true,
        PlayerMultiAudio::First => !state.instances.is_empty(),
    }
}

pub fn watch_reduce(state: &WatchState, action: WatchAction) -> WatchState {
    match action {
        WatchAction::Open {
            login,
            mode,
            multi_audio,
        } => {
            if state.is_watching(&login) {
                return WatchState {
                    focused_login: if mode == PlayerMode::Multi {
                        state.focused_login.clone()
                    } else {
                        Some(login)
                    },
                    view_active: true,
                    ..state.clone()
                };
            }

            if mode == PlayerMode::Classic {
                let logins = vec![login.clone()];
                return WatchState {
                    instances: vec![WatchInstance {
                        login: login.clone(),
                        muted: false,
                    }],
                    layout: normalize_split_layout(None, &logins),
                    chat_login: Some(login.clone()),
                    focused_login: Some(login),
                    view_active: true,
                };
            }

            let muted = start_muted(state, mode, multi_audio);
            let mut instances: Vec<WatchInstance> = state
                .instances
                .iter()
                .map(|instance| {
                    if mode == PlayerMode::Sidebar {
                        WatchInstance {
                            login: instance.login.clone(),
                            muted: true,
                        }
                    } else {
                        instance.clone()
                    }
                })
                .collect();
            instances.push(WatchInstance {
                login: login.clone(),
                muted,
            });
            let logins: Vec<String> = instances.iter().map(|i| i.login.clone()).collect();
            let layout = place_new_pane(state.layout.as_ref(), &logins, &login);

            WatchState {
                instances,
                layout,
                chat_login: state.chat_login.clone().or_else(|| Some(login.clone())),
                focused_login: if mode == PlayerMode::Sidebar || state.focused_login.is_none() {
                    Some(login)
                } else {
                    state.focused_login.clone()
                },
                view_active: true,
            }
        }
        WatchAction::Close { login } => {
            let Some(index) = state.instances.iter().position(|i| i.login == login) else {
                return state.clone();
            };
            let instances: Vec<WatchInstance> = state
                .instances
                .iter()
                .filter(|i| i.login != login)
                .cloned()
                .collect();
            if instances.is_empty() {
                return WatchState::default();
            }
            let logins: Vec<String> = instances.iter().map(|i| i.login.clone()).collect();
            WatchState {
                instances,
                layout: normalize_split_layout(state.layout.as_ref(), &logins),
                chat_login: if state.chat_login.as_deref() == Some(login.as_str()) {
                    pick_neighbor(&logins, index)
                } else {
                    state.chat_login.clone()
                },
                focused_login: if state.focused_login.as_deref() == Some(login.as_str()) {
                    pick_neighbor(&logins, index)
                } else {
                    state.focused_login.clone()
                },
                view_active: state.view_active,
            }
        }
        WatchAction::CloseAll => WatchState::default(),
        WatchAction::Collapse { login } => {
            if state.instances.len() <= 1 {
                return state.clone();
            }
            let kept = login
                .as_deref()
                .and_then(|l| state.instances.iter().find(|i| i.login == l))
                .or_else(|| {
                    state
                        .focused_login
                        .as_deref()
                        .and_then(|l| state.instances.iter().find(|i| i.login == l))
                })
                .unwrap_or(&state.instances[0]);
            let logins = vec![kept.login.clone()];
            WatchState {
                instances: vec![WatchInstance {
                    login: kept.login.clone(),
                    muted: false,
                }],
                layout: normalize_split_layout(None, &logins),
                chat_login: Some(kept.login.clone()),
                focused_login: Some(kept.login.clone()),
                view_active: state.view_active,
            }
        }
        WatchAction::Show { login } => {
            if state.instances.is_empty() {
                return state.clone();
            }
            let focused_login = match login {
                Some(ref l) if state.is_watching(l) => Some(l.clone()),
                _ => state.focused_login.clone(),
            };
            if state.view_active && focused_login == state.focused_login {
                return state.clone();
            }
            WatchState {
                focused_login,
                view_active: true,
                ..state.clone()
            }
        }
        WatchAction::Hide => {
            if !state.view_active {
                return state.clone();
            }
            WatchState {
                view_active: false,
                ..state.clone()
            }
        }
        WatchAction::SetChat { login } => {
            if state.chat_login.as_deref() == Some(login.as_str()) || !state.is_watching(&login) {
                return state.clone();
            }
            WatchState {
                chat_login: Some(login),
                ..state.clone()
            }
        }
        WatchAction::Move {
            source_login,
            target_login,
            edge,
        } => {
            let logins = state.logins();
            WatchState {
                layout: move_split_layout_pane(
                    state.layout.as_ref(),
                    &logins,
                    &source_login,
                    &target_login,
                    edge,
                ),
                ..state.clone()
            }
        }
        WatchAction::Resize { path, sizes } => {
            let logins = state.logins();
            WatchState {
                layout: resize_split_layout_children(state.layout.as_ref(), &logins, &path, &sizes),
                ..state.clone()
            }
        }
        WatchAction::ReportMuted { login, muted } => {
            let Some(current) = state.instances.iter().find(|i| i.login == login) else {
                return state.clone();
            };
            if current.muted == muted {
                return state.clone();
            }
            let instances = state
                .instances
                .iter()
                .map(|entry| {
                    if entry.login == login {
                        WatchInstance {
                            login: entry.login.clone(),
                            muted,
                        }
                    } else {
                        entry.clone()
                    }
                })
                .collect();
            WatchState {
                instances,
                ..state.clone()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_mode_mutes_subsequent_streams_under_first_audio_mode() {
        let s1 = watch_reduce(
            &WatchState::default(),
            WatchAction::Open {
                login: "alice".into(),
                mode: PlayerMode::Multi,
                multi_audio: PlayerMultiAudio::First,
            },
        );
        assert_eq!(s1.instances.len(), 1);
        assert!(!s1.instances[0].muted);
        assert!(s1.view_active);

        let s2 = watch_reduce(
            &s1,
            WatchAction::Open {
                login: "bob".into(),
                mode: PlayerMode::Multi,
                multi_audio: PlayerMultiAudio::First,
            },
        );
        assert_eq!(s2.instances.len(), 2);
        assert!(!s2.instances[0].muted);
        assert!(s2.instances[1].muted);
        assert_eq!(s2.chat_login.as_deref(), Some("alice"));
    }

    #[test]
    fn classic_mode_replaces_existing_instance() {
        let s1 = watch_reduce(
            &WatchState::default(),
            WatchAction::Open {
                login: "alice".into(),
                mode: PlayerMode::Classic,
                multi_audio: PlayerMultiAudio::First,
            },
        );
        let s2 = watch_reduce(
            &s1,
            WatchAction::Open {
                login: "bob".into(),
                mode: PlayerMode::Classic,
                multi_audio: PlayerMultiAudio::First,
            },
        );
        assert_eq!(s2.logins(), vec!["bob"]);
        assert_eq!(s2.focused_login.as_deref(), Some("bob"));
    }

    #[test]
    fn closing_active_chat_falls_back_to_neighbor_and_empties_cleanly() {
        let s1 = watch_reduce(
            &WatchState::default(),
            WatchAction::Open {
                login: "alice".into(),
                mode: PlayerMode::Multi,
                multi_audio: PlayerMultiAudio::All,
            },
        );
        let s2 = watch_reduce(
            &s1,
            WatchAction::Open {
                login: "bob".into(),
                mode: PlayerMode::Multi,
                multi_audio: PlayerMultiAudio::All,
            },
        );
        let s3 = watch_reduce(
            &s2,
            WatchAction::Close {
                login: "alice".into(),
            },
        );
        assert_eq!(s3.logins(), vec!["bob"]);
        assert_eq!(s3.chat_login.as_deref(), Some("bob"));

        let s4 = watch_reduce(
            &s3,
            WatchAction::Close {
                login: "bob".into(),
            },
        );
        assert!(s4.is_empty());
        assert!(!s4.view_active);
    }
}
