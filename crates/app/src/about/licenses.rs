use std::sync::LazyLock;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ListAlignment,
    ListState, ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, div,
    list, prelude::FluentBuilder, px,
};
use serde::Deserialize;

use super::{About, Page, external_link};
use crate::chat::row::lucide;
use crate::theme::ActivePalette;
use crate::ui::text::TailwindText;

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    match serde_json::from_str::<Catalog>(include_str!("../../assets/licenses.json")) {
        Ok(mut catalog) => {
            for text in &mut catalog.texts {
                *text = unwrap_paragraphs(text).into();
            }
            catalog
        }
        Err(error) => {
            tracing::error!(%error, "failed to read the bundled licenses");
            Catalog::default()
        }
    }
});

const WRAPPED_LINE_LEN: usize = 55;

fn unwrap_paragraphs(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut previous = "";
    for line in text.lines() {
        let line = line.trim_end();
        if previous.chars().count() >= WRAPPED_LINE_LEN && continues_paragraph(line.trim_start()) {
            output.push(' ');
            output.push_str(line.trim_start());
        } else {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(line);
        }
        previous = line.trim_start();
    }
    output
}

fn continues_paragraph(line: &str) -> bool {
    let Some(word) = line.split_whitespace().next() else {
        return false;
    };
    let numbered = word.len() <= 4 && word.ends_with(['.', ')', ':']) && {
        let marker = word.trim_matches(['(', ')', '.', ':']);
        marker.len() == 1 || marker.chars().all(|c| c.is_ascii_digit())
    };
    let heading = ["copyright", "http://", "https://"]
        .iter()
        .any(|prefix| line.to_lowercase().starts_with(prefix));
    word.starts_with(|c: char| c.is_alphanumeric() || "\"'(“‘".contains(c)) && !numbered && !heading
}

#[derive(Default, Deserialize)]
struct Catalog {
    assets: Vec<Component>,
    #[serde(default)]
    media: Vec<Component>,
    crates: Vec<Component>,
    texts: Vec<SharedString>,
}

#[derive(Deserialize)]
pub(super) struct Component {
    name: SharedString,
    version: Option<SharedString>,
    url: String,
    licenses: Vec<String>,
    texts: Vec<usize>,
}

#[derive(Clone, Copy)]
enum Row {
    Header(&'static str),
    Component(&'static Component),
}

impl Catalog {
    fn row(&'static self, index: usize) -> Option<Row> {
        let mut cursor = index;
        if cursor == 0 {
            return Some(Row::Header("Fonts and icons"));
        }
        cursor -= 1;
        if cursor < self.assets.len() {
            return self.assets.get(cursor).map(Row::Component);
        }
        cursor -= self.assets.len();

        if !self.media.is_empty() {
            if cursor == 0 {
                return Some(Row::Header("Media libraries"));
            }
            cursor -= 1;
            if cursor < self.media.len() {
                return self.media.get(cursor).map(Row::Component);
            }
            cursor -= self.media.len();
        }

        if cursor == 0 {
            Some(Row::Header("Libraries"))
        } else {
            self.crates.get(cursor - 1).map(Row::Component)
        }
    }

    fn row_count(&self) -> usize {
        let media_rows = if self.media.is_empty() {
            0
        } else {
            self.media.len() + 1
        };
        self.assets.len() + media_rows + self.crates.len() + 2
    }
}

pub(super) fn list_state() -> ListState {
    ListState::new(CATALOG.row_count(), ListAlignment::Top, px(400.))
}

pub(super) fn render_list(state: &ListState, cx: &mut Context<About>) -> AnyElement {
    let p = *cx.palette();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .px_4()
                .py_3()
                .tw_text_xs()
                .line_height(px(19.5))
                .text_color(p.muted_foreground)
                .child("Peepochat is built with these open source projects. Select one to read its license."),
        )
        .child(
            list(
                state.clone(),
                cx.processor(|_, index, _, cx| render_row(index, cx)),
            )
            .flex_1()
            .min_h_0()
            .w_full(),
        )
        .child(crate::ui::scroll::vertical_scrollbar(
            "licenses-scrollbar",
            state,
        ))
        .into_any_element()
}

fn render_row(index: usize, cx: &mut Context<About>) -> AnyElement {
    let p = *cx.palette();
    let row = div().w_full().px_4().flex().items_center();
    match CATALOG.row(index) {
        None => row.into_any_element(),
        Some(Row::Header(label)) => row
            .h(px(if index > 0 { 40. } else { 32. }))
            .when(index > 0, |this| this.pt_2())
            .tw_text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.muted_foreground)
            .child(label)
            .into_any_element(),
        Some(Row::Component(component)) => row
            .id(SharedString::from(format!("license-{index}")))
            .test_support()
            .h(px(36.))
            .gap_2()
            .cursor_pointer()
            .hover(move |style| style.bg(p.muted))
            .on_click(cx.listener(move |about, _, window, cx| {
                about.open(Page::License(component), window, cx)
            }))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw_text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(component.name.clone()),
            )
            .children(component.version.clone().map(|version| {
                div()
                    .flex_shrink_0()
                    .tw_text_xs()
                    .text_color(p.muted_foreground)
                    .child(version)
            }))
            .child(
                div()
                    .ml_auto()
                    .flex_shrink_0()
                    .tw_text_xs()
                    .text_color(p.muted_foreground)
                    .child(component.licenses.join(", ")),
            )
            .child(
                lucide("chevron-right")
                    .flex_shrink_0()
                    .size(px(14.))
                    .text_color(p.muted_foreground.opacity(0.7)),
            )
            .into_any_element(),
    }
}

