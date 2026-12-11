mod account_menu;
pub mod hotkeys;
mod sidebar;
mod split;
mod title_bar;

use crate::ui::tooltip::TooltipLayer;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    WindowBounds, deferred, div, prelude::FluentBuilder, px,
};
use peepochat_config::split_layout::SplitLayoutEdge;
use peepochat_config::{AppConfig, active_channel_login, active_split, ops};

use crate::chat::pane::{ChatPane, PaneEvent};
use crate::chat::row::lucide;
use crate::dialogs::add_channel::{AddChannelDialog, AddChannelEvent};
use crate::dialogs::login::{LoginDialog, LoginEvent};
use crate::session::{NoticeLevel, Session, SessionEvent};
use crate::settings::{SettingsDialog, SettingsEvent};
use crate::theme::{ActivePalette, UI_FONT_FAMILY, apply_theme};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::{layers, motion};
use crate::ui_state::{UiPrefs, WindowGeometry};

const TOAST_DURATION: Duration = Duration::from_secs(4);
const MAX_TOASTS: usize = 4;
const TOAST_ENTER: Duration = Duration::from_millis(400);
const TOAST_EXIT: Duration = Duration::from_millis(200);
const TOAST_SLIDE: f32 = 48.;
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
    Account,
    App,
}

#[derive(Clone)]
enum Dialog {
    AddChannel(Entity<AddChannelDialog>),
    Login(Entity<LoginDialog>),
    Settings(Entity<SettingsDialog>),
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

struct Toast {
    id: u64,
    level: NoticeLevel,
    message: String,
    leaving: bool,
}

pub struct Workspace {
    session: Entity<Session>,
    panes: HashMap<String, Entity<ChatPane>>,
    sidebar_visible: bool,
    menu: Option<WorkspaceMenu>,
    dialog: Option<Dialog>,
    closing_dialog: Option<Dialog>,
    focus: FocusHandle,
    focus_return: Option<FocusHandle>,
    last_focused_pane: Option<String>,
    pending_composer_focus: Option<String>,
    resize: Option<ResizeDrag>,
    pane_drag: Option<PaneDrag>,
    sidebar_drag: Option<sidebar::SidebarDrag>,
    sidebar_generation: u64,
    geometry: Rc<RefCell<Geometry>>,
    toasts: Vec<Toast>,
    next_toast_id: u64,
    toast_tasks: HashMap<u64, Task<()>>,
    bounds_task: Option<Task<()>>,
    account_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    logo_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    tooltips: Entity<TooltipLayer>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        session: Entity<Session>,
        sidebar_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &session,
                window,
                |workspace, _, event: &SessionEvent, _, cx| match event {
                    SessionEvent::Notice { level, message } => {
                        workspace.push_toast(*level, message.clone(), cx)
                    }
                    SessionEvent::ConfigChanged => {
                        workspace.prune_panes(cx);
                        cx.notify();
                    }
                    SessionEvent::AuthChanged => cx.notify(),
                },
            ),
            cx.observe_window_appearance(window, |_, window, cx| {
                let state = UiPrefs::state(cx);
                let (mode, scheme) = (state.theme_mode, state.color_scheme);
                apply_theme(mode, scheme, window.appearance(), Some(window), cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |workspace, window, cx| {
                workspace.schedule_bounds_save(window, cx)
            }),
        ];
        Self {
            session,
            panes: HashMap::new(),
            sidebar_visible,
            menu: None,
            dialog: None,
            closing_dialog: None,
            focus: cx.focus_handle(),
            focus_return: None,
            last_focused_pane: None,
            pending_composer_focus: None,
            resize: None,
            pane_drag: None,
            sidebar_drag: None,
            sidebar_generation: 0,
            geometry: Rc::default(),
            toasts: Vec::new(),
            next_toast_id: 0,
            toast_tasks: HashMap::new(),
            bounds_task: None,
            account_bounds: Rc::default(),
            logo_bounds: Rc::default(),
            tooltips: TooltipLayer::new(window, cx),
            _subscriptions: subscriptions,
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        let visible = self.sidebar_visible;
        UiPrefs::update(cx, |state| state.sidebar_visible = visible);
        cx.notify();
    }

    pub(crate) fn set_menu(&mut self, menu: Option<WorkspaceMenu>, cx: &mut Context<Self>) {
        self.menu = menu;
        cx.notify();
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.set_menu(None, cx);
    }

    fn schedule_bounds_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn prune_panes(&mut self, cx: &App) {
        let logins: HashSet<&str> = self
            .config(cx)
            .twitch
            .channels
            .iter()
            .map(|channel| channel.login.as_str())
            .collect();
        self.panes
            .retain(|login, _| logins.contains(login.as_str()));
    }

    fn pane(
        &mut self,
        login: &str,
        removable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChatPane>> {
        if let Some(pane) = self.panes.get(login) {
            let pane = pane.clone();
            pane.update(cx, |pane, cx| pane.set_removable(removable, cx));
            return Some(pane);
        }
        let room = self.session.read(cx).room(login)?;
        let session = self.session.clone();
        let login_owned = login.to_owned();
        let pane = cx.new(|cx| ChatPane::new(login_owned, session, room, removable, window, cx));
        cx.subscribe_in(
            &pane,
            window,
            |workspace, pane, event: &PaneEvent, _, cx| match event {
                PaneEvent::RemoveFromSplit(login) => {
                    let login = login.clone();
                    workspace.update_config(cx, |config| ops::remove_split_channel(config, &login));
                }
                PaneEvent::HeaderPressed(position) => {
                    let login = pane.read(cx).login().to_owned();
                    workspace.begin_pane_drag(login, *position, cx);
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
            if self.resize.is_some() || self.pane_drag.is_some() || self.sidebar_drag.is_some() {
                self.finish_interaction(cx);
            }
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

    fn push_toast(&mut self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            level,
            message,
            leaving: false,
        });
        while self.toasts.len() > MAX_TOASTS {
            let removed = self.toasts.remove(0);
            self.toast_tasks.remove(&removed.id);
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_DURATION).await;
            let _ = this.update(cx, |workspace, cx| workspace.dismiss_toast(id, cx));
        });
        self.toast_tasks.insert(id, task);
        cx.notify();
    }

    fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(toast) = self
            .toasts
            .iter_mut()
            .find(|toast| toast.id == id && !toast.leaving)
        else {
            return;
        };
        toast.leaving = true;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_EXIT).await;
            let _ = this.update(cx, |workspace, cx| workspace.remove_toast(id, cx));
        });
        self.toast_tasks.insert(id, task);
        cx.notify();
    }

    fn remove_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        self.toast_tasks.remove(&id);
        cx.notify();
    }

    pub fn open_add_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let session = self.session.clone();
        let dialog = cx.new(|cx| AddChannelDialog::new(session, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |workspace, _, event: &AddChannelEvent, _, cx| match event {
                AddChannelEvent::Dismiss => workspace.close_dialog(cx),
            },
        )
        .detach();
        self.show_dialog(Dialog::AddChannel(dialog), window, cx);
    }

    pub fn open_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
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
        self.show_dialog(Dialog::Login(dialog), window, cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let session = self.session.clone();
        let dialog = cx.new(|cx| SettingsDialog::new(session, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |workspace, _, event: &SettingsEvent, _, cx| match event {
                SettingsEvent::Dismiss => workspace.close_dialog(cx),
            },
        )
        .detach();
        self.show_dialog(Dialog::Settings(dialog), window, cx);
    }

    #[cfg(test)]
    pub fn pane_for(&self, login: &str) -> Option<Entity<ChatPane>> {
        self.panes.get(login).cloned()
    }

    #[cfg(test)]
    pub fn settings_dialog(&self) -> Option<Entity<SettingsDialog>> {
        match &self.dialog {
            Some(Dialog::Settings(dialog)) => Some(dialog.clone()),
            _ => None,
        }
    }

    fn show_dialog(&mut self, dialog: Dialog, window: &Window, cx: &mut Context<Self>) {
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

    fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let config = self.config(cx).clone();
        if config.twitch.channels.is_empty() {
            self.session.update(cx, |session, cx| {
                session.set_visible_rooms(HashSet::new(), cx)
            });
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .tw_text_sm()
                .text_color(palette.muted_foreground)
                .child("Add a channel from the sidebar to start chatting.")
                .into_any_element();
        }
        if let Some(split) = active_split(&config).cloned() {
            let visible: HashSet<String> = split.channels.iter().cloned().collect();
            self.session
                .update(cx, |session, cx| session.set_visible_rooms(visible, cx));
            return self.render_split(&split, window, cx);
        }
        let login = active_channel_login(&config);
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
        self.session.update(cx, |session, cx| {
            session.set_visible_rooms(HashSet::from([login.clone()]), cx)
        });
        match self.pane(&login, false, window, cx) {
            Some(pane) => div().size_full().flex().child(pane).into_any_element(),
            None => div().size_full().into_any_element(),
        }
    }

    fn render_toasts(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let palette = *cx.palette();
        let mut stack = div()
            .absolute()
            .right(px(24.))
            .bottom(px(24.))
            .w(px(356.))
            .flex()
            .flex_col()
            .gap_2();
        for toast in &self.toasts {
            let (icon, color) = match toast.level {
                NoticeLevel::Success => ("circle-check", palette.foreground),
                NoticeLevel::Error => ("circle-alert", palette.destructive),
            };
            let id = toast.id;
            let leaving = toast.leaving;
            let sample = motion::presence(
                gpui_kit::SharedString::from(format!("toast-{id}")),
                !leaving,
                motion::animate(if leaving { TOAST_EXIT } else { TOAST_ENTER }),
                window,
                cx,
            );
            let entrance = motion::Entrance::new(
                motion::presence_progress(sample),
                Some(motion::SlideFrom::Bottom),
                px(TOAST_SLIDE),
            );
            stack = stack.child(
                div()
                    .id(("toast", id as usize))
                    .relative()
                    .top(entrance.offset_y)
                    .opacity(entrance.opacity)
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_4()
                    .tw_rounded_lg()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.popover)
                    .shadow_lg()
                    .tw_text_sm()
                    .text_color(palette.popover_foreground)
                    .when(!leaving, |this| {
                        this.cursor_pointer().on_click(
                            cx.listener(move |workspace, _, _, cx| workspace.dismiss_toast(id, cx)),
                        )
                    })
                    .child(lucide(icon).size(px(16.)).flex_shrink_0().text_color(color))
                    .child(div().flex_1().min_w_0().child(toast.message.clone())),
            );
        }
        Some(stack.into_any_element())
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
        let content: AnyElement = match dialog {
            Dialog::AddChannel(dialog) => dialog.clone().into_any_element(),
            Dialog::Login(dialog) => dialog.clone().into_any_element(),
            Dialog::Settings(dialog) => dialog.clone().into_any_element(),
        };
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
                .bg(gpui_kit::black().opacity(0.35 * progress))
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
        let main = self.render_main(window, cx);
        self.apply_pending_focus(window, cx);
        self.track_focused_pane(window, cx);
        let sidebar = self
            .sidebar_visible
            .then(|| self.render_sidebar(window, cx));
        let title_bar = self.render_title_bar(window, cx);
        let menu = self.render_menu(cx);
        let dialog = self.render_dialog(window, cx);
        let toasts = self.render_toasts(window, cx);
        let chip = self.render_drag_chip(cx);
        let cursor = if let Some(resize) = &self.resize {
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

        let root = self.register_actions(div().id("workspace"), cx);
        root.relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground)
            .font_family(UI_FONT_FAMILY)
            .line_height(gpui_kit::relative(1.5))
            .when_some(cursor, |this, cursor| this.cursor(cursor))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(title_bar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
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
                    ),
            )
            .children(dialog.map(|dialog| deferred(dialog).with_priority(layers::DIALOG)))
            .children(menu)
            .children(toasts.map(|toasts| deferred(toasts).with_priority(layers::TOAST)))
            .children(chip.map(|chip| deferred(chip).with_priority(layers::DRAG)))
            .child(self.tooltips.clone())
    }
}
