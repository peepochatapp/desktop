use std::collections::BTreeMap;

use gpui_kit::{
    Action, App, Context, Div, Entity, Focusable, InteractiveElement, KeyBinding,
    KeyBindingContextPredicate, Keystroke, Stateful, Window, actions, prelude::FluentBuilder,
};
use peepochat_config::{
    AppConfig, active_channel_login, active_split, split_layout::SplitLayoutEdge,
};

use super::Workspace;
use super::sidebar::{SidebarEntry, sidebar_entries};
use crate::chat::pane::{ChatPane, ClearSelection, CopySelection, SELECTION_KEY_CONTEXT};
use crate::menus::{
    self, OpenSettings, PopOutStream, SYSTEM_KEYS, SelectNextEntry, SelectPreviousEntry,
    ToggleTheaterMode, WatchStream,
};
use crate::session::NoticeLevel;
use crate::ui_state::UiPrefs;
use crate::windows::zoom_actions;

actions!(
    peepochat,
    [
        AddChannel,
        NextSidebarEntry,
        PreviousSidebarEntry,
        OpenChatters,
        CloseChannel,
        ToggleChatModes,
        OpenTwitch,
        OpenChatlogs,
        JumpToLatest,
        ToggleScrolling,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        ToggleSettings,
        ToggleSidebar,
        ToggleEmotePicker,
        ReloadEmotes,
        FocusComposer,
        SearchMessages,
        ToggleNotifications,
        ToggleDoNotDisturb,
        SelectSidebarEntry1,
        SelectSidebarEntry2,
        SelectSidebarEntry3,
        SelectSidebarEntry4,
        SelectSidebarEntry5,
        SelectSidebarEntry6,
        SelectSidebarEntry7,
        SelectSidebarEntry8,
        SelectSidebarEntry9,
        SelectSidebarEntry10,
    ]
);

pub const KEY_CONTEXT: &str = "Workspace";

#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

pub type Overrides = BTreeMap<String, Option<String>>;

pub struct Shortcut {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub default: Option<&'static str>,
    action: fn() -> Box<dyn Action>,
}

macro_rules! shortcut {
    (@default) => { None };
    (@default $key:expr) => { Some($key) };
    ($group:literal, $action:ident, $label:expr $(, $key:expr)?) => {
        Shortcut {
            id: stringify!($action),
            label: $label,
            group: $group,
            default: shortcut!(@default $($key)?),
            action: || Box::new($action),
        }
    };
}

macro_rules! sidebar_shortcut {
    ($action:ident, $entry:literal, $key:literal) => {
        shortcut!(
            "Sidebar",
            $action,
            concat!("Select sidebar entry ", $entry),
            secondary!($key)
        )
    };
}

