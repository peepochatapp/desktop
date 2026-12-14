use gpui_kit::{
    App, Context, Div, Entity, Focusable, InteractiveElement, KeyBinding, Stateful, Window, actions,
};
use peepochat_config::{AppConfig, active_channel_login, active_split};

use super::sidebar::{SidebarEntry, sidebar_entries};
use super::{Dialog, Workspace};
use crate::chat::pane::ChatPane;
use crate::session::NoticeLevel;

actions!(
    peepochat,
    [
        AddChannel,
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

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(secondary!("t"), AddChannel, None),
        KeyBinding::new(
            secondary!("c"),
            crate::chat::pane::CopySelection,
            Some(crate::chat::pane::SELECTION_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "escape",
            crate::chat::pane::ClearSelection,
            Some(crate::chat::pane::SELECTION_KEY_CONTEXT),
        ),
        KeyBinding::new(secondary!("."), ToggleSettings, None),
        KeyBinding::new(secondary!("."), ToggleSettings, Some("Input")),
        KeyBinding::new(secondary!(","), ToggleSettings, None),
        KeyBinding::new(secondary!("s"), ToggleSidebar, None),
        KeyBinding::new(secondary!("e"), ToggleEmotePicker, None),
        KeyBinding::new(secondary!("r"), ReloadEmotes, None),
        KeyBinding::new(secondary!("l"), FocusComposer, None),
        KeyBinding::new(secondary!("f"), SearchMessages, None),
        KeyBinding::new(secondary!("f"), SearchMessages, Some("Input")),
        KeyBinding::new("alt-f", SearchMessages, None),
        KeyBinding::new(secondary!("n"), ToggleNotifications, None),
        KeyBinding::new(secondary!("shift-n"), ToggleDoNotDisturb, None),
        KeyBinding::new(secondary!("1"), SelectSidebarEntry1, None),
        KeyBinding::new(secondary!("2"), SelectSidebarEntry2, None),
        KeyBinding::new(secondary!("3"), SelectSidebarEntry3, None),
        KeyBinding::new(secondary!("4"), SelectSidebarEntry4, None),
        KeyBinding::new(secondary!("5"), SelectSidebarEntry5, None),
        KeyBinding::new(secondary!("6"), SelectSidebarEntry6, None),
        KeyBinding::new(secondary!("7"), SelectSidebarEntry7, None),
        KeyBinding::new(secondary!("8"), SelectSidebarEntry8, None),
        KeyBinding::new(secondary!("9"), SelectSidebarEntry9, None),
        KeyBinding::new(secondary!("0"), SelectSidebarEntry10, None),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    AddChannel,
    Login,
}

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
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        macro_rules! select_entries {
            ($element:expr, $($action:ident => $index:expr),* $(,)?) => {
                $element$(.on_action(cx.listener(|workspace, _: &$action, window, cx| {
                    workspace.select_sidebar_index($index, window, cx)
                })))*
            };
        }
        let element =
            element
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|workspace, _: &AddChannel, window, cx| {
                    workspace.toggle_add_channel(window, cx)
                }))
                .on_action(cx.listener(|workspace, _: &ToggleSettings, window, cx| {
                    if workspace.surface().is_none() {
                        workspace.open_settings(window, cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &ToggleSidebar, _, cx| {
                    if workspace.surface().is_none() {
                        workspace.toggle_sidebar(cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &ToggleEmotePicker, window, cx| {
                    workspace.toggle_target_emote_picker(window, cx)
                }))
                .on_action(cx.listener(|workspace, _: &ReloadEmotes, _, cx| {
                    workspace.reload_visible_emotes(cx)
                }))
                .on_action(cx.listener(|workspace, _: &FocusComposer, window, cx| {
                    if workspace.surface().is_none()
                        && let Some(pane) = workspace.target_pane(window, cx)
                    {
                        pane.update(cx, |pane, cx| pane.focus_composer(window, cx));
                    }
                }))
                .on_action(cx.listener(|workspace, _: &SearchMessages, window, cx| {
                    if workspace.surface().is_none() {
                        workspace.open_search(None, window, cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &ToggleNotifications, _, cx| {
                    if workspace.surface().is_none() {
                        workspace.toggle_notifications(cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &ToggleDoNotDisturb, _, cx| {
                    if workspace.surface().is_none() {
                        workspace.toggle_do_not_disturb(cx);
                    }
                }));
        select_entries!(
            element,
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
        )
    }

    fn surface(&self) -> Option<Surface> {
        self.dialog.as_ref().map(|dialog| match dialog {
            Dialog::AddChannel(_) => Surface::AddChannel,
            Dialog::Login(_) => Surface::Login,
        })
    }

    fn visible_panes(&self, cx: &App) -> Vec<(String, Entity<ChatPane>)> {
        visible_logins(self.config(cx))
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

    fn target_pane(&self, window: &Window, cx: &App) -> Option<Entity<ChatPane>> {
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

    fn toggle_add_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.surface() {
            None => self.open_add_channel(window, cx),
            Some(Surface::AddChannel) => self.close_dialog(cx),
            Some(_) => {}
        }
    }

    fn toggle_target_emote_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.surface().is_some() {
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
        if self.surface().is_some() {
            return;
        }
        let logins = visible_logins(self.config(cx));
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

    fn select_sidebar_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.surface().is_some() {
            return;
        }
        let composer_was_focused = self.composer_focused(window, cx);
        let Some((key, entry)) = sidebar_entries(self.config(cx)).into_iter().nth(index) else {
            return;
        };
        self.select_sidebar_entry(&key, cx);
        if composer_was_focused && let Some(login) = entry_login(&entry) {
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
        cx.update(|cx| {
            gpui_kit::init(cx);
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
            assert_eq!(host.settings, 2);
            assert_eq!(host.searches, 1);
            assert_eq!(host.selected, vec![2, 9]);
        });

        cx.update(|window, cx| {
            let focus = host.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes(secondary!("."));
        host.read_with(cx, |host, _| assert_eq!(host.settings, 3));
    }
}
