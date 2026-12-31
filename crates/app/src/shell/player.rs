use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, ElementId, Entity, Focusable,
    Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, WindowId, canvas,
    deferred, div, prelude::FluentBuilder, px, relative,
};
use peepochat_config::split_layout::{
    ChatSplitLayoutNode, MIN_CHILD_SIZE, SplitLayoutDirection, SplitLayoutEdge,
    clamp_adjacent_split_sizes, normalize_split_layout,
};
use peepochat_config::{
    PLAYER_CHAT_MIN_WIDTH_PX, PLAYER_DESKTOP_SIZE_MAX, PLAYER_DESKTOP_SIZE_MIN, PlayerMode,
    PlayerMultiAudio,
};
use peepochat_model::normalize_login;

use crate::background;
use crate::chat::pane::PlayerPaneHeader;
use crate::chat::row::lucide;
use crate::player::popout::{popout_options, popout_title};
use crate::player::{
    PlayerDetails, PlayerTile, PlayerTileEvent, PopoutPlayerWindow, StreamPopouts, WatchAction,
    WatchState, watch_reduce,
};
use crate::theme::ActivePalette;
use crate::ui::button::surface;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui_state::UiPrefs;

use super::{Workspace, sidebar::SIDEBAR_WIDTH};

const DIVIDER_HIT_AREA: Pixels = px(11.);
const DRAG_ACTIVATION_DISTANCE: f32 = 8.;
const PLAYER_VERTICAL_BREAKPOINT_PX: f64 = 700.0;
const PLAYER_MIN_VERTICAL_HEIGHT_PX: f32 = 180.0;
const PLAYER_MAX_VERTICAL_HEIGHT_RATIO: f32 = 0.55;
const MULTI_HEADER_HEIGHT_PX: f32 = 36.0;

pub(crate) fn get_player_max_percent(container_width: f64) -> f64 {
    if !container_width.is_finite() || container_width <= 0.0 {
        return PLAYER_DESKTOP_SIZE_MAX;
    }
    (((container_width - f64::from(PLAYER_CHAT_MIN_WIDTH_PX)) / container_width) * 100.0)
        .clamp(0.0, PLAYER_DESKTOP_SIZE_MAX)
}

pub(crate) fn clamp_player_percent(percent: f64, container_width: f64) -> f64 {
    let normalized = if percent.is_finite() {
        percent
    } else {
        PLAYER_DESKTOP_SIZE_MIN
    };
    normalized.clamp(0.0, get_player_max_percent(container_width))
}

pub(crate) fn get_persisted_player_percent(percent: f64, container_width: f64) -> Option<f64> {
    let max = get_player_max_percent(container_width).floor();
    if max < PLAYER_DESKTOP_SIZE_MIN {
        return None;
    }
    Some(
        percent
            .round()
            .clamp(PLAYER_DESKTOP_SIZE_MIN, PLAYER_DESKTOP_SIZE_MAX.min(max)),
    )
}

pub(crate) fn should_use_vertical_layout(container_width: f64) -> bool {
    container_width.is_finite()
        && container_width > 0.0
        && container_width < PLAYER_VERTICAL_BREAKPOINT_PX
}

struct DetachedPlayers {
    watch: WatchState,
    popouts: Vec<(String, AnyWindowHandle, WeakEntity<PlayerTile>)>,
}

