use std::collections::BTreeSet;
use std::sync::LazyLock;

use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, App, Context, Div, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::Settings;
use super::widgets::{SwitchRow, group, pagination, row_text, section, segmented, tab};
use crate::autostart::Autostart;
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::spellcheck::{Language, LanguageStatus, Spellcheck};
use crate::theme::ActivePalette;
use crate::tray::{Tray, TrayIconStyle};
use crate::ui::button::{ButtonSize, ButtonVariant, button, icon_button};
use crate::ui::spinner::spinner;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

const LANGUAGE_PAGE_SIZE: usize = 8;

static SYSTEM_LOCALE: LazyLock<Option<String>> = LazyLock::new(sys_locale::get_locale);

fn format_size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_000_000.;
    if megabytes < 0.95 {
        format!("{} KB", bytes.div_ceil(1000))
    } else {
        format!("{megabytes:.1} MB")
    }
}

fn downloadable(query: &str, locale: Option<&str>, cx: &App) -> Vec<&'static Language> {
    let suggested = Language::for_locale(locale.unwrap_or("en"))
        .or_else(|| Language::for_locale("en"))
        .map(|language| &language.code);
    let mut languages: Vec<_> = Language::all()
        .iter()
        .filter(|language| {
            language.matches(query) && Spellcheck::status(language, cx) != LanguageStatus::Installed
        })
        .collect();
    languages.sort_by_key(|language| Some(&language.code) != suggested);
    languages
}

impl Settings {
    pub(super) fn render_system(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let spellcheck = UiPrefs::state(cx).spellcheck.clone();
        let spelling = group(
            vec![
                SwitchRow::new("settings-spellcheck", "Check spelling", spellcheck.enabled)
                    .description(
                        "Underline misspelled words as you type. Right-click one to correct it or learn it.",
                    )
                    .icon("spell-check")
                    .render(
                        |checked, _, cx| {
                            UiPrefs::update(cx, |state| state.spellcheck.enabled = checked)
                        },
                        cx,
                    ),
            ],
            cx,
        );
        let mut sections = vec![
            section(
                "Startup and background",
                None,
                self.render_background(cx),
                cx,
            ),
            section("Spell checking", None, spelling, cx),
        ];
        if spellcheck.enabled {
            sections.push(self.render_languages(cx));
            if !spellcheck.words.is_empty() {
                sections.push(section(
                    "Learned words",
                    Some("Words the spell checker accepts because you told it to learn them."),
                    render_learned_words(&spellcheck.words, cx),
                    cx,
                ));
            }
        }
        tab(sections)
    }