pub const SHORTCUTS: &[Shortcut] = &[
    shortcut!("Workspace", AddChannel, "Add channel", secondary!("t")),
    shortcut!(
        "Workspace",
        ToggleSettings,
        "Toggle settings",
        if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-."
        }
    ),
    shortcut!(
        "Workspace",
        ToggleSidebar,
        "Toggle sidebar",
        secondary!("s")
    ),
    shortcut!(
        "Workspace",
        ToggleNotifications,
        "Toggle notifications",
        secondary!("n")
    ),
    shortcut!(
        "Workspace",
        ToggleDoNotDisturb,
        "Toggle do not disturb",
        secondary!("shift-n")
    ),
    shortcut!(
        "Workspace",
        NextSidebarEntry,
        "Next sidebar entry",
        "ctrl-tab"
    ),
    shortcut!(
        "Workspace",
        PreviousSidebarEntry,
        "Previous sidebar entry",
        "ctrl-shift-tab"
    ),
    shortcut!("Channel", OpenChatters, "Open chatter list", "ctrl-u"),
    shortcut!("Channel", CloseChannel, "Close current channel", "ctrl-w"),
    shortcut!(
        "Channel",
        ToggleChatModes,
        "Toggle chat modes panel",
        "ctrl-m"
    ),
    shortcut!("Channel", OpenTwitch, "Open channel on Twitch"),
    shortcut!("Channel", OpenChatlogs, "Open channel in Chatlogs"),
    shortcut!(
        "Chat",
        FocusComposer,
        "Focus message input",
        secondary!("l")
    ),
    shortcut!("Chat", SearchMessages, "Search messages", secondary!("f")),
    shortcut!(
        "Chat",
        ToggleEmotePicker,
        "Toggle emote picker",
        secondary!("e")
    ),
    shortcut!("Chat", ReloadEmotes, "Reload emotes", secondary!("r")),
    shortcut!(
        "Chat",
        CopySelection,
        "Copy chat selection",
        secondary!("c")
    ),
    shortcut!("Chat", ClearSelection, "Clear chat selection", "escape"),
    shortcut!("Chat", JumpToLatest, "Jump to latest message"),
    shortcut!("Chat", ToggleScrolling, "Toggle chat scrolling"),
    shortcut!("Split panes", FocusPaneLeft, "Focus pane left", "alt-left"),
    shortcut!(
        "Split panes",
        FocusPaneRight,
        "Focus pane right",
        "alt-right"
    ),
    shortcut!("Split panes", FocusPaneUp, "Focus pane up", "alt-up"),
    shortcut!("Split panes", FocusPaneDown, "Focus pane down", "alt-down"),
    sidebar_shortcut!(SelectSidebarEntry1, 1, "1"),
    sidebar_shortcut!(SelectSidebarEntry2, 2, "2"),
    sidebar_shortcut!(SelectSidebarEntry3, 3, "3"),
    sidebar_shortcut!(SelectSidebarEntry4, 4, "4"),
    sidebar_shortcut!(SelectSidebarEntry5, 5, "5"),
    sidebar_shortcut!(SelectSidebarEntry6, 6, "6"),
    sidebar_shortcut!(SelectSidebarEntry7, 7, "7"),
    sidebar_shortcut!(SelectSidebarEntry8, 8, "8"),
    sidebar_shortcut!(SelectSidebarEntry9, 9, "9"),
    sidebar_shortcut!(SelectSidebarEntry10, 10, "0"),
];

impl Shortcut {
    pub fn key<'a>(&self, overrides: &'a Overrides) -> Option<&'a str> {
        if let Some(key) = overrides.get(self.id) {
            return key.as_deref();
        }
        self.default
            .filter(|key| !overrides.values().flatten().any(|k| k == key))
    }

    pub fn conflict(&self, key: &str, overrides: &Overrides) -> Option<&'static str> {
        SHORTCUTS
            .iter()
            .find(|other| other.id != self.id && other.key(overrides) == Some(key))
            .map(|other| other.label)
    }

    pub fn accepts(&self, stroke: &Keystroke) -> bool {
        let m = stroke.modifiers;
        let key = stroke.key.as_str();
        if matches!(
            key,
            "" | "control" | "shift" | "alt" | "platform" | "function"
        ) {
            return false;
        }
        m.control
            || m.platform
            || m.alt
            || key
                .strip_prefix('f')
                .is_some_and(|n| matches!(n.parse::<u8>(), Ok(1..=24)))
            || (self.id == "ClearSelection" && key == "escape" && !m.modified())
    }
}

pub(crate) fn key_label(key: &str) -> String {
    match key {
        "escape" => "Esc".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        key => {
            let mut chars = key.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect()
        }
    }
}

pub fn save(overrides: Overrides, cx: &mut App) {
    UiPrefs::update(cx, |state| state.keybindings = overrides);
    bind_keys(cx);
}

