use gpui_kit::{
    Div, Hsla, ParentElement, Pixels, Styled, div, prelude::FluentBuilder, px, relative, rgb, white,
};
use peepochat_config::PlayerMode;

use super::theme_preview::bar;
use crate::chat::row::lucide;
use crate::theme::Palette;
use crate::ui::text::radius_inner;

const STREAMS: [u32; 4] = [0x8b5cf6, 0x0ea5e9, 0xf97316, 0x10b981];
const MESSAGES: [(u32, f32, f32); 6] = [
    (0x9acd32, 0.2, 0.46),
    (0xff6b4a, 0.16, 0.6),
    (0x1e90ff, 0.26, 0.34),
    (0xdaa520, 0.14, 0.54),
    (0xa970ff, 0.22, 0.42),
    (0x2eb872, 0.18, 0.58),
];
const RAIL_TILE: f32 = 13.;

fn stream_color(index: usize) -> Hsla {
    rgb(STREAMS[index % STREAMS.len()]).into()
}

fn video(index: usize) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(stream_color(index))
        .child(
            lucide("play")
                .size(px(14.))
                .text_color(white().opacity(0.9)),
        )
}

fn title_bar(corner: Pixels, palette: &Palette) -> Div {
    div()
        .h(px(11.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .px(px(6.))
        .rounded_t(corner)
        .border_b_1()
        .border_color(palette.border)
        .bg(palette.sidebar)
        .child(
            bar(palette.sidebar_foreground.opacity(0.5))
                .h(px(3.))
                .w(px(14.)),
        )
}

fn rail_tile(color: Hsla) -> Div {
    div()
        .size(px(RAIL_TILE))
        .flex_shrink_0()
        .rounded(px(4.))
        .bg(color)
}

fn rail_row(tile: Div, active: bool, palette: &Palette) -> Div {
    div()
        .relative()
        .w_full()
        .flex()
        .justify_center()
        .when(active, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(2.))
                    .w(px(2.))
                    .h(px(RAIL_TILE - 4.))
                    .rounded_r(px(2.))
                    .bg(palette.sidebar_foreground),
            )
        })
        .child(tile)
}

fn rail(streams: Vec<Div>, corner: Pixels, palette: &Palette) -> Div {
    let has_streams = !streams.is_empty();
    let channels = if streams.len() > 1 { 1 } else { 2 };
    div()
        .w(px(23.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .pt(px(6.))
        .overflow_hidden()
        .rounded_bl(corner)
        .border_r_1()
        .border_color(palette.sidebar_border)
        .bg(palette.sidebar)
        .children(streams)
        .when(has_streams, |this| {
            this.child(
                div()
                    .w(px(RAIL_TILE))
                    .h_px()
                    .flex_shrink_0()
                    .bg(palette.muted_foreground.opacity(0.4)),
            )
        })
        .children((0..channels).map(|_| rail_tile(palette.muted_foreground.opacity(0.25))))
}

fn chat(corner: Pixels, palette: &Palette) -> Div {
    div()
        .h_full()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_end()
        .gap(px(6.))
        .p(px(6.))
        .overflow_hidden()
        .rounded_br(corner)
        .bg(palette.chat_background)
        .children(MESSAGES.map(|(color, name, text)| {
            div()
                .flex()
                .flex_shrink_0()
                .gap(px(3.))
                .child(bar(rgb(color).into()).h(px(4.)).w(relative(name)))
                .child(
                    bar(palette.chat_message_foreground.opacity(0.35))
                        .h(px(4.))
                        .w(relative(text)),
                )
        }))
        .child(
            div()
                .h(px(12.))
                .flex_shrink_0()
                .rounded(px(3.))
                .border_1()
                .border_color(palette.input)
                .bg(palette.background),
        )
}

fn stream_details(palette: &Palette) -> Div {
    div()
        .h(px(18.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(6.))
        .border_t_1()
        .border_color(palette.border)
        .bg(palette.background)
        .child(
            div()
                .size(px(8.))
                .flex_shrink_0()
                .rounded_full()
                .bg(stream_color(0)),
        )
        .child(
            bar(palette.foreground.opacity(0.6))
                .h(px(4.))
                .w(relative(0.35)),
        )
}

fn docked(streams: Vec<Div>, player: Div, corner: Pixels, palette: &Palette) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(title_bar(corner, palette))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(rail(streams, corner, palette))
                .child(player.h_full().flex_1().min_w_0())
                .child(
                    chat(corner, palette)
                        .w(relative(0.27))
                        .flex_shrink_0()
                        .border_l_1()
                        .border_color(palette.border),
                ),
        )
}

fn single_player(palette: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .child(video(0))
        .child(stream_details(palette))
}

fn window(palette: &Palette) -> Div {
    div()
        .absolute()
        .flex()
        .flex_col()
        .rounded(radius_inner(6.))
        .border_1()
        .border_color(palette.border)
        .bg(palette.background)
        .shadow_md()
}

fn popout_preview(corner: Pixels, palette: &Palette) -> Div {
    let inner = radius_inner(5.);
    let stream_window = |index: usize| {
        window(palette)
            .w(relative(0.4))
            .h(relative(0.5))
            .child(title_bar(inner, palette))
            .child(video(index).rounded_b(inner))
    };
    div()
        .relative()
        .size_full()
        .rounded(corner)
        .bg(palette.muted)
        .child(
            window(palette)
                .left(relative(0.05))
                .top(relative(0.1))
                .w(relative(0.56))
                .h(relative(0.8))
                .child(title_bar(inner, palette))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(rail(Vec::new(), inner, palette))
                        .child(chat(inner, palette).flex_1()),
                ),
        )
        .child(stream_window(0).left(relative(0.47)).top(relative(0.06)))
        .child(stream_window(1).left(relative(0.55)).top(relative(0.43)))
}

pub fn watch_mode_preview(mode: Option<PlayerMode>, corner: Pixels, palette: &Palette) -> Div {
    match mode {
        None => popout_preview(corner, palette),
        Some(PlayerMode::Multi) => {
            let row = |left: usize, right: usize| {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(2.))
                    .child(video(left))
                    .child(video(right))
            };
            let grid = div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .bg(palette.background)
                .child(row(0, 1))
                .child(row(2, 3));
            let dots = |left: usize, right: usize| {
                let dot = |index| div().size(px(4.)).rounded_full().bg(stream_color(index));
                div().flex().gap(px(1.)).child(dot(left)).child(dot(right))
            };
            let tile = rail_tile(palette.muted_foreground.opacity(0.25))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.))
                .child(dots(0, 1))
                .child(dots(2, 3));
            docked(vec![rail_row(tile, true, palette)], grid, corner, palette)
        }
        Some(PlayerMode::Sidebar) => docked(
            (0..3)
                .map(|index| rail_row(rail_tile(stream_color(index)), index == 0, palette))
                .collect(),
            single_player(palette),
            corner,
            palette,
        ),
        Some(PlayerMode::Classic) => docked(
            vec![rail_row(rail_tile(stream_color(0)), true, palette)],
            single_player(palette),
            corner,
            palette,
        ),
    }
}
