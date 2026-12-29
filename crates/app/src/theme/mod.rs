mod color;
mod custom;
mod derive;
mod library;
mod palette;

use std::cell::Cell;
use std::sync::OnceLock;

use gpui_kit::component::{Theme, ThemeMode as ComponentThemeMode};
use gpui_kit::{App, Global, Hsla, Pixels, SharedString, WindowAppearance, px};

pub use color::parse_hex_color;
pub use library::ThemeLibrary;
pub use palette::{ColorScheme, Palette, ThemeChoice, ThemeMode};

use crate::ui_state::UiPrefs;

pub const UI_FONT_FAMILY: &str = "Outfit";
pub const GENERIC_MONOSPACE: &str = "monospace";

const MONO_FONT_CANDIDATES: [&str; 9] = [
    "SF Mono",
    "Menlo",
    "Monaco",
    "Consolas",
    "Liberation Mono",
    "Courier New",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Ubuntu Mono",
];

const DEFAULT_RADIUS: f32 = 10.;
const DEFAULT_FONT_SIZE: f32 = 16.;

thread_local! {
    static RADIUS: Cell<f32> = const { Cell::new(DEFAULT_RADIUS) };
}

pub fn radius(design: f32) -> Pixels {
    px(design * RADIUS.get() / DEFAULT_RADIUS)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub palette: Palette,
    pub radius: f32,
    pub font_size: f32,
    pub ui_font: Option<SharedString>,
    pub mono_font: Option<SharedString>,
}

impl Look {
    pub fn built_in(scheme: ColorScheme, is_dark: bool) -> Self {
        Self {
            palette: Palette::build(scheme, is_dark),
            radius: DEFAULT_RADIUS,
            font_size: DEFAULT_FONT_SIZE,
            ui_font: None,
            mono_font: None,
        }
    }
}

type RequestedFonts = [Option<SharedString>; 2];

struct AppTheme {
    look: Look,
    appearance: WindowAppearance,
    requested_fonts: RequestedFonts,
    missing_fonts: Vec<SharedString>,
}

impl Global for AppTheme {}

pub fn missing_fonts(cx: &App) -> &[SharedString] {
    &cx.global::<AppTheme>().missing_fonts
}

pub fn ui_font(cx: &App) -> SharedString {
    cx.look()
        .ui_font
        .clone()
        .unwrap_or_else(|| SharedString::new_static(UI_FONT_FAMILY))
}

struct FontFamilies {
    mono: OnceLock<SharedString>,
}

impl Global for FontFamilies {}

pub fn mono_font(cx: &App) -> SharedString {
    if let Some(font) = cx
        .try_global::<AppTheme>()
        .and_then(|theme| theme.look.mono_font.clone())
    {
        return font;
    }
    cx.try_global::<FontFamilies>()
        .map(|fonts| {
            fonts
                .mono
                .get_or_init(|| {
                    let available = cx.text_system().all_font_names();
                    pick_mono_font(&available)
                })
                .clone()
        })
        .unwrap_or_else(|| SharedString::new_static(GENERIC_MONOSPACE))
}

pub fn resolve_font_family(family: &SharedString, cx: &App) -> SharedString {
    if family.eq_ignore_ascii_case(GENERIC_MONOSPACE) {
        mono_font(cx)
    } else {
        family.clone()
    }
}

fn pick_mono_font(available: &[String]) -> SharedString {
    MONO_FONT_CANDIDATES
        .iter()
        .find(|candidate| available.iter().any(|name| name == *candidate))
        .map(|name| SharedString::new_static(name))
        .unwrap_or_else(|| SharedString::new_static(GENERIC_MONOSPACE))
}

fn ensure_font_families(cx: &mut App) {
    if cx.has_global::<FontFamilies>() {
        return;
    }
    cx.set_global(FontFamilies {
        mono: OnceLock::new(),
    });
}

pub trait ActivePalette {
    fn palette(&self) -> &Palette;
    fn look(&self) -> &Look;
}

impl ActivePalette for App {
    fn palette(&self) -> &Palette {
        &self.look().palette
    }

    fn look(&self) -> &Look {
        &self.global::<AppTheme>().look
    }
}

