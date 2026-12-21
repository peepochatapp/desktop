use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, ElementId, FontWeight, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, deferred, div, prelude::FluentBuilder, px,
    relative,
};
use peepochat_config::split_layout::{
    ChatSplitLayoutNode, MIN_CHILD_SIZE, SplitLayoutDirection, SplitLayoutEdge,
    clamp_adjacent_split_sizes, normalize_split_layout,
};
use peepochat_config::{PLAYER_DESKTOP_SIZE_MAX, PLAYER_DESKTOP_SIZE_MIN, PlayerMode};
use peepochat_model::normalize_login;

use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::player::{
    PlayerTile, PlayerTileEvent, PopoutPlayerWindow, WatchAction, render_player_details,
    watch_reduce,
};
use crate::theme::ActivePalette;
use crate::ui::button::surface;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows;

use super::Workspace;

const DIVIDER_HIT_AREA: Pixels = px(11.);
const DRAG_ACTIVATION_DISTANCE: f32 = 8.;

pub(super) struct PlayerSplitResize {
    pub(super) start_x: Pixels,
    pub(super) start_percent: f64,
    pub(super) preview_percent: f64,
}

pub(super) struct PlayerTileResize {
    pub(super) path: Vec<usize>,
    pub(super) index: usize,
    pub(super) row: bool,
    pub(super) start: Pixels,
    pub(super) start_sizes: Vec<f64>,
    pub(super) preview: Vec<f64>,
}

pub(super) struct PlayerTileDrag {
    pub(super) source: String,
    pub(super) origin: Point<Pixels>,
    pub(super) position: Point<Pixels>,
    pub(super) active: bool,
    pub(super) target: Option<(String, SplitLayoutEdge)>,
}