pub fn bind_keys(cx: &mut App) {
    let overrides = &UiPrefs::state(cx).keybindings;
    let names = SHORTCUTS
        .iter()
        .map(|shortcut| (shortcut.action)().name())
        .chain([OpenSettings.name()])
        .chain(SYSTEM_KEYS.iter().map(|(_, action)| action().name()))
        .collect::<Vec<_>>();
    let mut bindings = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| !names.contains(&binding.action().name()))
        .cloned()
        .collect::<Vec<_>>();
    let mut assigned = std::collections::HashSet::new();
    for shortcut in SHORTCUTS {
        let contexts: &[Option<&str>] = match shortcut.id {
            "CopySelection" | "ClearSelection" => &[Some(SELECTION_KEY_CONTEXT)],
            _ => &[None, Some("Input")],
        };
        if let Some(key) = shortcut.key(overrides) {
            let os = cx.platform_info().os;
            let Ok(stroke) = Keystroke::parse_with_os(key, os) else {
                continue;
            };
            if !shortcut.accepts(&stroke)
                || stroke.unparse(os) != key
                || key.contains(char::is_whitespace)
                || !assigned.insert(key)
            {
                continue;
            }
            let mut actions = vec![(shortcut.action)()];
            if shortcut.id == "ToggleSettings" {
                actions.insert(0, Box::new(OpenSettings));
            }
            for (action, context) in actions
                .iter()
                .flat_map(|action| contexts.iter().map(move |context| (action, context)))
            {
                let predicate =
                    context.map(|name| KeyBindingContextPredicate::parse(name).unwrap().into());
                if let Ok(binding) =
                    KeyBinding::load(key, action.boxed_clone(), predicate, false, None, cx)
                {
                    bindings.push(binding);
                }
            }
        }
    }
    bindings.extend(
        SYSTEM_KEYS
            .iter()
            .filter(|(key, _)| !assigned.contains(key))
            .filter_map(|(key, action)| {
                KeyBinding::load(key, action(), None, false, None, cx).ok()
            }),
    );
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    menus::refresh(cx);
}

macro_rules! sidebar_actions {
    ($($action:ident => $index:literal),* $(,)?) => {
        pub(super) fn sidebar_action(index: usize) -> Option<&'static dyn Action> {
            match index {
                $($index => Some(&$action),)*
                _ => None,
            }
        }

        impl Workspace {
            fn register_sidebar_actions(&self, element: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
                element$(.on_action(cx.listener(|workspace, _: &$action, window, cx| {
                    workspace.select_sidebar_index($index, window, cx)
                })))*
            }
        }
    };
}

sidebar_actions!(
    SelectSidebarEntry1 => 0,
    SelectSidebarEntry2 => 1,
    SelectSidebarEntry3 => 2,
    SelectSidebarEntry4 => 3,
    SelectSidebarEntry5 => 4,
    SelectSidebarEntry6 => 5,
    SelectSidebarEntry7 => 6,
    SelectSidebarEntry8 => 7,
    SelectSidebarEntry9 => 8,
    SelectSidebarEntry10 => 9,
);

pub fn visible_logins(config: &AppConfig) -> Vec<String> {
    if config.twitch.channels.is_empty() {
        return Vec::new();
    }
    if let Some(split) = active_split(config) {
        return split.channels.clone();
    }
    let login = active_channel_login(config);
    if config
        .twitch
        .channels
        .iter()
        .any(|channel| channel.login == login)
    {
        vec![login]
    } else {
        vec![config.twitch.channels[0].login.clone()]
    }
}

fn entry_login(entry: &SidebarEntry) -> Option<String> {
    match entry {
        SidebarEntry::Channel(channel) => Some(channel.login.clone()),
        SidebarEntry::Split(_, channels) => channels.first().map(|channel| channel.login.clone()),
    }
}

