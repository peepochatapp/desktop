use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use super::Settings;
use super::appearance::update_theme;
use super::theme_preview::{split_theme_preview, theme_preview};
use super::widgets::{group, link_divider, row_text, section_with_actions};
use crate::chat::row::lucide;
use crate::theme::{
    ActivePalette, ColorScheme, Look, ThemeChoice, ThemeLibrary, ThemeMode, linkable_theme,
    missing_fonts, supports_both_modes, theme_in_use, themes_linked,
};
use crate::ui::button::{Button, ButtonSize, ButtonVariant, button, surface};
use crate::ui::text::{ShadcnRadius, TailwindText, radius_inner};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

const PREVIEW_HEIGHT: f32 = 132.;
const PREVIEW_RADIUS: f32 = 6.;
const THEME_NAME_WIDTH: f32 = 148.;

fn mode_of(is_dark: bool) -> ThemeMode {
    if is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

fn mode_tile(mode: ThemeMode, selected: bool, preview: Div, cx: &App) -> Button {
    let palette = *cx.palette();
    surface(SharedString::from(format!(
        "settings-mode-{}",
        mode.label()
    )))
    .min_w_0()
    .flex()
    .flex_col()
    .gap_1p5()
    .p_1p5()
    .tw_rounded_lg()
    .border_1()
    .tw_text_sm()
    .font_weight(FontWeight::MEDIUM)
    .cursor_pointer()
    .map(|this| {
        if selected {
            let fill = palette.primary.opacity(0.1);
            this.colors(fill, fill)
                .border_colors(palette.primary, palette.primary)
                .foreground(palette.foreground, palette.foreground)
        } else {
            this.colors(gpui_kit::transparent_black(), palette.muted)
                .border_colors(palette.border, palette.border)
                .foreground(palette.muted_foreground, palette.foreground)
        }
    })
    .on_click(move |_, window, cx| {
        update_theme(window, cx, |state| state.theme_mode = mode);
    })
    .child(
        div()
            .h(px(PREVIEW_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .tw_rounded_sm()
            .border_1()
            .border_color(palette.border)
            .child(preview),
    )
    .child(
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .child(lucide(mode.icon()).size(px(14.)).flex_shrink_0())
            .child(mode.label()),
    )
}

struct ThemeOption {
    choice: ThemeChoice,
    name: SharedString,
    author: Option<SharedString>,
    look: Look,
}

fn theme_options(is_dark: bool, cx: &App) -> Vec<ThemeOption> {
    let built_in = ColorScheme::ALL.into_iter().map(|scheme| ThemeOption {
        choice: ThemeChoice::BuiltIn(scheme),
        name: SharedString::new_static(scheme.label()),
        author: None,
        look: Look::built_in(scheme, is_dark),
    });
    let custom = ThemeLibrary::entries(cx)
        .into_iter()
        .filter_map(|(id, entry)| {
            let theme = entry.theme.filter(|theme| theme.supports(is_dark))?;
            Some(ThemeOption {
                choice: ThemeChoice::Custom(id),
                name: theme.name.clone(),
                author: theme.author.clone(),
                look: theme.look(is_dark),
            })
        });
    built_in.chain(custom).collect()
}

fn swatch(option: &ThemeOption, is_dark: bool, selected: bool, cx: &App) -> Button {
    let palette = *cx.palette();
    let clear = gpui_kit::transparent_black();
    let mode = mode_of(is_dark).label().to_lowercase();
    let id = match &option.choice {
        ThemeChoice::BuiltIn(scheme) => format!("theme-{mode}-{}", scheme.label()),
        ThemeChoice::Custom(id) => format!("theme-{mode}-file-{id}"),
    };
    let choice = option.choice.clone();
    surface(SharedString::from(id))
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .cursor_pointer()
        .map(|this| {
            if selected {
                this.border_colors(palette.primary, palette.primary)
            } else {
                this.border_colors(clear, palette.foreground.opacity(0.25))
            }
        })
        .on_click(move |_, window, cx| {
            let choice = choice.clone();
            let both = themes_linked(cx) && supports_both_modes(&choice, cx);
            update_theme(window, cx, |state| {
                state.choose_theme(is_dark, choice, both)
            });
        })
        .child(
            div()
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(palette.foreground.opacity(0.2))
                .bg(option.look.palette.chat_background)
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(option.look.palette.primary),
                ),
        )
}

fn problems(cx: &App) -> Vec<String> {
    let state = UiPrefs::state(cx);
    let entries = ThemeLibrary::entries(cx);
    let shown = theme_in_use(cx.palette().is_dark, cx);
    let mut problems = Vec::new();
    let missing = |choice: &ThemeChoice| match choice {
        ThemeChoice::Custom(id) if !entries.iter().any(|(candidate, _)| candidate == id) => {
            Some(id.clone())
        }
        _ => None,
    };
    let mut missing: Vec<String> = [&state.light_theme, &state.dark_theme]
        .into_iter()
        .filter_map(missing)
        .collect();
    missing.dedup();
    problems.extend(
        missing.into_iter().map(|id| {
            format!("{id}.toml is missing. It will be used again if the file comes back.")
        }),
    );
    for (id, entry) in entries {
        let choice = ThemeChoice::Custom(id.clone());
        let assigned = [false, true]
            .into_iter()
            .any(|is_dark| *state.theme(is_dark) == choice);
        if let Some(error) = &entry.error {
            let fallback = if assigned && entry.theme.is_some() {
                " Still using the last version that worked."
            } else {
                ""
            };
            problems.push(format!("{id}.toml has a mistake. {error}.{fallback}"));
        } else if let Some(theme) = entry.theme.filter(|_| assigned) {
            problems.extend(
                theme
                    .warnings
                    .iter()
                    .map(|warning| format!("{id}.toml: {warning}")),
            );
            if shown == choice {
                problems.extend(
                    missing_fonts(cx)
                        .iter()
                        .map(|font| format!("{id}.toml: The font \"{font}\" isn't installed.")),
                );
            }
        }
    }
    problems
}

impl Settings {
    fn hover_theme(
        &mut self,
        is_dark: bool,
        choice: &ThemeChoice,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let target = (is_dark, choice.clone());
        if hovered {
            self.hovered_theme = Some(target);
        } else if self.hovered_theme.as_ref() == Some(&target) {
            self.hovered_theme = None;
        } else {
            return;
        }
        cx.notify();
    }

    fn shown_theme<'a>(
        &self,
        options: &'a [ThemeOption],
        is_dark: bool,
        cx: &App,
    ) -> Option<&'a ThemeOption> {
        let find = |choice: &ThemeChoice| options.iter().find(|option| option.choice == *choice);
        self.hovered_theme
            .as_ref()
            .filter(|(hovered_dark, _)| *hovered_dark == is_dark || themes_linked(cx))
            .and_then(|(_, choice)| find(choice))
            .or_else(|| find(&theme_in_use(is_dark, cx)))
    }

    fn render_theme_row(
        &self,
        options: &[ThemeOption],
        is_dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let in_use = theme_in_use(is_dark, cx);
        let name = self
            .shown_theme(options, is_dark, cx)
            .map(|option| match &option.author {
                Some(author) => format!("{} by {author}", option.name),
                None => option.name.to_string(),
            });
        let mode = mode_of(is_dark);
        let title = format!("{} theme", mode.label());
        let swatches: Vec<AnyElement> = options
            .iter()
            .enumerate()
            .map(|(index, option)| {
                let choice = option.choice.clone();
                div()
                    .id(("theme-swatch", index * 2 + usize::from(is_dark)))
                    .flex_shrink_0()
                    .on_hover(cx.listener(move |settings, hovered: &bool, _, cx| {
                        settings.hover_theme(is_dark, &choice, *hovered, cx)
                    }))
                    .child(swatch(option, is_dark, option.choice == in_use, cx))
                    .into_any_element()
            })
            .collect();
        div()
            .px_3()
            .py_2p5()
            .flex()
            .items_center()
            .gap_3()
            .child(
                lucide(mode.icon())
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(cx.palette().muted_foreground),
            )
            .child(
                row_text(&title, name.as_deref(), cx)
                    .flex_none()
                    .w(px(THEME_NAME_WIDTH))
                    .truncate(),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_0p5()
                    .children(swatches),
            )
            .into_any_element()
    }

    pub(super) fn render_themes(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let light_options = theme_options(false, cx);
        let dark_options = theme_options(true, cx);
        let look = |options: &[ThemeOption], is_dark| {
            self.shown_theme(options, is_dark, cx)
                .map(|option| option.look.clone())
                .unwrap_or_else(|| Look::built_in(ColorScheme::default(), is_dark))
        };
        let light = look(&light_options, false);
        let dark = look(&dark_options, true);
        let corner = radius_inner(PREVIEW_RADIUS);
        let current = UiPrefs::state(cx).theme_mode;
        let modes = div()
            .grid()
            .grid_cols(3)
            .gap_2()
            .children(ThemeMode::ALL.map(|mode| {
                let preview = match mode {
                    ThemeMode::System => split_theme_preview(&light, &dark, corner),
                    ThemeMode::Light => theme_preview(&light, corner),
                    ThemeMode::Dark => theme_preview(&dark, corner),
                };
                mode_tile(mode, current == mode, preview, cx)
            }));
        let linked = themes_linked(cx);
        let linkable = linkable_theme(cx);
        let link_label = if linked {
            "Disconnect light and dark themes"
        } else if linkable.is_some() {
            "Connect light and dark themes"
        } else {
            "Neither theme has both a light and a dark version"
        };
        let toggle_link =
            (linked || linkable.is_some()).then_some(move |window: &mut Window, cx: &mut App| {
                let choice = linkable_theme(cx);
                update_theme(window, cx, |state| {
                    if linked {
                        state.link_themes = false;
                    } else if let Some(choice) = choice {
                        state.link_themes(choice);
                    }
                });
            });
        let themes = group(
            vec![
                div()
                    .child(self.render_theme_row(&light_options, false, cx))
                    .child(link_divider(
                        "settings-theme-link",
                        linked,
                        link_label,
                        toggle_link,
                        cx,
                    ))
                    .child(self.render_theme_row(&dark_options, true, cx))
                    .into_any_element(),
            ],
            cx,
        );
        let open_folder = button(
            "settings-theme-folder",
            ButtonVariant::Outline,
            ButtonSize::Sm,
            cx,
        )
        .on_click(|_, _, cx| ThemeLibrary::open_dir(cx))
        .app_tooltip(Tooltip::text(
            "Theme files go here. Edits show up as soon as you save.",
        ))
        .child(lucide("folder-open").size(px(14.)))
        .child("Open folder")
        .into_any_element();
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(modes)
            .child(themes)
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
            }));
        section_with_actions("Theme", None, Some(open_folder), content, cx)
    }
}
