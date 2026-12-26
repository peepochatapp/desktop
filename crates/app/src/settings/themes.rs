use gpui_kit::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::Settings;
use super::appearance::{theme_tile, update_theme};
use super::widgets::section;
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, CustomTheme, ThemeLibrary, missing_fonts};
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::text::TailwindText;
use crate::ui_state::UiPrefs;

fn swatch(theme: &CustomTheme, prefers_dark: bool, border: Hsla) -> AnyElement {
    let palette = theme.look(prefers_dark).palette;
    div()
        .size(px(20.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(palette.background)
        .child(div().size(px(10.)).rounded_full().bg(palette.primary))
        .into_any_element()
}

fn problems(cx: &gpui_kit::App) -> Vec<String> {
    let selected = UiPrefs::state(cx).custom_theme.clone();
    let entries = ThemeLibrary::entries(cx);
    let mut problems = Vec::new();
    if let Some(id) = &selected
        && !entries.iter().any(|(candidate, _)| candidate == id)
    {
        problems.push(format!(
            "{id}.toml is missing. It will be used again if the file comes back."
        ));
    }
    for (id, entry) in entries {
        let active = selected.as_ref() == Some(&id);
        if let Some(error) = &entry.error {
            let fallback = if active && entry.theme.is_some() {
                " Still using the last version that worked."
            } else {
                ""
            };
            problems.push(format!("{id}.toml has a mistake. {error}.{fallback}"));
        } else if let Some(theme) = entry.theme.filter(|_| active) {
            problems.extend(
                theme
                    .warnings
                    .iter()
                    .map(|warning| format!("{id}.toml: {warning}")),
            );
            problems.extend(
                missing_fonts(cx)
                    .iter()
                    .map(|font| format!("{id}.toml: The font \"{font}\" isn't installed.")),
            );
        }
    }
    problems
}

impl Settings {
    fn create_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = UiPrefs::state(cx).color_scheme;
        match ThemeLibrary::create(base, cx) {
            Ok((id, path)) => {
                self.notice(NoticeLevel::Success, format!("Created {id}.toml"), cx);
                update_theme(window, cx, |state| state.custom_theme = Some(id));
                cx.reveal_path(&path);
            }
            Err(error) => self.notice(
                NoticeLevel::Error,
                format!("Could not create a theme: {error}"),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn render_custom_themes(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let selected = UiPrefs::state(cx).custom_theme.clone();
        let mut tiles = div().grid().grid_cols(2).gap_2();
        let mut count = 0;
        for (id, entry) in ThemeLibrary::entries(cx) {
            let Some(theme) = entry.theme else {
                continue;
            };
            count += 1;
            tiles = tiles.child(
                theme_tile(
                    SharedString::from(format!("settings-theme-file-{id}")),
                    selected.as_ref() == Some(&id),
                    cx,
                )
                .min_w_0()
                .on_click(move |_, window, cx| {
                    let id = id.clone();
                    update_theme(window, cx, |state| state.custom_theme = Some(id));
                })
                .child(swatch(&theme, palette.is_dark, palette.border))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(theme.name.clone()),
                )
                .children(theme.author.clone().map(|author| {
                    div()
                        .min_w_0()
                        .max_w(px(96.))
                        .truncate()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(author)
                })),
            );
        }
        let actions = div()
            .flex()
            .gap_2()
            .child(
                button(
                    "settings-theme-new",
                    ButtonVariant::Outline,
                    ButtonSize::Sm,
                    cx,
                )
                .on_click(cx.listener(|settings, _, window, cx| settings.create_theme(window, cx)))
                .child(lucide("plus").size(px(14.)))
                .child("New theme"),
            )
            .child(
                button(
                    "settings-theme-folder",
                    ButtonVariant::Outline,
                    ButtonSize::Sm,
                    cx,
                )
                .on_click(|_, _, cx| {
                    if let Some(dir) = ThemeLibrary::dir(cx) {
                        cx.open_with_system(dir);
                    }
                })
                .child(lucide("folder-open").size(px(14.)))
                .child("Open folder"),
            );
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .children((count > 0).then_some(tiles))
            .children(problems(cx).into_iter().map(|problem| {
                div()
                    .flex()
                    .gap_2()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(
                        lucide("triangle-alert")
                            .mt(px(1.))
                            .size(px(14.))
                            .flex_shrink_0()
                            .text_color(palette.warning),
                    )
                    .child(div().min_w_0().flex_1().child(problem))
            }))
            .child(actions);
        section(
            "Custom themes",
            Some("Theme files in your themes folder. Edits show up as soon as you save."),
            content,
            cx,
        )
    }
}
