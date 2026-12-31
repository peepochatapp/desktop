use gpui_kit::{
    Div, Hsla, ParentElement, Pixels, Styled, div, prelude::FluentBuilder, px, relative, rgb,
};

use crate::theme::Look;

const MESSAGES: [(u32, f32, f32, bool); 6] = [
    (0x9acd32, 0.2, 0.5, false),
    (0xff6b4a, 0.16, 0.62, false),
    (0x1e90ff, 0.26, 0.34, false),
    (0xdaa520, 0.14, 0.56, true),
    (0xa970ff, 0.22, 0.42, false),
    (0x2eb872, 0.18, 0.6, false),
];

pub(super) fn bar(color: Hsla) -> Div {
    div().h(px(5.)).flex_shrink_0().rounded_full().bg(color)
}

pub fn split_theme_preview(light: &Look, dark: &Look, corner: Pixels) -> Div {
    let half = |look: &Look, offset: f32| {
        div()
            .relative()
            .h_full()
            .w(relative(0.5))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(2.))
                    .left(relative(offset))
                    .child(theme_preview(look, corner)),
            )
    };
    div()
        .size_full()
        .flex()
        .child(half(light, 0.))
        .child(half(dark, -1.))
}

pub fn theme_preview(look: &Look, corner: Pixels) -> Div {
    let palette = &look.palette;
    let rounding = px((look.radius * 0.45).min(7.));
    let tile = |color: Hsla| {
        div()
            .size(px(14.))
            .flex_shrink_0()
            .rounded(rounding)
            .bg(color)
    };
    let title_bar = div()
        .h(px(13.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .px(px(8.))
        .rounded_t(corner)
        .border_b_1()
        .border_color(palette.border)
        .bg(palette.sidebar)
        .child(bar(palette.sidebar_foreground.opacity(0.5)).w(px(11.)));
    let rail = div()
        .w(px(25.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.))
        .pt(px(7.))
        .rounded_bl(corner)
        .border_r_1()
        .border_color(palette.sidebar_border)
        .bg(palette.sidebar)
        .child(tile(palette.primary))
        .child(tile(palette.primary.opacity(0.3)))
        .child(tile(palette.muted));
    let header = div()
        .h(px(17.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .border_b_1()
        .border_color(palette.border)
        .bg(palette.background)
        .child(
            div()
                .size(px(8.))
                .flex_shrink_0()
                .rounded_full()
                .bg(palette.muted_foreground.opacity(0.6)),
        )
        .child(bar(palette.foreground.opacity(0.7)).w(relative(0.25)));
    let messages = MESSAGES.map(|(color, name, text, ping)| {
        div()
            .h(px(12.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .when(ping, |this| this.bg(palette.ping_highlight))
            .child(bar(rgb(color).into()).w(relative(name)))
            .child(bar(palette.chat_message_foreground.opacity(0.35)).w(relative(text)))
    });
    let composer = div()
        .flex_shrink_0()
        .flex()
        .gap(px(4.))
        .px(px(7.))
        .pb(px(6.))
        .child(
            div()
                .h(px(16.))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .px(px(6.))
                .rounded(rounding)
                .border_1()
                .border_color(palette.input)
                .bg(palette.background)
                .child(bar(palette.muted_foreground.opacity(0.4)).w(relative(0.4))),
        )
        .child(tile(palette.primary).size(px(16.)));
    let chat = div()
        .h_full()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded_br(corner)
        .bg(palette.chat_background)
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .justify_center()
                .children(messages),
        )
        .child(composer);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(title_bar)
        .child(div().flex_1().min_h_0().flex().child(rail).child(chat))
}
