use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyElement, App, Bounds, Div, Entity, FontWeight, ParentElement, Pixels, Point, SharedString,
    Size, Styled, Subscription, Window, WindowBounds, WindowDecorations, WindowOptions, div, px,
    relative,
};

use crate::assets;
use crate::theme::{ActivePalette, UI_FONT_FAMILY};
use crate::ui::text::TailwindText;
use crate::ui::tooltip::TooltipLayer;

pub fn options(bounds: WindowBounds, minimum: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        icon: assets::window_icon(),
        window_bounds: Some(bounds),
        window_min_size: Some(minimum),
        app_id: Some("lol.rcw.peepochat".into()),
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    }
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

pub struct WindowFrame {
    title: SharedString,
    tooltips: Entity<TooltipLayer>,
    _owner_release: Subscription,
}

impl WindowFrame {
    pub fn new<T: 'static>(
        owner: &Entity<T>,
        title: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let title = title.into();
        window.set_window_title(&title);
        Self {
            title,
            tooltips: TooltipLayer::new(window, cx),
            _owner_release: cx
                .observe_release_in(owner, window, |_, window, _| window.remove_window()),
        }
    }

    pub fn set_title(&mut self, title: &str, window: &mut Window) {
        if self.title.as_ref() != title {
            self.title = title.to_owned().into();
            window.set_window_title(title);
        }
    }

    pub fn render(&self, control: Option<AnyElement>, cx: &App) -> Div {
        let palette = *cx.palette();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .font_family(UI_FONT_FAMILY)
            .line_height(relative(1.5))
            .child(
                TitleBar::new()
                    .h(px(36.))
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
                    ),
            )
            .child(self.tooltips.clone())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::{AnyWindowHandle, Entity, Modifiers, TestAppContext, VisualTestContext};
    use peepochat_config::{AppConfig, ops};

    use crate::chat::composer::{Composer, ComposerEvent};
    use crate::chat::row::UserTarget;
    use crate::runtime;
    use crate::session::Session;
    use crate::shell::{Workspace, hotkeys};
    use crate::theme::{ColorScheme, ThemeMode, apply_theme};
    use crate::ui_state::{UiPrefs, UiStateStore};

    fn workspace(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        AnyWindowHandle,
        Entity<Workspace>,
        Entity<Session>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        runtime::init().unwrap();
        let session = cx.update(|cx| {
            gpui_kit::init(cx);
            hotkeys::bind_keys(cx);
            UiPrefs::init(UiStateStore::new(dir.path().into()), cx);
            apply_theme(
                ThemeMode::Dark,
                ColorScheme::Gray,
                cx.window_appearance(),
                None,
                cx,
            );
            let config = ops::set_active_channel(&AppConfig::default(), "other");
            Session::offline(
                dir.path().into(),
                ops::set_active_channel(&config, "channel"),
                cx,
            )
        });
        let handle = cx.add_window(|window, cx| Workspace::new(session.clone(), true, window, cx));
        cx.run_until_parked();
        (dir, handle.into(), handle.root(cx).unwrap(), session)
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