    fn render_background(&self, cx: &mut Context<Self>) -> Div {
        let state = UiPrefs::state(cx);
        let (close_to_tray, tray_icon) = (state.close_to_tray, state.tray_icon);
        let weak = cx.weak_entity();
        let mut rows = vec![
            SwitchRow::new("settings-autostart", "Run on startup", Autostart::enabled(cx))
                .description("Open Peepochat when you sign in to your computer.")
                .icon("power")
                .render(
                    move |checked, _, cx| {
                        let Err(error) = Autostart::set(checked, cx) else {
                            return;
                        };
                        tracing::error!(%error, "failed to change the startup entry");
                        let _ = weak.update(cx, |dialog, cx| {
                            dialog.notice(
                                NoticeLevel::Error,
                                "Couldn't change whether Peepochat runs on startup.".to_owned(),
                                cx,
                            )
                        });
                    },
                    cx,
                ),
            SwitchRow::new("settings-close-to-tray", "Close to tray icon", close_to_tray)
                .description(if close_to_tray && Tray::missing(cx) {
                    "No system tray was found, so closing the window still exits Peepochat."
                } else {
                    "Keep Peepochat running when you close the window, so chats stay connected and mentions still reach you."
                })
                .icon("app-window")
                .render(
                    |checked, _, cx| UiPrefs::update(cx, |state| state.close_to_tray = checked),
                    cx,
                ),
        ];
        if close_to_tray {
            let options = TrayIconStyle::ALL
                .iter()
                .map(|style| (*style, None, style.label().to_owned()))
                .collect();
            let styles = segmented(
                "settings-tray-icon",
                tray_icon,
                options,
                false,
                false,
                |style, _, cx| UiPrefs::update(cx, |state| state.tray_icon = style),
                cx,
            );
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2p5()
                    .child(
                        lucide("paintbrush")
                            .size(px(16.))
                            .flex_shrink_0()
                            .self_start()
                            .mt(px(2.))
                            .text_color(cx.palette().muted_foreground),
                    )
                    .child(row_text(
                        "Tray icon appearance",
                        Some("Auto follows your system theme. Light shows best on a dark tray, and dark on a light one."),
                        cx,
                    ))
                    .child(div().flex_shrink_0().child(styles))
                    .into_any_element(),
            );
        }
        group(rows, cx)
    }

    fn render_languages(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let installed: Vec<_> = Language::all()
            .iter()
            .filter(|language| Spellcheck::status(language, cx) == LanguageStatus::Installed)
            .collect();
        let installed: Vec<_> = installed
            .into_iter()
            .map(|language| self.render_language(language, cx))
            .collect();

        let query = self.language_search.read(cx).value().to_string();
        let languages = downloadable(&query, SYSTEM_LOCALE.as_deref(), cx);
        let total = languages.len();
        let pages = total.div_ceil(LANGUAGE_PAGE_SIZE).max(1);
        self.language_page = self.language_page.min(pages - 1);
        let page = self.language_page;
        let mut rows: Vec<_> = languages
            .into_iter()
            .skip(page * LANGUAGE_PAGE_SIZE)
            .take(LANGUAGE_PAGE_SIZE)
            .map(|language| self.render_language(language, cx))
            .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .px_3()
                    .py_6()
                    .text_center()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child("No other languages match your search.")
                    .into_any_element(),
            );
        }
        let pagination = (pages > 1).then(|| {
            pagination(
                "settings-languages",
                format!("{total} languages"),
                page,
                pages,
                cx.listener(|dialog, page: &usize, _, cx| {
                    dialog.language_page = *page;
                    cx.notify();
                }),
                cx,
            )
        });

        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .children((!installed.is_empty()).then(|| group(installed, cx)))
            .child(
                Input::new(&self.language_search).h(px(32.)).prefix(
                    lucide("search")
                        .size(px(14.))
                        .text_color(palette.muted_foreground),
                ),
            )
            .child(group(rows, cx))
            .children(pagination);
        section(
            "Languages",
            Some(
                "Download a dictionary for each language you chat in. A word is accepted if any of them knows it.",
            ),
            content,
            cx,
        )
    }

    fn render_language(&self, language: &'static Language, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let status = Spellcheck::status(language, cx);
        let id = |action: &str| SharedString::from(format!("settings-{action}-{}", language.code));
        let size = format_size(language.size());
        let description = match status {
            LanguageStatus::Failed => {
                "Couldn't set up this dictionary. Check your connection and try again.".to_owned()
            }
            LanguageStatus::Downloading => format!("Downloading {size}…"),
            _ if language.name.starts_with(&language.native) => size,
            _ => format!("{} · {size}", language.native),
        };
        let action = match status {
            LanguageStatus::Installed => icon_button(
                id("remove-language"),
                "trash",
                ButtonVariant::GhostDanger,
                ButtonSize::IconSm,
                cx,
            )
            .app_tooltip(Tooltip::text("Remove dictionary"))
            .on_click(cx.listener(move |dialog, _, _, cx| {
                if let Err(error) = Spellcheck::remove(language, cx) {
                    tracing::error!(%error, "failed to remove a dictionary");
                    dialog.notice(
                        NoticeLevel::Error,
                        format!("Couldn't remove the {} dictionary.", language.name),
                        cx,
                    );
                }
            }))
            .into_any_element(),
            LanguageStatus::Downloading => div()
                .flex()
                .items_center()
                .gap_2()
                .child(spinner(px(14.), palette.muted_foreground))
                .child(
                    icon_button(
                        id("cancel-language"),
                        "x",
                        ButtonVariant::GhostMuted,
                        ButtonSize::IconSm,
                        cx,
                    )
                    .app_tooltip(Tooltip::text("Cancel download"))
                    .on_click(move |_, _, cx| Spellcheck::cancel_download(language, cx)),
                )
                .into_any_element(),
            LanguageStatus::Available | LanguageStatus::Failed => button(
                id("download-language"),
                ButtonVariant::Outline,
                ButtonSize::Sm,
                cx,
            )
            .on_click(move |_, _, cx| Spellcheck::download(language, cx))
            .child(lucide("download").size(px(14.)))
            .child(if status == LanguageStatus::Failed {
                "Try again"
            } else {
                "Download"
            })
            .into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .child(row_text(&language.name, Some(&description), cx))
            .child(div().flex_shrink_0().child(action))
            .into_any_element()
    }
}