fn path_key(path: &[usize]) -> String {
    path.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

fn drop_edge(point: Point<Pixels>, bounds: Bounds<Pixels>) -> SplitLayoutEdge {
    let distances = [
        (SplitLayoutEdge::Top, (point.y - bounds.top()).abs()),
        (SplitLayoutEdge::Right, (bounds.right() - point.x).abs()),
        (SplitLayoutEdge::Bottom, (bounds.bottom() - point.y).abs()),
        (SplitLayoutEdge::Left, (point.x - bounds.left()).abs()),
    ];
    distances
        .into_iter()
        .fold(
            None::<(SplitLayoutEdge, Pixels)>,
            |best, (edge, distance)| match best {
                Some((_, best_distance)) if best_distance <= distance => best,
                _ => Some((edge, distance)),
            },
        )
        .map_or(SplitLayoutEdge::Right, |(edge, _)| edge)
}

fn distance_to_bounds(point: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    let dx = if point.x < bounds.left() {
        bounds.left() - point.x
    } else if point.x > bounds.right() {
        point.x - bounds.right()
    } else {
        px(0.)
    };
    let dy = if point.y < bounds.top() {
        bounds.top() - point.y
    } else if point.y > bounds.bottom() {
        point.y - bounds.bottom()
    } else {
        px(0.)
    };
    f32::from(dx).hypot(f32::from(dy))
}

impl Workspace {
    pub fn open_player(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        let login = normalize_login(login);
        if login.is_empty() {
            return;
        }
        let player_cfg = self.config(cx).player.clone();
        self.watch = watch_reduce(
            &self.watch,
            WatchAction::Open {
                login: login.clone(),
                mode: player_cfg.mode,
                multi_audio: player_cfg.multi_audio,
            },
        );
        self.close_menu(cx);
        self.sync_player_tiles(window, cx);
        cx.notify();
    }

    pub fn open_split_players(
        &mut self,
        logins: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let player_cfg = self.config(cx).player.clone();
        for login in logins {
            let normalized = normalize_login(login);
            if normalized.is_empty() {
                continue;
            }
            self.watch = watch_reduce(
                &self.watch,
                WatchAction::Open {
                    login: normalized,
                    mode: PlayerMode::Multi,
                    multi_audio: player_cfg.multi_audio,
                },
            );
        }
        self.close_menu(cx);
        self.sync_player_tiles(window, cx);
        cx.notify();
    }

    pub fn show_player(&mut self, login: Option<&str>, cx: &mut Context<Self>) {
        self.watch = watch_reduce(
            &self.watch,
            WatchAction::Show {
                login: login.map(str::to_owned),
            },
        );
        self.close_menu(cx);
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub fn hide_player(&mut self, cx: &mut Context<Self>) {
        if !self.watch.view_active {
            return;
        }
        self.watch = watch_reduce(&self.watch, WatchAction::Hide);
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub fn close_player(&mut self, login: &str, cx: &mut Context<Self>) {
        let login = normalize_login(login);
        self.watch = watch_reduce(
            &self.watch,
            WatchAction::Close {
                login: login.clone(),
            },
        );
        if let Some(tile) = self.player_tiles.remove(&login) {
            tile.update(cx, |tile, cx| tile.shutdown(cx));
        }
        if let Some(handle) = self.popout_windows.remove(&login) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub fn close_all_players(&mut self, cx: &mut Context<Self>) {
        self.watch = watch_reduce(&self.watch, WatchAction::CloseAll);
        for (_, tile) in self.player_tiles.drain() {
            tile.update(cx, |tile, cx| tile.shutdown(cx));
        }
        for (_, handle) in self.popout_windows.drain() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        cx.notify();
    }

    pub fn popout_player(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        let login = normalize_login(login);
        if let Some(handle) = self.popout_windows.get(&login)
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let Some(tile) = self.player_tiles.get(&login).cloned() else {
            return;
        };
        let title = format!("{login} - Peepochat Player");
        let options = windows::floating_options(
            window,
            None,
            gpui_kit::size(px(854.), px(516.)),
            gpui_kit::size(px(360.), px(240.)),
            cx,
        );
        let owner = cx.entity();
        let login_key = login.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| PopoutPlayerWindow::new(&owner, title, tile, window, cx))
        });
        cx.spawn(async move |this, cx| {
            if let Ok((handle, _)) = opening.await {
                let _ = this.update(cx, |workspace, cx| {
                    workspace.popout_windows.insert(login_key, handle);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_player_tiles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_logins: Vec<String> = self.watch.logins();
        let stale: Vec<String> = self
            .player_tiles
            .keys()
            .filter(|login| !active_logins.contains(login))
            .cloned()
            .collect();
        for login in stale {
            if let Some(tile) = self.player_tiles.remove(&login) {
                tile.update(cx, |tile, cx| tile.shutdown(cx));
            }
            if let Some(handle) = self.popout_windows.remove(&login) {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        }

        let show_headers =
            self.config(cx).player.mode == PlayerMode::Multi && self.watch.instances.len() > 1;

        for instance in self.watch.instances.clone() {
            if let Some(tile) = self.player_tiles.get(&instance.login) {
                let is_popout = self.is_popout_open(&instance.login, cx);
                tile.update(cx, |tile, cx| {
                    tile.set_show_header(show_headers && !is_popout, cx);
                    tile.set_muted(instance.muted, cx);
                });
                continue;
            }
            let session = self.session.clone();
            let login = instance.login.clone();
            let tile =
                cx.new(|cx| PlayerTile::new(login, session, instance.muted, show_headers, cx));
            cx.subscribe_in(
                &tile,
                window,
                |workspace, _, event: &PlayerTileEvent, window, cx| match event {
                    PlayerTileEvent::Close(login) => workspace.close_player(login, cx),
                    PlayerTileEvent::Focus(login) => {
                        if workspace.watch.focused_login.as_deref() != Some(login.as_str()) {
                            workspace.watch.focused_login = Some(login.clone());
                            workspace.sync_player_visibility(cx);
                            cx.notify();
                        }
                    }
                    PlayerTileEvent::Popout(login) => workspace.popout_player(login, window, cx),
                    PlayerTileEvent::MutedChanged(login, muted) => {
                        workspace.watch = watch_reduce(
                            &workspace.watch,
                            WatchAction::ReportMuted {
                                login: login.clone(),
                                muted: *muted,
                            },
                        );
                    }
                    PlayerTileEvent::Toast(level, message) => {
                        workspace.push_toast(*level, message.clone(), cx);
                    }
                    PlayerTileEvent::HeaderPressed(login, position) => {
                        workspace.begin_player_tile_drag(login.clone(), *position);
                    }
                },
            )
            .detach();
            self.player_tiles.insert(instance.login, tile);
        }

        self.sync_player_visibility(cx);
    }

    fn is_popout_open(&self, login: &str, cx: &App) -> bool {
        self.popout_windows
            .get(login)
            .is_some_and(|handle| cx.windows().contains(handle))
    }

    pub(super) fn sync_player_visibility(&mut self, cx: &mut Context<Self>) {
        let player_cfg = self.config(cx).player.clone();
        if player_cfg.mode == PlayerMode::Classic && self.watch.instances.len() > 1 {
            self.watch = watch_reduce(
                &self.watch,
                WatchAction::Collapse {
                    login: self.watch.focused_login.clone(),
                },
            );
            let active_logins = self.watch.logins();
            let stale: Vec<String> = self
                .player_tiles
                .keys()
                .filter(|login| !active_logins.contains(login))
                .cloned()
                .collect();
            for login in stale {
                if let Some(tile) = self.player_tiles.remove(&login) {
                    tile.update(cx, |tile, cx| tile.shutdown(cx));
                }
                if let Some(handle) = self.popout_windows.remove(&login) {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            }
        }

        let open_popouts: Vec<String> = self
            .popout_windows
            .iter()
            .filter(|(_, handle)| cx.windows().contains(handle))
            .map(|(login, _)| login.clone())
            .collect();
        self.popout_windows
            .retain(|login, _| open_popouts.contains(login));

        let multi = player_cfg.mode == PlayerMode::Multi;
        let show_headers = multi && self.watch.instances.len() > 1;
        let view_active = self.watch.view_active;
        let focused = self.watch.focused_login.clone();

        for (login, tile) in &self.player_tiles {
            let popped = open_popouts.contains(login);
            let visible_in_workspace = if !view_active {
                false
            } else if multi {
                !popped
            } else {
                focused.as_deref() == Some(login.as_str()) && !popped
            };
            let visible = popped || visible_in_workspace;
            let is_focused = popped || focused.as_deref() == Some(login.as_str());
            let should_pause_hidden = !visible && !player_cfg.background_playback_enabled;

            tile.update(cx, |tile, cx| {
                tile.set_popout(popped, cx);
                tile.set_show_header(show_headers && !popped, cx);
                tile.set_visible(visible, cx);
                tile.set_focused_tile(is_focused, cx);
                tile.set_hidden_pause(should_pause_hidden, cx);
                tile.apply_prefs(cx);
            });
        }
    }

    pub(super) fn render_player_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        self.sync_player_tiles(window, cx);
        self.player_geometry.borrow_mut().panes.clear();
        self.player_geometry.borrow_mut().containers.clear();

        let logins = self.watch.logins();
        let chat_login = self
            .watch
            .chat_login
            .clone()
            .or_else(|| logins.first().cloned())
            .unwrap_or_default();

        self.update_title(&logins, window, cx);
        if chat_login.is_empty() {
            self.sync_visible_rooms(&[], cx);
            return div().size_full().into_any_element();
        }
        self.sync_visible_rooms(std::slice::from_ref(&chat_login), cx);

        let player_cfg = self.config(cx).player.clone();
        let percent = self
            .player_split_drag
            .as_ref()
            .map_or(player_cfg.desktop_size_percent, |drag| drag.preview_percent)
            .clamp(PLAYER_DESKTOP_SIZE_MIN, PLAYER_DESKTOP_SIZE_MAX);

        let single_stream = logins.len() == 1;
        let show_details = !player_cfg.hide_stream_info_enabled
            && (player_cfg.mode != PlayerMode::Multi || single_stream);

        let video_section = if player_cfg.mode == PlayerMode::Multi {
            let layout = normalize_split_layout(self.watch.layout.as_ref(), &logins);
            let grid = match layout {
                Some(node) => self.render_player_node(&node, Vec::new(), cx),
                None => div().size_full().bg(gpui_kit::black()).into_any_element(),
            };
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(div().flex_1().min_w_0().min_h_0().child(grid))
                .when(show_details, |this| {
                    let details_login = logins.first().cloned().unwrap_or_default();
                    this.child(render_player_details(
                        &details_login,
                        self.session.read(cx),
                        cx,
                    ))
                })
                .into_any_element()
        } else {
            let focused_login = self
                .watch
                .focused_login
                .clone()
                .or_else(|| logins.first().cloned())
                .unwrap_or_default();
            let content = self.render_player_tile_slot(&focused_login, cx);
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(div().flex_1().min_w_0().min_h_0().child(content))
                .when(show_details, |this| {
                    this.child(render_player_details(
                        &focused_login,
                        self.session.read(cx),
                        cx,
                    ))
                })
                .into_any_element()
        };

        let chat_switcher =
            (logins.len() > 1).then(|| self.render_chat_switcher(&logins, &chat_login, cx));
        let chat_pane = self.pane(&chat_login, false, window, cx);
        let chat_section = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(chat_switcher)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .children(chat_pane),
            );

        let area_bounds = self.player_area_bounds.clone();
        let active_drag = self.player_split_drag.is_some();
        let half = (DIVIDER_HIT_AREA - px(1.)) / 2.;
        let divider = div()
            .relative()
            .flex_shrink_0()
            .w_px()
            .h_full()
            .bg(palette.border)
            .child(deferred(
                div()
                    .id("player-chat-divider")
                    .group("player-chat-divider-group")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(-half)
                    .w(DIVIDER_HIT_AREA)
                    .cursor_col_resize()
                    .flex()
                    .items_center()
                    .justify_center()
                    .block_mouse_except_scroll()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                workspace.update_config(cx, |config| {
                                    let mut next = config.clone();
                                    next.player.desktop_size_percent =
                                        peepochat_config::PLAYER_DESKTOP_SIZE_DEFAULT;
                                    next
                                });
                                return;
                            }
                            workspace.player_split_drag = Some(PlayerSplitResize {
                                start_x: event.position.x,
                                start_percent: percent,
                                preview_percent: percent,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w_px()
                            .h_full()
                            .bg(if active_drag {
                                palette.primary.opacity(0.6)
                            } else {
                                palette.border
                            })
                            .group_hover("player-chat-divider-group", move |style| {
                                style.bg(palette.primary.opacity(0.6))
                            }),
                    ),
            ));

        div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, _| area_bounds.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex_basis(relative((percent / 100.0) as f32))
                    .flex_grow(percent as f32)
                    .flex_shrink(1.)
                    .child(video_section),
            )
            .child(divider)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex_basis(relative(((100.0 - percent) / 100.0) as f32))
                    .flex_grow((100.0 - percent) as f32)
                    .flex_shrink(1.)
                    .child(chat_section),
            )
            .into_any_element()
    }

    fn render_chat_switcher(
        &self,
        logins: &[String],
        selected: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let config = self.config(cx);

        let chips: Vec<AnyElement> = logins
            .iter()
            .map(|login| {
                let is_selected = login == selected;
                let channel = config.twitch.channels.iter().find(|c| &c.login == login);
                let label = channel
                    .and_then(|c| c.display_name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| login.clone());
                let profile = channel.and_then(|c| c.profile_image_url.clone());
                let target = login.clone();
                surface(ElementId::Name(format!("player-chat-tab-{login}").into()))
                    .colors(
                        if is_selected {
                            palette.primary.opacity(0.18)
                        } else {
                            gpui_kit::transparent_black()
                        },
                        palette.accent,
                    )
                    .foreground(
                        if is_selected {
                            palette.foreground
                        } else {
                            palette.muted_foreground
                        },
                        palette.foreground,
                    )
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .tw_rounded_md()
                    .cursor_pointer()
                    .tw_text_xs()
                    .font_weight(if is_selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .on_click(cx.listener(move |workspace, _, _, cx| {
                        workspace.watch = watch_reduce(
                            &workspace.watch,
                            WatchAction::SetChat {
                                login: target.clone(),
                            },
                        );
                        cx.notify();
                    }))
                    .child(channel_avatar(login, profile.as_deref(), px(16.), cx))
                    .child(div().max_w(px(96.)).truncate().child(label))
                    .into_any_element()
            })
            .collect();

        div()
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.sidebar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(chips),
            )
            .child(
                surface("player-close-all")
                    .colors(gpui_kit::transparent_black(), palette.accent)
                    .foreground(palette.muted_foreground, palette.foreground)
                    .size(px(24.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .tw_rounded_md()
                    .cursor_pointer()
                    .app_tooltip(Tooltip::text("Close all streams"))
                    .on_click(cx.listener(|workspace, _, _, cx| {
                        workspace.close_all_players(cx);
                    }))
                    .child(lucide("x").size(px(14.))),
            )
            .into_any_element()
    }

    fn render_player_node(
        &self,
        node: &ChatSplitLayoutNode,
        path: Vec<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (direction, children) = match node {
            ChatSplitLayoutNode::Pane { channel } => {
                return self.render_player_tile_frame(channel, cx);
            }
            ChatSplitLayoutNode::Split {
                direction,
                children,
            } => (*direction, children),
        };
        let row = direction == SplitLayoutDirection::Row;
        let sizes: Vec<f64> = match self
            .player_tile_resize
            .as_ref()
            .filter(|resize| resize.path == path)
        {
            Some(resize) => resize.preview.clone(),
            None => children.iter().map(|c| c.size).collect(),
        };
        let geometry = self.player_geometry.clone();
        let key = path_key(&path);
        let mut container = div()
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(!row, |this| this.flex_col())
            .child(
                canvas(
                    move |bounds, _, _| {
                        geometry.borrow_mut().containers.insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        for (index, child) in children.iter().enumerate() {
            let size = sizes.get(index).copied().unwrap_or(child.size);
            let mut child_path = path.clone();
            child_path.push(index);
            let content = self.render_player_node(&child.node, child_path, cx);
            container = container.child(
                div()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex_basis(relative((size / 100.) as f32))
                    .flex_grow(size as f32)
                    .flex_shrink(1.)
                    .child(content),
            );
            if index + 1 < children.len() {
                container =
                    container.child(self.render_player_separator(&path, index, row, &sizes, cx));
            }
        }
        container.into_any_element()
    }

    fn render_player_separator(
        &self,
        path: &[usize],
        index: usize,
        row: bool,
        sizes: &[f64],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let id = SharedString::from(format!("player-sep-{}-{index}", path_key(path)));
        let group = SharedString::from(format!("{id}-group"));
        let active = self
            .player_tile_resize
            .as_ref()
            .is_some_and(|r| r.path == path && r.index == index);
        let path_vec = path.to_vec();
        let start_sizes = sizes.to_vec();
        let count = sizes.len();
        let half = (DIVIDER_HIT_AREA - px(1.)) / 2.;
        let hit_area = div()
            .id(id)
            .group(group.clone())
            .absolute()
            .when(row, |this| {
                this.top_0()
                    .bottom_0()
                    .left(-half)
                    .w(DIVIDER_HIT_AREA)
                    .cursor_col_resize()
            })
            .when(!row, |this| {
                this.left_0()
                    .right_0()
                    .top(-half)
                    .h(DIVIDER_HIT_AREA)
                    .cursor_row_resize()
            })
            .flex()
            .items_center()
            .justify_center()
            .when(!row, |this| this.flex_col())
            .block_mouse_except_scroll()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        let even = vec![100.0 / count as f64; count];
                        workspace.watch = watch_reduce(
                            &workspace.watch,
                            WatchAction::Resize {
                                path: path_vec.clone(),
                                sizes: even,
                            },
                        );
                        cx.notify();
                        return;
                    }
                    workspace.player_tile_resize = Some(PlayerTileResize {
                        path: path_vec.clone(),
                        index,
                        row,
                        start: if row {
                            event.position.x
                        } else {
                            event.position.y
                        },
                        start_sizes: start_sizes.clone(),
                        preview: start_sizes.clone(),
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .when(row, |this| this.w_px().h_full())
                    .when(!row, |this| this.h_px().w_full())
                    .bg(if active {
                        palette.primary.opacity(0.6)
                    } else {
                        palette.border
                    })
                    .group_hover(group, move |style| style.bg(palette.primary.opacity(0.6))),
            );
        div()
            .relative()
            .flex_shrink_0()
            .bg(palette.border)
            .when(row, |this| this.w_px().h_full())
            .when(!row, |this| this.h_px().w_full())
            .child(deferred(hit_area))
            .into_any_element()
    }

    fn render_player_tile_frame(&self, login: &str, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let geometry = self.player_geometry.clone();
        let key = login.to_owned();
        let drag = self.player_tile_drag.as_ref().filter(|d| d.active);
        let is_source = drag.is_some_and(|d| d.source == login);
        let edge = drag
            .and_then(|d| d.target.as_ref())
            .filter(|(target, _)| target == login)
            .map(|(_, edge)| *edge);
        let indicator = edge.map(|edge| {
            let bar = div()
                .absolute()
                .tw_rounded_sm()
                .bg(palette.primary.opacity(0.6));
            match edge {
                SplitLayoutEdge::Top => bar.top_0().left_0().right_0().h_1(),
                SplitLayoutEdge::Right => bar.top_0().right_0().bottom_0().w_1(),
                SplitLayoutEdge::Bottom => bar.left_0().right_0().bottom_0().h_1(),
                SplitLayoutEdge::Left => bar.top_0().left_0().bottom_0().w_1(),
            }
        });

        div()
            .relative()
            .flex()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(is_source, |this| this.opacity(0.5))
            .child(
                canvas(
                    move |bounds, _, _| {
                        geometry.borrow_mut().panes.insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.render_player_tile_slot(login, cx))
            .children(indicator)
            .into_any_element()
    }

    fn render_player_tile_slot(&self, login: &str, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        if self.is_popout_open(login, cx) {
            let focus_login = login.to_owned();
            return div()
                .size_full()
                .bg(gpui_kit::black())
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    lucide("picture-in-picture-2")
                        .size(px(24.))
                        .text_color(palette.muted_foreground),
                )
                .child(
                    div()
                        .tw_text_sm()
                        .text_color(gpui_kit::white().opacity(0.8))
                        .child(format!("{login} is playing in a pop-out window")),
                )
                .child(
                    surface(ElementId::Name(format!("focus-popout-{login}").into()))
                        .colors(palette.secondary, palette.accent)
                        .foreground(palette.foreground, palette.foreground)
                        .px_3()
                        .py_1()
                        .tw_rounded_md()
                        .tw_text_xs()
                        .cursor_pointer()
                        .on_click(cx.listener(move |workspace, _, _, cx| {
                            if let Some(handle) = workspace.popout_windows.get(&focus_login) {
                                let _ = handle.update(cx, |_, window, _| window.activate_window());
                            }
                        }))
                        .child("Bring window to front"),
                )
                .into_any_element();
        }
        match self.player_tiles.get(login) {
            Some(tile) => div()
                .size_full()
                .flex()
                .child(tile.clone())
                .into_any_element(),
            None => div().size_full().bg(gpui_kit::black()).into_any_element(),
        }
    }

    fn begin_player_tile_drag(&mut self, login: String, position: Point<Pixels>) {
        if self.watch.instances.len() <= 1 {
            return;
        }
        self.player_tile_drag = Some(PlayerTileDrag {
            source: login,
            origin: position,
            position,
            active: false,
            target: None,
        });
    }

    pub(super) fn update_player_interactions(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(resize) = self.player_split_drag.as_mut() {
            if let Some(bounds) = self.player_area_bounds.get()
                && bounds.size.width > px(0.)
            {
                let delta = f64::from((position.x - resize.start_x) / bounds.size.width) * 100.0;
                let next = (resize.start_percent + delta)
                    .clamp(PLAYER_DESKTOP_SIZE_MIN, PLAYER_DESKTOP_SIZE_MAX);
                if (next - resize.preview_percent).abs() > 0.05 {
                    resize.preview_percent = next;
                    cx.notify();
                }
            }
            return true;
        }
        if let Some(resize) = self.player_tile_resize.as_mut() {
            if let Some(bounds) = self
                .player_geometry
                .borrow()
                .containers
                .get(&path_key(&resize.path))
                .copied()
            {
                let axis = if resize.row {
                    bounds.size.width
                } else {
                    bounds.size.height
                };
                if axis > px(0.) && resize.index + 1 < resize.start_sizes.len() {
                    let coord = if resize.row { position.x } else { position.y };
                    let delta = f64::from((coord - resize.start) / axis) * 100.0;
                    let mut next = resize.start_sizes.clone();
                    next[resize.index] += delta;
                    next[resize.index + 1] -= delta;
                    let next = clamp_adjacent_split_sizes(&next, resize.index, MIN_CHILD_SIZE);
                    if next != resize.preview {
                        resize.preview = next;
                        cx.notify();
                    }
                }
            }
            return true;
        }
        if let Some(drag) = self.player_tile_drag.as_mut() {
            drag.position = position;
            if !drag.active {
                let dx = f32::from(position.x - drag.origin.x);
                let dy = f32::from(position.y - drag.origin.y);
                if dx.hypot(dy) < DRAG_ACTIVATION_DISTANCE {
                    return true;
                }
                drag.active = true;
            }
            let geometry = self.player_geometry.borrow();
            let target = geometry
                .panes
                .iter()
                .find(|(_, bounds)| bounds.contains(&position))
                .or_else(|| {
                    geometry.panes.iter().min_by(|a, b| {
                        distance_to_bounds(position, *a.1)
                            .total_cmp(&distance_to_bounds(position, *b.1))
                    })
                })
                .map(|(login, bounds)| (login.clone(), drop_edge(position, *bounds)));
            drag.target = target.filter(|(login, _)| *login != drag.source);
            drop(geometry);
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn finish_player_interactions(&mut self, cx: &mut Context<Self>) {
        if let Some(resize) = self.player_split_drag.take() {
            if (resize.preview_percent - resize.start_percent).abs() > 0.05 {
                let percent = (resize.preview_percent * 10.0).round() / 10.0;
                self.update_config(cx, |config| {
                    let mut next = config.clone();
                    next.player.desktop_size_percent = percent;
                    next
                });
            }
            cx.notify();
        }
        if let Some(resize) = self.player_tile_resize.take() {
            if resize.preview != resize.start_sizes {
                self.watch = watch_reduce(
                    &self.watch,
                    WatchAction::Resize {
                        path: resize.path,
                        sizes: resize.preview,
                    },
                );
            }
            cx.notify();
        }
        if let Some(drag) = self.player_tile_drag.take() {
            if drag.active
                && let Some((target, edge)) = drag.target
            {
                self.watch = watch_reduce(
                    &self.watch,
                    WatchAction::Move {
                        source_login: drag.source,
                        target_login: target,
                        edge,
                    },
                );
            }
            cx.notify();
        }
    }

    pub(super) fn active_player_cursor(&self) -> Option<gpui_kit::CursorStyle> {
        if self.player_split_drag.is_some() {
            return Some(gpui_kit::CursorStyle::ResizeLeftRight);
        }
        if let Some(resize) = &self.player_tile_resize {
            return Some(if resize.row {
                gpui_kit::CursorStyle::ResizeLeftRight
            } else {
                gpui_kit::CursorStyle::ResizeUpDown
            });
        }
        if self.player_tile_drag.as_ref().is_some_and(|d| d.active) {
            return Some(gpui_kit::CursorStyle::ClosedHand);
        }
        None
    }

    pub(super) fn has_active_player_interaction(&self) -> bool {
        self.player_split_drag.is_some()
            || self.player_tile_resize.is_some()
            || self.player_tile_drag.is_some()
    }
}