pub fn system_is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

pub fn resolve_is_dark(mode: ThemeMode, appearance: WindowAppearance) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_is_dark(appearance),
    }
}

#[cfg(test)]
pub fn apply_theme(
    mode: ThemeMode,
    scheme: ColorScheme,
    appearance: WindowAppearance,
    cx: &mut App,
) {
    let look = Look::built_in(scheme, resolve_is_dark(mode, appearance));
    apply_look(look, appearance, cx);
}

pub fn sync_theme(appearance: WindowAppearance, cx: &mut App) {
    let is_dark = resolve_is_dark(UiPrefs::state(cx).theme_mode, appearance);
    apply_look(look_for(is_dark, cx), appearance, cx);
}

pub fn theme_in_use(is_dark: bool, cx: &App) -> ThemeChoice {
    let choice = UiPrefs::state(cx).theme(is_dark);
    if supports_mode(choice, is_dark, cx) {
        choice.clone()
    } else {
        ThemeChoice::default()
    }
}

fn supports_mode(choice: &ThemeChoice, is_dark: bool, cx: &App) -> bool {
    match choice {
        ThemeChoice::BuiltIn(_) => true,
        ThemeChoice::Custom(id) => {
            ThemeLibrary::get(id, cx).is_some_and(|theme| theme.supports(is_dark))
        }
    }
}

pub fn supports_both_modes(choice: &ThemeChoice, cx: &App) -> bool {
    supports_mode(choice, false, cx) && supports_mode(choice, true, cx)
}

pub fn linkable_theme(cx: &App) -> Option<ThemeChoice> {
    let is_dark = cx.palette().is_dark;
    [is_dark, !is_dark]
        .into_iter()
        .map(|is_dark| theme_in_use(is_dark, cx))
        .find(|choice| supports_both_modes(choice, cx))
}

pub fn themes_linked(cx: &App) -> bool {
    UiPrefs::state(cx).link_themes && theme_in_use(false, cx) == theme_in_use(true, cx)
}

pub fn look_for(is_dark: bool, cx: &App) -> Look {
    match theme_in_use(is_dark, cx) {
        ThemeChoice::BuiltIn(scheme) => Look::built_in(scheme, is_dark),
        ThemeChoice::Custom(id) => ThemeLibrary::get(&id, cx)
            .map(|theme| theme.look(is_dark))
            .unwrap_or_else(|| Look::built_in(ColorScheme::default(), is_dark)),
    }
}

fn resync_theme(cx: &mut App) {
    if let Some(appearance) = cx.try_global::<AppTheme>().map(|theme| theme.appearance) {
        sync_theme(appearance, cx);
    }
}

fn drop_missing_fonts(look: &mut Look, cx: &App) -> Vec<SharedString> {
    if look.ui_font.is_none() && look.mono_font.is_none() {
        return Vec::new();
    }
    let available = cx.text_system().all_font_names();
    let mut missing = Vec::new();
    for font in [&mut look.ui_font, &mut look.mono_font] {
        let Some(name) = font.take() else {
            continue;
        };
        match available
            .iter()
            .find(|candidate| candidate.eq_ignore_ascii_case(&name))
        {
            Some(installed) => *font = Some(installed.clone().into()),
            None => missing.push(name),
        }
    }
    missing
}

