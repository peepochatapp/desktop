mod account_menu;
pub(crate) mod hints;
pub mod hotkeys;
mod notifications;
mod player;
mod search;
mod sidebar;
mod split;
mod title_bar;

use crate::ui::menu::Dismissible;
use crate::ui::tooltip::TooltipLayer;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, Styled, Subscription, Task, WeakEntity, Window, WindowBounds, deferred,
    div, prelude::FluentBuilder, px,
};
use peepochat_config::split_layout::SplitLayoutEdge;
use peepochat_config::{AppConfig, active_channel_login, active_split, ops};

use crate::about::{self, About};
use crate::chat::pane::{ChatPane, PaneEvent, PlayerPaneHeader};
use crate::dialogs::add_channel::AddChannelDialog;
use crate::dialogs::login::{LoginDialog, LoginEvent};
use crate::session::{NoticeLevel, Session, SessionEvent};
use crate::settings::{Settings, SettingsPage};
use crate::theme::{ActivePalette, sync_theme, ui_font};
use crate::ui::text::TailwindText;
use crate::ui::toast::ToastLayer;
use crate::ui::{layers, motion};
use crate::ui_state::{UiPrefs, WindowGeometry};
use crate::windows;

const COMPACT_BREAKPOINT: Pixels = px(640.);
const BOUNDS_SAVE_DELAY: Duration = Duration::from_millis(500);

pub enum WorkspaceMenu {
    Channel {
        login: String,
        position: Point<Pixels>,
    },
    Split {
        split_id: String,
        position: Point<Pixels>,
    },
    Player {
        login: Option<String>,
        position: Point<Pixels>,
    },
    Account,
    Notifications,
    App,
}

enum SecondaryWindow {
    Opening,
    Open(AnyWindowHandle),
}

impl SecondaryWindow {
    fn activate(state: &Option<Self>, cx: &mut App) -> bool {
        match state {
            Some(Self::Opening) => true,
            Some(Self::Open(handle)) => handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok(),
            None => false,
        }
    }
}

enum SettingsWindow {
    Opening(SettingsPage),
    Open(AnyWindowHandle, WeakEntity<Settings>),
}

enum AboutWindow {
    Opening(Option<about::Page>),
    Open(AnyWindowHandle, WeakEntity<About>),
}

#[derive(Default)]
pub struct Geometry {
    pub containers: HashMap<String, Bounds<Pixels>>,
    pub panes: HashMap<String, Bounds<Pixels>>,
}

pub struct ResizeDrag {
    pub split_id: String,
    pub path: Vec<usize>,
    pub index: usize,
    pub row: bool,
    pub start: Pixels,
    pub start_sizes: Vec<f64>,
    pub preview: Vec<f64>,
}

pub struct PaneDrag {
    pub split_id: String,
    pub source: String,
    pub origin: Point<Pixels>,
    pub position: Point<Pixels>,
    pub active: bool,
    pub target: Option<(String, SplitLayoutEdge)>,
}

pub struct Workspace {
    title: String,
    session: Entity<Session>,
    panes: HashMap<String, Entity<ChatPane>>,
    visible_panes: Vec<String>,
    sidebar_visible: bool,
    menu: Dismissible<WorkspaceMenu>,
    dialog: Option<Entity<LoginDialog>>,
    search: Option<search::SearchWindow>,
    settings: Option<SettingsWindow>,
    about: Option<AboutWindow>,
    add_channel: Option<SecondaryWindow>,
    closing_dialog: Option<Entity<LoginDialog>>,
    focus: FocusHandle,
    focus_return: Option<FocusHandle>,
    last_focused_pane: Option<String>,
    pending_composer_focus: Option<String>,
    resize: Option<ResizeDrag>,
    pane_drag: Option<PaneDrag>,
    sidebar_drag: Option<sidebar::SidebarDrag>,
    sidebar_generation: u64,
    watched_rooms: HashMap<String, sidebar::WatchedRoom>,
    geometry: Rc<RefCell<Geometry>>,
    watch: crate::player::WatchState,
    theater_mode: bool,
    player_chat_hidden: bool,
    player_fullscreen: crate::player::Fullscreen,
    fullscreen_login: Option<String>,
    player_tiles: HashMap<String, Entity<crate::player::PlayerTile>>,
    popout_windows: HashMap<String, AnyWindowHandle>,
    opening_popouts: HashSet<String>,
    player_details: Option<Entity<crate::player::PlayerDetails>>,
    player_split_drag: Option<player::PlayerSplitResize>,
    player_area_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    player_tile_resize: Option<player::PlayerTileResize>,
    player_tile_drag: Option<player::PlayerTileDrag>,
    player_geometry: Rc<RefCell<Geometry>>,
    toasts: Entity<ToastLayer>,
    hints: hints::ShortcutHints,
    bounds_task: Option<Task<()>>,
    live_tab: bool,
    selection: Option<crate::session::pings::Selection>,
    bell_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    account_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    logo_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    tooltips: Entity<TooltipLayer>,
    _subscriptions: Vec<Subscription>,
}