impl Workspace {
    pub(super) fn register_actions(
        &self,
        element: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let element = element.key_context(KEY_CONTEXT).track_focus(&self.focus);
        let element = zoom_actions(element);
        if self.dialog.is_some() {
            return element;
        }
        let element = element
            .on_action(cx.listener(|workspace, _: &NextSidebarEntry, window, cx| {
                workspace.cycle_sidebar(true, window, cx)
            }))
            .on_action(
                cx.listener(|workspace, _: &PreviousSidebarEntry, window, cx| {
                    workspace.cycle_sidebar(false, window, cx)
                }),
            )
            .on_action(cx.listener(|workspace, _: &AddChannel, window, cx| {
                if workspace.dialog.is_none() {
                    workspace.open_add_channel(window, cx);
                }
            }))
            .on_action(cx.listener(|workspace, _: &ToggleSettings, window, cx| {
                if workspace.dialog.is_none() {
                    workspace.open_settings(window, cx);
                }
            }))
            .on_action(cx.listener(|workspace, _: &ToggleSidebar, _, cx| {
                if workspace.dialog.is_none() {
                    workspace.toggle_sidebar(cx);
                }
            }))
            .on_action(cx.listener(|workspace, _: &SearchMessages, window, cx| {
                if workspace.dialog.is_none() {
                    workspace.open_search(None, window, cx);
                }
            }))
            .on_action(cx.listener(|workspace, _: &ToggleNotifications, _, cx| {
                if workspace.dialog.is_none() {
                    workspace.toggle_notifications(cx);
                }
            }))
            .on_action(cx.listener(|workspace, _: &ToggleDoNotDisturb, _, cx| {
                if workspace.dialog.is_none() {
                    workspace.toggle_do_not_disturb(cx);
                }
            }))
            .when(sidebar_entries(self.config(cx)).len() > 1, |element| {
                element
                    .on_action(cx.listener(|workspace, _: &SelectNextEntry, window, cx| {
                        workspace.cycle_sidebar(true, window, cx)
                    }))
                    .on_action(
                        cx.listener(|workspace, _: &SelectPreviousEntry, window, cx| {
                            workspace.cycle_sidebar(false, window, cx)
                        }),
                    )
            })
            .when(self.displayed_logins(cx).len() > 1, |element| {
                element
                    .on_action(cx.listener(|workspace, _: &FocusPaneLeft, window, cx| {
                        workspace.focus_neighbor(SplitLayoutEdge::Left, window, cx)
                    }))
                    .on_action(cx.listener(|workspace, _: &FocusPaneRight, window, cx| {
                        workspace.focus_neighbor(SplitLayoutEdge::Right, window, cx)
                    }))
                    .on_action(cx.listener(|workspace, _: &FocusPaneUp, window, cx| {
                        workspace.focus_neighbor(SplitLayoutEdge::Top, window, cx)
                    }))
                    .on_action(cx.listener(|workspace, _: &FocusPaneDown, window, cx| {
                        workspace.focus_neighbor(SplitLayoutEdge::Bottom, window, cx)
                    }))
            })
            .when(self.can_toggle_theater(), |element| {
                element.on_action(cx.listener(|workspace, _: &ToggleTheaterMode, _, cx| {
                    workspace.toggle_theater_mode(cx)
                }))
            });
        let element = self.register_channel_actions(element, window, cx);
        self.register_sidebar_actions(element, cx)
    }

