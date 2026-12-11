use gpui_kit::Hsla;
use serde::{Deserialize, Serialize};

use super::color::{Oklch, parse_hex_color};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    Dark,
    #[default]
    System,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
            ThemeMode::System => "System",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            ThemeMode::Light => "sun",
            ThemeMode::Dark => "moon",
            ThemeMode::System => "monitor",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Gray,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
}

impl ColorScheme {
    pub const ALL: [ColorScheme; 8] = [
        ColorScheme::Gray,
        ColorScheme::Red,
        ColorScheme::Orange,
        ColorScheme::Yellow,
        ColorScheme::Green,
        ColorScheme::Blue,
        ColorScheme::Purple,
        ColorScheme::Pink,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorScheme::Gray => "Gray",
            ColorScheme::Red => "Red",
            ColorScheme::Orange => "Orange",
            ColorScheme::Yellow => "Yellow",
            ColorScheme::Green => "Green",
            ColorScheme::Blue => "Blue",
            ColorScheme::Purple => "Purple",
            ColorScheme::Pink => "Pink",
        }
    }

    pub fn swatch(self) -> Hsla {
        let hex = match self {
            ColorScheme::Gray => "#737373",
            ColorScheme::Red => "#ef4444",
            ColorScheme::Orange => "#f97316",
            ColorScheme::Yellow => "#eab308",
            ColorScheme::Green => "#22c55e",
            ColorScheme::Blue => "#3b82f6",
            ColorScheme::Purple => "#a855f7",
            ColorScheme::Pink => "#ec4899",
        };
        parse_hex_color(hex).map(Hsla::from).unwrap_or_default()
    }

    fn chroma_and_hue_shift(self) -> (f32, f32) {
        match self {
            ColorScheme::Gray => (0.0, 0.0),
            ColorScheme::Red => (0.8, -278.0),
            ColorScheme::Orange => (0.7, -248.0),
            ColorScheme::Yellow => (0.6, -213.0),
            ColorScheme::Green => (0.65, -160.0),
            ColorScheme::Blue => (0.8, -48.0),
            ColorScheme::Purple => (1.0, 0.0),
            ColorScheme::Pink => (0.85, 42.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub is_dark: bool,
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub card_foreground: Hsla,
    pub popover: Hsla,
    pub popover_foreground: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub secondary: Hsla,
    pub secondary_foreground: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub destructive: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub sidebar: Hsla,
    pub sidebar_foreground: Hsla,
    pub sidebar_primary: Hsla,
    pub sidebar_primary_foreground: Hsla,
    pub sidebar_accent: Hsla,
    pub sidebar_accent_foreground: Hsla,
    pub sidebar_border: Hsla,
    pub chat_background: Hsla,
    pub chat_row_alt: Hsla,
    pub chat_row_hover: Hsla,
    pub chat_row_alt_hover: Hsla,
    pub chat_row_separator: Hsla,
    pub chat_message_foreground: Hsla,
    pub chat_timestamp: Hsla,
    pub chat_colon: Hsla,
    pub chat_link: Hsla,
    pub chat_link_hover: Hsla,
    pub chat_scrollbar_thumb: Hsla,
    pub chat_notice_background: Hsla,
    pub chat_announcement_background: Hsla,
    pub chat_notice_sub_border: Hsla,
    pub chat_notice_raid_border: Hsla,
    pub chat_first_message_border: Hsla,
    pub chat_automod_border: Hsla,
    pub ping_highlight: Hsla,
    pub ping_highlight_hover: Hsla,
    pub ping_highlight_alt: Hsla,
    pub ping_highlight_alt_hover: Hsla,
    pub live: Hsla,
    pub overlay: Hsla,
    pub shine_base: Hsla,
    pub shine: Hsla,
    pub shine_foreground: Hsla,
}

struct Scheme {
    chroma: f32,
    hue_shift: f32,
}

impl Scheme {
    fn color(&self, l: f32, c: f32, h: f32) -> Oklch {
        Oklch::new(l, c * self.chroma, (h + self.hue_shift).rem_euclid(360.0))
    }
}

fn hex(value: &str) -> Oklch {
    parse_hex_color(value)
        .map(Oklch::from_rgba)
        .unwrap_or(Oklch::new(0.5, 0.0, 0.0))
}

impl Palette {
    pub fn build(scheme_kind: ColorScheme, is_dark: bool) -> Palette {
        let (chroma, hue_shift) = scheme_kind.chroma_and_hue_shift();
        let s = Scheme { chroma, hue_shift };
        let white = Oklch::new(1.0, 0.0, 0.0);

        let tokens = if is_dark {
            let card = s.color(0.212, 0.032, 322.12);
            let muted = s.color(0.263, 0.038, 320.12);
            let mut primary = s.color(0.438, 0.218, 303.724);
            let mut primary_foreground = s.color(0.977, 0.014, 308.299);
            let mut sidebar_primary = s.color(0.627, 0.265, 303.9);
            let mut chat_link = s.color(0.72, 0.16, 303.0);
            let mut chat_link_hover = s.color(0.8, 0.14, 303.0);
            match scheme_kind {
                ColorScheme::Gray => {
                    primary = Oklch::new(0.85, 0.0, 0.0);
                    primary_foreground = Oklch::new(0.145, 0.0, 0.0);
                    sidebar_primary = primary;
                }
                ColorScheme::Yellow => {
                    primary = Oklch::new(0.76, 0.155, 90.724);
                    primary_foreground = Oklch::new(0.24, 0.06, 90.915);
                    sidebar_primary = primary;
                    chat_link = Oklch::new(0.83, 0.16, 90.0);
                    chat_link_hover = Oklch::new(0.88, 0.14, 90.0);
                }
                _ => {}
            }
            let chat_colon = s.color(0.67, 0.038, 323.02);
            let (shine_base, shine, shine_foreground) = match scheme_kind {
                ColorScheme::Gray => (
                    Oklch::new(0.68, 0.0, 0.0),
                    Oklch::new(0.99, 0.0, 0.0),
                    Oklch::new(0.145, 0.0, 0.0),
                ),
                ColorScheme::Yellow => (
                    Oklch::new(0.74, 0.16, 90.915),
                    Oklch::new(0.84, 0.16, 94.972),
                    Oklch::new(0.24, 0.06, 90.915),
                ),
                _ => (
                    s.color(0.438, 0.218, 303.915),
                    s.color(0.54, 0.194, 307.972),
                    white,
                ),
            };
            Tokens {
                background: s.color(0.145, 0.022, 326.0),
                foreground: Oklch::new(0.985, 0.0, 0.0),
                card,
                popover: card,
                primary,
                primary_foreground,
                secondary: s.color(0.274, 0.03, 286.033),
                secondary_foreground: Oklch::new(0.985, 0.0, 0.0),
                muted,
                muted_foreground: s.color(0.711, 0.038, 323.02),
                accent: muted,
                accent_foreground: Oklch::new(0.985, 0.0, 0.0),
                destructive: Oklch::new(0.704, 0.191, 22.216),
                border: white.with_alpha(0.10),
                input: white.with_alpha(0.15),
                ring: s.color(0.542, 0.05, 322.5),
                sidebar: card,
                sidebar_primary,
                chat_background: s.color(0.17, 0.028, 322.12),
                chat_row_alt: s.color(0.215, 0.032, 322.12),
                chat_row_separator: s.color(0.285, 0.035, 322.12).with_alpha(0.7),
                chat_message_foreground: s.color(0.93, 0.006, 325.6),
                chat_timestamp: s.color(0.67, 0.038, 323.02).with_alpha(0.8),
                chat_colon,
                chat_link,
                chat_link_hover,
                chat_scrollbar_thumb: white.with_alpha(0.18),
                chat_notice_background: s.color(0.225, 0.032, 322.12).with_alpha(0.9),
                chat_announcement_background: s.color(0.225, 0.032, 322.12).with_alpha(0.55),
                chat_notice_sub_border: hex("#bf94ff"),
                chat_notice_raid_border: hex("#ff6b6b"),
                chat_first_message_border: hex("#00db84"),
                chat_automod_border: hex("#ff6b6b"),
                shine_base,
                shine,
                shine_foreground,
            }
        } else {
            let muted = s.color(0.945, 0.028, 325.6);
            let mut primary = s.color(0.496, 0.265, 301.924);
            let mut primary_foreground = s.color(0.977, 0.014, 308.299);
            let mut sidebar_primary = s.color(0.558, 0.288, 302.321);
            let mut chat_link = s.color(0.45, 0.22, 303.0);
            let mut chat_link_hover = s.color(0.38, 0.22, 303.0);
            if scheme_kind == ColorScheme::Yellow {
                primary = Oklch::new(0.7, 0.145, 90.915);
                primary_foreground = Oklch::new(0.24, 0.06, 90.915);
                sidebar_primary = Oklch::new(0.74, 0.15, 92.0);
                chat_link = Oklch::new(0.56, 0.125, 90.0);
                chat_link_hover = Oklch::new(0.47, 0.12, 90.0);
            }
            let border = s.color(0.922, 0.02, 325.62);
            let (shine_base, shine, shine_foreground) = match scheme_kind {
                ColorScheme::Gray => (
                    Oklch::new(0.06, 0.0, 0.0),
                    Oklch::new(0.36, 0.0, 0.0),
                    Oklch::new(0.985, 0.0, 0.0),
                ),
                ColorScheme::Yellow => (
                    Oklch::new(0.8, 0.16, 90.915),
                    Oklch::new(0.875, 0.155, 94.972),
                    Oklch::new(0.24, 0.06, 90.915),
                ),
                _ => (
                    s.color(0.438, 0.218, 303.915),
                    s.color(0.54, 0.194, 307.972),
                    white,
                ),
            };
            Tokens {
                background: s.color(0.982, 0.012, 325.6),
                foreground: s.color(0.145, 0.008, 326.0),
                card: white,
                popover: white,
                primary,
                primary_foreground,
                secondary: s.color(0.955, 0.03, 286.375),
                secondary_foreground: s.color(0.21, 0.006, 285.885),
                muted,
                muted_foreground: s.color(0.542, 0.05, 322.5),
                accent: muted,
                accent_foreground: s.color(0.212, 0.019, 322.12),
                destructive: Oklch::new(0.577, 0.245, 27.325),
                border,
                input: border,
                ring: s.color(0.711, 0.05, 323.02),
                sidebar: s.color(0.975, 0.014, 325.6),
                sidebar_primary,
                chat_background: s.color(0.98, 0.014, 325.6),
                chat_row_alt: s.color(0.95, 0.03, 325.6),
                chat_row_separator: s.color(0.885, 0.038, 325.6).with_alpha(0.65),
                chat_message_foreground: s.color(0.24, 0.025, 322.12),
                chat_timestamp: s.color(0.555, 0.05, 322.5).with_alpha(0.85),
                chat_colon: s.color(0.555, 0.05, 322.5),
                chat_link,
                chat_link_hover,
                chat_scrollbar_thumb: Oklch::new(0.0, 0.0, 0.0).with_alpha(0.18),
                chat_notice_background: s.color(0.955, 0.02, 325.6).with_alpha(0.8),
                chat_announcement_background: s.color(0.955, 0.02, 325.6).with_alpha(0.55),
                chat_notice_sub_border: hex("#9146ff"),
                chat_notice_raid_border: hex("#eb0400"),
                chat_first_message_border: hex("#00a865"),
                chat_automod_border: hex("#eb0400"),
                shine_base,
                shine,
                shine_foreground,
            }
        };

        let hover = |base: Oklch| base.mix(tokens.chat_message_foreground, 0.08).to_hsla();
        Palette {
            is_dark,
            background: tokens.background.to_hsla(),
            foreground: tokens.foreground.to_hsla(),
            card: tokens.card.to_hsla(),
            card_foreground: tokens.foreground.to_hsla(),
            popover: tokens.popover.to_hsla(),
            popover_foreground: tokens.foreground.to_hsla(),
            primary: tokens.primary.to_hsla(),
            primary_foreground: tokens.primary_foreground.to_hsla(),
            secondary: tokens.secondary.to_hsla(),
            secondary_foreground: tokens.secondary_foreground.to_hsla(),
            muted: tokens.muted.to_hsla(),
            muted_foreground: tokens.muted_foreground.to_hsla(),
            accent: tokens.accent.to_hsla(),
            accent_foreground: tokens.accent_foreground.to_hsla(),
            destructive: tokens.destructive.to_hsla(),
            border: tokens.border.to_hsla(),
            input: tokens.input.to_hsla(),
            ring: tokens.ring.to_hsla(),
            sidebar: tokens.sidebar.to_hsla(),
            sidebar_foreground: tokens.foreground.to_hsla(),
            sidebar_primary: tokens.sidebar_primary.to_hsla(),
            sidebar_primary_foreground: tokens.primary_foreground.to_hsla(),
            sidebar_accent: tokens.accent.to_hsla(),
            sidebar_accent_foreground: tokens.accent_foreground.to_hsla(),
            sidebar_border: tokens.border.to_hsla(),
            chat_background: tokens.chat_background.to_hsla(),
            chat_row_alt: tokens.chat_row_alt.to_hsla(),
            chat_row_hover: hover(tokens.chat_background),
            chat_row_alt_hover: hover(tokens.chat_row_alt),
            chat_row_separator: tokens.chat_row_separator.to_hsla(),
            chat_message_foreground: tokens.chat_message_foreground.to_hsla(),
            chat_timestamp: tokens.chat_timestamp.to_hsla(),
            chat_colon: tokens.chat_colon.to_hsla(),
            chat_link: tokens.chat_link.to_hsla(),
            chat_link_hover: tokens.chat_link_hover.to_hsla(),
            chat_scrollbar_thumb: tokens.chat_scrollbar_thumb.to_hsla(),
            chat_notice_background: tokens.chat_notice_background.to_hsla(),
            chat_announcement_background: tokens.chat_announcement_background.to_hsla(),
            chat_notice_sub_border: tokens.chat_notice_sub_border.to_hsla(),
            chat_notice_raid_border: tokens.chat_notice_raid_border.to_hsla(),
            chat_first_message_border: tokens.chat_first_message_border.to_hsla(),
            chat_automod_border: tokens.chat_automod_border.to_hsla(),
            ping_highlight: tokens.chat_background.mix(tokens.primary, 0.14).to_hsla(),
            ping_highlight_hover: tokens.chat_background.mix(tokens.primary, 0.20).to_hsla(),
            ping_highlight_alt: tokens.chat_row_alt.mix(tokens.primary, 0.14).to_hsla(),
            ping_highlight_alt_hover: tokens.chat_row_alt.mix(tokens.primary, 0.20).to_hsla(),
            live: hex("#ef4444").to_hsla(),
            overlay: Oklch::new(0.0, 0.0, 0.0).with_alpha(0.5).to_hsla(),
            shine_base: tokens.shine_base.to_hsla(),
            shine: tokens.shine.to_hsla(),
            shine_foreground: tokens.shine_foreground.to_hsla(),
        }
    }
}

struct Tokens {
    background: Oklch,
    foreground: Oklch,
    card: Oklch,
    popover: Oklch,
    primary: Oklch,
    primary_foreground: Oklch,
    secondary: Oklch,
    secondary_foreground: Oklch,
    muted: Oklch,
    muted_foreground: Oklch,
    accent: Oklch,
    accent_foreground: Oklch,
    destructive: Oklch,
    border: Oklch,
    input: Oklch,
    ring: Oklch,
    sidebar: Oklch,
    sidebar_primary: Oklch,
    chat_background: Oklch,
    chat_row_alt: Oklch,
    chat_row_separator: Oklch,
    chat_message_foreground: Oklch,
    chat_timestamp: Oklch,
    chat_colon: Oklch,
    chat_link: Oklch,
    chat_link_hover: Oklch,
    chat_scrollbar_thumb: Oklch,
    chat_notice_background: Oklch,
    chat_announcement_background: Oklch,
    chat_notice_sub_border: Oklch,
    chat_notice_raid_border: Oklch,
    chat_first_message_border: Oklch,
    chat_automod_border: Oklch,
    shine_base: Oklch,
    shine: Oklch,
    shine_foreground: Oklch,
}
