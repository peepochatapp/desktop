pub mod add_channel;
pub mod login;

use gpui_kit::{
    App, Div, FontWeight, InteractiveElement, ParentElement, Stateful, Styled, div, px,
};

use crate::theme::{ActivePalette, radius};
use crate::ui::text::TailwindText;

pub const RING_WIDTH: f32 = 1.;

pub fn dialog_frame(id: &'static str, width: gpui_kit::Pixels, cx: &App) -> Stateful<Div> {
    let palette = *cx.palette();
    div()
        .id(id)
        .occlude()
        .w(width + px(RING_WIDTH * 2.))
        .max_w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(radius(14. + RING_WIDTH))
        .border(px(RING_WIDTH))
        .border_color(palette.foreground.opacity(0.1))
        .bg(palette.popover)
        .tw_text_sm()
        .text_color(palette.popover_foreground)
        .shadow_lg()
}

pub fn dialog_title(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    let palette = *cx.palette();
    div()
        .tw_text_base()
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.popover_foreground)
        .child(text.into())
}