fn apply_look(mut look: Look, appearance: WindowAppearance, cx: &mut App) {
    ensure_font_families(cx);
    let requested_fonts = [look.ui_font.clone(), look.mono_font.clone()];
    let resolved = cx
        .try_global::<AppTheme>()
        .filter(|theme| theme.requested_fonts == requested_fonts)
        .map(|theme| {
            (
                theme.look.ui_font.clone(),
                theme.look.mono_font.clone(),
                theme.missing_fonts.clone(),
            )
        });
    let missing_fonts = match resolved {
        Some((ui_font, mono_font, missing_fonts)) => {
            look.ui_font = ui_font;
            look.mono_font = mono_font;
            missing_fonts
        }
        None => drop_missing_fonts(&mut look, cx),
    };
    let palette = look.palette;
    let is_dark = palette.is_dark;
    let font_size = look.font_size;
    RADIUS.set(look.radius);
    cx.set_global(AppTheme {
        look,
        appearance,
        requested_fonts,
        missing_fonts,
    });
    let font = ui_font(cx);

    let component_mode = if is_dark {
        ComponentThemeMode::Dark
    } else {
        ComponentThemeMode::Light
    };
    if Theme::global(cx).mode != component_mode {
        Theme::change(component_mode, None, cx);
    }
    Theme::update(cx, |theme| {
        theme.font_family = font;
        theme.font_size = px(font_size);
        theme.radius = radius(8.);
        theme.radius_lg = radius(10.);
        theme.shadow = true;
        let colors = &mut theme.colors;
        let p = &palette;
        colors.background = p.background;
        colors.foreground = p.foreground;
        colors.border = p.border;
        colors.input = p.input;
        colors.ring = p.ring;
        colors.caret = p.foreground;
        colors.selection = p.primary.opacity(0.35);
        colors.primary = p.primary;
        colors.primary_foreground = p.primary_foreground;
        colors.primary_hover = p.primary.opacity(0.9);
        colors.primary_active = p.primary.opacity(0.8);
        colors.secondary = p.secondary;
        colors.secondary_foreground = p.secondary_foreground;
        colors.secondary_hover = p.secondary.opacity(0.8);
        colors.secondary_active = p.secondary.opacity(0.7);
        colors.muted = p.muted;
        colors.muted_foreground = p.muted_foreground;
        colors.accent = p.accent;
        colors.accent_foreground = p.accent_foreground;
        colors.popover = p.popover;
        colors.popover_foreground = p.popover_foreground;
        colors.danger = p.destructive;
        colors.danger_foreground = p.destructive_foreground;
        colors.danger_hover = p.destructive.opacity(0.9);
        colors.danger_active = p.destructive.opacity(0.8);
        colors.button_primary = p.primary;
        colors.button_primary_foreground = p.primary_foreground;
        colors.button_primary_hover = p.primary.opacity(0.9);
        colors.button_primary_active = p.primary.opacity(0.8);
        colors.button_danger = p.destructive;
        colors.button_danger_foreground = p.destructive_foreground;
        colors.button_danger_hover = p.destructive.opacity(0.9);
        colors.button_danger_active = p.destructive.opacity(0.8);
        colors.list = p.popover;
        colors.list_hover = p.accent;
        colors.list_active = p.accent;
        colors.list_active_border = p.ring;
        colors.sidebar = p.sidebar;
        colors.sidebar_foreground = p.sidebar_foreground;
        colors.sidebar_border = p.sidebar_border;
        colors.sidebar_accent = p.accent;
        colors.sidebar_accent_foreground = p.accent_foreground;
        colors.sidebar_primary = p.primary;
        colors.sidebar_primary_foreground = p.primary_foreground;
        colors.title_bar = p.sidebar;
        colors.title_bar_border = p.border;
        colors.window_border = p.border;
        colors.overlay = p.overlay;
        colors.switch = p.input;
        colors.slider_bar = p.primary;
        colors.slider_thumb = p.background;
        colors.scrollbar = Hsla::transparent_black();
        colors.scrollbar_thumb = p.chat_scrollbar_thumb;
        colors.scrollbar_thumb_hover = p.chat_scrollbar_thumb.opacity(1.4);
        colors.link = p.chat_link;
        colors.link_hover = p.chat_link_hover;
        colors.link_active = p.chat_link_hover;
        colors.tab_bar = p.muted;
        colors.tab = Hsla::transparent_black();
        colors.tab_active = p.background;
        colors.tab_active_foreground = p.foreground;
        colors.tab_foreground = p.muted_foreground;
        colors.drop_target = p.primary.opacity(0.18);
        colors.drag_border = p.primary;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_font_follows_the_tailwind_stack() {
        let available = vec![
            "DejaVu Sans Mono".to_owned(),
            "Liberation Mono".to_owned(),
            "Outfit".to_owned(),
        ];
        assert_eq!(pick_mono_font(&available).as_ref(), "Liberation Mono");
        assert_eq!(pick_mono_font(&[]).as_ref(), GENERIC_MONOSPACE);
    }
}
