use chrono::{DateTime, Local, Timelike, Utc};
use gpui_kit::{Pixels, Rgba, SharedString, px};
use peepochat_config::{ChatConfig, MessageTimestampFormat, fonts::migrate_chat_font_family_input};

use crate::theme::parse_hex_color;

const BASE_EMOTE_SIZE: f32 = 28.0;
const BASE_GIF_MAX_HEIGHT: f32 = 140.0;
const LINE_HEIGHT_MULTIPLIER: f32 = 1.25;
const EMOTE_MARGIN_REM: f32 = -0.35;
const ROOT_FONT_SIZE: f32 = 16.0;
const DEFAULT_FONT_SIZE: f32 = 13.0;
const DEFAULT_EMOTE_SCALE: f32 = 13.0;
const ROW_PADDING_OVERFLOW_FACTOR: f32 = 0.4;
const ROW_PADDING_BASE: f32 = 4.0;
const BADGE_SIZE_RATIO: f32 = 18.0 / 13.0;
const TIMESTAMP_FONT_SIZE: f32 = 12.0;
const TIMESTAMP_LINE_HEIGHT: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChatMetrics {
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub emote_size: Pixels,
    pub gif_max_height: Pixels,
    pub emote_margin: Pixels,
    pub row_padding_y: Pixels,
    pub badge_size: Pixels,
    pub timestamp_size: Pixels,
    pub timestamp_line_height: Pixels,
}

impl ChatMetrics {
    pub fn from_config(chat: &ChatConfig) -> Self {
        let font_size = chat.font_size_px as f32;
        let emote_scale = if chat.link_emote_scale_to_font_size {
            font_size
        } else {
            chat.emote_scale as f32
        };
        compute_metrics(font_size, emote_scale)
    }
}

fn nominal_overflow() -> f32 {
    BASE_EMOTE_SIZE - DEFAULT_FONT_SIZE * LINE_HEIGHT_MULTIPLIER
}

fn compute_metrics(font_size: f32, emote_scale: f32) -> ChatMetrics {
    let ratio = emote_scale / DEFAULT_EMOTE_SCALE;
    let line_height = font_size * LINE_HEIGHT_MULTIPLIER;
    let emote_size = (BASE_EMOTE_SIZE * ratio).round();
    let gif_max_height = (BASE_GIF_MAX_HEIGHT * ratio).round();
    let overflow = emote_size - line_height;
    let extra_padding = ((overflow - nominal_overflow()) * ROW_PADDING_OVERFLOW_FACTOR).max(0.0);
    let desired_margin = EMOTE_MARGIN_REM * ratio * ROOT_FONT_SIZE;
    let overflow_beyond = (overflow - nominal_overflow()).max(0.0);
    let break_t = (overflow_beyond / nominal_overflow()).min(1.0);
    let target_net_line = line_height + (emote_size - line_height) * break_t;
    let min_margin = (target_net_line - emote_size) / 2.0;
    let emote_margin = desired_margin.max(min_margin);
    ChatMetrics {
        font_size: px(font_size),
        line_height: px(line_height),
        emote_size: px(emote_size),
        gif_max_height: px(gif_max_height),
        emote_margin: px(emote_margin),
        row_padding_y: px(ROW_PADDING_BASE + extra_padding),
        badge_size: px(font_size * BADGE_SIZE_RATIO),
        timestamp_size: px(TIMESTAMP_FONT_SIZE),
        timestamp_line_height: px(TIMESTAMP_LINE_HEIGHT),
    }
}

pub fn chat_font_family(chat: &ChatConfig, fallback: SharedString) -> SharedString {
    let migrated = migrate_chat_font_family_input(&chat.font_family);
    if migrated.trim().eq_ignore_ascii_case("mono") {
        return SharedString::new_static("monospace");
    }
    let first = migrated
        .split(',')
        .map(|part| part.trim().trim_matches(|c| c == '"' || c == '\''))
        .find(|part| !part.is_empty());
    match first {
        Some(family) if family.eq_ignore_ascii_case("monospace") => {
            SharedString::new_static("monospace")
        }
        Some(family) if !is_generic_family(family) => SharedString::from(family.to_owned()),
        _ => fallback,
    }
}

