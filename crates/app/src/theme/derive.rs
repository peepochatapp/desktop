use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::Hsla;

use super::color::Oklch;
use super::palette::Palette;

type Rule = (&'static str, &'static [&'static str], fn(&Palette) -> Hsla);

const RULES: &[Rule] = &[
    ("popover", &["background"], |p| {
        if p.is_dark {
            mix(p.background, p.foreground, 0.06)
        } else {
            mix(p.background, Hsla::white(), 0.6)
        }
    }),
    ("popover_foreground", &["foreground"], |p| p.foreground),
    ("primary_foreground", &["primary"], |p| {
        readable_on(p.primary)
    }),
    ("muted", &["background"], |p| {
        mix(p.background, p.foreground, 0.11)
    }),
    ("muted_foreground", &["background", "foreground"], |p| {
        mix(p.foreground, p.background, 0.35)
    }),
    ("secondary", &["muted"], |p| p.muted),
    ("secondary_foreground", &["foreground"], |p| p.foreground),
    ("accent", &["muted"], |p| p.muted),
    ("accent_foreground", &["foreground"], |p| p.foreground),
    ("destructive_foreground", &["destructive"], |p| {
        readable_on(p.destructive)
    }),
    ("border", &["foreground"], |p| {
        p.foreground.alpha(if p.is_dark { 0.1 } else { 0.12 })
    }),
    ("input", &["border"], |p| {
        if p.is_dark && p.border.a < 1. {
            p.border.alpha((p.border.a * 1.5).min(1.))
        } else {
            p.border
        }
    }),
    ("ring", &["primary"], |p| p.primary),
    ("sidebar", &["background", "popover"], |p| {
        if p.is_dark {
            p.popover
        } else {
            mix(p.background, p.foreground, 0.03)
        }
    }),
    ("sidebar_foreground", &["foreground"], |p| p.foreground),
    ("sidebar_border", &["border"], |p| p.border),
    ("chat_background", &["background"], |p| p.background),
    ("chat_message_foreground", &["foreground"], |p| p.foreground),
    ("chat_row_alt", &["chat_background"], |p| {
        mix(p.chat_background, p.chat_message_foreground, 0.05)
    }),
    (
        "chat_row_hover",
        &["chat_background", "chat_message_foreground"],
        |p| mix(p.chat_background, p.chat_message_foreground, 0.08),
    ),
    (
        "chat_row_alt_hover",
        &["chat_row_alt", "chat_message_foreground"],
        |p| mix(p.chat_row_alt, p.chat_message_foreground, 0.08),
    ),
    ("chat_row_separator", &["border"], |p| p.border),
    ("chat_timestamp", &["muted_foreground"], |p| {
        p.muted_foreground.opacity(0.8)
    }),
    ("chat_colon", &["muted_foreground"], |p| p.muted_foreground),
    ("chat_link", &["primary"], |p| link(p.primary, p.is_dark)),
    ("chat_link_hover", &["chat_link"], |p| {
        shift_lightness(p.chat_link, if p.is_dark { 0.08 } else { -0.07 })
    }),
    ("chat_scrollbar_thumb", &["foreground"], |p| {
        p.foreground.alpha(0.18)
    }),
    ("chat_notice_background", &["chat_row_alt"], |p| {
        p.chat_row_alt.opacity(0.9)
    }),
    ("chat_announcement_background", &["chat_row_alt"], |p| {
        p.chat_row_alt.opacity(0.55)
    }),
    ("ping_highlight", &["chat_background", "primary"], |p| {
        mix(p.chat_background, p.primary, 0.14)
    }),
    (
        "ping_highlight_hover",
        &["chat_background", "primary"],
        |p| mix(p.chat_background, p.primary, 0.2),
    ),
    ("ping_highlight_alt", &["chat_row_alt", "primary"], |p| {
        mix(p.chat_row_alt, p.primary, 0.14)
    }),
    (
        "ping_highlight_alt_hover",
        &["chat_row_alt", "primary"],
        |p| mix(p.chat_row_alt, p.primary, 0.2),
    ),
    ("live_foreground", &["live"], |p| readable_on(p.live)),
    ("shine_base", &["primary"], |p| p.primary),
    ("shine", &["shine_base"], |p| {
        shift_lightness(p.shine_base, 0.1)
    }),
    (
        "shine_foreground",
        &["shine_base", "primary_foreground"],
        |p| {
            if p.shine_base == p.primary {
                p.primary_foreground
            } else {
                readable_on(p.shine_base)
            }
        },
    ),
];

fn mix(base: Hsla, other: Hsla, weight: f32) -> Hsla {
    Oklch::from_rgba(base.into())
        .mix(Oklch::from_rgba(other.into()), weight)
        .to_hsla()
}

fn shift_lightness(color: Hsla, amount: f32) -> Hsla {
    let color = Oklch::from_rgba(color.into());
    Oklch {
        l: (color.l + amount).clamp(0., 1.),
        ..color
    }
    .to_hsla()
}

fn link(color: Hsla, is_dark: bool) -> Hsla {
    let color = Oklch::from_rgba(color.into());
    let l = if is_dark {
        color.l.max(0.72)
    } else {
        color.l.min(0.5)
    };
    Oklch { l, ..color }.to_hsla()
}

impl Palette {
    pub fn emote_backdrop(&self, dark: bool) -> Hsla {
        let background = Oklch::from_rgba(self.background.into());
        let tint = Oklch::from_rgba(self.muted.into());
        let (l, max_chroma) = if dark {
            ((background.l - 0.03).clamp(0., 0.16), 0.03)
        } else {
            (background.l.clamp(0.97, 0.985), 0.015)
        };
        Oklch::new(l, tint.c.min(max_chroma), tint.h).to_hsla()
    }
}

fn readable_on(color: Hsla) -> Hsla {
    if Oklch::from_rgba(color.into()).l > 0.65 {
        Oklch::new(0.145, 0., 0.).to_hsla()
    } else {
        Oklch::new(0.985, 0., 0.).to_hsla()
    }
}

pub fn with_overrides(mut palette: Palette, overrides: &BTreeMap<&'static str, Hsla>) -> Palette {
    let mut changed = BTreeSet::new();
    for (token, color) in overrides {
        palette.set_token(token, *color);
        changed.insert(*token);
    }
    for (token, sources, derive) in RULES {
        if overrides.contains_key(token) || !sources.iter().any(|source| changed.contains(source)) {
            continue;
        }
        let color = derive(&palette);
        palette.set_token(token, color);
        changed.insert(*token);
    }
    palette
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::palette::{ColorScheme, TOKENS};
    use crate::theme::parse_hex_color;

    fn color(hex: &str) -> Hsla {
        parse_hex_color(hex).unwrap().into()
    }

    #[test]
    fn rules_name_real_tokens_and_only_read_settled_ones() {
        for (index, (token, sources, _)) in RULES.iter().enumerate() {
            assert!(TOKENS.contains(token), "{token}");
            for source in *sources {
                assert!(TOKENS.contains(source), "{source}");
                assert!(
                    !RULES[index..].iter().any(|(later, ..)| later == source),
                    "{token} reads {source} before it is derived"
                );
            }
        }
    }

    #[test]
    fn emote_backdrops_contrast_in_every_theme() {
        let mut palettes: Vec<_> = ColorScheme::ALL
            .into_iter()
            .flat_map(|scheme| [false, true].map(|is_dark| Palette::build(scheme, is_dark)))
            .collect();
        for background in ["#000000", "#ffffff", "#808080", "#0000ff"] {
            let mut palette = Palette::build(ColorScheme::Gray, true);
            palette.background = color(background);
            palette.muted = color(background);
            palettes.push(palette);
        }
        for palette in palettes {
            let dark = Oklch::from_rgba(palette.emote_backdrop(true).into());
            let light = Oklch::from_rgba(palette.emote_backdrop(false).into());
            assert!(dark.l < 0.17, "{dark:?}");
            assert!(light.l > 0.96, "{light:?}");
            assert_eq!((dark.alpha, light.alpha), (1., 1.));
        }
    }

    #[test]
    fn no_overrides_leave_the_base_untouched() {
        for scheme in ColorScheme::ALL {
            for is_dark in [true, false] {
                let base = Palette::build(scheme, is_dark);
                assert_eq!(with_overrides(base, &BTreeMap::new()), base);
            }
        }
    }

    #[test]
    fn unset_tokens_follow_the_ones_that_are_set() {
        let base = Palette::build(ColorScheme::Gray, true);
        let background = color("#1e1e2e");
        let ring = color("#ff0000");
        let palette = with_overrides(
            base,
            &BTreeMap::from([
                ("background", background),
                ("primary", color("#f5c2e7")),
                ("ring", ring),
            ]),
        );
        assert_eq!(palette.chat_background, background);
        assert_ne!(palette.popover, base.popover);
        assert_eq!(palette.sidebar, palette.popover);
        assert_eq!(palette.ring, ring);
        assert!(palette.primary_foreground.l < 0.2);
        assert_eq!(palette.shine_foreground, palette.primary_foreground);
        let pale_button = with_overrides(
            Palette::build(ColorScheme::Purple, true),
            &BTreeMap::from([("shine_base", color("#f5e0dc"))]),
        );
        assert!(pale_button.shine_foreground.l < 0.2);
        assert_eq!(palette.foreground, base.foreground);
        assert_eq!(palette.destructive, base.destructive);
        assert_eq!(palette.border, base.border);
    }
}
