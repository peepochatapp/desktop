mod color;
mod palette;

use gpui_kit::component::{Theme, ThemeMode as ComponentThemeMode};
use gpui_kit::{App, Global, Hsla, Window, WindowAppearance, px};

pub use color::parse_hex_color;
pub use palette::{ColorScheme, Palette, ThemeMode};

pub const UI_FONT_FAMILY: &str = "Outfit";

#[derive(Debug, Clone, Copy)]
pub struct AppTheme {
    pub palette: Palette,
}

impl Global for AppTheme {}

pub trait ActivePalette {
    fn palette(&self) -> &Palette;
}

impl ActivePalette for App {
    fn palette(&self) -> &Palette {
        &self.global::<AppTheme>().palette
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

pub fn apply_theme(
    mode: ThemeMode,
    scheme: ColorScheme,
    appearance: WindowAppearance,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    let is_dark = resolve_is_dark(mode, appearance);
    let palette = Palette::build(scheme, is_dark);
    cx.set_global(AppTheme { palette });

    let component_mode = if is_dark {
        ComponentThemeMode::Dark
    } else {
        ComponentThemeMode::Light
    };
    if Theme::global(cx).mode != component_mode {
        Theme::change(component_mode, window, cx);
    }
    Theme::update(cx, |theme| {
        theme.font_family = UI_FONT_FAMILY.into();
        theme.font_size = px(14.);
        theme.radius = px(8.);
        theme.radius_lg = px(10.);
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
        colors.danger_foreground = Hsla::white();
        colors.danger_hover = p.destructive.opacity(0.9);
        colors.danger_active = p.destructive.opacity(0.8);
        colors.button_primary = p.primary;
        colors.button_primary_foreground = p.primary_foreground;
        colors.button_primary_hover = p.primary.opacity(0.9);
        colors.button_primary_active = p.primary.opacity(0.8);
        colors.button_danger = p.destructive;
        colors.button_danger_foreground = Hsla::white();
        colors.button_danger_hover = p.destructive.opacity(0.9);
        colors.button_danger_active = p.destructive.opacity(0.8);
        colors.list = p.popover;
        colors.list_hover = p.accent;
        colors.list_active = p.accent;
        colors.list_active_border = p.ring;
        colors.sidebar = p.sidebar;
        colors.sidebar_foreground = p.sidebar_foreground;
        colors.sidebar_border = p.sidebar_border;
        colors.sidebar_accent = p.sidebar_accent;
        colors.sidebar_accent_foreground = p.sidebar_accent_foreground;
        colors.sidebar_primary = p.sidebar_primary;
        colors.sidebar_primary_foreground = p.sidebar_primary_foreground;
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
