use gpui_kit::component::input;
use gpui_kit::{Action, App, Global, Menu, MenuItem, OsAction, SystemMenuType, Window, actions};

use crate::about::Page;
use crate::background;
use crate::settings::SettingsPage;
use crate::shell::hotkeys::{
    AddChannel, CloseChannel, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp,
    JumpToLatest, OpenChatlogs, OpenChatters, OpenTwitch, ReloadEmotes, SearchMessages,
    ToggleChatModes, ToggleDoNotDisturb, ToggleEmotePicker, ToggleNotifications, ToggleSidebar,
};
use crate::updates;

actions!(
    peepochat,
    [
        OpenAbout,
        CheckForUpdates,
        OpenSettings,
        OpenAccounts,
        HideApp,
        HideOtherApps,
        ShowAllApps,
        Quit,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullScreen,
        ToggleTheaterMode,
        WatchStream,
        PopOutStream,
        SelectNextEntry,
        SelectPreviousEntry,
        OpenRepository,
        OpenReleaseNotes,
        ReportIssue,
        OpenLicenses,
    ]
);

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const NEW_ISSUE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new");

pub type SystemKey = (&'static str, fn() -> Box<dyn Action>);

pub const SYSTEM_KEYS: &[SystemKey] = if cfg!(target_os = "macos") {
    &[
        ("cmd-q", || Box::new(Quit)),
        ("cmd-h", || Box::new(HideApp)),
        ("alt-cmd-h", || Box::new(HideOtherApps)),
        ("cmd-w", || Box::new(CloseWindow)),
        ("cmd-m", || Box::new(MinimizeWindow)),
        ("ctrl-cmd-f", || Box::new(ToggleFullScreen)),
    ]
} else {
    &[]
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct State {
    sidebar: bool,
    notifications: bool,
    theater: bool,
    do_not_disturb: bool,
}

impl State {
    fn current(cx: &App) -> Self {
        let do_not_disturb = background::session(cx)
            .read(cx)
            .config()
            .highlights
            .do_not_disturb_enabled;
        match background::main_workspace(cx) {
            Some(workspace) => {
                let workspace = workspace.read(cx);
                Self {
                    sidebar: workspace.sidebar_visible(),
                    notifications: workspace.notifications_open(),
                    theater: workspace.is_theater_active(),
                    do_not_disturb,
                }
            }
            None => Self {
                do_not_disturb,
                ..Self::default()
            },
        }
    }
}

struct Menus(State);

impl Global for Menus {}

#[cfg(target_os = "macos")]
pub fn prepare() {
    use objc2_foundation::{NSString, NSUserDefaults};

    NSUserDefaults::standardUserDefaults()
        .setBool_forKey(false, &NSString::from_str("NSFullScreenMenuItemEverywhere"));
}

pub fn init(cx: &mut App) {
    register_actions(cx);
    let state = State::current(cx);
    cx.set_global(Menus(state));
    refresh(cx);
    let session = background::session(cx);
    cx.observe(&session, |_, cx| sync(cx)).detach();
}

pub fn refresh(cx: &App) {
    if let Some(Menus(state)) = cx.try_global::<Menus>() {
        cx.set_menus(menu_bar(*state));
        cx.set_dock_menu(vec![
            MenuItem::action("Add Channel…", AddChannel),
            do_not_disturb(*state),
        ]);
    }
}

pub fn sync(cx: &mut App) {
    let Some(Menus(previous)) = cx.try_global::<Menus>() else {
        return;
    };
    let state = State::current(cx);
    if *previous != state {
        cx.set_global(Menus(state));
        refresh(cx);
    }
}

fn do_not_disturb(state: State) -> MenuItem {
    MenuItem::action("Do Not Disturb", ToggleDoNotDisturb).checked(state.do_not_disturb)
}

fn menu_bar(state: State) -> Vec<Menu> {
    vec![
        Menu::new("Peepochat").items([
            MenuItem::action("About Peepochat", OpenAbout),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Accounts…", OpenAccounts),
            do_not_disturb(state),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Peepochat", HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit Peepochat", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Add Channel…", AddChannel),
            MenuItem::separator(),
            MenuItem::action("Close Channel", CloseChannel),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Search Messages…", SearchMessages),
        ]),
        Menu::new("View").items([
            MenuItem::action(
                if state.sidebar {
                    "Hide Sidebar"
                } else {
                    "Show Sidebar"
                },
                ToggleSidebar,
            ),
            MenuItem::action(
                if state.notifications {
                    "Hide Notifications"
                } else {
                    "Show Notifications"
                },
                ToggleNotifications,
            ),
            MenuItem::action("Emote Picker", ToggleEmotePicker),
            MenuItem::separator(),
            MenuItem::action("Theater Mode", ToggleTheaterMode).checked(state.theater),
            MenuItem::action("Toggle Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Channel").items([
            MenuItem::action("Watch Stream", WatchStream),
            MenuItem::action("Pop Out Stream", PopOutStream),
            MenuItem::separator(),
            MenuItem::action("Chatters", OpenChatters),
            MenuItem::action("Chat Modes", ToggleChatModes),
            MenuItem::action("Jump to Latest Message", JumpToLatest),
            MenuItem::action("Reload Emotes", ReloadEmotes),
            MenuItem::separator(),
            MenuItem::action("Open on Twitch", OpenTwitch),
            MenuItem::action("Open in Chatlogs", OpenChatlogs),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Next Sidebar Entry", SelectNextEntry),
            MenuItem::action("Previous Sidebar Entry", SelectPreviousEntry),
            MenuItem::submenu(Menu::new("Focus Pane").items([
                MenuItem::action("Left", FocusPaneLeft),
                MenuItem::action("Right", FocusPaneRight),
                MenuItem::action("Up", FocusPaneUp),
                MenuItem::action("Down", FocusPaneDown),
            ])),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Peepochat on GitHub", OpenRepository),
            MenuItem::action("Release Notes", OpenReleaseNotes),
            MenuItem::action("Report an Issue", ReportIssue),
            MenuItem::separator(),
            MenuItem::action("Open Source Licenses", OpenLicenses),
        ]),
    ]
}

fn register_actions(cx: &mut App) {
    cx.on_action(|_: &OpenAbout, cx| open_about(Page::Overview, cx))
        .on_action(|_: &CheckForUpdates, cx| {
            updates::refresh(cx);
            open_about(Page::Overview, cx);
        })
        .on_action(|_: &OpenLicenses, cx| open_about(Page::Licenses, cx))
        .on_action(|_: &OpenSettings, cx| {
            background::defer(
                |workspace, window, cx| workspace.open_settings(window, cx),
                cx,
            )
        })
        .on_action(|_: &OpenAccounts, cx| {
            background::defer(
                |workspace, window, cx| {
                    workspace.open_settings_page(SettingsPage::Accounts, window, cx)
                },
                cx,
            )
        })
        .on_action(|_: &AddChannel, cx| {
            background::defer(
                |workspace, window, cx| workspace.open_add_channel(window, cx),
                cx,
            )
        })
        .on_action(|_: &ToggleDoNotDisturb, cx| {
            background::session(cx).update(cx, |session, cx| {
                session.update_config(cx, |config| {
                    let mut next = config.clone();
                    next.highlights.do_not_disturb_enabled =
                        !next.highlights.do_not_disturb_enabled;
                    next
                })
            });
        })
        .on_action(|_: &HideApp, cx| cx.hide())
        .on_action(|_: &HideOtherApps, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps())
        .on_action(|_: &Quit, cx| cx.quit())
        .on_action(|_: &CloseWindow, cx| with_active_window(Window::remove_window, cx))
        .on_action(|_: &MinimizeWindow, cx| {
            with_active_window(|window| window.minimize_window(), cx)
        })
        .on_action(|_: &OpenRepository, cx| cx.open_url(REPOSITORY))
        .on_action(|_: &OpenReleaseNotes, cx| cx.open_url(updates::RELEASES))
        .on_action(|_: &ReportIssue, cx| cx.open_url(NEW_ISSUE));
}

fn open_about(page: Page, cx: &mut App) {
    background::defer(
        move |workspace, window, cx| workspace.open_about_page(page, window, cx),
        cx,
    );
}

fn with_active_window(action: impl FnOnce(&mut Window) + 'static, cx: &mut App) {
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| action(window));
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AnyWindowHandle, Entity, OwnedMenuItem, TestAppContext};

    use super::*;
    use crate::session::Session;
    use crate::shell::hotkeys;
    use crate::windows::tests::workspace;

    struct Fixture {
        _dir: tempfile::TempDir,
        main: AnyWindowHandle,
        session: Entity<Session>,
    }

    fn fixture(cx: &mut TestAppContext) -> Fixture {
        let (_dir, main, _, session) = workspace(cx);
        cx.update(|cx| {
            cx.set_global(updates::Status::Checking);
            init(cx);
        });
        main.update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        Fixture {
            _dir,
            main,
            session,
        }
    }

    fn collect(items: Vec<OwnedMenuItem>, found: &mut Vec<(String, Box<dyn Action>, bool)>) {
        for item in items {
            match item {
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    ..
                } => found.push((name.to_string(), action, checked)),
                OwnedMenuItem::Submenu(menu) => collect(menu.items, found),
                OwnedMenuItem::Separator | OwnedMenuItem::SystemMenu(_) => {}
            }
        }
    }

    fn items(cx: &mut TestAppContext) -> Vec<(String, Box<dyn Action>, bool)> {
        let mut found = Vec::new();
        for menu in cx.update(|cx| cx.get_menus()).unwrap() {
            collect(menu.items, &mut found);
        }
        found
    }

    fn unavailable(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
        let items = items(cx);
        window
            .update(cx, |_, window, cx| {
                items
                    .into_iter()
                    .filter(|(_, action, _)| !window.is_action_available(action.as_ref(), cx))
                    .map(|(name, ..)| name)
                    .collect()
            })
            .unwrap()
    }

    fn dispatch(window: AnyWindowHandle, action: impl Action, cx: &mut TestAppContext) {
        window
            .update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .unwrap();
        cx.run_until_parked();
    }

    fn opened(before: &[AnyWindowHandle], cx: &TestAppContext) -> AnyWindowHandle {
        let mut opened = cx
            .windows()
            .into_iter()
            .filter(|window| !before.contains(window));
        let window = opened.next().expect("a window should have opened");
        assert!(opened.next().is_none());
        window
    }

    #[gpui_kit::test]
    fn only_items_with_nothing_to_act_on_are_greyed_out(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        dispatch(fixture.main, hotkeys::FocusComposer, cx);
        assert_eq!(
            unavailable(fixture.main, cx),
            [
                "Undo",
                "Redo",
                "Cut",
                "Theater Mode",
                "Left",
                "Right",
                "Up",
                "Down"
            ]
        );
    }

    #[gpui_kit::test]
    fn menu_matches_the_window_before_anything_changes(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        cx.update(|cx| cx.set_global(Menus(State::default())));
        main.update(cx, |_, window, cx| {
            background::attach(&workspace, window, cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert!(items(cx).iter().any(|(name, ..)| name == "Hide Sidebar"));
    }

    #[gpui_kit::test]
    fn app_items_work_behind_the_login_dialog(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        cx.update(init);
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open_login(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        let missing = unavailable(main, cx);
        for name in ["Hide Sidebar", "Search Messages…", "Next Sidebar Entry"] {
            assert!(missing.iter().any(|item| item == name), "{name}");
        }
        dispatch(main, ToggleDoNotDisturb, cx);
        session.read_with(cx, |session, _| {
            assert!(session.config().highlights.do_not_disturb_enabled)
        });
        dispatch(main, AddChannel, cx);
        assert_eq!(cx.windows().len(), 2);
    }

    #[gpui_kit::test]
    fn popped_out_streams_can_go_fullscreen_right_away(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        dispatch(fixture.main, PopOutStream, cx);
        let popout = opened(&[fixture.main], cx);
        let missing = unavailable(popout, cx);
        for name in ["Zoom", "Toggle Full Screen"] {
            assert!(!missing.iter().any(|item| item == name), "{name}");
        }
    }

    #[gpui_kit::test]
    fn channel_items_need_a_channel(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        dispatch(fixture.main, CloseChannel, cx);
        dispatch(fixture.main, CloseChannel, cx);
        fixture.session.read_with(cx, |session, _| {
            assert!(session.config().twitch.channels.is_empty())
        });
        let unavailable = unavailable(fixture.main, cx);
        for name in ["Close Channel", "Watch Stream", "Chatters", "Reload Emotes"] {
            assert!(unavailable.iter().any(|item| item == name), "{name}");
        }
        assert!(!unavailable.iter().any(|item| item == "Add Channel…"));
    }

    #[gpui_kit::test]
    fn app_items_work_from_other_windows(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        dispatch(fixture.main, OpenSettings, cx);
        let settings = opened(&[fixture.main], cx);
        let missing = unavailable(settings, cx);
        assert!(missing.iter().any(|item| item == "Hide Sidebar"));
        for name in [
            "Settings…",
            "Add Channel…",
            "Close Window",
            "Zoom",
            "Quit Peepochat",
        ] {
            assert!(!missing.iter().any(|item| item == name), "{name}");
        }

        dispatch(settings, OpenSettings, cx);
        assert_eq!(cx.windows().len(), 2);

        dispatch(settings, OpenLicenses, cx);
        let about = opened(&[fixture.main, settings], cx);
        assert!(unavailable(about, cx).iter().any(|item| item == "Zoom"));
        dispatch(about, OpenAbout, cx);
        dispatch(about, OpenLicenses, cx);
        assert_eq!(cx.windows().len(), 3);

        about
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        dispatch(about, CloseWindow, cx);
        assert_eq!(cx.windows().len(), 2);
        assert!(!cx.windows().contains(&about));
    }

    #[gpui_kit::test]
    fn settings_shortcut_opens_settings_from_other_windows(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        dispatch(fixture.main, OpenAbout, cx);
        let about = opened(&[fixture.main], cx);
        let key = if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-."
        };
        cx.simulate_keystrokes(about, key);
        cx.run_until_parked();
        let settings = opened(&[fixture.main, about], cx);
        cx.simulate_keystrokes(settings, key);
        cx.run_until_parked();
        assert!(!cx.windows().contains(&settings));
    }

    #[gpui_kit::test]
    fn labels_and_checkmarks_follow_the_app(cx: &mut TestAppContext) {
        let fixture = fixture(cx);
        let names = |cx: &mut TestAppContext| {
            items(cx)
                .into_iter()
                .map(|(name, ..)| name)
                .collect::<Vec<_>>()
        };
        let checked = |cx: &mut TestAppContext| {
            items(cx)
                .into_iter()
                .filter(|(_, _, checked)| *checked)
                .map(|(name, ..)| name)
                .collect::<Vec<_>>()
        };
        assert!(names(cx).contains(&"Hide Sidebar".to_owned()));
        assert!(names(cx).contains(&"Show Notifications".to_owned()));
        assert!(checked(cx).is_empty());

        dispatch(fixture.main, ToggleSidebar, cx);
        dispatch(fixture.main, ToggleNotifications, cx);
        dispatch(fixture.main, ToggleDoNotDisturb, cx);
        assert!(names(cx).contains(&"Show Sidebar".to_owned()));
        assert!(names(cx).contains(&"Hide Notifications".to_owned()));
        assert_eq!(checked(cx), ["Do Not Disturb"]);

        dispatch(fixture.main, OpenSettings, cx);
        let settings = opened(&[fixture.main], cx);
        dispatch(settings, ToggleDoNotDisturb, cx);
        assert!(checked(cx).is_empty());
        assert!(names(cx).contains(&"Show Notifications".to_owned()));
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn custom_shortcuts_take_over_system_keys(cx: &mut TestAppContext) {
        let _fixture = fixture(cx);
        let bound = |action: &dyn Action, cx: &mut TestAppContext| {
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(action)
                    .count()
            })
        };
        assert_eq!(bound(&CloseWindow, cx), 1);
        cx.update(|cx| hotkeys::save([("CloseChannel".into(), Some("cmd-w".into()))].into(), cx));
        assert_eq!(bound(&CloseWindow, cx), 0);
        cx.update(|cx| hotkeys::save(Default::default(), cx));
        assert_eq!(bound(&CloseWindow, cx), 1);
    }
}