fn render_learned_words(words: &BTreeSet<String>, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    let chips = words.iter().map(|word| {
        let removed = word.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .max_w_full()
            .pl_2p5()
            .pr_1()
            .py_0p5()
            .tw_rounded_md()
            .border_1()
            .border_color(palette.border)
            .tw_text_sm()
            .text_color(palette.foreground)
            .child(div().min_w_0().truncate().child(word.clone()))
            .child(
                icon_button(
                    SharedString::from(format!("settings-forget-word-{word}")),
                    "x",
                    ButtonVariant::GhostMuted,
                    ButtonSize::IconXs,
                    cx,
                )
                .app_tooltip(Tooltip::text("Remove word"))
                .on_click(move |_, _, cx| {
                    UiPrefs::update(cx, |state| {
                        state.spellcheck.words.remove(&removed);
                    })
                }),
            )
    });
    let row = div()
        .flex()
        .flex_wrap()
        .gap_1p5()
        .px_3()
        .py_2p5()
        .children(chips)
        .into_any_element();
    group(vec![row], cx).into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::settings::SettingsPage;
    use crate::spellcheck::{self, fixtures};
    use crate::windows::tests::{click, workspace};

    #[test]
    fn sizes_are_readable() {
        assert_eq!(format_size(40_939), "41 KB");
        assert_eq!(format_size(949_999), "950 KB");
        assert_eq!(format_size(19_442_025), "19.4 MB");
    }

    #[gpui_kit::test]
    fn installed_languages_are_listed_apart_and_can_be_removed(cx: &mut TestAppContext) {
        let (dir, main, workspace, _) = workspace(cx);
        let root = dir.path().join("dictionaries");
        fixtures::install(&root, "de", fixtures::GERMAN);
        cx.update(|cx| {
            UiPrefs::update(cx, |state| state.spellcheck.enabled = true);
            spellcheck::init(root.clone(), cx);
        });
        let first = |query: &str, cx: &mut TestAppContext| {
            cx.update(|cx| {
                downloadable(query, Some("de-DE"), cx)
                    .first()
                    .map(|language| language.code.clone())
            })
        };
        assert_eq!(first("", cx).as_deref(), Some("eu"));
        assert_eq!(first("deutsch", cx).as_deref(), Some("de-AT"));
        assert_eq!(first("nothing like it", cx), None);

        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::System, window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let settings = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let mut view = VisualTestContext::from_window(settings, cx);
        view.run_until_parked();
        click(&mut view, "settings-remove-language-de");
        view.run_until_parked();
        assert!(!root.join("de").exists());
        assert_eq!(first("", cx).as_deref(), Some("de"));
    }
}
