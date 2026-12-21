use chrono::Utc;
use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder,
    px,
};

use crate::chat::pane::{channel_avatar, format_stream_uptime};
use crate::chat::row::lucide;
use crate::session::Session;
use crate::theme::ActivePalette;
use crate::ui::text::TailwindText;

pub fn render_player_details(login: &str, session: &Session, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    let channel = session
        .config()
        .twitch
        .channels
        .iter()
        .find(|c| c.login == login);
    let display_name = channel
        .and_then(|c| c.display_name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| login.to_owned());
    let profile_url = channel.and_then(|c| c.profile_image_url.clone());

    let room = session.room(login).map(|r| r.read(cx));
    let stream = room.as_ref().and_then(|r| r.stream.as_ref());
    let offline = room.as_ref().and_then(|r| r.offline_info.as_ref());

    let title = stream
        .map(|s| s.title.as_str())
        .or_else(|| offline.map(|o| o.title.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{display_name}'s stream"));
    let category = stream
        .map(|s| s.game_name.as_str())
        .or_else(|| offline.map(|o| o.game_name.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if stream.is_some() {
                "Uncategorized".to_owned()
            } else {
                "Offline".to_owned()
            }
        });
    let viewer_count = stream.map(|s| s.viewer_count);
    let uptime =
        stream.map(|s| format_stream_uptime((Utc::now() - s.started_at).num_milliseconds()));

    div()
        .flex_shrink_0()
        .border_t_1()
        .border_color(palette.border)
        .bg(palette.background)
        .px_5()
        .py_3p5()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap_3()
                .child(channel_avatar(login, profile_url.as_deref(), px(36.), cx))
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .tw_text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.foreground)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .tw_text_xs()
                                .text_color(palette.muted_foreground)
                                .child(format!("{display_name} · {category}")),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_3()
                .tw_text_xs()
                .when_some(viewer_count, |this, count| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(palette.live)
                            .child(lucide("eye").size(px(13.)).text_color(palette.live))
                            .child(format_viewer_count(count)),
                    )
                })
                .when_some(uptime, |this, uptime| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(palette.muted_foreground)
                            .child(lucide("clock").size(px(13.)))
                            .child(uptime),
                    )
                }),
        )
        .into_any_element()
}

fn format_viewer_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
