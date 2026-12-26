use gpui_kit::base::TestSupportExt;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement, Interactivity, IntoElement,
    ParentElement, Pixels, Position, RenderOnce, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px,
};

use crate::chat::row::lucide;
use crate::theme::{ActivePalette, Palette, radius};
use crate::ui::motion::{self, brighten};
use crate::ui::text::{ShadcnRadius, TailwindText};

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

#[derive(Clone, Copy)]
struct ButtonColors {
    background: Hsla,
    background_hover: Hsla,
    foreground: Option<(Hsla, Hsla)>,
    border: Option<(Hsla, Hsla)>,
}

impl ButtonColors {
    fn solid(background: Hsla, background_hover: Hsla, foreground: Hsla) -> Self {
        Self {
            background,
            background_hover,
            foreground: Some((foreground, foreground)),
            border: None,
        }
    }

    fn for_variant(variant: ButtonVariant, palette: &Palette) -> Self {
        let dark = palette.is_dark;
        let clear = gpui_kit::transparent_black();
        let ghost_hover = if dark {
            palette.muted.opacity(0.5)
        } else {
            palette.muted
        };
        match variant {
            ButtonVariant::Default => Self::solid(
                palette.primary,
                palette.primary.opacity(0.8),
                palette.primary_foreground,
            ),
            ButtonVariant::Outline => {
                let (colors, border) = if dark {
                    (
                        Self::solid(
                            palette.input.opacity(0.3),
                            palette.input.opacity(0.5),
                            palette.foreground,
                        ),
                        palette.input,
                    )
                } else {
                    (
                        Self::solid(palette.background, palette.muted, palette.foreground),
                        palette.border,
                    )
                };
                Self {
                    border: Some((border, border)),
                    ..colors
                }
            }
            ButtonVariant::Ghost => Self::solid(clear, ghost_hover, palette.foreground),
            ButtonVariant::GhostMuted => Self {
                background: clear,
                background_hover: ghost_hover,
                foreground: Some((palette.muted_foreground, palette.foreground)),
                border: None,
            },
            ButtonVariant::GhostDanger => Self {
                background: clear,
                background_hover: ghost_hover,
                foreground: Some((palette.muted_foreground, palette.destructive)),
                border: None,
            },
            ButtonVariant::Destructive => {
                let (rest, hover) = if dark { (0.2, 0.3) } else { (0.1, 0.2) };
                Self::solid(
                    palette.destructive.opacity(rest),
                    palette.destructive.opacity(hover),
                    palette.destructive,
                )
            }
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: Stateful<Div>,
    colors: ButtonColors,
    disabled: bool,
    pressable: bool,
}

pub fn surface(id: impl Into<ElementId>) -> Button {
    let id = id.into();
    let clear = gpui_kit::transparent_black();
    Button {
        base: div().id(id.clone()),
        id,
        colors: ButtonColors {
            background: clear,
            background_hover: clear,
            foreground: None,
            border: None,
        },
        disabled: false,
        pressable: false,
    }
}

impl Button {
    pub fn colors(mut self, background: Hsla, background_hover: Hsla) -> Self {
        self.colors.background = background;
        self.colors.background_hover = background_hover;
        self
    }

    pub fn foreground(mut self, foreground: Hsla, foreground_hover: Hsla) -> Self {
        self.colors.foreground = Some((foreground, foreground_hover));
        self
    }

    pub fn border_colors(mut self, border: Hsla, border_hover: Hsla) -> Self {
        self.colors.border = Some((border, border_hover));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Button {}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl RenderOnce for Button {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = motion::hover(self.id.clone(), motion::colors(), window, cx);
        let hovered = !self.disabled && hover.hovered(cx);
        let colors = self.colors;
        let style = self.base.style();
        let custom_background = style.background.is_some();
        let custom_foreground = style.text.color.is_some();
        let custom_border = style.border_color.is_some();
        let absolute = style.position == Some(Position::Absolute);
        let id = Arc::new(self.id.clone());
        let mut channel = |name: &'static str, (rest, hover): (Hsla, Hsla)| {
            motion::color(
                ElementId::NamedChild(id.clone(), name.into()),
                if hovered { hover } else { rest },
                motion::colors(),
                window,
                cx,
            )
        };
        let background = (!custom_background)
            .then(|| channel("background", (colors.background, colors.background_hover)));
        let foreground = colors
            .foreground
            .filter(|_| !custom_foreground)
            .map(|pair| channel("foreground", pair));
        let border = colors
            .border
            .filter(|_| !custom_border)
            .map(|pair| channel("border", pair));
        self.base
            .test_support()
            .when_some(background, |this, color| this.bg(color))
            .when_some(foreground, |this, color| this.text_color(color))
            .when_some(border, |this, color| this.border_color(color))
            .on_hover(hover.listener())
            .when(self.disabled, |this| this.opacity(0.5).cursor_default())
            .when(self.pressable && !self.disabled && !absolute, |this| {
                this.relative().active(|style| style.top(px(1.)))
            })
    }
}

pub fn button(
    id: impl Into<ElementId>,
    variant: ButtonVariant,
    size: ButtonSize,
    cx: &App,
) -> Button {
    let id = id.into();
    let palette = *cx.palette();
    let base = div()
        .id(id.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .tw_rounded_lg()
        .border_1()
        .tw_text_sm()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer();
    let base = match size {
        ButtonSize::Sm => base
            .h(px(28.))
            .gap_1()
            .px_2p5()
            .rounded(radius(8.))
            .text_size(px(12.8)),
        ButtonSize::Default => base.h(px(32.)).gap_1p5().px_2p5(),
        ButtonSize::IconXs => base.size(px(24.)).rounded(radius(8.)),
        ButtonSize::IconSm => base.size(px(28.)).rounded(radius(8.)),
    };
    let mut colors = ButtonColors::for_variant(variant, &palette);
    if colors.border.is_none() {
        let clear = gpui_kit::transparent_black();
        colors.border = Some((clear, clear));
    }
    Button {
        id,
        base,
        colors,
        disabled: false,
        pressable: true,
    }
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: &str,
    variant: ButtonVariant,
    size: ButtonSize,
    cx: &App,
) -> Button {
    let icon_size = match size {
        ButtonSize::IconXs => px(12.),
        ButtonSize::IconSm | ButtonSize::Sm => px(14.),
        _ => px(16.),
    };
    button(id, variant, size, cx).child(lucide(icon).size(icon_size))
}

pub fn disabled_when(element: Button, disabled: bool) -> Button {
    element.disabled(disabled)
}

fn vertical_halves(top: (Hsla, Hsla), bottom: (Hsla, Hsla), radius: Pixels) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .child(div().flex_1().rounded_t(radius).bg(linear_gradient(
            180.,
            linear_color_stop(top.0, 0.),
            linear_color_stop(top.1, 1.),
        )))
        .child(div().flex_1().rounded_b(radius).bg(linear_gradient(
            180.,
            linear_color_stop(bottom.0, 0.),
            linear_color_stop(bottom.1, 1.),
        )))
}

pub fn shine_surface(radius: Pixels, border: Pixels, brightness: f32, palette: &Palette) -> Div {
    let base = brighten(palette.shine_base, brightness);
    let shine = brighten(palette.shine, brightness);
    div()
        .absolute()
        .inset_0()
        .child(vertical_halves((shine, base), (base, shine), radius))
        .child(
            vertical_halves((base, shine), (shine, base), (radius - border).max(px(0.)))
                .inset(border),
        )
}
