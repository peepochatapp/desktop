#[cfg(target_os = "macos")]
#[path = "windows/macos.rs"]
mod macos;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyElement, App, Bounds, Div, Entity, FontWeight, InteractiveElement, ParentElement, Pixels,
    Point, SharedString, Size, Styled, Subscription, Window, WindowBounds, WindowDecorations,
    WindowOptions, div, prelude::FluentBuilder, px, relative,
};

use crate::assets;
use crate::menus::{ToggleFullScreen, ZoomWindow};
use crate::theme::{ActivePalette, ui_font};
use crate::ui::text::TailwindText;
use crate::ui::tooltip::TooltipLayer;

pub const MAIN_MIN_SIZE: Size<Pixels> = Size {
    width: px(400.),
    height: px(360.),
};

pub fn options(bounds: WindowBounds, minimum: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        icon: assets::window_icon(),
        window_bounds: Some(bounds),
        window_min_size: Some(minimum),
        app_id: Some("lol.rcw.peepochat".into()),
        window_decorations: Some(WindowDecorations::Client),
        inactive_frame_interval: None,
        ..TitleBar::window_options()
    }
}

pub fn floating_options(
    parent: &Window,
    position: Option<Point<Pixels>>,
    size: Size<Pixels>,
    minimum: Size<Pixels>,
    cx: &App,
) -> WindowOptions {
    let mut options = secondary_options(parent, position, size, minimum, cx);
    if cfg!(target_os = "linux") {
        options.kind = gpui_kit::WindowKind::Floating;
    }
    options
}

pub fn secondary_options(
    parent: &Window,
    position: Option<Point<Pixels>>,
    size: Size<Pixels>,
    minimum: Size<Pixels>,
    cx: &App,
) -> WindowOptions {
    let display = parent.display(cx);
    let parent = parent.bounds();
    let mut bounds = match position {
        Some(position) => Bounds::new(parent.origin + position, size),
        None => Bounds::centered_at(parent.center(), size),
    };
    if let Some(display) = &display {
        let area = display.visible_bounds();
        bounds.size = bounds.size.min(&area.size);
        bounds.origin = bounds.origin.clamp(
            &area.origin,
            &(area.bottom_right() - Point::from(bounds.size)),
        );
    }
    WindowOptions {
        display_id: display.map(|display| display.id()),
        ..options(WindowBounds::Windowed(bounds), minimum.min(&bounds.size))
    }
}

pub fn zoom_actions<E: InteractiveElement>(element: E) -> E {
    element
        .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
        .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
}

pub struct WindowFrame {
    title: SharedString,
    tooltips: Entity<TooltipLayer>,
    zoomable: bool,
    _owner_release: Option<Subscription>,
}

