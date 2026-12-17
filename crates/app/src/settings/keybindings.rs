use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, Keystroke, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};

use super::Settings;
use super::widgets::{group, row_text, section, tab};
use crate::session::NoticeLevel;
use crate::shell::hotkeys::{self, SHORTCUTS, Shortcut};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button, icon_button, surface};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

pub(super) struct Recording {
    id: &'static str,
    _subscription: Subscription,
}

impl Settings {
    fn record(&mut self, shortcut: &'static Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus.clone();
        window.focus(&focus, cx);
        let weak = cx.weak_entity();
        let subscription = cx.intercept_keystrokes(move |event, window, cx| {
            if !focus.is_focused(window) {
                return;
            }
            cx.stop_propagation();
            let _ = weak.update(cx, |settings, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "escape" && !stroke.modifiers.modified() {
                    settings.recording = None;
                    cx.notify();
                    return;
                }
                let os = cx.platform_info().os;
                let key = stroke.unparse(os);
                if !shortcut.accepts(stroke)
                    || key.contains(char::is_whitespace)
                    || !Keystroke::parse_with_os(&key, os).is_ok_and(|parsed| {
                        parsed.key == stroke.key && parsed.modifiers == stroke.modifiers
                    })
                {
                    settings.notice(
                        NoticeLevel::Error,
                        "Use a modifier with a key, or press F1–F24.",
                        cx,
                    );
                    return;
                }
                settings.set_key(shortcut, Some(&key), cx);
            });
        });
        self.recording = Some(Recording {
            id: shortcut.id,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn set_key(&mut self, shortcut: &Shortcut, key: Option<&str>, cx: &mut Context<Self>) {
        let mut overrides = UiPrefs::state(cx).keybindings.clone();
        if let Some(key) = key
            && let Some(label) = shortcut.conflict(key, &overrides)
        {
            self.notice(
                NoticeLevel::Error,
                format!("Shortcut already used by “{label}”. Remove it there first."),
                cx,
            );
            return;
        }
        if key == shortcut.default {
            overrides.remove(shortcut.id);
        } else {
            overrides.insert(shortcut.id.into(), key.map(str::to_owned));
        }
        self.recording = None;
        hotkeys::save(overrides, cx);
        cx.notify();
    }

    fn shortcut_row(&self, shortcut: &'static Shortcut, cx: &mut Context<Self>) -> AnyElement {
        let id = shortcut.id;
        let key = shortcut
            .key(&UiPrefs::state(cx).keybindings)
            .map(str::to_owned);
        let recording = self.recording.as_ref().is_some_and(|r| r.id == id);
        let palette = *cx.palette();
        let mut trigger = surface(SharedString::from(format!("key-{id}")))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(34.))
            .rounded(px(6.))
            .text_size(px(12.))
            .cursor_pointer()
            .colors(gpui_kit::transparent_black(), palette.accent)
            .foreground(palette.muted_foreground, palette.foreground)
            .on_click(cx.listener(move |dialog, _, window, cx| {
                if recording {
                    dialog.recording = None;
                    cx.notify();
                } else {
                    dialog.record(shortcut, window, cx)
                }
            }));
        if recording {
            trigger = trigger
                .bg(palette.primary.opacity(0.12))
                .text_color(palette.primary)
                .child("Press keys…  Esc to cancel");
        } else if let Some(stroke) = key
            .as_deref()
            .and_then(|key| Keystroke::parse_with_os(key, cx.platform_info().os).ok())
        {
            for (i, label) in key_labels(&stroke).into_iter().enumerate() {
                if i != 0 {
                    trigger = trigger.child("+");
                }
                trigger = trigger.child(keycap(label, cx));
            }
        } else {
            trigger = trigger.child("Unbound");
        }
        let reset = key.as_deref() != shortcut.default;
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_4()
            .py_1p5()
            .child(row_text(shortcut.label, None, cx))
            .child(trigger)
            .when(key.is_some() && !recording, |row| {
                row.child(
                    icon_button(
                        SharedString::from(format!("remove-{id}")),
                        "x",
                        ButtonVariant::GhostDanger,
                        ButtonSize::IconXs,
                        cx,
                    )
                    .app_tooltip(Tooltip::text("Clear shortcut"))
                    .on_click(
                        cx.listener(move |dialog, _, _, cx| dialog.set_key(shortcut, None, cx)),
                    ),
                )
            })
            .when(reset && !recording, |row| {
                row.child(
                    icon_button(
                        SharedString::from(format!("reset-key-{id}")),
                        "rotate-ccw",
                        ButtonVariant::GhostMuted,
                        ButtonSize::IconXs,
                        cx,
                    )
                    .app_tooltip(Tooltip::text("Restore default"))
                    .on_click(cx.listener(move |dialog, _, _, cx| {
                        dialog.set_key(shortcut, shortcut.default, cx)
                    })),
                )
            })
            .into_any_element()
    }

    pub(super) fn reset_keybindings_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.category != super::SettingsPage::Keybindings
            || UiPrefs::state(cx).keybindings.is_empty()
        {
            return None;
        }
        Some(
            button(
                "reset-keybindings",
                ButtonVariant::Outline,
                ButtonSize::Sm,
                cx,
            )
            .absolute()
            .right_6()
            .top_5()
            .child("Reset all")
            .on_click(cx.listener(|dialog, _, _, cx| {
                dialog.recording = None;
                hotkeys::save(Default::default(), cx);
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    pub(super) fn render_keybindings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut sections = Vec::new();
        for shortcuts in SHORTCUTS.chunk_by(|a, b| a.group == b.group) {
            let rows = shortcuts
                .iter()
                .map(|shortcut| self.shortcut_row(shortcut, cx))
                .collect();
            sections.push(section(shortcuts[0].group, None, group(rows, cx), cx));
        }
        tab(sections)
    }
}

fn key_labels(stroke: &Keystroke) -> Vec<String> {
    let m = stroke.modifiers;
    let mut labels = Vec::new();
    for (enabled, name) in [
        (m.function, "Fn"),
        (m.control, "Ctrl"),
        (
            m.alt,
            if cfg!(target_os = "macos") {
                "Opt"
            } else {
                "Alt"
            },
        ),
        (m.shift, "Shift"),
        (
            m.platform,
            if cfg!(target_os = "macos") {
                "Cmd"
            } else if cfg!(target_os = "windows") {
                "Win"
            } else {
                "Super"
            },
        ),
    ] {
        if enabled {
            labels.push(name.to_owned());
        }
    }
    labels.push(match stroke.key.as_str() {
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
    });
    labels
}

fn keycap(label: String, cx: &App) -> impl IntoElement {
    let palette = cx.palette();
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(24.))
        .h(px(24.))
        .px(px(6.))
        .rounded(px(5.))
        .border_1()
        .border_b_2()
        .border_color(palette.foreground.opacity(0.19))
        .bg(palette.secondary)
        .text_color(palette.foreground)
        .font_family(mono_font(cx))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.))
        .line_height(px(15.))
        .child(label)
}