pub(super) fn render_license(
    component: &'static Component,
    scroll: &ScrollHandle,
    cx: &App,
) -> AnyElement {
    let p = *cx.palette();
    let version = component
        .version
        .as_ref()
        .map(|version| format!("{version} · "))
        .unwrap_or_default();
    let link = if component.url.starts_with("https://crates.io/") {
        "crates.io"
    } else {
        "Website"
    };
    let texts = component
        .texts
        .iter()
        .filter_map(|index| CATALOG.texts.get(*index))
        .enumerate()
        .map(|(index, text)| {
            div()
                .when(index > 0, |this| {
                    this.pt_4().border_t_1().border_color(p.border)
                })
                .child(text.clone())
        });
    div()
        .id("license-text")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p_4()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .tw_text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(component.name.clone()),
                        )
                        .child(
                            div()
                                .tw_text_xs()
                                .text_color(p.muted_foreground)
                                .child(format!("{version}{}", component.licenses.join(", "))),
                        ),
                )
                .child(external_link(link, &component.url, p.muted_foreground)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .tw_text_xs()
                .line_height(px(18.))
                .text_color(p.muted_foreground)
                .children(texts),
        )
        .child(crate::ui::scroll::vertical_scrollbar(
            "license-scrollbar",
            scroll,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_component_has_a_complete_license() {
        assert!(CATALOG.crates.len() > 100);
        for component in CATALOG.assets.iter().chain(&CATALOG.crates) {
            let name = &component.name;
            assert!(!component.licenses.is_empty(), "{name}");
            assert!(!component.texts.is_empty(), "{name}");
            assert!(component.url.starts_with("https://"), "{name}");
            for index in &component.texts {
                let text = &CATALOG.texts[*index];
                assert!(text.len() > 100, "{name}");
                for placeholder in ["<year>", "<owner>", "<copyright holders>"] {
                    assert!(!text.contains(placeholder), "{name}");
                }
            }
        }
        for component in &CATALOG.media {
            let name = &component.name;
            assert!(!component.licenses.is_empty(), "{name}");
            assert!(!component.texts.is_empty(), "{name}");
            assert!(component.url.starts_with("https://"), "{name}");
            for index in &component.texts {
                let text = &CATALOG.texts[*index];
                assert!(text.len() > 80, "{name}");
            }
        }
        for name in ["Lucide", "Outfit"] {
            assert!(CATALOG.assets.iter().any(|asset| asset.name == name));
        }
        for name in ["mpv", "ffmpeg", "libplacebo", "libass", "dav1d"] {
            assert!(CATALOG.media.iter().any(|media| media.name == name));
        }
    }

    #[test]
    fn wrapped_paragraphs_are_joined() {
        let wrapped = "MIT License\n\n\
            Copyright (c) 2020 Someone With A Rather Long Name <someone@example.com>\n\
            Copyright (c) 2021 Someone Else\n\n\
            Permission is hereby granted, free of charge, to any person obtaining\n\
            a copy of this software.\n\n  \
            1. Redistributions of source code must retain the above copyright\n     \
            notice, this list of conditions and the following disclaimer.\n  \
            2. Redistributions in binary form.\n";
        assert_eq!(
            unwrap_paragraphs(wrapped),
            "MIT License\n\n\
            Copyright (c) 2020 Someone With A Rather Long Name <someone@example.com>\n\
            Copyright (c) 2021 Someone Else\n\n\
            Permission is hereby granted, free of charge, to any person obtaining \
            a copy of this software.\n\n  \
            1. Redistributions of source code must retain the above copyright \
            notice, this list of conditions and the following disclaimer.\n  \
            2. Redistributions in binary form."
        );
    }

    #[test]
    fn unwrapping_only_changes_whitespace() {
        let original: Catalog =
            serde_json::from_str(include_str!("../../assets/licenses.json")).unwrap();
        for (original, shown) in original.texts.iter().zip(&CATALOG.texts) {
            assert!(original.split_whitespace().eq(shown.split_whitespace()));
        }
    }

    #[test]
    fn every_row_resolves() {
        let count = CATALOG.row_count();
        assert!((0..count).all(|index| CATALOG.row(index).is_some()));
        assert!(CATALOG.row(count).is_none());
    }
}