impl Global for DetachedPlayers {}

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
        if self.open_stream_popout(&login, window, cx) {
            self.close_menu(cx);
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

    pub fn watch_channel(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_player(login, window, cx);
        if self.watch.is_watching(login) {
            window.activate_window();
        }
    }

    pub fn open_split_players(
        &mut self,
        logins: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let player_cfg = self.config(cx).player.clone();
        let mut docked = false;
        for login in logins {
            let normalized = normalize_login(login);
            if normalized.is_empty() || self.open_stream_popout(&normalized, window, cx) {
                continue;
            }
            docked = true;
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
        if docked {
            self.sync_player_tiles(window, cx);
            cx.notify();
        }
    }

    pub fn is_watching(&self, login: &str, cx: &App) -> bool {
        self.watch.is_watching(login) || StreamPopouts::contains(login, cx)
    }

    fn open_stream_popout(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if StreamPopouts::contains(login, cx) {
            StreamPopouts::activate(login, cx);
            return true;
        }
        if !UiPrefs::state(cx).player.open_in_popout || self.watch.is_watching(login) {
            return false;
        }
        self.launch_stream_popout(login, window, cx);
        true
    }

    fn launch_stream_popout(&self, login: &str, window: &Window, cx: &mut Context<Self>) {
        let muted = match self.config(cx).player.multi_audio {
            PlayerMultiAudio::All => false,
            PlayerMultiAudio::Muted => true,
            PlayerMultiAudio::First => StreamPopouts::count(cx) > 0 || !self.watch.is_empty(),
        };
        StreamPopouts::open(login.to_owned(), self.session.clone(), muted, window, cx);
    }

    pub(super) fn pop_out_stream(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let login = normalize_login(login);
        if login.is_empty() {
            return;
        }
        if self.watch.is_watching(&login) {
            self.popout_player(&login, window, cx);
        } else if StreamPopouts::contains(&login, cx) {
            StreamPopouts::activate(&login, cx);
        } else {
            self.launch_stream_popout(&login, window, cx);
        }
    }

    pub(super) fn target_stream(&self, window: &Window, cx: &App) -> Option<String> {
        self.target_pane(window, cx)
            .map(|pane| pane.read(cx).login().to_owned())
            .or_else(|| {
                self.watch
                    .view_active
                    .then(|| self.watch.focused_login.clone())
                    .flatten()
            })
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
        if self.watch.is_empty() {
            self.theater_mode = false;
            self.player_chat_hidden = false;
        }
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
        self.theater_mode = false;
        self.player_chat_hidden = false;
        self.player_details = None;
        for (_, tile) in self.player_tiles.drain() {
            tile.update(cx, |tile, cx| tile.shutdown(cx));
        }
        for (_, handle) in self.popout_windows.drain() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub fn toggle_theater_mode(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_empty() {
            return;
        }
        self.theater_mode = !self.theater_mode;
        self.sync_player_visibility(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn player_tile(&self, login: &str) -> Option<Entity<PlayerTile>> {
        self.player_tiles.get(login).cloned()
    }

    pub fn toggle_player_chat(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.player_chat_hidden = !self.player_chat_hidden;
        self.player_split_drag = None;
        if self.player_chat_hidden
            && let Some(tile) = self.player_tiles.get(login)
        {
            let focus = tile.focus_handle(cx);
            window.focus(&focus, cx);
        }
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub(super) fn fullscreen_login(&self) -> Option<&str> {
        self.fullscreen_login
            .as_deref()
            .filter(|_| self.player_fullscreen.is_active())
    }

    pub fn toggle_player_fullscreen(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.player_fullscreen.is_active() {
            self.player_fullscreen.leave(window, cx);
        } else if let Some(tile) = self.player_tiles.get(login) {
            let focus = tile.focus_handle(cx);
            self.player_fullscreen.enter(&focus, window, cx);
            self.fullscreen_login = Some(login.to_owned());
            self.watch.focused_login = Some(login.to_owned());
            self.player_split_drag = None;
            self.player_tile_resize = None;
            self.player_tile_drag = None;
            self.close_menu(cx);
        }
        self.sync_player_visibility(cx);
        cx.notify();
    }

    pub(super) fn sync_player_fullscreen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.player_fullscreen.sync(window, cx);
        let login = self.fullscreen_login().map(str::to_owned)?;
        let docked = self.watch.view_active
            && self.player_tiles.contains_key(&login)
            && !self.is_popout_open(&login, cx)
            && (self.config(cx).player.mode == PlayerMode::Multi
                || self.watch.focused_login.as_deref() == Some(login.as_str()));
        if !docked {
            self.player_fullscreen.leave(window, cx);
            return None;
        }
        Some(login)
    }

    pub(super) fn render_fullscreen_player(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_player_tiles(window, cx);
        self.player_details = None;
        self.update_title(&self.watch.logins(), window, cx);
        self.sync_visible_rooms(&[], cx);
        if let Some(tile) = self.player_tiles.get(login)
            && self.dialog.is_none()
            && self.menu.get().is_none()
        {
            let focus = tile.focus_handle(cx);
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        }
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(gpui_kit::black())
            .child(self.render_player_tile_slot(login, cx))
            .into_any_element()
    }

    pub(super) fn can_toggle_theater(&self) -> bool {
        self.watch.view_active && !self.watch.is_empty()
    }

    pub(crate) fn is_theater_active(&self) -> bool {
        self.theater_mode && self.can_toggle_theater()
    }

    pub(super) fn player_chat_login(&self, cx: &App) -> Option<String> {
        if !self.watch.view_active {
            return None;
        }
        let selected = if self.config(cx).player.mode == PlayerMode::Multi {
            &self.watch.chat_login
        } else {
            &self.watch.focused_login
        };
        selected
            .clone()
            .or_else(|| self.watch.logins().into_iter().next())
    }

    pub(super) fn search_logins(&self, cx: &App) -> Vec<String> {
        match self.player_chat_login(cx) {
            Some(login) => vec![login],
            None => super::hotkeys::visible_logins(self.config(cx)),
        }
    }

    fn sync_watched_channels(&mut self, cx: &mut Context<Self>) {
        let logins = self.watch.logins();
        self.session
            .update(cx, |session, cx| session.set_watched_channels(&logins, cx));
        self.prune_panes(cx);
    }

    pub(super) fn displayed_logins(&self, cx: &App) -> Vec<String> {
        if !self.watch.view_active || self.watch.is_empty() {
            return super::hotkeys::visible_logins(self.config(cx));
        }
        if self.player_chat_hidden || self.fullscreen_login().is_some() {
            return Vec::new();
        }
        self.player_chat_login(cx).into_iter().collect()
    }

    pub(super) fn player_window_closed(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if self
            .popout_windows
            .values()
            .any(|handle| handle.window_id() == id)
        {
            self.popout_windows
                .retain(|_, handle| handle.window_id() != id);
            self.sync_player_visibility(cx);
            cx.notify();
        }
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
        if self.fullscreen_login() == Some(login.as_str()) {
            self.player_fullscreen.leave(window, cx);
        }
        if !self.opening_popouts.insert(login.clone()) {
            return;
        }
        let opened_tile = tile.entity_id();
        let title = popout_title(&login);
        let options = popout_options(window, self.popout_windows.len(), cx);
        let login_key = login.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| PopoutPlayerWindow::new(title, tile, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            let registered = this.update(cx, |workspace, cx| {
                workspace.opening_popouts.remove(&login_key);
                let (handle, _) = opened.as_ref().ok()?;
                let current = workspace.player_tiles.get(&login_key)?;
                if current.entity_id() != opened_tile {
                    return None;
                }
                workspace.popout_windows.insert(login_key, *handle);
                workspace.sync_player_visibility(cx);
                cx.notify();
                Some(())
            });
            match opened {
                Ok((handle, _)) if !matches!(registered, Ok(Some(()))) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "failed to open a player popout"),
            }
        })
        .detach();
    }

    fn return_popout(&mut self, login: &str, cx: &mut Context<Self>) {
        let Some(handle) = self.popout_windows.remove(login) else {
            return;
        };
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        self.sync_player_visibility(cx);
        cx.notify();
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
            Self::subscribe_player_tile(&tile, window, cx);
            self.player_tiles.insert(instance.login, tile);
        }

        self.sync_player_visibility(cx);
    }

    fn subscribe_player_tile(
        tile: &Entity<PlayerTile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            tile,
            window,
            |workspace, tile, event: &PlayerTileEvent, window, cx| match event {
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
                PlayerTileEvent::HeaderPressed(login, position) => {
                    workspace.begin_player_tile_drag(login.clone(), *position);
                }
                PlayerTileEvent::ToggleTheater => {
                    if workspace.player_fullscreen.is_active() {
                        workspace.player_fullscreen.leave(window, cx);
                        if workspace.theater_mode {
                            cx.notify();
                            return;
                        }
                    }
                    workspace.toggle_theater_mode(cx);
                }
                PlayerTileEvent::ToggleChat(login) => {
                    workspace.toggle_player_chat(login, window, cx);
                }
                PlayerTileEvent::ToggleFullscreen(login) => {
                    if !tile.read(cx).is_popout() {
                        workspace.toggle_player_fullscreen(login, window, cx);
                    }
                }
            },
        )
        .detach();
    }

    pub(super) fn detach_popouts(&mut self, cx: &mut App) {
        if !background::stays_open(cx) {
            return;
        }
        let mut watch = self.watch.clone();
        let mut popouts = Vec::new();
        for login in watch.logins() {
            let handle = self
                .popout_windows
                .get(&login)
                .copied()
                .filter(|handle| cx.windows().contains(handle));
            match (handle, self.player_tiles.get(&login)) {
                (Some(handle), Some(tile)) => {
                    let session = self.session.clone();
                    let released = login.clone();
                    cx.observe_release(tile, move |_, cx| {
                        if cx.has_global::<DetachedPlayers>() {
                            session.update(cx, |session, cx| {
                                session.release_watched_channel(&released, cx)
                            });
                        }
                    })
                    .detach();
                    popouts.push((login, handle, tile.downgrade()));
                }
                _ => watch = watch_reduce(&watch, WatchAction::Close { login }),
            }
        }
        let logins = watch.logins();
        self.session
            .update(cx, |session, cx| session.set_watched_channels(&logins, cx));
        if !popouts.is_empty() {
            cx.set_global(DetachedPlayers { watch, popouts });
        }
    }

    pub(super) fn adopt_popouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<DetachedPlayers>() {
            return;
        }
        let DetachedPlayers { mut watch, popouts } = cx.remove_global::<DetachedPlayers>();
        for (login, handle, tile) in popouts {
            let Some(tile) = tile.upgrade().filter(|_| cx.windows().contains(&handle)) else {
                watch = watch_reduce(&watch, WatchAction::Close { login });
                continue;
            };
            let muted = tile.read(cx).is_muted();
            watch = watch_reduce(
                &watch,
                WatchAction::ReportMuted {
                    login: login.clone(),
                    muted,
                },
            );
            Self::subscribe_player_tile(&tile, window, cx);
            self.player_tiles.insert(login.clone(), tile);
            self.popout_windows.insert(login, handle);
        }
        self.watch = watch;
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

        self.sync_watched_channels(cx);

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
        if !view_active {
            self.player_details = None;
        }
        let focused = self.watch.focused_login.clone();
        let fullscreen = self.fullscreen_login().map(str::to_owned);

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
            let is_fullscreen = fullscreen.as_deref() == Some(login.as_str());
            let covered = !popped && fullscreen.is_some() && !is_fullscreen;
            let is_focused = popped || focused.as_deref() == Some(login.as_str());
            let should_pause_hidden = !visible && !player_cfg.background_playback_enabled;

            let theater_mode = self.theater_mode;
            let chat_hidden = self.player_chat_hidden;
            tile.update(cx, |tile, cx| {
                tile.set_popout(popped, cx);
                tile.set_theater_mode(theater_mode, cx);
                tile.set_chat_hidden(chat_hidden, cx);
                tile.set_show_header(show_headers && !popped, cx);
                if !popped {
                    tile.set_fullscreen(is_fullscreen, cx);
                }
                tile.set_visible(visible && !covered, cx);
                tile.set_focused_tile(is_focused, cx);
                tile.set_hidden_pause(should_pause_hidden, cx);
                tile.apply_prefs(cx);
            });
        }
    }

    fn sync_player_details(
        &mut self,
        login: Option<&String>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PlayerDetails>> {
        self.player_details = login.map(|login| match self.player_details.take() {
            Some(details) if details.read(cx).login() == login => details,
            _ => {
                let session = self.session.clone();
                cx.new(|cx| PlayerDetails::new(login.clone(), session, cx))
            }
        });
        self.player_details.clone()
    }

    pub fn switch_player_chat(&mut self, login: &str, cx: &mut Context<Self>) {
        self.watch = watch_reduce(
            &self.watch,
            WatchAction::SetChat {
                login: normalize_login(login),
            },
        );
        cx.notify();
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
        let chat_login = self.player_chat_login(cx).unwrap_or_default();

        self.update_title(&logins, window, cx);
        if chat_login.is_empty() {
            self.sync_visible_rooms(&[], cx);
            return div().size_full().into_any_element();
        }
        if self.player_chat_hidden {
            self.sync_visible_rooms(&[], cx);
        } else {
            self.sync_visible_rooms(std::slice::from_ref(&chat_login), cx);
        }

        let viewport = window.viewport_size();
        let sidebar_width = if self.sidebar_visible && !self.is_theater_active() {
            f32::from(SIDEBAR_WIDTH)
        } else {
            0.0
        };
        let available_width = (f32::from(viewport.width) - sidebar_width).max(0.0);
        let available_height = (f32::from(viewport.height) - 36.0).max(0.0);
        let vertical = should_use_vertical_layout(f64::from(available_width));
        if vertical && self.player_split_drag.is_some() {
            self.player_split_drag = None;
        }

        let player_cfg = self.config(cx).player.clone();
        let single_stream = logins.len() == 1;
        let show_details = !vertical
            && !self.theater_mode
            && (player_cfg.mode != PlayerMode::Multi || single_stream);

        let focused_login = if player_cfg.mode == PlayerMode::Multi {
            None
        } else {
            self.watch.focused_login.clone()
        }
        .or_else(|| logins.first().cloned())
        .unwrap_or_default();
        let details = self.sync_player_details(show_details.then_some(&focused_login), cx);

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
                .children(details)
                .into_any_element()
        } else {
            let content = self.render_player_tile_slot(&focused_login, cx);
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(div().flex_1().min_w_0().min_h_0().child(content))
                .children(details)
                .into_any_element()
        };

        if self.player_chat_hidden {
            return div()
                .size_full()
                .flex()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(video_section)
                .into_any_element();
        }

        let player_header = PlayerPaneHeader {
            chat_switcher: if player_cfg.mode == PlayerMode::Multi && logins.len() >= 2 {
                logins.clone()
            } else {
                Vec::new()
            },
            can_watch: false,
            is_watching: true,
            close_player: player_cfg.mode != PlayerMode::Multi || single_stream,
        };
        let chat_pane = self.pane_with_header(&chat_login, false, player_header, window, cx);

        let area_bounds = self.player_area_bounds.clone();
        if vertical {
            let header_extra = if player_cfg.mode == PlayerMode::Multi && logins.len() > 1 {
                MULTI_HEADER_HEIGHT_PX
            } else {
                0.0
            };
            let max_height = (available_height * PLAYER_MAX_VERTICAL_HEIGHT_RATIO)
                .max(PLAYER_MIN_VERTICAL_HEIGHT_PX);
            let player_height = ((available_width * 9.0 / 16.0) + header_extra)
                .clamp(PLAYER_MIN_VERTICAL_HEIGHT_PX, max_height);
            return div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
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
                        .w_full()
                        .h(px(player_height))
                        .flex_shrink_0()
                        .flex()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(video_section),
                )
                .child(div().h_px().w_full().flex_shrink_0().bg(palette.border))
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .children(chat_pane),
                )
                .into_any_element();
        }

        let container_width = f64::from(available_width);
        let raw_percent = self
            .player_split_drag
            .as_ref()
            .map_or(player_cfg.desktop_size_percent, |drag| drag.preview_percent);
        let percent = clamp_player_percent(raw_percent, container_width);
        let can_resize = get_player_max_percent(container_width).floor() >= PLAYER_DESKTOP_SIZE_MIN;

        let active_drag = self.player_split_drag.is_some();
        let half = (DIVIDER_HIT_AREA - px(1.)) / 2.;
        let divider = can_resize.then(|| {
            div()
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
                                    let width = workspace
                                        .player_area_bounds
                                        .get()
                                        .map_or(container_width, |b| f64::from(b.size.width));
                                    if let Some(next_pct) =
                                        get_persisted_player_percent(PLAYER_DESKTOP_SIZE_MAX, width)
                                    {
                                        workspace.update_config(cx, |config| {
                                            let mut next = config.clone();
                                            next.player.desktop_size_percent = next_pct;
                                            next
                                        });
                                    }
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
                ))
        });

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
            .children(divider)
            .child(
                div()
                    .flex()
                    .min_w(px(PLAYER_CHAT_MIN_WIDTH_PX as f32))
                    .min_h_0()
                    .overflow_hidden()
                    .flex_basis(relative(((100.0 - percent) / 100.0) as f32))
                    .flex_grow((100.0 - percent) as f32)
                    .flex_shrink(1.)
                    .children(chat_pane),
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
            let return_login = login.to_owned();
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
                    surface(ElementId::Name(format!("return-popout-{login}").into()))
                        .colors(palette.secondary, palette.accent)
                        .foreground(palette.foreground, palette.foreground)
                        .px_3()
                        .py_1()
                        .tw_rounded_md()
                        .tw_text_xs()
                        .cursor_pointer()
                        .debug_selector(|| "return-popout".into())
                        .on_click(cx.listener(move |workspace, _, _, cx| {
                            workspace.return_popout(&return_login, cx);
                        }))
                        .child("Return to main window"),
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
                let width = f64::from(bounds.size.width);
                let delta = f64::from((position.x - resize.start_x) / bounds.size.width) * 100.0;
                let next = clamp_player_percent(resize.start_percent + delta, width);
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
                let width = self
                    .player_area_bounds
                    .get()
                    .map_or(0.0, |b| f64::from(b.size.width));
                if let Some(percent) = get_persisted_player_percent(resize.preview_percent, width) {
                    self.update_config(cx, |config| {
                        let mut next = config.clone();
                        next.player.desktop_size_percent = percent;
                        next
                    });
                }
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

#[cfg(test)]
mod tests {
    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::background::{main_workspace, tests::close_to_tray};
    use crate::images::ImageStore;
    use crate::session::Session;
    use crate::windows::tests::workspace;

    fn docked_workspace(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        AnyWindowHandle,
        Entity<Workspace>,
        Entity<Session>,
    ) {
        let opened = workspace(cx);
        cx.update(|cx| UiPrefs::update(cx, |state| state.player.open_in_popout = false));
        opened
    }

    #[gpui_kit::test]
    fn streams_open_in_popouts_that_own_their_playback(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = workspace(cx);
        close_to_tray(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.open_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        view.read_with(cx, |workspace, cx| {
            assert!(workspace.watch.is_empty());
            assert!(workspace.player_tiles.is_empty());
            assert!(workspace.is_watching("other", cx));
            assert_eq!(workspace.visible_panes, ["channel"]);
        });

        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_split_players(&["other".into(), "channel".into()], window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 3);

        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        for window in cx.windows() {
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(StreamPopouts::count(cx), 0);
            background::show(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            let workspace = main_workspace(cx).unwrap();
            assert!(!workspace.read(cx).is_watching("other", cx));
        });
    }

    #[gpui_kit::test]
    fn hiding_the_chat_leaves_only_the_player(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |workspace, _| {
            assert_eq!(workspace.visible_panes, ["other"]);
        });
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.toggle_player_chat("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |workspace, _| {
            assert!(workspace.visible_panes.is_empty());
            assert!(workspace.watch.view_active);
        });
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.jump_to_message("other", "missing", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |workspace, _| {
            assert_eq!(workspace.visible_panes, ["other"]);
        });
    }

    #[gpui_kit::test]
    fn video_frames_never_outgrow_their_area(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        tile.update(cx, |tile, cx| {
            tile.preview_frame(image::RgbaImage::new(1920, 1080), cx);
        });
        let mut window = VisualTestContext::from_window(main, cx);
        let mut check = |label: &str| {
            for (width, height) in [(2560., 1440.), (2560., 1000.), (1000., 1400.)] {
                window.simulate_resize(gpui_kit::size(px(width), px(height)));
                window.run_until_parked();
                let video = window.debug_bounds("player-video").unwrap();
                let frame = window.debug_bounds("player-frame").unwrap();
                assert_eq!(frame, video, "{label} at {width}x{height}");
            }
        };
        check("beside chat");
        view.update(cx, |workspace, cx| workspace.toggle_theater_mode(cx));
        check("theater");
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.toggle_player_chat("other", window, cx);
            })
        })
        .unwrap();
        check("theater without chat");
        view.update(cx, |workspace, cx| workspace.toggle_theater_mode(cx));
        check("chat hidden");
    }

    #[gpui_kit::test]
    fn clicking_the_video_never_pauses_and_double_clicking_goes_fullscreen(
        cx: &mut TestAppContext,
    ) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        let mut window = VisualTestContext::from_window(main, cx);
        let controls = window.debug_bounds("player-volume").unwrap();
        let video = Point::new(controls.right() + px(60.), controls.top() - px(80.));
        window.simulate_click(video, Modifiers::default());
        assert!(!tile.read_with(&window, |tile, _| tile.is_paused() || tile.is_fullscreen()));

        window.simulate_event(MouseDownEvent {
            position: video,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        window.run_until_parked();
        assert!(tile.read_with(&window, |tile, _| tile.is_fullscreen()));
        assert!(!tile.read_with(&window, |tile, _| tile.is_paused()));
        assert_eq!(window.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn popouts_outlive_the_main_window_and_rejoin_it(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        close_to_tray(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.update_config(cx, |config| {
                    let mut config = config.clone();
                    config.player.mode = PlayerMode::Multi;
                    config
                });
                workspace.open_player("channel", window, cx);
                workspace.open_player("other", window, cx);
                workspace.popout_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        let (tile, docked) = view.read_with(cx, |workspace, _| {
            (
                workspace.player_tiles["other"].downgrade(),
                workspace.player_tiles["channel"].downgrade(),
            )
        });
        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        let popout = cx.windows()[0];
        assert!(docked.upgrade().is_none());
        let muted = tile
            .update(cx, |tile, cx| {
                tile.toggle_muted(cx);
                tile.is_muted()
            })
            .unwrap();

        cx.update(background::show);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        cx.update(|cx| {
            let workspace = main_workspace(cx).unwrap();
            let workspace = workspace.read(cx);
            assert_eq!(workspace.watch.logins(), ["other"]);
            assert_eq!(workspace.watch.instances[0].muted, muted);
            assert_eq!(workspace.popout_windows["other"], popout);
            assert_eq!(
                workspace.player_tiles["other"].entity_id(),
                tile.entity_id()
            );
            assert_eq!(tile.upgrade().unwrap().read(cx).is_muted(), muted);
        });
    }

    #[gpui_kit::test]
    fn popouts_closed_from_the_tray_stop_playing(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        close_to_tray(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.popout_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| {
            workspace.player_tiles["other"].downgrade()
        });
        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.windows()[0]
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(tile.upgrade().is_none());

        cx.update(background::show);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            let workspace = main_workspace(cx).unwrap();
            assert!(workspace.read(cx).watch.is_empty());
        });
    }

    #[gpui_kit::test]
    fn temporary_chats_end_with_popouts_closed_from_the_tray(cx: &mut TestAppContext) {
        let (_dir, main, view, session) = docked_workspace(cx);
        close_to_tray(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("stranger", window, cx);
                workspace.popout_player("stranger", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let joined = |cx: &mut TestAppContext| {
            session.read_with(cx, |session, _| session.room("stranger").is_some())
        };
        assert!(joined(cx));
        cx.windows()[0]
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(!joined(cx));
    }

    #[gpui_kit::test]
    fn old_pings_from_temporary_chats_never_save_the_channel(cx: &mut TestAppContext) {
        let (_dir, main, view, session) = docked_workspace(cx);
        let before = session.read_with(cx, |session, _| session.config().clone());
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("stranger", window, cx);
                workspace.close_player("stranger", cx);
                workspace.open_notification("stranger", Some("ping"), window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        session.read_with(cx, |session, _| {
            assert_eq!(session.config().twitch, before.twitch);
            assert!(session.room("stranger").is_none());
        });
    }

    fn is_fullscreen(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
        window
            .update(cx, |_, window, _| window.is_fullscreen())
            .unwrap()
    }

    fn toggle_fullscreen(tile: &Entity<PlayerTile>, cx: &mut TestAppContext) {
        tile.update(cx, |_, cx| {
            cx.emit(PlayerTileEvent::ToggleFullscreen("other".into()));
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn fullscreen_covers_the_workspace_until_it_is_left(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        let focus = main
            .update(cx, |_, window, cx| window.focused(cx))
            .unwrap()
            .unwrap();

        toggle_fullscreen(&tile, cx);
        assert!(is_fullscreen(main, cx));
        assert!(tile.read_with(cx, |tile, _| tile.is_fullscreen()));
        view.read_with(cx, |workspace, _| {
            assert_eq!(workspace.fullscreen_login(), Some("other"));
            assert!(workspace.visible_panes.is_empty());
        });

        cx.simulate_keystrokes(main, "escape");
        cx.run_until_parked();
        assert!(!is_fullscreen(main, cx));
        assert!(!tile.read_with(cx, |tile, _| tile.is_fullscreen()));
        view.read_with(cx, |workspace, _| {
            assert_eq!(workspace.fullscreen_login(), None);
            assert_eq!(workspace.visible_panes, ["other"]);
            assert!(workspace.watch.is_watching("other"));
        });
        main.update(cx, |_, window, _| assert!(focus.is_focused(window)))
            .unwrap();

        toggle_fullscreen(&tile, cx);
        main.update(cx, |_, window, _| window.toggle_fullscreen())
            .unwrap();
        cx.run_until_parked();
        assert!(!is_fullscreen(main, cx));
        assert!(!tile.read_with(cx, |tile, _| tile.is_fullscreen()));

        toggle_fullscreen(&tile, cx);
        assert!(is_fullscreen(main, cx));
        view.update(cx, |workspace, cx| workspace.close_player("other", cx));
        cx.run_until_parked();
        assert!(!is_fullscreen(main, cx));
    }

    #[gpui_kit::test]
    fn volume_slider_opens_sideways_on_hover_and_stays_while_dragged(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let mut cx = VisualTestContext::from_window(main, cx);
        let closed = cx.debug_bounds("player-volume").unwrap();
        assert!(cx.debug_bounds("player-volume-slider").is_none());

        cx.simulate_mouse_move(closed.center(), None, Modifiers::default());
        cx.run_until_parked();
        let open = cx.debug_bounds("player-volume").unwrap();
        let slider = cx.debug_bounds("player-volume-slider").unwrap();
        assert_eq!(open.origin, closed.origin);
        assert_eq!(open.size.height, closed.size.height);
        assert!(open.size.width > closed.size.width);

        let away = Point::new(open.right() + px(80.), open.top() - px(80.));
        let start = Point::new(slider.left() + px(30.), slider.center().y);
        cx.simulate_mouse_move(start, None, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("player-volume-slider").is_some());

        cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(away, None, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("player-volume-slider").is_none());
    }

    #[gpui_kit::test]
    fn loudness_toggle_is_per_stream_and_keeps_the_slider_open(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            UiPrefs::update(cx, |state| state.player.loudness_normalization = true);
        });
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        assert!(tile.read_with(cx, |tile, _| tile.is_loudness_normalized()));
        cx.update(|cx| UiPrefs::update(cx, |state| state.player.loudness_normalization = false));
        cx.run_until_parked();
        assert!(tile.read_with(cx, |tile, _| tile.is_loudness_normalized()));
        cx.update(|cx| UiPrefs::update(cx, |state| state.player.loudness_normalization = true));

        let mut cx = VisualTestContext::from_window(main, cx);
        let resting = cx.debug_bounds("player-loudness").unwrap();
        cx.simulate_mouse_move(resting.center(), None, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("player-loudness").unwrap(), resting);

        let volume = cx.debug_bounds("player-volume").unwrap();
        cx.simulate_mouse_move(volume.center(), None, Modifiers::default());
        cx.run_until_parked();
        let shifted = cx.debug_bounds("player-loudness").unwrap();
        let slider = cx.debug_bounds("player-volume-slider").unwrap();
        assert!(shifted.left() >= slider.right());

        cx.simulate_mouse_move(shifted.center(), None, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("player-loudness").unwrap(), shifted);
        cx.simulate_click(shifted.center(), Modifiers::default());
        assert!(!tile.read_with(&cx, |tile, _| tile.is_loudness_normalized()));
        assert!(cx.update(|_, cx| UiPrefs::state(cx).player.loudness_normalization));

        let away = Point::new(shifted.right() + px(80.), shifted.top() - px(80.));
        cx.simulate_mouse_move(away, None, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("player-volume-slider").is_none());
    }

    #[gpui_kit::test]
    fn leaving_the_player_keeps_a_window_that_was_already_fullscreen(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            window.toggle_fullscreen();
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        toggle_fullscreen(&tile, cx);
        assert!(tile.read_with(cx, |tile, _| tile.is_fullscreen()));
        toggle_fullscreen(&tile, cx);
        assert!(!tile.read_with(cx, |tile, _| tile.is_fullscreen()));
        assert!(is_fullscreen(main, cx));
    }

    #[gpui_kit::test]
    fn popouts_go_fullscreen_in_their_own_window(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        toggle_fullscreen(&tile, cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.popout_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let popout = view.read_with(cx, |workspace, _| workspace.popout_windows["other"]);
        assert!(!is_fullscreen(main, cx));
        assert!(!is_fullscreen(popout, cx));
        assert!(!tile.read_with(cx, |tile, _| tile.is_fullscreen()));

        toggle_fullscreen(&tile, cx);
        assert!(is_fullscreen(popout, cx));
        assert!(!is_fullscreen(main, cx));
        assert!(tile.read_with(cx, |tile, _| tile.is_fullscreen()));

        popout
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |workspace, _| {
            assert!(workspace.popout_windows.is_empty())
        });
        assert!(!is_fullscreen(main, cx));
        assert!(!tile.read_with(cx, |tile, _| tile.is_fullscreen()));
    }

    #[gpui_kit::test]
    fn popouts_return_to_the_main_window(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.popout_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        toggle_fullscreen(&tile, cx);

        let mut window = VisualTestContext::from_window(main, cx);
        let button = window.debug_bounds("return-popout").unwrap();
        window.simulate_click(button.center(), Modifiers::default());
        window.run_until_parked();

        assert_eq!(window.windows(), [main]);
        assert!(window.debug_bounds("player-video").is_some());
        view.read_with(&window, |workspace, cx| {
            assert!(workspace.popout_windows.is_empty());
            assert!(workspace.watch.is_watching("other"));
            assert_eq!(workspace.player_tiles["other"], tile);
            assert!(!tile.read(cx).is_popout());
            assert!(!tile.read(cx).is_fullscreen());
        });
    }

    #[gpui_kit::test]
    fn closing_a_popped_out_stream_closes_its_window(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.popout_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        view.update(cx, |workspace, cx| workspace.close_player("other", cx));
        cx.run_until_parked();
        assert_eq!(cx.windows(), [main]);
        view.read_with(cx, |workspace, _| {
            assert!(workspace.watch.is_empty());
            assert!(workspace.popout_windows.is_empty());
        });
    }

    #[gpui_kit::test]
    fn offline_channels_show_their_banner_once_it_loads(cx: &mut TestAppContext) {
        const BANNER: &str = "https://static-cdn.jtvnw.net/offline-1920x1080.png";

        let (_dir, main, view, session) = docked_workspace(cx);
        cx.update(|cx| {
            ImageStore::install_failed_for_tests(&[BANNER], std::time::Instant::now(), cx);
        });
        session.update(cx, |session, _| {
            session.cache_user(peepochat_model::TwitchUser {
                id: "7".into(),
                login: "other".into(),
                display_name: "Other".into(),
                profile_image_url: String::new(),
                offline_image_url: BANNER.into(),
                description: String::new(),
                created_at: None,
                broadcaster_type: String::new(),
            });
        });
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        tile.update(cx, |tile, cx| {
            tile.preview_state(peepochat_stream::StreamState::Offline, cx)
        });
        let mut window = VisualTestContext::from_window(main, cx);
        window.run_until_parked();
        assert!(window.debug_bounds("player-offline").is_some());
        assert!(window.debug_bounds("player-offline-banner").is_none());

        window.update(|_, cx| {
            ImageStore::insert_ready_for_tests(BANNER, image::RgbaImage::new(16, 9), cx);
            cx.refresh_windows();
        });
        window.run_until_parked();
        assert!(window.debug_bounds("player-offline").is_none());
        assert_eq!(
            window.debug_bounds("player-offline-banner").unwrap(),
            window.debug_bounds("player-video").unwrap()
        );
    }

    #[gpui_kit::test]
    fn ended_streams_play_out_before_showing_as_offline(cx: &mut TestAppContext) {
        use peepochat_stream::StreamState;

        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        tile.update(cx, |tile, cx| {
            tile.preview_frame(image::RgbaImage::new(16, 9), cx);
            tile.preview_drained(false);
            tile.preview_state(StreamState::Offline, cx);
            assert!(!tile.is_offline());
            tile.preview_drained(true);
            tile.preview_state(StreamState::Offline, cx);
            assert!(tile.is_offline());
        });
        let mut window = VisualTestContext::from_window(main, cx);
        window.run_until_parked();
        assert!(window.debug_bounds("player-offline").is_some());
        assert!(window.debug_bounds("player-frame").is_none());

        tile.update(&mut window, |tile, cx| {
            tile.preview_state(StreamState::Live, cx);
            assert!(!tile.is_offline());
            assert!(!tile.has_frame());
        });
        window.run_until_parked();
        assert!(window.debug_bounds("player-offline").is_none());
    }

    #[gpui_kit::test]
    fn jumping_to_a_message_reveals_chats_covered_by_the_player(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.jump_to_message("other", "missing", window, cx);
                assert!(workspace.watch.view_active);
                workspace.jump_to_message("channel", "missing", window, cx);
                assert!(!workspace.watch.view_active);
                assert!(workspace.watch.is_watching("other"));
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sidebar_mode_keeps_chat_and_shortcuts_with_the_focused_stream(cx: &mut TestAppContext) {
        let (_dir, main, view, session) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.update_config(cx, |config| {
                    let mut config = config.clone();
                    config.player.mode = PlayerMode::Sidebar;
                    config
                });
                workspace.open_player("channel", window, cx);
                workspace.open_player("other", window, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.visible_panes, ["other"]);
            assert_eq!(workspace.displayed_logins(cx), ["other"]);
        });
        view.update(cx, |workspace, cx| {
            workspace.show_player(Some("channel"), cx)
        });
        cx.run_until_parked();
        view.read_with(cx, |workspace, _| {
            assert_eq!(workspace.visible_panes, ["channel"]);
        });

        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["channel"].clone());
        tile.update(cx, |_, cx| {
            cx.emit(PlayerTileEvent::ToggleFullscreen("channel".into()));
        });
        cx.run_until_parked();
        let channels = |cx: &mut TestAppContext| {
            session.read_with(cx, |session, _| session.config().twitch.channels.len())
        };
        let before = channels(cx);
        cx.simulate_keystrokes(main, "ctrl-w");
        cx.run_until_parked();
        assert_eq!(channels(cx), before);
    }

    #[gpui_kit::test]
    fn long_pauses_suspend_the_feed_until_playback_resumes(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let tile = view.read_with(cx, |workspace, _| workspace.player_tiles["other"].clone());
        let suspended =
            |cx: &mut TestAppContext| tile.read_with(cx, |tile, _| tile.is_feed_suspended());
        let wait = |seconds, cx: &mut TestAppContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        tile.update(cx, |tile, cx| tile.toggle_paused(cx));
        wait(2, cx);
        tile.update(cx, |tile, cx| tile.toggle_paused(cx));
        wait(6, cx);
        assert!(!suspended(cx));

        tile.update(cx, |tile, cx| tile.toggle_paused(cx));
        wait(6, cx);
        assert!(suspended(cx));
        tile.update(cx, |tile, cx| tile.toggle_paused(cx));
        assert!(!suspended(cx));
    }

    #[gpui_kit::test]
    fn popouts_of_streams_closed_while_opening_do_not_linger(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = docked_workspace(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| {
                workspace.open_player("other", window, cx);
                workspace.popout_player("other", window, cx);
                workspace.popout_player("other", window, cx);
                workspace.close_player("other", cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        view.read_with(cx, |workspace, _| {
            assert!(workspace.popout_windows.is_empty());
            assert!(workspace.opening_popouts.is_empty());
        });
    }

    #[test]
    fn player_max_percent_preserves_chat_minimum_width() {
        assert!((get_player_max_percent(1000.0) - 66.0).abs() < 0.01);
        assert_eq!(get_player_max_percent(340.0), 0.0);
        assert_eq!(get_player_max_percent(200.0), 0.0);
        assert_eq!(get_player_max_percent(0.0), PLAYER_DESKTOP_SIZE_MAX);
    }

    #[test]
    fn clamp_and_persist_respect_chat_min_width() {
        assert!((clamp_player_percent(99.0, 1000.0) - 66.0).abs() < 0.01);
        assert_eq!(get_persisted_player_percent(99.0, 1000.0), Some(66.0));
        assert_eq!(get_persisted_player_percent(50.4, 1000.0), Some(50.0));
        assert_eq!(get_persisted_player_percent(50.0, 340.0), None);
    }

    #[test]
    fn switches_to_vertical_layout_when_too_narrow_for_player_and_chat() {
        assert!(should_use_vertical_layout(699.0));
        assert!(should_use_vertical_layout(500.0));
        assert!(!should_use_vertical_layout(700.0));
        assert!(!should_use_vertical_layout(1200.0));
    }
}