fn is_generic_family(family: &str) -> bool {
    matches!(
        family.to_ascii_lowercase().as_str(),
        "serif"
            | "sans-serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "system-ui"
            | "ui-sans-serif"
            | "ui-serif"
            | "ui-monospace"
            | "inherit"
            | "initial"
    )
}

pub fn format_timestamp(at: DateTime<Utc>, format: MessageTimestampFormat) -> Option<String> {
    let local = at.with_timezone(&Local);
    let (is_pm, hour12) = local.hour12();
    match format {
        MessageTimestampFormat::None => None,
        MessageTimestampFormat::TwentyFourHour => Some(local.format("%H:%M").to_string()),
        MessageTimestampFormat::TwelveHour => Some(format!("{hour12}:{:02}", local.minute())),
        MessageTimestampFormat::TwelveHourMeridiem => Some(format!(
            "{hour12}:{:02} {}",
            local.minute(),
            if is_pm { "PM" } else { "AM" }
        )),
    }
}

fn relative_luminance(color: Rgba) -> f32 {
    let channel = |value: f32| {
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

fn contrast_ratio(a: f32, b: f32) -> f32 {
    let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
    (lighter + 0.05) / (darker + 0.05)
}

fn round_channel(value: f32) -> f32 {
    (value * 255.0).round().clamp(0.0, 255.0)
}

pub fn readable_username_color(color: &str, background: Rgba) -> Option<Rgba> {
    let foreground = parse_hex_color(color)?;
    let backdrop_luminance = relative_luminance(background);
    if contrast_ratio(relative_luminance(foreground), backdrop_luminance) >= 4.5 {
        return Some(foreground);
    }
    let lighten = backdrop_luminance < 0.5;
    let step = if lighten { 18.0 } else { -18.0 };
    let mut channels = [
        round_channel(foreground.r),
        round_channel(foreground.g),
        round_channel(foreground.b),
    ];
    for _ in 0..12 {
        for channel in &mut channels {
            *channel = (*channel + step).clamp(0.0, 255.0);
        }
        let adjusted = Rgba {
            r: channels[0] / 255.0,
            g: channels[1] / 255.0,
            b: channels[2] / 255.0,
            a: 1.0,
        };
        if contrast_ratio(relative_luminance(adjusted), backdrop_luminance) >= 4.5 {
            return Some(adjusted);
        }
    }
    Some(foreground)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_metrics_match_web() {
        let metrics = compute_metrics(13.0, 13.0);
        assert_eq!(metrics.line_height, px(16.25));
        assert_eq!(metrics.emote_size, px(28.0));
        assert_eq!(metrics.row_padding_y, px(4.0));
        assert!((f32::from(metrics.emote_margin) - -5.6).abs() < 0.001);
        assert!((f32::from(metrics.badge_size) - 18.0).abs() < 0.001);
    }

    #[test]
    fn large_emotes_add_row_padding() {
        let metrics = compute_metrics(13.0, 24.0);
        assert_eq!(metrics.emote_size, px(52.0));
        assert!(metrics.row_padding_y > px(4.0));
    }

    #[test]
    fn dark_names_are_lightened_on_dark_backgrounds() {
        let background = Rgba {
            r: 0.07,
            g: 0.07,
            b: 0.07,
            a: 1.0,
        };
        let adjusted = readable_username_color("#0000ff", background).unwrap();
        assert!(adjusted.r > 0.0 && adjusted.g > 0.0);
        let unchanged = readable_username_color("#ffffff", background).unwrap();
        assert_eq!(unchanged.r, 1.0);
    }

    #[test]
    fn picks_first_concrete_font_family() {
        let mut chat = peepochat_config::create_default_config().chat;
        chat.font_family = "'Comic Sans MS', cursive".into();
        assert_eq!(
            chat_font_family(&chat, "Inter".into()).as_ref(),
            "Comic Sans MS"
        );
        chat.font_family = "system-ui".into();
        assert_eq!(chat_font_family(&chat, "Inter".into()).as_ref(), "Inter");
        chat.font_family = "mono".into();
        assert_eq!(
            chat_font_family(&chat, "Inter".into()).as_ref(),
            "monospace"
        );
    }
}