impl WindowFrame {
    pub fn new<T: 'static>(
        owner: &Entity<T>,
        title: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let owner_release =
            cx.observe_release_in(owner, window, |_, window, _| window.remove_window());
        Self {
            _owner_release: Some(owner_release),
            ..Self::standalone(title, window, cx)
        }
    }

    pub fn standalone(title: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let title = title.into();
        window.set_window_title(&title);
        Self {
            title,
            tooltips: TooltipLayer::new(window, cx),
            zoomable: true,
            _owner_release: None,
        }
    }

    pub fn without_zoom(mut self, window: &Window) -> Self {
        #[cfg(target_os = "macos")]
        macos::hide_zoom_button(window);
        #[cfg(not(target_os = "macos"))]
        let _ = window;
        self.zoomable = false;
        self
    }

    pub fn set_title(&mut self, title: &str, window: &mut Window) {
        if self.title.as_ref() != title {
            self.title = title.to_owned().into();
            window.set_window_title(title);
        }
    }

    pub fn render(&self, control: Option<AnyElement>, window: &Window, cx: &App) -> Div {
        self.render_with_trailing(control, None, window, cx)
    }

    pub fn render_with_trailing(
        &self,
        control: Option<AnyElement>,
        trailing: Option<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> Div {
        let palette = *cx.palette();
        self.base(cx)
            .child(crate::ui::scroll::smooth_wheel())
            .child(
                TitleBar::new()
                    .h(px(36.))
                    .when(
                        cfg!(target_os = "macos") && window.is_fullscreen(),
                        |this| this.pl_3(),
                    )
                    .bg(palette.sidebar)
                    .border_color(palette.border)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(control)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .tw_text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.title.clone()),
                            ),
                    )
                    .children(trailing),
            )
            .child(self.tooltips.clone())
    }

    pub fn render_fullscreen(&self, cx: &App) -> Div {
        self.base(cx).child(self.tooltips.clone())
    }

    fn base(&self, cx: &App) -> Div {
        let palette = *cx.palette();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .font_family(ui_font(cx))
            .line_height(relative(1.5))
            .when(self.zoomable, zoom_actions)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{
        AnyWindowHandle, AppContext, Context, Entity, IntoElement, Modifiers, Render,
        TestAppContext, VisualContext, VisualTestContext, Window,
    };
    use peepochat_config::{AppConfig, ops};

    use crate::background;
    use crate::chat::composer::{Composer, ComposerEvent};
    use crate::chat::row::UserTarget;
    use crate::runtime;
    use crate::session::Session;
    use crate::shell::{Workspace, hotkeys};
    use crate::theme::{ColorScheme, ThemeMode, apply_theme};
    use crate::ui_state::{UiPrefs, UiStateStore};

    fn default_config() -> AppConfig {
        let config = ops::set_active_channel(&AppConfig::default(), "other");
        ops::set_active_channel(&config, "channel")
    }

    fn offline_session(
        config: AppConfig,
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Session>) {
        let dir = tempfile::tempdir().unwrap();
        runtime::init().unwrap();
        let session = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_app_identity("lol.rcw.peepochat", "Peepochat");
            UiPrefs::init(UiStateStore::new(dir.path().into()), cx);
            hotkeys::bind_keys(cx);
            apply_theme(
                ThemeMode::Dark,
                ColorScheme::Gray,
                cx.window_appearance(),
                cx,
            );
            let session = Session::offline(dir.path().into(), config, cx);
            background::init(session.clone(), cx);
            session
        });
        (dir, session)
    }

    pub(crate) fn workspace(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        AnyWindowHandle,
        Entity<Workspace>,
        Entity<Session>,
    ) {
        let (dir, session) = offline_session(default_config(), cx);
        let handle = cx.add_window(|window, cx| Workspace::new(session.clone(), true, window, cx));
        let root = handle.root(cx).unwrap();
        AnyWindowHandle::from(handle)
            .update(cx, |_, window, cx| background::attach(&root, window, cx))
            .unwrap();
        cx.run_until_parked();
        (dir, handle.into(), root, session)
    }

    pub(crate) struct CountedWorkspace {
        pub _dir: tempfile::TempDir,
        pub workspace: Entity<Workspace>,
        pub session: Entity<Session>,
        pub draws: Rc<Cell<usize>>,
    }

    struct DrawCounter {
        workspace: Entity<Workspace>,
        draws: Rc<Cell<usize>>,
    }

    impl Render for DrawCounter {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.draws.set(self.draws.get() + 1);
            self.workspace.clone()
        }
    }

    pub(crate) fn counted_workspace(
        config: AppConfig,
        cx: &mut TestAppContext,
    ) -> CountedWorkspace {
        let (dir, session) = offline_session(config, cx);
        let draws = Rc::new(Cell::new(0));
        let counter = draws.clone();
        let mut workspace = None;
        cx.add_window(|window, cx| {
            let view = cx.new(|cx| Workspace::new(session.clone(), true, window, cx));
            workspace = Some(view.clone());
            DrawCounter {
                workspace: view,
                draws: counter,
            }
        });
        cx.run_until_parked();
        CountedWorkspace {
            _dir: dir,
            workspace: workspace.unwrap(),
            session,
            draws,
        }
    }

    pub(crate) fn push_chat(
        session: &Entity<Session>,
        channel: &str,
        ids: std::ops::Range<usize>,
        cx: &mut TestAppContext,
    ) {
        for index in ids {
            let messages = peepochat_irc::recent::parse_recent_chat_messages(
                &[format!(
                    "@id={channel}-{index} :alice!alice@alice.tmi.twitch.tv PRIVMSG #{channel} :hello number{index}"
                )],
                chrono::Utc::now(),
            );
            session.update(cx, |session, cx| {
                session.handle_read_events(
                    messages
                        .into_iter()
                        .map(|message| peepochat_model::ChatEvent::Message(Box::new(message)))
                        .collect(),
                    cx,
                )
            });
            cx.run_until_parked();
        }
    }

    fn secondary(cx: &TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
        let windows = cx.windows();
        assert_eq!(windows.len(), 2);
        windows.into_iter().find(|handle| *handle != main).unwrap()
    }

    pub(crate) fn card_window(cx: &mut TestAppContext) -> (tempfile::TempDir, AnyWindowHandle) {
        let (dir, main, workspace, _) = workspace(cx);
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        open_card(&composer, cx);
        (dir, secondary(cx, main))
    }

    #[gpui_kit::test]
    fn settings_test_button_posts_a_native_notification(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(
                    crate::settings::SettingsPage::Notifications,
                    window,
                    cx,
                )
            });
        })
        .unwrap();
        cx.run_until_parked();
        let mut view = VisualTestContext::from_window(secondary(cx, main), cx);
        click(&mut view, "test-notification");
        view.run_until_parked();
        let notifications = cx.shown_system_notifications();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].title.as_ref(), "Peepochat");
    }

    #[gpui_kit::test]
    fn desktop_activation_opens_the_channel_only_for_the_same_account(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        for (tag, expected) in [("different:other", "channel"), (":other", "other")] {
            cx.simulate_system_notification_response(gpui_kit::SystemNotificationResponse {
                tag: tag.into(),
                action_id: None,
            });
            cx.run_until_parked();
            session.read_with(cx, |session, _| {
                assert_eq!(session.config().twitch.active_channel_login, expected)
            });
        }
        assert_eq!(cx.windows(), vec![main]);
    }

    fn seed_chat(session: &Entity<Session>, channel: &str, cx: &mut TestAppContext) {
        let room = session.read_with(cx, |session, _| session.room(channel).unwrap());
        let messages = peepochat_irc::recent::parse_recent_chat_messages(
            &(0..100).map(|i| format!("@id=ping{i} :alice!alice@alice.tmi.twitch.tv PRIVMSG #{channel} :hello number{i}")).collect::<Vec<_>>(),
            chrono::Utc::now(),
        );
        room.update(cx, |room, cx| {
            for message in messages {
                room.push_message(message.into(), None, cx);
            }
        });
        cx.run_until_parked();
    }

    fn jump_from_search(search: &mut VisualTestContext, row: &'static str) {
        let position = search.update(|window, _| {
            let bounds = gpui_kit::base::test_support::find(window, &[], &row.into())
                .unwrap()
                .bounds();
            gpui_kit::point(bounds.center().x, bounds.bottom() - gpui_kit::px(6.))
        });
        search.simulate_mouse_move(position, None, Modifiers::default());
        search.run_until_parked();
        click(search, "jump-ping42");
        search.run_until_parked();
    }

    #[gpui_kit::test]
    fn search_header_and_sort_direction(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        seed_chat(&session, "channel", cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "search-messages");
        view.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        search.simulate_input("in:* number4");
        search.run_until_parked();
        let bounds = |search: &mut VisualTestContext, id: &'static str| {
            search.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into())
                    .unwrap()
                    .bounds()
            })
        };
        let count = bounds(&mut search, "search-count");
        let scope = bounds(&mut search, "search-scope");
        let sort = bounds(&mut search, "search-sort");
        assert!(count.right() <= scope.left() && scope.bottom() <= sort.top());
        let newest = "search-result-channel-ping49";
        let oldest = "search-result-channel-ping4";
        assert!(bounds(&mut search, newest).top() < bounds(&mut search, oldest).top());
        click(&mut search, "search-sort");
        search.run_until_parked();
        assert!(bounds(&mut search, oldest).top() < bounds(&mut search, newest).top());
    }

    #[gpui_kit::test]
    fn search_suggestions_overlay_results_and_accept_exclusions(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        seed_chat(&session, "channel", cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "search-messages");
        view.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        search.simulate_input("in:* !from:bob number42 !in:");
        search.run_until_parked();
        let (menu, row, first) = search.update(|window, _| {
            let bounds = |id| {
                gpui_kit::base::test_support::find(window, &[], &id)
                    .unwrap()
                    .bounds()
            };
            (
                bounds("search-suggestions".into()),
                bounds("search-result-channel-ping42".into()),
                bounds(("suggestion", 0usize).into()),
            )
        });
        assert!(menu.top() < row.center().y && menu.bottom() > row.center().y);
        assert_eq!(first.size.height, gpui_kit::px(28.));
        search.simulate_click(first.center(), Modifiers::default());
        search.run_until_parked();
        search.update(|window, _| {
            assert!(
                gpui_kit::base::test_support::find(window, &[], &"search-suggestions".into())
                    .is_none()
            );
            let result = gpui_kit::base::test_support::find(
                window,
                &[],
                &"search-result-channel-ping42".into(),
            )
            .unwrap();
            assert_eq!(result.bounds().top(), row.top());
        });
    }

    #[gpui_kit::test]
    fn search_reuses_window_and_jumps_to_loaded_message(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        seed_chat(&session, "other", cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "search-messages");
        view.run_until_parked();
        let handle = secondary(cx, main);
        click(&mut view, "search-messages");
        view.run_until_parked();
        assert_eq!(secondary(cx, main), handle);
        let mut search = VisualTestContext::from_window(handle, cx);
        search.simulate_input("in:* from:alice number42");
        search.run_until_parked();
        jump_from_search(&mut search, "search-result-other-ping42");
        search.run_until_parked();
        let pane = workspace.read_with(cx, |workspace, _| workspace.pane_for("other").unwrap());
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position(), Some(("ping42", 42)))
        });
        assert_eq!(cx.windows(), vec![main]);
    }

    #[gpui_kit::test]
    fn quick_actions_are_built_for_the_hovered_row_and_survive_a_drag(cx: &mut TestAppContext) {
        use gpui_kit::{ElementId, MouseButton, px};
        let (_dir, main, workspace, session) = workspace(cx);
        seed_chat(&session, "channel", cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "search-messages");
        view.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        search.simulate_input("in:* number4");
        search.run_until_parked();
        let actions = |search: &mut VisualTestContext| {
            search.update(|window, _| {
                let mut actions = gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .filter_map(|snapshot| match snapshot.path().last() {
                        Some(ElementId::Name(name))
                            if name.starts_with("jump-") || name.starts_with("qa-") =>
                        {
                            Some((name.to_string(), snapshot.bounds(), snapshot.visible()))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                actions.sort_by(|a, b| a.1.left().partial_cmp(&b.1.left()).unwrap());
                actions
            })
        };
        let bounds = |search: &mut VisualTestContext, id: &'static str| {
            search.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into())
                    .unwrap()
                    .bounds()
            })
        };
        let away = bounds(&mut search, "search-count").center();
        search.simulate_mouse_move(away, None, Modifiers::default());
        search.run_until_parked();
        assert!(actions(&mut search).is_empty());

        let row = bounds(&mut search, "search-result-channel-ping42");
        let inside = gpui_kit::point(row.center().x, row.bottom() - px(6.));
        search.simulate_mouse_move(inside, None, Modifiers::default());
        search.run_until_parked();
        let shown = actions(&mut search);
        assert!(shown.len() > 1);
        assert!(shown.iter().all(|(name, bounds, visible)| {
            name.ends_with("-ping42")
                && *visible
                && bounds.top() == row.top() - px(11.)
                && bounds.size.height == px(24.)
        }));
        assert_eq!(shown[0].0, "jump-ping42");
        assert_eq!(shown.last().unwrap().1.right(), row.right() - px(11.));
        let jump = shown[0].1;
        let hidden = shown
            .iter()
            .map(|(name, bounds, _)| (name.clone(), *bounds, false))
            .collect::<Vec<_>>();

        search.simulate_mouse_down(jump.center(), MouseButton::Left, Modifiers::default());
        search.simulate_mouse_move(away, MouseButton::Left, Modifiers::default());
        search.run_until_parked();
        assert_eq!(actions(&mut search), hidden);
        search.simulate_mouse_move(jump.center(), MouseButton::Left, Modifiers::default());
        search.run_until_parked();
        let (target, others): (Vec<_>, Vec<_>) = actions(&mut search)
            .into_iter()
            .partition(|(name, _, _)| name.ends_with("-ping42"));
        assert_eq!(target, shown);
        assert!(others.iter().all(|(_, _, visible)| !visible));
        search.simulate_mouse_up(jump.center(), MouseButton::Left, Modifiers::default());
        search.run_until_parked();
        let pane = workspace.read_with(cx, |workspace, _| workspace.pane_for("channel").unwrap());
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position(), Some(("ping42", 42)))
        });
        assert_eq!(cx.windows(), vec![main]);
    }

    #[gpui_kit::test]
    fn card_search_targets_its_original_channel(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        seed_chat(&session, "channel", cx);
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        open_card(&composer, cx);
        let mut card = VisualTestContext::from_window(secondary(cx, main), cx);
        click(&mut card, "card-search");
        card.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        search.simulate_input("number42");
        search.run_until_parked();
        jump_from_search(&mut search, "search-result-channel-ping42");
        search.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position(), Some(("ping42", 42)))
        });
    }

    #[gpui_kit::test]
    fn search_completion_and_live_timeline_changes(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "search-messages");
        view.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        let has_result = |search: &mut VisualTestContext| {
            search.update(|window, _| {
                gpui_kit::base::test_support::find(
                    window,
                    &[],
                    &"search-result-other-ping42".into(),
                )
                .is_some()
            })
        };
        search.simulate_input("in:ot");
        search.run_until_parked();
        search.simulate_keystrokes("tab");
        search.run_until_parked();
        search.simulate_input("number42");
        search.run_until_parked();
        assert!(!has_result(&mut search));
        seed_chat(&session, "other", cx);
        assert!(has_result(&mut search));
        let room = session.read_with(cx, |session, _| session.room("other").unwrap());
        room.update(cx, |room, cx| room.remove_timeline_entry("ping42", cx));
        search.run_until_parked();
        assert!(!has_result(&mut search));
    }

    #[gpui_kit::test]
    fn desktop_ping_activates_the_exact_message(cx: &mut TestAppContext) {
        let (_dir, _, workspace, session) = workspace(cx);
        seed_chat(&session, "other", cx);
        cx.simulate_system_notification_response(gpui_kit::SystemNotificationResponse {
            tag: ":other:ping37".into(),
            action_id: None,
        });
        cx.run_until_parked();
        let pane = workspace.read_with(cx, |workspace, _| workspace.pane_for("other").unwrap());
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position(), Some(("ping37", 37)))
        });
    }

    fn seed_pings(session: &Entity<Session>, count: usize, cx: &mut TestAppContext) {
        session.update(cx, |session, cx| {
            session.update_config(cx, |current| {
                let mut config = current.clone();
                config
                    .highlights
                    .pings
                    .push(peepochat_config::HighlightPingRule {
                        id: "test".into(),
                        pattern: "hello".into(),
                        enabled: true,
                        notify: true,
                    });
                config
            });
            let messages = peepochat_irc::recent::parse_recent_chat_messages(
                &(0..count)
                    .map(|i| {
                        format!(
                            "@id=ping{i} :alice!alice@alice.tmi.twitch.tv PRIVMSG #other :hello"
                        )
                    })
                    .collect::<Vec<_>>(),
                chrono::Utc::now(),
            );
            session.record_pings("other", messages.iter(), false, |_, _| {});
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn floating_actions_leave_the_end_of_history_accessible(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, ScrollEvent, point, px};
        let (_dir, main, _, session) = workspace(cx);
        seed_pings(&session, 60, cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "notifications");
        view.run_until_parked();
        let bounds = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into())
                    .unwrap()
                    .bounds()
            })
        };
        for enabled in [true, false] {
            let control = bounds(&mut view, "notification-dnd");
            let position = if enabled {
                control.center()
            } else {
                point(control.right() - px(12.), control.center().y)
            };
            view.simulate_click(position, Modifiers::default());
            view.run_until_parked();
            assert_eq!(
                session.read_with(&view.cx, |s, _| s
                    .config()
                    .highlights
                    .do_not_disturb_enabled),
                enabled
            );
        }
        let read = bounds(&mut view, "read-pings");
        let trash = bounds(&mut view, "select-delete");
        click(&mut view, "select-delete");
        view.run_until_parked();
        let close = bounds(&mut view, "cancel-selection");
        assert_eq!(close.left(), trash.left());
        for selected in [true, false] {
            click(&mut view, "select-pings");
            view.run_until_parked();
            assert_eq!(bounds(&mut view, "cancel-selection"), close);
            let select = bounds(&mut view, "select-pings");
            assert_eq!(select.left() - close.right(), px(6.));
            if selected {
                let delete = bounds(&mut view, "delete-selected");
                assert!(select.right() < delete.left());
                assert_eq!(delete.right(), read.right());
            }
        }
        click(&mut view, "cancel-selection");
        view.run_until_parked();
        let position = read.center() - point(px(0.), px(100.));
        view.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
            ..Default::default()
        });
        view.run_until_parked();
        assert_eq!(bounds(&mut view, "read-pings"), read);
        assert!(bounds(&mut view, "older-pings").bottom() < read.top());
        click(&mut view, "older-pings");
        view.run_until_parked();
        assert_eq!(
            session.read_with(&view.cx, |s, _| s.pings.history.rows.len()),
            60
        );
    }

    #[gpui_kit::test]
    fn notifications_fill_narrow_windows_and_keep_selection_on_resize(cx: &mut TestAppContext) {
        use gpui_kit::{px, size};
        let (_dir, main, _, session) = workspace(cx);
        seed_pings(&session, 1, cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "notifications");
        view.run_until_parked();
        click(&mut view, "select-delete");
        view.run_until_parked();
        click(&mut view, "select-pings");
        view.run_until_parked();
        cx.executor()
            .advance_clock(crate::ui::motion::POPOVER_DURATION);
        for width in [400., 640., 639., 980., 400.] {
            cx.simulate_window_resize(main, size(px(width), px(360.)));
            view.run_until_parked();
            view.update(|window, _| {
                let find = |id: &'static str| {
                    gpui_kit::base::test_support::find(window, &[], &id.into())
                        .map(|el| el.bounds())
                };
                let panel = find("notification-center").unwrap();
                assert!(find("delete-selected").is_some());
                if width < 640. {
                    assert_eq!(panel.left(), px(0.));
                    assert_eq!(panel.top(), px(36.));
                    assert_eq!(panel.right(), px(width));
                    assert_eq!(panel.bottom(), px(360.));
                    assert!(find("add-channel").is_none());
                } else {
                    assert_eq!(panel.size.width, px(448.));
                    assert!(find("add-channel").is_some());
                }
            });
        }
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        view.update(|window, _| {
            assert!(
                gpui_kit::base::test_support::find(window, &[], &"add-channel".into()).is_some()
            );
        });
    }

    #[gpui_kit::test]
    fn composer_placeholder_follows_the_active_account(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        session.update(cx, |session, cx| {
            session.mock_connection(cx);
            session.mock_saved_accounts(&["first", "second"], cx);
        });
        let mut view = VisualTestContext::from_window(main, cx);
        view.run_until_parked();
        let placeholder = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                let pane = workspace.read(cx).pane_for("channel").unwrap();
                let composer = pane.read(cx).composer().clone();
                composer.read(cx).applied_placeholder().map(str::to_owned)
            })
        };
        assert_eq!(placeholder(&mut view).as_deref(), Some("Chat as first..."));
        session.update(cx, |session, cx| {
            session.mock_saved_accounts(&["second"], cx)
        });
        view.run_until_parked();
        assert_eq!(placeholder(&mut view).as_deref(), Some("Chat as second..."));
    }

    #[gpui_kit::test]
    fn account_name_shows_in_wide_title_bars(cx: &mut TestAppContext) {
        use gpui_kit::{px, size};
        let (_dir, main, _, session) = workspace(cx);
        session.update(cx, |session, cx| {
            session.mock_saved_accounts(&["first", "second"], cx)
        });
        let mut view = VisualTestContext::from_window(main, cx);
        for width in [640., 639., 980.] {
            cx.simulate_window_resize(main, size(px(width), px(360.)));
            view.run_until_parked();
            view.update(|window, _| {
                let button =
                    gpui_kit::base::test_support::find(window, &[], &"account-menu-button".into())
                        .unwrap()
                        .bounds();
                assert_eq!(button.size.height, px(28.));
                if width < 640. {
                    assert_eq!(button.size.width, px(28.));
                } else {
                    assert!(button.size.width > px(28.));
                }
            });
        }
    }

    #[gpui_kit::test]
    fn notification_menu_marks_read_and_navigates_without_opening_a_window(
        cx: &mut TestAppContext,
    ) {
        let (_dir, main, workspace, session) = workspace(cx);
        seed_chat(&session, "other", cx);
        seed_pings(&session, 1, cx);
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "notifications");
        view.run_until_parked();
        assert!(session.read_with(&view.cx, |s, _| s.pings.history.rows[0].unread));
        for width in [820., 720., 980., 400.] {
            cx.simulate_window_resize(
                main,
                gpui_kit::size(gpui_kit::px(width), gpui_kit::px(600.)),
            );
            view.run_until_parked();
        }
        click(&mut view, "read-pings");
        view.run_until_parked();
        assert!(!session.read_with(&view.cx, |s, _| s.pings.history.rows[0].unread));
        let row = view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"navigate".into())
                .unwrap()
                .bounds()
                .center()
        });
        view.simulate_mouse_move(row, None, Modifiers::default());
        view.run_until_parked();
        click(&mut view, "toggle-read");
        view.run_until_parked();
        assert!(session.read_with(&view.cx, |s, _| s.pings.history.rows[0].unread));
        click(&mut view, "navigate");
        view.run_until_parked();
        session.read_with(&view.cx, |s, _| {
            assert_eq!(s.config().twitch.active_channel_login, "other");
            assert!(s.pings.history.unread.is_empty());
        });
        assert_eq!(cx.windows(), vec![main]);
        let pane = workspace.read_with(cx, |workspace, _| workspace.pane_for("other").unwrap());
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position(), Some(("ping0", 0)))
        });
        for id in [
            "notifications",
            "select-delete",
            "select-pings",
            "select-pings",
            "navigate",
            "delete-selected",
        ] {
            click(&mut view, id);
            view.run_until_parked();
        }
        assert!(session.read_with(&view.cx, |s, _| s.pings.history.rows.is_empty()));
    }

    #[gpui_kit::test]
    fn add_channel_reuses_its_window_and_switches_channels(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        let mut view = VisualTestContext::from_window(main, cx);
        let mut open = |cx: &mut TestAppContext| {
            click(&mut view, "add-channel");
            cx.run_until_parked();
            secondary(cx, main)
        };
        let first = open(cx);
        assert_eq!(open(cx), first);
        cx.simulate_keystrokes(first, "escape");
        assert_eq!(cx.windows(), vec![main]);
        let reopened = open(cx);
        assert_ne!(reopened, first);
        let mut picker = VisualTestContext::from_window(reopened, cx);
        picker.simulate_input("other");
        picker.simulate_keystrokes("enter");
        picker.run_until_parked();
        assert_eq!(cx.windows(), vec![main]);
        session.read_with(cx, |s, _| {
            assert_eq!(s.config().twitch.active_channel_login, "other")
        });
    }

    fn open_picker(
        main: AnyWindowHandle,
        workspace: &Entity<Workspace>,
        cx: &mut TestAppContext,
    ) -> VisualTestContext {
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open_add_channel(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        VisualTestContext::from_window(secondary(cx, main), cx)
    }

    fn saved_logins(session: &Entity<Session>, cx: &TestAppContext) -> Vec<String> {
        session.read_with(cx, |session, _| {
            session
                .config()
                .twitch
                .channels
                .iter()
                .map(|channel| channel.login.clone())
                .collect()
        })
    }

    #[gpui_kit::test]
    fn picker_watches_in_a_popout_without_joining_the_chat(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let saved = saved_logins(&session, cx);
        let mut picker = open_picker(main, &workspace, cx);
        picker.simulate_input("stranger");
        picker.simulate_keystrokes("shift-enter");
        picker.run_until_parked();
        let popout = secondary(cx, main);
        assert_ne!(popout, picker.window_handle());
        cx.update(|cx| assert!(crate::player::StreamPopouts::contains("stranger", cx)));
        assert_eq!(saved_logins(&session, cx), saved);
        session.read_with(cx, |session, _| {
            assert!(session.room("stranger").is_none());
            assert!(session.channel("stranger").is_none());
        });
    }

    #[gpui_kit::test]
    fn picker_joins_docked_streams_until_they_are_closed(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        cx.update(|cx| UiPrefs::update(cx, |state| state.player.open_in_popout = false));
        cx.update(|cx| {
            crate::images::ImageStore::install_failed_for_tests(
                &["https://cdn.example/stranger.png"],
                std::time::Instant::now(),
                cx,
            )
        });
        let saved = saved_logins(&session, cx);
        session.update(cx, |session, _| {
            session.cache_user(peepochat_model::TwitchUser {
                id: "42".into(),
                login: "stranger".into(),
                display_name: "Stranger".into(),
                profile_image_url: "https://cdn.example/stranger.png".into(),
                offline_image_url: String::new(),
                description: String::new(),
                broadcaster_type: String::new(),
                created_at: None,
            })
        });
        let mut picker = open_picker(main, &workspace, cx);
        picker.simulate_input("stranger");
        picker.simulate_keystrokes("left enter");
        picker.run_until_parked();
        assert_eq!(cx.windows(), vec![main]);
        assert_eq!(saved_logins(&session, cx), saved);
        let room = session.read_with(cx, |session, _| {
            let channel = session.channel("stranger").unwrap();
            assert_eq!(channel.display_name.as_deref(), Some("Stranger"));
            assert_eq!(
                channel.profile_image_url.as_deref(),
                Some("https://cdn.example/stranger.png")
            );
            session.room("stranger").unwrap()
        });
        seed_chat(&session, "stranger", cx);

        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| ops::set_active_channel(config, "third"))
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.pane_for("stranger").is_some())
        });

        let mut view = VisualTestContext::from_window(main, cx);
        view.simulate_keystrokes("ctrl-f");
        view.run_until_parked();
        let mut search = VisualTestContext::from_window(secondary(cx, main), cx);
        search.simulate_input("number42");
        search.run_until_parked();
        jump_from_search(&mut search, "search-result-stranger-ping42");
        search.run_until_parked();
        workspace.read_with(cx, |workspace, cx| {
            let pane = workspace.pane_for("stranger").unwrap();
            assert_eq!(
                pane.read(cx).jump_position().map(|(id, _)| id),
                Some("ping42")
            );
        });

        let set_saved = |added: bool, cx: &mut TestAppContext| {
            workspace.update(cx, |workspace, cx| {
                workspace.update_config(cx, |config| {
                    if added {
                        ops::set_active_channel(config, "stranger")
                    } else {
                        ops::remove_channel(config, "stranger")
                    }
                })
            });
            cx.run_until_parked();
        };
        for added in [true, false] {
            set_saved(added, cx);
            session.read_with(cx, |session, _| {
                assert_eq!(session.room("stranger").as_ref(), Some(&room))
            });
        }

        cx.dispatch_action(main, hotkeys::CloseChannel);
        cx.run_until_parked();
        session.read_with(cx, |session, _| {
            assert!(session.room("stranger").is_none());
            assert!(session.channel("stranger").is_none());
        });
        workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.pane_for("stranger").is_none());
            assert!(!workspace.is_watching("stranger", cx));
        });
        assert!(!saved_logins(&session, cx).contains(&"stranger".to_owned()));
    }

    #[gpui_kit::test]
    fn picker_adds_several_channels_and_can_watch_the_last(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let mut picker = open_picker(main, &workspace, cx);
        for login in ["first", "second"] {
            picker.simulate_input(login);
            picker.simulate_keystrokes("ctrl-enter");
            picker.run_until_parked();
            assert_eq!(secondary(cx, main), picker.window_handle());
            assert!(saved_logins(&session, cx).contains(&login.to_owned()));
        }
        picker.simulate_input("third");
        picker.simulate_keystrokes("ctrl-shift-enter");
        picker.run_until_parked();
        assert!(saved_logins(&session, cx).contains(&"third".to_owned()));
        assert_ne!(secondary(cx, main), picker.window_handle());
        cx.update(|cx| assert!(crate::player::StreamPopouts::contains("third", cx)));
        session.read_with(cx, |session, _| assert!(session.room("third").is_some()));
    }

    #[gpui_kit::test]
    fn about_reuses_its_window_and_reopens_after_close(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        cx.update(|cx| cx.set_global(crate::updates::Status::Current(chrono::Local::now())));
        let open = |cx: &mut TestAppContext| {
            main.update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.open_about(window, cx);
                    workspace.open_about(window, cx);
                });
            })
            .unwrap();
            cx.run_until_parked();
            secondary(cx, main)
        };
        let about = open(cx);
        assert_eq!(open(cx), about);
        cx.simulate_keystrokes(about, "escape");
        assert_eq!(cx.windows(), vec![main]);
        assert_ne!(open(cx), about);
    }

    #[gpui_kit::test]
    fn channel_shortcuts_follow_the_focused_split_pane(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                let mut config = ops::open_split_view(config, &["channel", "other"]);
                config.chat.chat_modes_visibility = peepochat_config::ChatModesVisibility::Always;
                config
            });
        });
        cx.run_until_parked();
        let right = workspace.read_with(cx, |workspace, _| workspace.pane_for("other").unwrap());
        cx.dispatch_action(main, hotkeys::FocusComposer);
        cx.simulate_keystrokes(main, "alt-right");
        main.update(cx, |_, window, cx| {
            assert!(right.read(cx).composer_focused(window, cx))
        })
        .unwrap();
        for open in [true, false] {
            cx.simulate_keystrokes(main, "ctrl-m");
            right.read_with(cx, |pane, cx| {
                assert_eq!(pane.modes().read(cx).is_open(), open)
            });
        }
        cx.simulate_keystrokes(main, "ctrl-m");
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                let mut config = config.clone();
                config.chat.chat_modes_visibility = peepochat_config::ChatModesVisibility::Hidden;
                config
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(main, "ctrl-m");
        right.read_with(cx, |pane, cx| assert!(!pane.modes().read(cx).is_open()));
        cx.update(|cx| {
            hotkeys::save(
                [
                    ("OpenTwitch".into(), Some("f6".into())),
                    ("OpenChatlogs".into(), Some("f7".into())),
                ]
                .into(),
                cx,
            )
        });
        cx.simulate_keystrokes(main, "f6");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://www.twitch.tv/other")
        );
        cx.simulate_keystrokes(main, "f7");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://logs.rcw.lol/?channel=other")
        );
        cx.simulate_keystrokes(main, "ctrl-w");
        session.read_with(cx, |session, _| {
            let config = session.config();
            assert_eq!(config.twitch.channels.len(), 1);
            assert_eq!(config.twitch.channels[0].login, "channel");
            assert!(config.layout.active_split_id.is_none());
        });
    }

    #[gpui_kit::test]
    fn sidebar_shortcuts_wrap_and_keep_composer_focus(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        cx.dispatch_action(main, hotkeys::FocusComposer);
        for (key, login) in [("ctrl-tab", "other"), ("ctrl-shift-tab", "channel")] {
            cx.simulate_keystrokes(main, key);
            session.read_with(cx, |session, _| {
                assert_eq!(session.config().twitch.active_channel_login, login)
            });
            main.update(cx, |_, window, cx| {
                let pane = workspace.read(cx).pane_for(login).unwrap();
                assert!(pane.read(cx).composer_focused(window, cx));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn settings_records_cancels_and_resets_live_shortcuts(cx: &mut TestAppContext) {
        let (_dir, main, _, _) = workspace(cx);
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        let settings = secondary(cx, main);
        let mut view = VisualTestContext::from_window(settings, cx);
        click(&mut view, "settings-nav-Keybindings");
        click(&mut view, "key-ToggleSettings");
        view.simulate_keystrokes("escape");
        assert_eq!(secondary(cx, main), settings);
        click(&mut view, "key-ToggleSettings");
        view.simulate_keystrokes("alt-left");
        cx.update(|cx| assert!(UiPrefs::state(cx).keybindings.is_empty()));
        view.simulate_keystrokes("f8");
        cx.update(|cx| {
            assert_eq!(
                UiPrefs::state(cx).keybindings["ToggleSettings"].as_deref(),
                Some("f8")
            )
        });
        view.simulate_keystrokes("f8");
        assert_eq!(cx.windows(), vec![main]);
        cx.simulate_keystrokes(main, "f8");
        let mut view = VisualTestContext::from_window(secondary(cx, main), cx);
        click(&mut view, "settings-nav-Keybindings");
        click(&mut view, "remove-AddChannel");
        cx.update(|cx| assert!(UiPrefs::state(cx).keybindings["AddChannel"].is_none()));
        click(&mut view, "key-AddChannel");
        view.simulate_keystrokes("ctrl-shift-k");
        cx.update(|cx| {
            assert_eq!(
                UiPrefs::state(cx).keybindings["AddChannel"].as_deref(),
                Some("ctrl-shift-k")
            )
        });
        click(&mut view, "reset-key-AddChannel");
        cx.update(|cx| assert!(!UiPrefs::state(cx).keybindings.contains_key("AddChannel")));
        click(&mut view, "reset-keybindings");
        cx.update(|cx| assert!(UiPrefs::state(cx).keybindings.is_empty()));
        view.simulate_keystrokes("f8");
        assert_eq!(cx.windows().len(), 2);
    }

    #[gpui_kit::test]
    fn settings_tiles_choose_the_watch_mode(cx: &mut TestAppContext) {
        use peepochat_config::PlayerMode;
        let (_dir, main, _, session) = workspace(cx);
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        let mut view = VisualTestContext::from_window(secondary(cx, main), cx);
        click(&mut view, "settings-nav-Player");
        for (id, in_popout, mode) in [
            ("settings-watch-multi", false, PlayerMode::Multi),
            ("settings-watch-sidebar", false, PlayerMode::Sidebar),
            ("settings-watch-classic", false, PlayerMode::Classic),
            ("settings-watch-popout", true, PlayerMode::Classic),
        ] {
            click(&mut view, id);
            view.update(|_, cx| {
                assert_eq!(UiPrefs::state(cx).player.open_in_popout, in_popout);
                assert_eq!(session.read(cx).config().player.mode, mode);
            });
        }
    }

    #[gpui_kit::test]
    fn settings_assign_themes_to_light_and_dark_mode(cx: &mut TestAppContext) {
        use crate::theme::{ActivePalette, Look, ThemeChoice};
        let (_dir, main, _, _) = workspace(cx);
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        let mut view = VisualTestContext::from_window(secondary(cx, main), cx);
        let mut assigned = |ids: &[&'static str]| {
            for id in ids {
                click(&mut view, id);
            }
            view.update(|_, cx| {
                let state = UiPrefs::state(cx);
                (
                    state.light_theme.clone(),
                    state.dark_theme.clone(),
                    cx.look().clone(),
                )
            })
        };
        let choice = ThemeChoice::BuiltIn;
        assert_eq!(
            assigned(&["settings-mode-Dark", "theme-dark-Green"]),
            (
                choice(ColorScheme::Green),
                choice(ColorScheme::Green),
                Look::built_in(ColorScheme::Green, true)
            )
        );
        assert_eq!(
            assigned(&["settings-theme-link", "theme-dark-Blue"]),
            (
                choice(ColorScheme::Green),
                choice(ColorScheme::Blue),
                Look::built_in(ColorScheme::Blue, true)
            )
        );
        assert_eq!(
            assigned(&["theme-light-Red"]),
            (
                choice(ColorScheme::Red),
                choice(ColorScheme::Blue),
                Look::built_in(ColorScheme::Blue, true)
            )
        );
        assert_eq!(
            assigned(&["settings-mode-Light"]),
            (
                choice(ColorScheme::Red),
                choice(ColorScheme::Blue),
                Look::built_in(ColorScheme::Red, false)
            )
        );
        assert_eq!(
            assigned(&["settings-theme-link"]),
            (
                choice(ColorScheme::Red),
                choice(ColorScheme::Red),
                Look::built_in(ColorScheme::Red, false)
            )
        );
    }

    #[gpui_kit::test]
    fn settings_reuses_its_window_and_reopens_after_close(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings(window, cx);
                workspace.open_settings(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        let settings = secondary(cx, main);
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        assert_eq!(secondary(cx, main), settings);
        cx.simulate_keystrokes(settings, "escape");
        assert_eq!(cx.windows(), vec![main]);
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        let reopened = secondary(cx, main);
        assert_ne!(reopened, settings);
        cx.dispatch_action(reopened, hotkeys::ToggleSettings);
        assert_eq!(cx.windows(), vec![main]);
    }

    #[gpui_kit::test]
    fn chatters_reuses_window_mentions_in_original_channel_and_opens_cards(
        cx: &mut TestAppContext,
    ) {
        let (_dir, main, workspace, session) = workspace(cx);
        let room = session.read_with(cx, |session, _| session.room("channel").unwrap());
        room.update(cx, |room, _| {
            room.chatters
                .note(peepochat_irc::chatters::ChatterSighting {
                    login: "alice",
                    display_name: "Alice",
                    user_id: Some("100"),
                    color: None,
                    flags: Default::default(),
                })
        });
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        let mut main_view = VisualTestContext::from_window(main, cx);
        main_view.update(|window, cx| {
            composer.update(cx, |composer, cx| composer.set_draft("hi", window, cx))
        });
        main_view.simulate_keystrokes("ctrl-u");
        cx.run_until_parked();
        let handle = secondary(cx, main);
        click(&mut main_view, "pane-options");
        cx.run_until_parked();
        click(&mut main_view, "pane-options-menu-0-0");
        cx.run_until_parked();
        assert_eq!(secondary(cx, main), handle);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.simulate_input("z");
        assert!(view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"chatter-alice".into()).is_none()
        }));
        view.simulate_keystrokes("backspace");
        click(&mut view, "chatter-sort");
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| ops::set_active_channel(config, "other"))
        });
        cx.run_until_parked();
        let position = view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"chatter-alice".into())
                .unwrap()
                .bounds()
                .center()
        });
        view.simulate_mouse_down(position, gpui_kit::MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(position, gpui_kit::MouseButton::Right, Modifiers::default());
        view.run_until_parked();
        click(&mut view, "chatter-menu-0");
        cx.run_until_parked();
        assert_eq!(
            session.read_with(cx, |s, _| peepochat_config::active_channel_login(
                s.config()
            )),
            "channel"
        );
        assert_eq!(composer.read_with(cx, |c, cx| c.draft(cx)), "hi @Alice ");
        click(&mut view, "chatter-alice");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 3);
    }

    #[gpui_kit::test]
    fn links_can_be_opened_copied_and_trusted_from_their_menu(cx: &mut TestAppContext) {
        use gpui_kit::MouseButton;
        use gpui_kit::px;
        const LINK: &str = "https://www.example.com/a?b=c";
        let (_dir, main, _, session) = workspace(cx);
        let room = session.read_with(cx, |s, _| s.room("channel").unwrap());
        let message = peepochat_irc::recent::parse_recent_chat_messages(
            &[format!(
                "@id=example :alice!alice@alice.tmi.twitch.tv PRIVMSG #channel :{LINK}"
            )],
            chrono::Utc::now(),
        )
        .pop()
        .unwrap();
        room.update(cx, |room, cx| room.push_message(message.into(), None, cx));
        cx.run_until_parked();
        let mut view = VisualTestContext::from_window(main, cx);
        let has = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into()).is_some()
            })
        };
        let size = view.update(|window, _| window.viewport_size());
        let mut position = None;
        'search: for y in (0..f32::from(size.height) as usize).step_by(8) {
            for x in (100..400).step_by(40) {
                let candidate = gpui_kit::point(px(x as f32), px(y as f32));
                view.simulate_mouse_down(candidate, MouseButton::Right, Modifiers::default());
                view.simulate_mouse_up(candidate, MouseButton::Right, Modifiers::default());
                view.run_until_parked();
                if has(&mut view, "link-menu-0") {
                    position = Some(candidate);
                    break 'search;
                }
            }
        }
        let position = position.expect("link should open its menu");
        assert!(!has(&mut view, "link-menu-3"));
        click(&mut view, "link-menu-1");
        view.run_until_parked();
        assert!(!has(&mut view, "link-menu-0"));
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some(LINK)
        );

        cx.update(|cx| {
            UiPrefs::update(cx, |state| state.link_previews.enabled = true);
        });
        let open_menu = |view: &mut VisualTestContext| {
            view.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
            view.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
            view.run_until_parked();
            assert!(has(view, "link-menu-0"));
        };
        open_menu(&mut view);
        click(&mut view, "link-menu-3");
        view.run_until_parked();
        cx.update(|cx| {
            let sites = &UiPrefs::state(cx).link_previews.custom_sites;
            assert_eq!(sites.len(), 1);
            assert_eq!(sites[0].domains, ["example.com"]);
        });
        open_menu(&mut view);
        assert!(!has(&mut view, "link-menu-3"));
        click(&mut view, "link-menu-0");
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    }

    #[gpui_kit::test]
    fn emote_menu_and_card_work_from_chat(cx: &mut TestAppContext) {
        use gpui_kit::MouseButton;
        let (_dir, main, _, session) = workspace(cx);
        let room = session.read_with(cx, |s, _| s.room("channel").unwrap());
        let mut message = peepochat_irc::recent::parse_recent_chat_messages(
            &["@id=example;emotes=25:0-4 :alice!alice@alice.tmi.twitch.tv PRIVMSG #channel :Kappa".into()],
            chrono::Utc::now(),
        ).pop().unwrap();
        let url = "https://example.invalid/emote.webp";
        message.emotes[0].provider = peepochat_model::EmoteProvider::Bttv;
        message.emotes[0].image = peepochat_model::EmoteImage::single(url);
        cx.update(|cx| {
            crate::images::ImageStore::install_failed_for_tests(
                &[url],
                std::time::Instant::now(),
                cx,
            )
        });
        room.update(cx, |room, cx| room.push_message(message.into(), None, cx));
        cx.run_until_parked();
        let mut view = VisualTestContext::from_window(main, cx);
        let position = view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"emote-25-0".into())
                .unwrap()
                .bounds()
                .center()
        });
        view.simulate_mouse_move(position, None, Modifiers::default());
        view.run_until_parked();
        assert_eq!(
            cx.update(|cx| cx.debug_state()["windows"][0]["cursor_style"].clone()),
            "PointingHand"
        );
        view.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        view.run_until_parked();
        click(&mut view, "emote-menu-5");
        view.run_until_parked();
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some(url)
        );
        click(&mut view, "emote-25-0");
        cx.run_until_parked();
        let handle = secondary(cx, main);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        click(&mut card, "emote-copy");
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some("Kappa")
        );
        click(&mut card, "card-pin");
        card.deactivate_window();
        assert_eq!(secondary(cx, main), handle);
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        click(&mut card, "card-pin");
        card.deactivate_window();
        assert_eq!(cx.windows(), vec![main]);
    }

    #[gpui_kit::test]
    fn user_card_pin_controls_blur_across_channel_changes(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        open_card(&composer, cx);
        let handle = secondary(cx, main);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        card.deactivate_window();
        assert_eq!(cx.windows(), vec![main]);

        open_card(&composer, cx);
        let handle = secondary(cx, main);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        click(&mut card, "card-pin");
        card.deactivate_window();
        assert_eq!(secondary(cx, main), handle);

        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| ops::set_active_channel(config, "other"))
        });
        cx.run_until_parked();
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        click(&mut card, "card-pin");
        card.deactivate_window();
        assert_eq!(cx.windows(), vec![main]);
    }

    fn push_lines(
        session: &Entity<Session>,
        lines: &[&str],
        edit: impl Fn(&mut peepochat_model::ChatMessage),
        cx: &mut TestAppContext,
    ) {
        let room = session.read_with(cx, |session, _| session.room("channel").unwrap());
        let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        let messages =
            peepochat_irc::recent::parse_recent_chat_messages(&lines, chrono::Utc::now());
        room.update(cx, |room, cx| {
            for mut message in messages {
                edit(&mut message);
                room.push_message(message.into(), None, cx);
            }
        });
        cx.run_until_parked();
    }

    fn find_bounds(
        view: &mut VisualTestContext,
        id: &'static str,
    ) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
        view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &id.into()).map(|found| found.bounds())
        })
    }

    fn open_active_card(
        composer: &Entity<Composer>,
        main: AnyWindowHandle,
        cx: &mut TestAppContext,
    ) -> VisualTestContext {
        open_card(composer, cx);
        let mut card = VisualTestContext::from_window(secondary(cx, main), cx);
        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        card
    }

    #[gpui_kit::test]
    fn user_card_messages_have_their_own_quick_actions(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        push_lines(
            &session,
            &["@id=bob1 :bob!bob@bob.tmi.twitch.tv PRIVMSG #channel :not alice"],
            |_| {},
            cx,
        );
        seed_chat(&session, "channel", cx);
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                let mut config = config.clone();
                let actions = &mut config.chat.message_quick_actions;
                actions.copy_enabled = false;
                actions.timeout_enabled = true;
                actions.ban_enabled = true;
                config
            });
        });
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        let mut card = open_active_card(&composer, main, cx);
        assert!(find_bounds(&mut card, "card-message-bob1").is_none());
        let list = find_bounds(&mut card, "card-messages").unwrap();
        let hover = |card: &mut VisualTestContext, id: &'static str| {
            card.simulate_mouse_move(gpui_kit::Point::default(), None, Modifiers::default());
            card.run_until_parked();
            let row = find_bounds(card, id).unwrap();
            let position = gpui_kit::point(row.center().x, row.bottom() - gpui_kit::px(4.));
            card.simulate_mouse_move(position, None, Modifiers::default());
            card.run_until_parked();
        };
        let newest = find_bounds(&mut card, "card-message-ping99").unwrap();
        assert!(newest.bottom() <= list.bottom() && newest.top() > list.top());
        hover(&mut card, "card-message-ping99");
        for (id, shown) in [
            ("jump-ping99", true),
            ("qa-copy-ping99", true),
            ("qa-delete-ping99", false),
            ("qa-reply-ping99", false),
        ] {
            assert_eq!(find_bounds(&mut card, id).is_some(), shown, "{id}");
        }
        click(&mut card, "qa-copy-ping99");
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some("hello number99")
        );

        session.update(cx, |session, cx| session.mock_broadcaster("channel", cx));
        cx.run_until_parked();
        hover(&mut card, "card-message-ping99");
        for (id, shown) in [
            ("qa-delete-ping99", true),
            ("qa-timeout-ping99", false),
            ("qa-ban-ping99", false),
        ] {
            assert_eq!(find_bounds(&mut card, id).is_some(), shown, "{id}");
        }

        click(&mut card, "card-pin");
        hover(&mut card, "card-message-ping99");
        click(&mut card, "jump-ping99");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position().map(|(id, _)| id), Some("ping99"))
        });

        push_lines(
            &session,
            &["@id=latest :alice!alice@alice.tmi.twitch.tv PRIVMSG #channel :newest"],
            |_| {},
            cx,
        );
        let latest = find_bounds(&mut card, "card-message-latest").unwrap();
        assert!(latest.bottom() <= list.bottom() + gpui_kit::px(1.));

        card.update(|window, _| window.activate_window());
        card.run_until_parked();
        click(&mut card, "card-pin");
        hover(&mut card, "card-message-latest");
        click(&mut card, "jump-latest");
        cx.run_until_parked();
        assert_eq!(cx.windows(), vec![main]);
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.jump_position().map(|(id, _)| id), Some("latest"))
        });
    }

    #[gpui_kit::test]
    fn user_cards_shrink_when_sections_are_disabled(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let composer = workspace.read_with(cx, |view, cx| {
            view.pane_for("channel")
                .unwrap()
                .read(cx)
                .composer()
                .clone()
        });
        let height = |recent: bool, info: bool, cx: &mut TestAppContext| {
            workspace.update(cx, |workspace, cx| {
                workspace.update_config(cx, |config| {
                    let mut config = config.clone();
                    config.chat.user_card.recent_messages_enabled = recent;
                    config.chat.user_card.info_cards_enabled = info;
                    config
                });
            });
            let mut card = open_active_card(&composer, main, cx);
            assert_eq!(find_bounds(&mut card, "card-messages").is_some(), recent);
            card.update(|window, _| {
                let height = window.viewport_size().height;
                window.remove_window();
                f32::from(height)
            })
        };
        assert_eq!(height(true, true, cx), 660.);
        assert_eq!(height(false, true, cx), 374.);
        assert_eq!(height(false, false, cx), 280.);
        session.update(cx, |session, cx| session.mock_broadcaster("channel", cx));
        assert_eq!(height(false, true, cx), 457.);
        assert_eq!(height(false, false, cx), 280.);
    }

    #[gpui_kit::test]
    fn emote_cards_outlive_the_user_card_they_were_opened_from(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let url = "https://example.invalid/emote.webp";
        cx.update(|cx| {
            crate::images::ImageStore::install_failed_for_tests(
                &[url],
                std::time::Instant::now(),
                cx,
            )
        });
        push_lines(
            &session,
            &["@id=example;emotes=25:0-4 :alice!alice@alice.tmi.twitch.tv PRIVMSG #channel :Kappa"],
            |message| {
                message.emotes[0].provider = peepochat_model::EmoteProvider::Bttv;
                message.emotes[0].image = peepochat_model::EmoteImage::single(url);
            },
            cx,
        );
        let composer = workspace.read_with(cx, |view, cx| {
            view.pane_for("channel")
                .unwrap()
                .read(cx)
                .composer()
                .clone()
        });
        let mut card = open_active_card(&composer, main, cx);
        let user_card = secondary(cx, main);
        let list = find_bounds(&mut card, "card-messages").unwrap();
        let row = find_bounds(&mut card, "card-message-example").unwrap();
        assert_eq!(row.top(), list.top());
        click(&mut card, "emote-25-0");
        cx.run_until_parked();
        let _ = user_card.update(cx, |_, window, _| window.remove_window());
        cx.run_until_parked();
        let emote_card = secondary(cx, main);
        assert_ne!(emote_card, user_card);
        let mut emote_card = VisualTestContext::from_window(emote_card, cx);
        assert!(find_bounds(&mut emote_card, "emote-copy").is_some());
    }

    #[gpui_kit::test]
    fn card_menu_dismissal_and_moderation_follow_current_permissions(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        open_card(&composer, cx);
        let handle = secondary(cx, main);
        let mut card = VisualTestContext::from_window(handle, cx);
        let visible = |card: &mut VisualTestContext, id: &'static str| {
            card.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into()).is_some()
            })
        };
        assert!(visible(&mut card, "card-search"));
        click(&mut card, "card-more");
        assert!(visible(&mut card, "card-actions-0"));
        cx.simulate_keystrokes(handle, "escape");
        assert_eq!(secondary(cx, main), handle);
        assert!(!visible(&mut card, "card-actions-0"));
        click(&mut card, "card-more");
        click(&mut card, "card-actions-3");
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some("alice")
        );
        assert!(!visible(&mut card, "card-actions-0"));

        let controls = [
            "card-timeout-30",
            "card-timeout-604800",
            "card-ban",
            "card-pardon",
        ];
        for control in controls {
            assert!(!visible(&mut card, control));
        }
        session.update(cx, |session, cx| session.mock_broadcaster("channel", cx));
        cx.run_until_parked();
        for control in controls {
            assert!(visible(&mut card, control), "{control}");
        }
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                let mut config = config.clone();
                config.chat.user_card.moderation_actions_enabled = false;
                config
            });
        });
        cx.run_until_parked();
        for control in controls {
            assert!(!visible(&mut card, control));
        }
    }

    #[gpui_kit::test]
    fn closing_workspace_closes_settings_and_pinned_cards(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        let composer = workspace.read_with(cx, |view, cx| {
            view.pane_for("channel")
                .unwrap()
                .read(cx)
                .composer()
                .clone()
        });
        drop(workspace);
        open_card(&composer, cx);
        let mut card = VisualTestContext::from_window(secondary(cx, main), cx);
        click(&mut card, "card-pin");
        cx.dispatch_action(main, hotkeys::ToggleSettings);
        assert_eq!(cx.windows().len(), 3);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    pub(crate) fn click(card: &mut VisualTestContext, id: &'static str) {
        let position = card.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &id.into())
                .unwrap()
                .bounds()
                .center()
        });
        card.simulate_click(position, Modifiers::default());
    }

    fn open_card(composer: &Entity<Composer>, cx: &mut TestAppContext) {
        composer.update(cx, |_, cx| {
            cx.emit(ComposerEvent::OpenUserCard(UserTarget {
                user_id: Some("100".into()),
                login: "alice".into(),
                display_name: "Alice".into(),
            }))
        });
        cx.run_until_parked();
    }
}
