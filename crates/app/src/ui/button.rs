use gpui_kit::{
    App, Div, ElementId, InteractiveElement, ParentElement, Stateful, Styled, div,
    prelude::FluentBuilder, px,
};

use crate::chat::row::lucide;
use crate::theme::ActivePalette;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Default,
    Outline,
    Ghost,
    GhostMuted,
    GhostDanger,
    Destructive,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    Default,
    IconXs,
    IconSm,
}

pub fn button(
    id: impl Into<ElementId>,
    variant: ButtonVariant,
    size: ButtonSize,
    cx: &App,
) -> Stateful<Div> {
    let palette = *cx.palette();
    let dark = palette.is_dark;
    let base = div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_lg()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .text_sm()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer();
    let base = match size {
        ButtonSize::Sm => base
            .h(px(28.))
            .gap_1()
            .px_2p5()
            .rounded(px(8.))
            .text_size(px(12.8)),
        ButtonSize::Default => base.h(px(32.)).gap_1p5().px_2p5(),
        ButtonSize::IconXs => base.size(px(24.)).rounded(px(8.)),
        ButtonSize::IconSm => base.size(px(28.)).rounded(px(8.)),
    };
    match variant {
        ButtonVariant::Default => base
            .bg(palette.primary)
            .text_color(palette.primary_foreground)
            .hover(move |style| style.bg(palette.primary.opacity(0.8))),
        ButtonVariant::Outline => {
            let (border, bg, hover) = if dark {
                (
                    palette.input,
                    palette.input.opacity(0.3),
                    palette.input.opacity(0.5),
                )
            } else {
                (palette.border, palette.background, palette.muted)
            };
            base.border_color(border)
                .bg(bg)
                .text_color(palette.foreground)
                .hover(move |style| style.bg(hover))
        }
        ButtonVariant::Ghost => {
            let hover = if dark {
                palette.muted.opacity(0.5)
            } else {
                palette.muted
            };
            base.text_color(palette.foreground)
                .hover(move |style| style.bg(hover))
        }
        ButtonVariant::GhostMuted => {
            let hover = if dark {
                palette.muted.opacity(0.5)
            } else {
                palette.muted
            };
            base.text_color(palette.muted_foreground)
                .hover(move |style| style.bg(hover).text_color(palette.foreground))
        }
        ButtonVariant::GhostDanger => {
            let hover = if dark {
                palette.muted.opacity(0.5)
            } else {
                palette.muted
            };
            base.text_color(palette.muted_foreground)
                .hover(move |style| style.bg(hover).text_color(palette.destructive))
        }
        ButtonVariant::Destructive => {
            let (bg, hover) = if dark { (0.2, 0.3) } else { (0.1, 0.2) };
            base.bg(palette.destructive.opacity(bg))
                .text_color(palette.destructive)
                .hover(move |style| style.bg(palette.destructive.opacity(hover)))
        }
    }
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: &str,
    variant: ButtonVariant,
    size: ButtonSize,
    cx: &App,
) -> Stateful<Div> {
    let icon_size = match size {
        ButtonSize::IconXs => px(12.),
        ButtonSize::IconSm | ButtonSize::Sm => px(14.),
        _ => px(16.),
    };
    button(id, variant, size, cx).child(lucide(icon).size(icon_size))
}

pub fn disabled_when(element: Stateful<Div>, disabled: bool) -> Stateful<Div> {
    element.when(disabled, |this| this.opacity(0.5).cursor_default())
}
