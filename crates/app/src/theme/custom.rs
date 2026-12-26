use std::collections::BTreeMap;
use std::fmt::Write;

use gpui_kit::{Hsla, SharedString};
use serde::Deserialize;

use super::color::{format_hex_color, parse_hex_color};
use super::derive::with_overrides;
use super::palette::TOKENS;
use super::{ColorScheme, DEFAULT_FONT_SIZE, DEFAULT_RADIUS, Look, Palette, ThemeMode};

const RADIUS_RANGE: (f32, f32) = (0., 24.);
const FONT_SIZE_RANGE: (f32, f32) = (12., 20.);
const NAME_MAX_CHARS: usize = 60;
const KEYS: [&str; 10] = [
    "name", "author", "base", "mode", "radius", "fonts", "palette", "colors", "dark", "light",
];
const FONT_KEYS: [&str; 3] = ["ui", "mono", "size"];

type Colors = BTreeMap<&'static str, Hsla>;

#[derive(Deserialize)]
struct ThemeFile {
    name: Option<String>,
    author: Option<String>,
    #[serde(default)]
    base: ColorScheme,
    mode: Option<ThemeMode>,
    radius: Option<f32>,
    #[serde(default)]
    fonts: FontsFile,
    #[serde(default)]
    palette: BTreeMap<String, String>,
    #[serde(default)]
    colors: BTreeMap<String, String>,
    dark: Option<BTreeMap<String, String>>,
    light: Option<BTreeMap<String, String>>,
}