    fn register_channel_actions(
        &self,
        element: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        macro_rules! pane_actions {
            ($element:expr, $($action:ident => $handler:expr),* $(,)?) => {
                $element$(.on_action(cx.listener(|workspace, _: &$action, window, cx| {
                    if workspace.dialog.is_none() && let Some(pane) = workspace.target_pane(window, cx) {
                        pane.update(cx, |pane, cx| ($handler)(pane, window, cx));
                    }
                })))*
            };
        }
        let element = element.when(self.target_stream(window, cx).is_some(), |element| {
            element
                .on_action(cx.listener(|workspace, _: &WatchStream, window, cx| {
                    if let Some(login) = workspace.target_stream(window, cx) {
                        workspace.watch_channel(&login, window, cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &PopOutStream, window, cx| {
                    if let Some(login) = workspace.target_stream(window, cx) {
                        workspace.pop_out_stream(&login, window, cx);
                    }
                }))
        });
        if self.target_pane(window, cx).is_none() {
            return element;
        }
        let element = pane_actions!(
            element,
            OpenChatters => ChatPane::open_chatters,
            ToggleChatModes => ChatPane::toggle_chat_modes,
            OpenTwitch => |pane: &mut ChatPane, _, cx: &mut Context<ChatPane>| cx.open_url(&pane.channel_url()),
            OpenChatlogs => |pane: &mut ChatPane, _, cx: &mut Context<ChatPane>| cx.open_url(&pane.logs_url()),
            JumpToLatest => |pane: &mut ChatPane, _, cx| pane.jump_to_latest(cx),
            ToggleScrolling => |pane: &mut ChatPane, _, cx| pane.toggle_scrolling(cx),
        );
        element
            .on_action(cx.listener(|workspace, _: &CloseChannel, window, cx| {
                if workspace.dialog.is_none()
                    && let Some(pane) = workspace.target_pane(window, cx)
                {
                    let login = pane.read(cx).login().to_owned();
                    let focused = pane.read(cx).composer_focused(window, cx);
                    workspace.leave_channel(&login, cx);
                    if focused {
                        workspace.pending_composer_focus =
                            workspace.displayed_logins(cx).into_iter().next();
                    }
                }
            }))
            .on_action(cx.listener(|workspace, _: &ToggleEmotePicker, window, cx| {
                workspace.toggle_target_emote_picker(window, cx)
            }))
            .on_action(
                cx.listener(|workspace, _: &ReloadEmotes, _, cx| {
                    workspace.reload_visible_emotes(cx)
                }),
            )
            .on_action(cx.listener(|workspace, _: &FocusComposer, window, cx| {
                if workspace.dialog.is_none()
                    && let Some(pane) = workspace.target_pane(window, cx)
                {
                    pane.update(cx, |pane, cx| pane.focus_composer(window, cx));
                }
            }))
    }

    fn visible_panes(&self, cx: &App) -> Vec<(String, Entity<ChatPane>)> {
        self.displayed_logins(cx)
            .into_iter()
            .filter_map(|login| {
                let pane = self.panes.get(&login)?.clone();
                Some((login, pane))
            })
            .collect()
    }

    pub(super) fn track_focused_pane(&mut self, window: &Window, cx: &App) {
        if let Some((login, _)) = self
            .visible_panes(cx)
            .into_iter()
            .find(|(_, pane)| pane.focus_handle(cx).contains_focused(window, cx))
        {
            self.last_focused_pane = Some(login);
        }
    }

    pub(super) fn target_pane(&self, window: &Window, cx: &App) -> Option<Entity<ChatPane>> {
        if self.notifications_fill_window(window) {
            return None;
        }
        let panes = self.visible_panes(cx);
        if let Some((_, pane)) = panes
            .iter()
            .find(|(_, pane)| pane.focus_handle(cx).contains_focused(window, cx))
        {
            return Some(pane.clone());
        }
        if let Some(last) = &self.last_focused_pane
            && let Some((_, pane)) = panes.iter().find(|(login, _)| login == last)
        {
            return Some(pane.clone());
        }
        panes.into_iter().next().map(|(_, pane)| pane)
    }

    fn composer_focused(&self, window: &Window, cx: &App) -> bool {
        self.visible_panes(cx)
            .iter()
            .any(|(_, pane)| pane.read(cx).composer_focused(window, cx))
    }

    fn toggle_target_emote_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let Some(pane) = self.target_pane(window, cx) else {
            return;
        };
        pane.update(cx, |pane, cx| {
            if !pane.toggle_emote_picker(window, cx) {
                pane.focus_composer(window, cx);
            }
        });
    }

    fn reload_visible_emotes(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let logins = self.displayed_logins(cx);
        self.session.update(cx, |session, cx| {
            for login in &logins {
                session.reload_room_emotes(login, cx);
            }
        });
    }

    pub(super) fn toggle_do_not_disturb(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.config(cx).highlights.do_not_disturb_enabled;
        self.update_config(cx, |config| {
            let mut next = config.clone();
            next.highlights.do_not_disturb_enabled = enabled;
            next
        });
        self.push_toast(
            NoticeLevel::Success,
            if enabled {
                "Do not disturb is on".to_owned()
            } else {
                "Do not disturb is off".to_owned()
            },
            cx,
        );
    }

    fn cycle_sidebar(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.config(cx);
        let entries = sidebar_entries(config);
        if entries.len() < 2 || self.dialog.is_some() {
            return;
        }
        let active = active_split(config);
        let login = active_channel_login(config);
        let current = entries.iter().position(|(_, entry)| match entry {
            SidebarEntry::Split(split, _) => active.is_some_and(|s| s.id == split.id),
            SidebarEntry::Channel(channel) => active.is_none() && channel.login == login,
        });
        let index = match (current, forward) {
            (Some(i), true) => (i + 1) % entries.len(),
            (Some(i), false) => (i + entries.len() - 1) % entries.len(),
            (None, true) => 0,
            (None, false) => entries.len() - 1,
        };
        let (key, entry) = &entries[index];
        self.activate_entry(key, entry, window, cx);
    }

    fn focus_neighbor(
        &mut self,
        edge: SplitLayoutEdge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let Some(current) = self.target_pane(window, cx) else {
            return;
        };
        let geometry = self.geometry.borrow();
        let Some(login) = geometry.neighbor(current.read(cx).login(), edge) else {
            return;
        };
        if let Some(pane) = self.panes.get(login) {
            pane.update(cx, |pane, cx| pane.focus_composer(window, cx));
            self.last_focused_pane = Some(login.to_owned());
        }
    }

    fn select_sidebar_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let Some((key, entry)) = sidebar_entries(self.config(cx)).into_iter().nth(index) else {
            return;
        };
        self.activate_entry(&key, &entry, window, cx);
    }

    fn activate_entry(
        &mut self,
        key: &str,
        entry: &SidebarEntry,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let composer_was_focused = self.composer_focused(window, cx);
        if self.notifications_fill_window(window) {
            self.close_menu(cx);
        }
        self.select_sidebar_entry(key, cx);
        if composer_was_focused && let Some(login) = entry_login(entry) {
            self.pending_composer_focus = Some(login);
            cx.notify();
        }
    }

    pub(super) fn apply_pending_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(login) = self.pending_composer_focus.take() {
            if let Some(pane) = self.panes.get(&login) {
                pane.update(cx, |pane, cx| pane.focus_composer(window, cx));
                self.last_focused_pane = Some(login);
            }
            return;
        }
        if self.dialog.is_none()
            && let Some(handle) = self.focus_return.take()
        {
            if handle.is_focused(window) {
                return;
            }
            window.focus(&handle, cx);
            return;
        }
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::{Textarea, TextareaState};
    use gpui_kit::{
        AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
        Render, TestAppContext, Window, div,
    };

    use super::{
        KEY_CONTEXT, SearchMessages, SelectSidebarEntry3, SelectSidebarEntry10, ToggleSettings,
        bind_keys,
    };

    struct Host {
        focus: FocusHandle,
        input: Entity<TextareaState>,
        settings: usize,
        searches: usize,
        selected: Vec<usize>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|host, _: &SearchMessages, _, _| host.searches += 1))
                .on_action(cx.listener(|host, _: &ToggleSettings, _, _| host.settings += 1))
                .on_action(cx.listener(|host, _: &SelectSidebarEntry3, _, _| host.selected.push(2)))
                .on_action(
                    cx.listener(|host, _: &SelectSidebarEntry10, _, _| host.selected.push(9)),
                )
                .child(Textarea::new(&self.input))
        }
    }

    #[gpui_kit::test]
    fn shortcuts_reach_the_workspace_from_text_inputs(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::UiPrefs::init(crate::ui_state::UiStateStore::new(dir.path().into()), cx);
            bind_keys(cx);
        });
        let (host, cx) = cx.add_window_view(|window, cx| Host {
            focus: cx.focus_handle(),
            input: cx.new(|cx| TextareaState::new(window, cx)),
            settings: 0,
            searches: 0,
            selected: Vec::new(),
        });
        cx.update(|window, cx| {
            let input = host.read(cx).input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.run_until_parked();

        cx.simulate_keystrokes(secondary!("."));
        cx.simulate_keystrokes(secondary!(","));
        cx.simulate_keystrokes(secondary!("f"));
        cx.simulate_keystrokes(secondary!("3"));
        cx.simulate_keystrokes(secondary!("0"));

        host.read_with(cx, |host, _| {
            assert_eq!(host.settings, 1);
            assert_eq!(host.searches, 1);
            assert_eq!(host.selected, vec![2, 9]);
        });

        cx.update(|_, cx| {
            super::save(
                [
                    ("SearchMessages".into(), Some("f7".into())),
                    ("SelectSidebarEntry3".into(), None),
                ]
                .into(),
                cx,
            );
        });
        cx.simulate_keystrokes(secondary!("f"));
        cx.simulate_keystrokes("alt-f");
        cx.simulate_keystrokes(secondary!("3"));
        cx.simulate_keystrokes("ctrl-shift-k");
        cx.simulate_keystrokes("f7");
        host.read_with(cx, |host, _| {
            assert_eq!(host.searches, 2);
            assert_eq!(host.selected, vec![2, 9]);
        });

        cx.update(|window, cx| {
            let focus = host.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes(secondary!("."));
        cx.simulate_keystrokes(secondary!(","));
        host.read_with(cx, |host, _| assert_eq!(host.settings, 2));
    }
}
