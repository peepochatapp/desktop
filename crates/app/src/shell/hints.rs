use std::time::Duration;

use gpui_kit::{
    Action, Animation, AnimationExt, AnyElement, App, Context, FontWeight, InteractiveElement,
    IntoElement, Modifiers, ParentElement, Styled, Task, Window, div, px,
};

use super::{Workspace, hotkeys};
use crate::theme::ActivePalette;

#[derive(Default)]
pub(super) struct ShortcutHints {
    modifiers: Modifiers,
    delay: Option<Task<()>>,
    pub(super) target: Option<gpui_kit::WeakEntity<crate::chat::pane::ChatPane>>,
}

impl Workspace {
    pub(super) fn update_hints(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if self.hints.modifiers == modifiers {
            return;
        }
        let visible = self.hints.modifiers.modified() && self.hints.delay.is_none();
        self.hints.modifiers = modifiers;
        if !modifiers.modified() {
            self.hints.delay = None;
        } else if !visible && self.hints.delay.is_none() {
            self.hints.delay = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = this.update(cx, |workspace, cx| {
                    workspace.hints.delay = None;
                    cx.notify();
                });
            }));
        }
        if visible {
            cx.notify();
        }
    }

    pub(super) fn hint_keys(&self) -> HintKeys {
        if self.dialog.is_some() || self.hints.delay.is_some() {
            HintKeys::default()
        } else {
            HintKeys(self.hints.modifiers)
        }
    }

    pub(super) fn sync_pane_hints(&mut self, window: &Window, cx: &mut Context<Self>) {
        let keys = self.hint_keys();
        let target = if keys.0.modified() {
            self.target_pane(window, cx)
        } else {
            None
        };
        let previous = self.hints.target.as_ref().and_then(|pane| pane.upgrade());
        if previous != target {
            if let Some(previous) = previous {
                previous.update(cx, |pane, cx| pane.set_hint_keys(HintKeys::default(), cx));
            }
            self.hints.target = target.as_ref().map(|pane| pane.downgrade());
        }
        if let Some(target) = target
            && target.read(cx).hint_keys != keys
        {
            target.update(cx, |pane, cx| pane.set_hint_keys(keys, cx));
        }
    }

    pub(super) fn shortcut_hint(&self, action: &dyn Action, cx: &App) -> Option<AnyElement> {
        self.hint_keys().badge(action, cx)
    }

    pub(super) fn sidebar_hint(&self, index: usize, cx: &App) -> Option<AnyElement> {
        self.shortcut_hint(hotkeys::sidebar_action(index)?, cx)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct HintKeys(Modifiers);

impl HintKeys {
    pub(crate) fn badge(self, action: &dyn Action, cx: &App) -> Option<AnyElement> {
        self.keycap(action, true, cx)
    }

    pub(crate) fn menu_item(
        self,
        item: crate::ui::menu::MenuItem,
        action: &dyn Action,
        cx: &App,
    ) -> crate::ui::menu::MenuItem {
        if let Some(cap) = self.keycap(action, false, cx) {
            item.trailing(cap)
        } else {
            item
        }
    }

    fn keycap(self, action: &dyn Action, overlay: bool, cx: &App) -> Option<AnyElement> {
        if !self.0.modified() {
            return None;
        }
        let bindings = cx.key_bindings();
        let bindings = bindings.borrow();
        let binding = bindings.bindings_for_action(action).next_back()?;
        let [stroke] = binding.keystrokes() else {
            return None;
        };
        if *stroke.modifiers() != self.0 {
            return None;
        }
        let palette = cx.palette();
        let cap = div()
            .debug_selector(|| action.name().to_owned())
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(palette.sidebar)
            .bg(palette.primary)
            .text_color(palette.primary_foreground)
            .font_weight(FontWeight::SEMIBOLD)
            .child(hotkeys::key_label(stroke.key()));
        Some(
            cap.with_animation(
                action.name(),
                Animation::new(Duration::from_millis(100)).with_easing(|t| 1. - (1. - t).powi(3)),
                move |cap, progress| {
                    let scale = 0.75 + 0.25 * progress;
                    let cap = cap
                        .opacity(progress)
                        .min_w(px(16. * scale))
                        .h(px(16. * scale))
                        .px(px(3. * scale))
                        .rounded(px(4. * scale))
                        .text_size(px(10. * scale))
                        .line_height(px(14. * scale));
                    if overlay {
                        let inset = px(5. - 8. * scale);
                        cap.absolute().right(inset).bottom(inset)
                    } else {
                        cap
                    }
                },
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn pane_hints_follow_keyboard_focus(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = crate::windows::tests::workspace(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                let mut config =
                    peepochat_config::ops::open_split_view(config, &["channel", "other"]);
                config.chat.chat_modes_visibility = peepochat_config::ChatModesVisibility::Always;
                config
            });
        });
        let mut view = VisualTestContext::from_window(main, cx);
        view.update(|window, cx| {
            window.activate_window();
            hotkeys::save(
                [("ToggleEmotePicker".into(), Some("ctrl-e".into()))].into(),
                cx,
            );
        });
        view.run_until_parked();
        cx.dispatch_action(main, hotkeys::FocusComposer);
        view.simulate_modifiers_change(Modifiers {
            control: true,
            ..Default::default()
        });
        cx.executor().advance_clock(Duration::from_millis(350));
        view.run_until_parked();
        let controls = [
            hotkeys::OpenChatters.name(),
            hotkeys::ToggleEmotePicker.name(),
            hotkeys::ToggleChatModes.name(),
        ];
        let left = controls.map(|id| view.debug_bounds(id).unwrap());
        cx.dispatch_action(main, hotkeys::FocusPaneRight);
        view.run_until_parked();
        for (id, bounds) in controls.into_iter().zip(left) {
            assert!(view.debug_bounds(id).unwrap().left() > bounds.left());
        }
        view.simulate_modifiers_change(Modifiers::default());
        view.run_until_parked();
        for id in controls {
            assert!(view.debug_bounds(id).is_none());
        }
    }

    #[gpui_kit::test]
    fn hints_follow_registered_bindings_and_held_modifiers(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = crate::windows::tests::workspace(cx);
        cx.update(|cx| {
            hotkeys::save(
                [
                    ("SelectSidebarEntry1".into(), Some("alt-k".into())),
                    ("SelectSidebarEntry2".into(), None),
                    ("SearchMessages".into(), Some("alt-shift-f".into())),
                ]
                .into(),
                cx,
            )
        });
        let mut view = VisualTestContext::from_window(main, cx);
        view.update(|window, _| window.activate_window());
        view.run_until_parked();
        let hints = |cx: &mut TestAppContext| {
            workspace.read_with(cx, |workspace, cx| {
                [
                    workspace.sidebar_hint(0, cx).is_some(),
                    workspace.sidebar_hint(1, cx).is_some(),
                    workspace
                        .shortcut_hint(&hotkeys::SearchMessages, cx)
                        .is_some(),
                ]
            })
        };
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        view.simulate_modifiers_change(alt);
        assert_eq!(hints(cx), [false; 3]);
        view.simulate_modifiers_change(Modifiers::default());
        cx.executor().advance_clock(Duration::from_millis(350));
        assert_eq!(hints(cx), [false; 3]);
        view.simulate_modifiers_change(alt);
        cx.executor().advance_clock(Duration::from_millis(350));
        assert_eq!(hints(cx), [true, false, false]);
        view.simulate_modifiers_change(Modifiers { shift: true, ..alt });
        assert_eq!(hints(cx), [false, false, true]);
        view.deactivate_window();
        assert_eq!(hints(cx), [false; 3]);
    }
}