#[derive(Default, Deserialize)]
struct FontsFile {
    ui: Option<String>,
    mono: Option<String>,
    size: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CustomTheme {
    pub name: SharedString,
    pub author: Option<SharedString>,
    pub warnings: Vec<String>,
    base: ColorScheme,
    mode: ThemeMode,
    radius: f32,
    font_size: f32,
    ui_font: Option<SharedString>,
    mono_font: Option<SharedString>,
    dark: Colors,
    light: Colors,
}

impl CustomTheme {
    pub fn parse(id: &str, source: &str) -> Result<Self, String> {
        let describe = |error: toml::de::Error| match error.span() {
            Some(span) => {
                let line = source[..span.start.min(source.len())].matches('\n').count() + 1;
                format!("line {line}: {}", error.message())
            }
            None => error.message().to_owned(),
        };
        let file: ThemeFile = toml::from_str(source).map_err(describe)?;
        let table: toml::Table = toml::from_str(source).map_err(describe)?;

        let mut warnings = Vec::new();
        for key in table.keys() {
            if !KEYS.contains(&key.as_str()) {
                warnings.push(format!("Unknown setting \"{key}\"."));
            }
        }
        if let Some(fonts) = table.get("fonts").and_then(toml::Value::as_table) {
            for key in fonts.keys() {
                if !FONT_KEYS.contains(&key.as_str()) {
                    warnings.push(format!("Unknown setting \"fonts.{key}\"."));
                }
            }
        }

        let mut named = BTreeMap::new();
        for (name, value) in &file.palette {
            let color = parse_hex_color(value).ok_or_else(|| {
                format!("palette.{name}: \"{value}\" isn't a hex color like #9146ff")
            })?;
            named.insert(name.as_str(), Hsla::from(color));
        }
        let mode = file.mode.unwrap_or(match (&file.dark, &file.light) {
            (Some(_), None) => ThemeMode::Dark,
            (None, Some(_)) => ThemeMode::Light,
            _ => ThemeMode::System,
        });
        let shared = read_colors("colors", &file.colors, &named, &mut warnings)?;
        let mut variant = |section, colors: Option<BTreeMap<String, String>>| {
            let mut merged = shared.clone();
            merged.extend(read_colors(
                section,
                &colors.unwrap_or_default(),
                &named,
                &mut warnings,
            )?);
            Ok::<_, String>(merged)
        };
        let dark = variant("dark", file.dark)?;
        let light = variant("light", file.light)?;

        let text = |value: Option<String>| {
            value
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        Ok(Self {
            name: text(file.name)
                .map(|name| name.chars().take(NAME_MAX_CHARS).collect::<String>())
                .unwrap_or_else(|| id.to_owned())
                .into(),
            author: text(file.author).map(SharedString::from),
            base: file.base,
            mode,
            radius: number(
                "radius",
                file.radius,
                DEFAULT_RADIUS,
                RADIUS_RANGE,
                &mut warnings,
            )?,
            font_size: number(
                "fonts.size",
                file.fonts.size,
                DEFAULT_FONT_SIZE,
                FONT_SIZE_RANGE,
                &mut warnings,
            )?,
            ui_font: text(file.fonts.ui).map(SharedString::from),
            mono_font: text(file.fonts.mono).map(SharedString::from),
            dark,
            light,
            warnings,
        })
    }

    pub fn only_mode(&self) -> Option<ThemeMode> {
        (self.mode != ThemeMode::System).then_some(self.mode)
    }

    pub fn look(&self, prefers_dark: bool) -> Look {
        let is_dark = match self.mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => prefers_dark,
        };
        let overrides = if is_dark { &self.dark } else { &self.light };
        Look {
            palette: with_overrides(Palette::build(self.base, is_dark), overrides),
            radius: self.radius,
            font_size: self.font_size,
            ui_font: self.ui_font.clone(),
            mono_font: self.mono_font.clone(),
        }
    }
}

fn number(
    key: &str,
    value: Option<f32>,
    default: f32,
    (min, max): (f32, f32),
    warnings: &mut Vec<String>,
) -> Result<f32, String> {
    let Some(value) = value else {
        return Ok(default);
    };
    if !value.is_finite() {
        return Err(format!("{key}: must be a number from {min} to {max}"));
    }
    let clamped = value.clamp(min, max);
    if clamped != value {
        warnings.push(format!(
            "\"{key}\" goes from {min} to {max}, so {value} became {clamped}."
        ));
    }
    Ok(clamped)
}

fn read_colors(
    section: &str,
    colors: &BTreeMap<String, String>,
    named: &BTreeMap<&str, Hsla>,
    warnings: &mut Vec<String>,
) -> Result<Colors, String> {
    let mut parsed = Colors::new();
    for (key, value) in colors {
        let Some(token) = TOKENS.iter().find(|token| *token == key) else {
            warnings.push(format!("Unknown color \"{section}.{key}\"."));
            continue;
        };
        let color =
            parse_color(value, named).map_err(|error| format!("{section}.{key}: {error}"))?;
        parsed.insert(token, color);
    }
    Ok(parsed)
}

fn parse_color(value: &str, named: &BTreeMap<&str, Hsla>) -> Result<Hsla, String> {
    let (base, opacity) = match value.split_once('/') {
        Some((base, opacity)) => (base.trim(), Some(opacity.trim())),
        None => (value.trim(), None),
    };
    let color = match base.strip_prefix('$') {
        Some(name) => *named
            .get(name)
            .ok_or_else(|| format!("\"${name}\" isn't defined in [palette]"))?,
        None => parse_hex_color(base)
            .ok_or_else(|| format!("\"{value}\" isn't a hex color like #9146ff"))?
            .into(),
    };
    let Some(opacity) = opacity else {
        return Ok(color);
    };
    let percent = opacity
        .strip_suffix('%')
        .and_then(|percent| percent.trim().parse::<f32>().ok())
        .filter(|percent| (0. ..=100.).contains(percent))
        .ok_or_else(|| format!("\"{opacity}\" isn't an opacity from 0% to 100%"))?;
    Ok(color.opacity(percent / 100.))
}

pub fn starter(name: &str, base: ColorScheme) -> String {
    let mut file = format!(
        r##"# Peepochat theme. Changes show up in the app when you save this file.
#
# Every setting is optional. Remove the # in front of a line to use it.
# Colors you leave out are worked out from the ones you set, or come from "base".
# Colors are written as "#rrggbb", "#rrggbbaa", or "#rrggbb/50%" for half opacity.

name = "{name}"
# author = "You"

# Built-in color scheme to start from:
# gray, red, orange, yellow, green, blue, purple or pink
base = "{base}"

# Corner roundness, from 0 (square) to 24.
# radius = 10

[fonts]
# ui = "Inter"
# mono = "JetBrains Mono"
# Size of interface text and spacing, from 12 to 20. Chat text has its own setting.
# size = 16

# Name a color here, then use it below as "$pink" or "$pink/50%".
[palette]
# pink = "#ff75e6"
"##,
        base = base.label().to_lowercase(),
    );
    for (section, is_dark) in [("dark", true), ("light", false)] {
        let _ = writeln!(file, "\n[{section}]");
        for (token, color) in Palette::build(base, is_dark).tokens() {
            let _ = writeln!(file, "# {token} = \"{}\"", format_hex_color(color));
        }
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(hex: &str) -> Hsla {
        parse_hex_color(hex).unwrap().into()
    }

    #[test]
    fn an_empty_file_is_the_default_look() {
        let theme = CustomTheme::parse("plain", "").unwrap();
        assert_eq!(theme.name.as_ref(), "plain");
        assert_eq!(theme.only_mode(), None);
        assert_eq!(theme.look(true), Look::built_in(ColorScheme::Gray, true));
        assert_eq!(theme.look(false), Look::built_in(ColorScheme::Gray, false));
    }

    #[test]
    fn reads_every_kind_of_setting() {
        let theme = CustomTheme::parse(
            "rose",
            r##"
name = " Rose "
author = "rcw"
base = "pink"
radius = 0
[fonts]
ui = "Inter"
mono = "Iosevka"
size = 14
[palette]
love = "#eb6f92"
[colors]
primary = "$love"
border = "$love / 50%"
[dark]
background = "#191724"
primary = "#ffffff"
[light]
background = "#faf4ed"
"##,
        )
        .unwrap();
        assert_eq!(theme.warnings, Vec::<String>::new());
        assert_eq!(theme.name.as_ref(), "Rose");
        assert_eq!(theme.author.as_deref(), Some("rcw"));
        let dark = theme.look(true);
        assert_eq!(dark.radius, 0.);
        assert_eq!(dark.font_size, 14.);
        assert_eq!(dark.ui_font.as_deref(), Some("Inter"));
        assert_eq!(dark.mono_font.as_deref(), Some("Iosevka"));
        assert_eq!(dark.palette.background, color("#191724"));
        assert_eq!(dark.palette.primary, color("#ffffff"));
        assert_eq!(dark.palette.border, color("#eb6f92").opacity(0.5));
        let light = theme.look(false);
        assert_eq!(light.palette.background, color("#faf4ed"));
        assert_eq!(light.palette.primary, color("#eb6f92"));
    }

    #[test]
    fn a_single_variant_pins_the_mode_unless_told_otherwise() {
        let dark = CustomTheme::parse("a", "[dark]\nbackground = \"#000\"").unwrap();
        assert_eq!(dark.only_mode(), Some(ThemeMode::Dark));
        assert!(dark.look(false).palette.is_dark);
        let light = CustomTheme::parse("a", "[light]\nbackground = \"#fff\"").unwrap();
        assert!(!light.look(true).palette.is_dark);
        let both =
            CustomTheme::parse("a", "mode = \"system\"\n[dark]\nbackground = \"#000\"").unwrap();
        assert!(!both.look(false).palette.is_dark);
        let shared = CustomTheme::parse("a", "mode = \"dark\"\n[colors]\nprimary = \"#fff\"");
        assert!(shared.unwrap().look(false).palette.is_dark);
    }

    #[test]
    fn mistakes_say_where_they_are() {
        let error = |source: &str| CustomTheme::parse("a", source).unwrap_err();
        assert!(error("name = \"a\"\nradius = \"big\"").starts_with("line 2: "));
        assert!(error("name = \"a\"\n\n[dark\n").starts_with("line 3: "));
        assert!(error("base = \"teal\"").contains("teal"));
        assert!(error("[dark]\nring = \"red\"").starts_with("dark.ring: "));
        assert!(error("[dark]\nring = \"$nope\"").contains("$nope"));
        assert!(error("[dark]\nring = \"#fff/half\"").contains("half"));
        assert!(error("[dark]\nring = \"#fff/140%\"").contains("140%"));
        assert!(error("[palette]\nx = \"é\"").starts_with("palette.x: "));
        assert!(error("radius = nan").starts_with("radius: "));
    }

    #[test]
    fn unknown_settings_and_ranges_only_warn() {
        let theme = CustomTheme::parse(
            "a",
            "radius = 90\nblur = true\n[fonts]\nweight = 4\n[dark]\nglow = \"#fff\"",
        )
        .unwrap();
        assert_eq!(theme.warnings.len(), 4);
        assert_eq!(theme.look(true).radius, 24.);
    }

    #[test]
    fn the_starter_file_changes_nothing_until_edited() {
        let source = starter("Mine", ColorScheme::Blue);
        let theme = CustomTheme::parse("mine", &source).unwrap();
        assert_eq!(theme.warnings, Vec::<String>::new());
        for is_dark in [true, false] {
            assert_eq!(
                theme.look(is_dark),
                Look::built_in(ColorScheme::Blue, is_dark)
            );
        }
        let uncommented = source
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest) if rest.contains(" = \"#") => rest,
                _ => line,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let theme = CustomTheme::parse("mine", &uncommented).unwrap();
        assert_eq!(theme.warnings, Vec::<String>::new());
        assert_eq!(theme.dark.len(), TOKENS.len());
        assert_eq!(theme.light.len(), TOKENS.len());
    }
}