fn is_compact(window: &Window) -> bool {
    window.viewport_size().width < COMPACT_BREAKPOINT
}

impl Workspace {
    pub fn new(
        session: Entity<Session>,
        sidebar_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe_window_activation(window, |workspace, window, cx| {
                if window.is_window_active() {
                    crate::clock::refresh(cx);
                } else {
                    workspace.update_hints(Default::default(), cx);
                }
            }),
            cx.observe_global::<crate::updates::Status>(|_, cx| cx.notify()),
            cx.observe_global::<crate::player::StreamPopouts>(|_, cx| cx.notify()),
            cx.on_window_closed({
                let workspace = cx.weak_entity();
                move |cx, id| {
                    let workspace = workspace.clone();
                    cx.defer(move |cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.player_window_closed(id, cx);
                        });
                    });
                }
            }),
            cx.observe(&session, |workspace, session, cx| {
                let center = &session.read(cx).pings;
                if center.entries(workspace.live_tab).rows.is_empty() {
                    workspace.selection = None;
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &session,
                window,
                |workspace, _, event: &SessionEvent, _, cx| match event {
                    SessionEvent::Notice { level, message } => {
                        workspace.push_toast(*level, message.clone(), cx)
                    }
                    SessionEvent::ConfigChanged => {
                        workspace.prune_panes(cx);
                        workspace.sync_player_visibility(cx);
                        cx.notify();
                    }
                    SessionEvent::AuthChanged => cx.notify(),
                    SessionEvent::Alert(_) => {}
                },
            ),
            cx.observe_window_appearance(window, |_, window, cx| {
                sync_theme(window.appearance(), cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |workspace, window, cx| {
                workspace.schedule_bounds_save(window, cx)
            }),
        ];
        cx.on_release(Self::detach_popouts).detach();
        let mut workspace = Self {
            title: String::new(),
            session,
            panes: HashMap::new(),
            visible_panes: Vec::new(),
            sidebar_visible,
            menu: Dismissible::default(),
            dialog: None,
            search: None,
            settings: None,
            about: None,
            add_channel: None,
            closing_dialog: None,
            focus: cx.focus_handle(),
            focus_return: None,
            last_focused_pane: None,
            pending_composer_focus: None,
            resize: None,
            pane_drag: None,
            sidebar_drag: None,
            sidebar_generation: 0,
            watched_rooms: HashMap::new(),
            geometry: Rc::default(),
            watch: crate::player::WatchState::default(),
            theater_mode: false,
            player_chat_hidden: false,
            player_fullscreen: Default::default(),
            fullscreen_login: None,
            player_tiles: HashMap::new(),
            popout_windows: HashMap::new(),
            opening_popouts: HashSet::new(),
            player_details: None,
            player_split_drag: None,
            player_area_bounds: Rc::default(),
            player_tile_resize: None,
            player_tile_drag: None,
            player_geometry: Rc::default(),
            toasts: cx.new(ToastLayer::workspace),
            hints: Default::default(),
            bounds_task: None,
            live_tab: false,
            selection: None,
            bell_bounds: Rc::default(),
            account_bounds: Rc::default(),
            logo_bounds: Rc::default(),
            tooltips: TooltipLayer::new(window, cx),
            _subscriptions: subscriptions,
        };
        workspace.adopt_popouts(window, cx);
        workspace
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        let visible = self.sidebar_visible;
        UiPrefs::update(cx, |state| state.sidebar_visible = visible);
        cx.notify();
    }

    pub fn sidebar_visible(&self) -> bool {
        self.sidebar_visible
    }

    pub fn notifications_open(&self) -> bool {
        matches!(self.menu.get(), Some(WorkspaceMenu::Notifications))
    }

    pub(crate) fn set_menu(&mut self, menu: Option<WorkspaceMenu>, cx: &mut Context<Self>) {
        let notifications = matches!(menu, Some(WorkspaceMenu::Notifications));
        let was_notifications = self.notifications_open();
        if notifications != was_notifications {
            self.selection = None;
            self.session.update(cx, |session, cx| {
                session.set_notifications_open(notifications, cx)
            });
        }
        match menu {
            Some(menu) => self.menu.open(menu),
            None if was_notifications => self.menu.clear(),
            None => {
                self.menu.close(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.set_menu(None, cx);
    }

    fn schedule_bounds_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player_fullscreen.controls_window() {
            return;
        }
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (bounds, false),
            WindowBounds::Maximized(bounds) => (bounds, true),
            WindowBounds::Fullscreen(bounds) => (bounds, true),
        };
        let geometry = WindowGeometry {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            maximized,
        };
        self.bounds_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(BOUNDS_SAVE_DELAY).await;
            cx.update(|cx| UiPrefs::update(cx, |state| state.window = Some(geometry)));
        }));
    }

    fn config<'a>(&self, cx: &'a App) -> &'a AppConfig {
        self.session.read(cx).config()
    }

    pub fn update_config(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&AppConfig) -> AppConfig,
    ) {
        self.session
            .update(cx, |session, cx| session.update_config(cx, update));
    }

    fn is_temporary(&self, login: &str, cx: &App) -> bool {
        self.watch.is_watching(login) && self.session.read(cx).saved_channel(login).is_none()
    }

    fn leave_channel(&mut self, login: &str, cx: &mut Context<Self>) {
        if self.is_temporary(login, cx) {
            self.close_player(login, cx);
        } else {
            self.update_config(cx, |config| ops::remove_channel(config, login));
        }
    }

    fn show_channel(&mut self, channel: &str, cx: &mut Context<Self>) {
        if self.is_temporary(channel, cx) {
            self.player_chat_hidden = false;
            self.switch_player_chat(channel, cx);
            self.show_player(Some(channel), cx);
            return;
        }
        if self.session.read(cx).saved_channel(channel).is_none() {
            self.close_menu(cx);
            self.push_toast(
                NoticeLevel::Error,
                format!("{channel} isn't in your channels."),
                cx,
            );
            return;
        }
        self.hide_player(cx);
        self.update_config(cx, |config| {
            if let Some(split) =
                peepochat_config::find_split_containing_channel(&config.layout.splits, channel)
            {
                ops::select_split(config, &split.id)
            } else {
                ops::set_active_channel(config, channel)
            }
        });
        self.close_menu(cx);
    }

    fn jump_to_message(
        &mut self,
        channel: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beside_player = self.player_chat_login(cx).as_deref() == Some(channel);
        if beside_player {
            self.player_chat_hidden = false;
            self.close_menu(cx);
        } else if hotkeys::visible_logins(self.config(cx))
            .iter()
            .any(|login| login == channel)
        {
            self.close_menu(cx);
            self.hide_player(cx);
        } else {
            self.show_channel(channel, cx);
        }
        let removable = active_split(self.config(cx)).is_some();
        if let Some(pane) = self.pane(channel, removable, window, cx) {
            pane.update(cx, |pane, cx| pane.jump_to_message(id, cx));
        }
        window.activate_window();
    }

    fn prune_panes(&mut self, cx: &App) {
        let session = self.session.read(cx);
        self.panes
            .retain(|login, _| session.channel(login).is_some());
    }

    fn pane(
        &mut self,
        login: &str,
        removable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChatPane>> {
        let default_header = PlayerPaneHeader {
            chat_switcher: Vec::new(),
            can_watch: true,
            is_watching: self.is_watching(login, cx),
            close_player: false,
        };
        self.pane_with_header(login, removable, default_header, window, cx)
    }

    pub(super) fn pane_with_header(
        &mut self,
        login: &str,
        removable: bool,
        player_header: PlayerPaneHeader,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChatPane>> {
        if let Some(pane) = self.panes.get(login) {
            let pane = pane.clone();
            pane.update(cx, |pane, cx| {
                pane.set_removable(removable, cx);
                pane.set_player_header(player_header, cx);
            });
            return Some(pane);
        }
        let room = self.session.read(cx).room(login)?;
        let session = self.session.clone();
        let login_owned = login.to_owned();
        let pane = cx.new(|cx| ChatPane::new(login_owned, session, room, removable, window, cx));
        pane.update(cx, |pane, cx| pane.set_player_header(player_header, cx));
        cx.subscribe_in(
            &pane,
            window,
            |workspace, pane, event: &PaneEvent, window, cx| match event {
                PaneEvent::SearchUser(login) => {
                    let channel = pane.read(cx).login();
                    workspace.open_search(Some(format!("in:{channel} from:{login} ")), window, cx);
                }
                PaneEvent::JumpToMessage(id) => {
                    let login = pane.read(cx).login().to_owned();
                    workspace.jump_to_message(&login, id, window, cx);
                }
                PaneEvent::Mention(token) => {
                    let login = pane.read(cx).login().to_owned();
                    if !workspace.displayed_logins(cx).contains(&login) {
                        workspace.show_channel(&login, cx);
                    }
                    workspace.pending_composer_focus = Some(login);
                    let composer = pane.read(cx).composer().clone();
                    composer.update(cx, |composer, cx| composer.append_token(token, window, cx));
                    window.activate_window();
                    cx.notify();
                }
                PaneEvent::RemoveFromSplit(login) => {
                    let login = login.clone();
                    workspace.update_config(cx, |config| ops::remove_split_channel(config, &login));
                }
                PaneEvent::HeaderPressed(position) => {
                    let login = pane.read(cx).login().to_owned();
                    workspace.begin_pane_drag(login, *position, cx);
                }
                PaneEvent::WatchStream(login) => {
                    workspace.open_player(login, window, cx);
                }
                PaneEvent::SwitchChat(login) => {
                    workspace.switch_player_chat(login, cx);
                }
                PaneEvent::ClosePlayer => {
                    let login = pane.read(cx).login().to_owned();
                    workspace.close_player(&login, cx);
                }
            },
        )
        .detach();
        self.panes.insert(login.to_owned(), pane.clone());
        Some(pane)
    }

    fn begin_pane_drag(&mut self, login: String, position: Point<Pixels>, cx: &mut Context<Self>) {
        let config = self.config(cx);
        let Some(split) = active_split(config) else {
            return;
        };
        if !split.channels.contains(&login) {
            return;
        }
        self.pane_drag = Some(PaneDrag {
            split_id: split.id.clone(),
            source: login,
            origin: position,
            position,
            active: false,
            target: None,
        });
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            if self.resize.is_some()
                || self.pane_drag.is_some()
                || self.sidebar_drag.is_some()
                || self.has_active_player_interaction()
            {
                self.finish_interaction(cx);
            }
            return;
        }
        if self.update_player_interactions(event.position, cx) {
            return;
        }
        if self.resize.is_some() {
            self.update_resize(event.position, cx);
            return;
        }
        if self.pane_drag.is_some() {
            self.update_pane_drag(event.position, cx);
        }
        if self.sidebar_drag.is_some() {
            self.update_sidebar_drag(event.position.y, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_interaction(cx);
    }

    fn finish_interaction(&mut self, cx: &mut Context<Self>) {
        self.finish_player_interactions(cx);
        self.finish_sidebar_drag(cx);
        if let Some(resize) = self.resize.take() {
            if resize.preview != resize.start_sizes {
                let ResizeDrag {
                    split_id,
                    path,
                    preview,
                    ..
                } = resize;
                self.update_config(cx, |config| {
                    ops::resize_split_pane_path(config, &split_id, &path, &preview)
                });
            }
            cx.notify();
        }
        if let Some(drag) = self.pane_drag.take() {
            if drag.active
                && let Some((target, edge)) = drag.target
            {
                self.update_config(cx, |config| {
                    ops::move_split_pane(config, &drag.split_id, &drag.source, &target, edge)
                });
            }
            cx.notify();
        }
    }

    fn push_toast(&self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        self.toasts
            .update(cx, |layer, cx| layer.push(level, message, cx));
    }

    pub fn open_add_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if SecondaryWindow::activate(&self.add_channel, cx) {
            return;
        }
        let options = windows::floating_options(
            window,
            None,
            gpui_kit::size(px(512.), px(560.)),
            gpui_kit::size(px(360.), px(320.)),
            cx,
        );
        self.add_channel = Some(SecondaryWindow::Opening);
        let owner = cx.entity();
        let main = window.window_handle();
        let session = self.session.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| AddChannelDialog::new(&owner, main, session, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |workspace, cx| {
                workspace.add_channel = match result {
                    Ok((handle, _)) => Some(SecondaryWindow::Open(handle)),
                    Err(error) => {
                        tracing::error!(%error, "failed to open Add channel");
                        workspace.push_toast(
                            NoticeLevel::Error,
                            "Could not open Add channel.".into(),
                            cx,
                        );
                        None
                    }
                };
            });
        })
        .detach();
    }

    pub fn open_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let session = self.session.clone();
        let dialog = cx.new(|cx| LoginDialog::new(session, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |workspace, _, event: &LoginEvent, _, cx| match event {
                LoginEvent::Dismiss => workspace.close_dialog(cx),
            },
        )
        .detach();
        self.show_dialog(dialog, window, cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_window(None, window, cx);
    }

    pub fn open_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_window(Some(page), window, cx);
    }

    fn open_settings_window(
        &mut self,
        page: Option<SettingsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        match &mut self.settings {
            Some(SettingsWindow::Opening(pending)) => {
                if let Some(page) = page {
                    *pending = page;
                }
                return;
            }
            Some(SettingsWindow::Open(handle, settings)) => {
                let settings = settings.clone();
                if handle
                    .update(cx, |_, window, cx| {
                        if let Some(page) = page {
                            let _ = settings
                                .update(cx, |settings, cx| settings.show_page(page, window, cx));
                        }
                        window.activate_window();
                    })
                    .is_ok()
                {
                    return;
                }
            }
            None => {}
        }
        let options = windows::secondary_options(
            window,
            None,
            gpui_kit::size(px(1024.), px(760.)),
            gpui_kit::size(px(760.), px(480.)),
            cx,
        );
        let owner = cx.entity();
        let session = self.session.clone();
        let initial = page.unwrap_or_default();
        self.settings = Some(SettingsWindow::Opening(initial));
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Settings::new(&owner, session, initial, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |workspace, cx| {
                let requested = match workspace.settings {
                    Some(SettingsWindow::Opening(page)) => page,
                    _ => initial,
                };
                workspace.settings = match result {
                    Ok((handle, settings)) => {
                        if requested != initial {
                            let _ = handle.update(cx, |_, window, cx| {
                                settings.update(cx, |settings, cx| {
                                    settings.show_page(requested, window, cx)
                                })
                            });
                        }
                        Some(SettingsWindow::Open(handle, settings.downgrade()))
                    }
                    Err(error) => {
                        tracing::error!(%error, "failed to open settings");
                        workspace.push_toast(
                            NoticeLevel::Error,
                            "Could not open Settings.".into(),
                            cx,
                        );
                        None
                    }
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub fn pane_for(&self, login: &str) -> Option<Entity<ChatPane>> {
        self.panes.get(login).cloned()
    }

    fn show_dialog(
        &mut self,
        dialog: Entity<LoginDialog>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_none() {
            self.focus_return = window.focused(cx);
        }
        self.closing_dialog = None;
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub(crate) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.take() {
            self.closing_dialog = Some(dialog);
            cx.notify();
        }
    }

    fn sync_visible_rooms(&mut self, logins: &[String], cx: &mut Context<Self>) {
        if self.visible_panes.as_slice() == logins {
            return;
        }
        for old in &self.visible_panes {
            if !logins.contains(old)
                && let Some(pane) = self.panes.get(old)
            {
                pane.update(cx, |pane, _| pane.on_hidden());
            }
        }
        self.visible_panes.clear();
        self.visible_panes.extend(logins.iter().cloned());
        let visible: HashSet<String> = logins.iter().cloned().collect();
        self.session
            .update(cx, |session, cx| session.set_visible_rooms(visible, cx));
    }

    fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.watch.view_active && !self.watch.is_empty() {
            return self.render_player_workspace(window, cx);
        }
        let palette = *cx.palette();
        enum MainTarget {
            Empty,
            Split(peepochat_config::ChatSplit),
            Channel(String),
        }
        let target = {
            let config = self.config(cx);
            if config.twitch.channels.is_empty() {
                MainTarget::Empty
            } else if let Some(split) = active_split(config) {
                MainTarget::Split(split.clone())
            } else {
                let login = active_channel_login(config);
                let login = if config
                    .twitch
                    .channels
                    .iter()
                    .any(|channel| channel.login == login)
                {
                    login
                } else {
                    config.twitch.channels[0].login.clone()
                };
                MainTarget::Channel(login)
            }
        };
        match target {
            MainTarget::Empty => {
                self.update_title(&[], window, cx);
                self.sync_visible_rooms(&[], cx);
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tw_text_sm()
                    .text_color(palette.muted_foreground)
                    .child("Add a channel from the sidebar to start chatting.")
                    .into_any_element()
            }
            MainTarget::Split(split) => {
                self.update_title(&split.channels, window, cx);
                self.sync_visible_rooms(&split.channels, cx);
                self.render_split(&split, window, cx)
            }
            MainTarget::Channel(login) => {
                self.update_title(std::slice::from_ref(&login), window, cx);
                self.sync_visible_rooms(std::slice::from_ref(&login), cx);
                match self.pane(&login, false, window, cx) {
                    Some(pane) => div().size_full().flex().child(pane).into_any_element(),
                    None => div().size_full().into_any_element(),
                }
            }
        }
    }

    fn render_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sample = motion::presence(
            "workspace-dialog",
            self.dialog.is_some(),
            motion::animate(motion::DIALOG_DURATION),
            window,
            cx,
        );
        if !sample.should_render() {
            self.closing_dialog = None;
            return None;
        }
        let closing = self.dialog.is_none();
        let dialog = self.dialog.as_ref().or(self.closing_dialog.as_ref())?;
        let progress = motion::presence_progress(sample);
        let content = dialog.clone();
        Some(
            div()
                .id("dialog-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(cx.palette().overlay.opacity(progress))
                .when(!closing, |this| {
                    this.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|workspace, _, _, cx| workspace.close_dialog(cx)),
                    )
                })
                .child(
                    div()
                        .opacity(progress)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(content),
                )
                .into_any_element(),
        )
    }

    fn render_drag_chip(&self, cx: &App) -> Option<AnyElement> {
        let drag = self.pane_drag.as_ref().filter(|drag| drag.active)?;
        let palette = *cx.palette();
        let config = self.config(cx);
        let channel = config
            .twitch
            .channels
            .iter()
            .find(|channel| channel.login == drag.source);
        let label = channel
            .and_then(|channel| channel.display_name.clone())
            .unwrap_or_else(|| drag.source.clone());
        let profile = channel.and_then(|channel| channel.profile_image_url.clone());
        Some(
            div()
                .absolute()
                .left(drag.position.x + px(12.))
                .top(drag.position.y + px(12.))
                .flex()
                .items_center()
                .gap_2()
                .rounded_full()
                .border_1()
                .border_color(palette.border.opacity(0.8))
                .bg(palette.popover.opacity(0.95))
                .px_2p5()
                .py_1p5()
                .tw_text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.popover_foreground)
                .shadow_lg()
                .child(crate::chat::pane::channel_avatar(
                    &drag.source,
                    profile.as_deref(),
                    px(20.),
                    cx,
                ))
                .child(div().max_w(px(128.)).truncate().child(label))
                .into_any_element(),
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        self.geometry.borrow_mut().panes.clear();
        self.geometry.borrow_mut().containers.clear();
        let fullscreen = self.sync_player_fullscreen(window, cx);
        let full_notifications = self.notifications_fill_window(window);
        let fullscreen = fullscreen
            .filter(|_| !full_notifications)
            .map(|login| self.render_fullscreen_player(&login, window, cx));
        let reveal = motion::value(
            "workspace-main-reveal",
            if full_notifications { 0. } else { 1. },
            motion::animate(motion::POPOVER_DURATION),
            window,
            cx,
        );
        let main = if fullscreen.is_some() {
            None
        } else if full_notifications {
            self.sync_visible_rooms(&[], cx);
            if !self.focus.is_focused(window) {
                self.focus_return = window.focused(cx);
                window.focus(&self.focus, cx);
            }
            None
        } else {
            Some(self.render_main(window, cx))
        };
        self.sync_watched_rooms(cx);
        let chat = main.map(|main| {
            self.apply_pending_focus(window, cx);
            self.track_focused_pane(window, cx);
            let sidebar = (self.sidebar_visible && !self.is_theater_active())
                .then(|| self.render_sidebar(window, cx));
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .opacity(reveal)
                .children(sidebar)
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .bg(palette.chat_background)
                        .child(main),
                )
        });
        self.sync_pane_hints(window, cx);
        let title_bar = fullscreen
            .is_none()
            .then(|| self.render_title_bar(window, cx));
        let menu = self.render_menu(window, cx);
        let dialog = self.render_dialog(window, cx);
        let chip = self.render_drag_chip(cx);
        let cursor = if let Some(cursor) = self.active_player_cursor() {
            Some(cursor)
        } else if let Some(resize) = &self.resize {
            Some(if resize.row {
                gpui_kit::CursorStyle::ResizeLeftRight
            } else {
                gpui_kit::CursorStyle::ResizeUpDown
            })
        } else {
            self.pane_drag
                .as_ref()
                .map(|drag| drag.active)
                .or_else(|| self.sidebar_drag.as_ref().map(|drag| drag.active))
                .filter(|active| *active)
                .map(|_| gpui_kit::CursorStyle::ClosedHand)
        };

        let root = self.register_actions(div().id("workspace"), window, cx);
        root.relative()
            .on_modifiers_changed(cx.listener(
                |workspace, event: &gpui_kit::ModifiersChangedEvent, window, cx| {
                    if window.is_window_active() {
                        workspace.update_hints(event.modifiers, cx);
                    }
                },
            ))
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground)
            .font_family(ui_font(cx))
            .line_height(gpui_kit::relative(1.5))
            .when(full_notifications, |root| {
                root.on_key_down(
                    cx.listener(|workspace, event: &gpui_kit::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            workspace.close_menu(cx);
                            cx.stop_propagation();
                        }
                    }),
                )
            })
            .when_some(cursor, |this, cursor| this.cursor(cursor))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(crate::ui::scroll::smooth_wheel())
            .children(title_bar)
            .children(chat)
            .children(fullscreen)
            .children(dialog.map(|dialog| deferred(dialog).with_priority(layers::DIALOG)))
            .children(menu)
            .child(self.toasts.clone())
            .children(chip.map(|chip| deferred(chip).with_priority(layers::DRAG)))
            .child(self.tooltips.clone())
    }
}
