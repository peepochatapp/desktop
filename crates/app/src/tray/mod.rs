#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod native;

use std::time::Duration;

use async_channel::Sender;
use gpui_kit::{App, DevicePixels, Entity, Global, SvgRenderer, SvgSize, Task, size};
use serde::{Deserialize, Serialize};

use crate::assets::AppAssets;
use crate::background;
use crate::session::Session;
use crate::ui_state::UiPrefs;

#[cfg(target_os = "linux")]
use linux::Icon;
#[cfg(not(target_os = "linux"))]
use native::Icon;

const APPEARANCE_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayIconStyle {
    #[default]
    Auto,
    Light,
    Dark,
}

impl TrayIconStyle {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

enum Event {
    Open,
    Quit,
    #[cfg(target_os = "linux")]
    Available(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    unread: usize,
    light: bool,
    automatic: bool,
}

impl State {
    fn current(session: &Entity<Session>, cx: &App) -> Self {
        let style = UiPrefs::state(cx).tray_icon;
        Self {
            unread: session.read(cx).pings.unread(),
            light: match style {
                TrayIconStyle::Auto => prefers_light_icon(cx),
                TrayIconStyle::Light => true,
                TrayIconStyle::Dark => false,
            },
            automatic: style == TrayIconStyle::Auto,
        }
    }

    fn unread_label(self) -> Option<String> {
        match self.unread {
            0 => None,
            1 => Some("1 unread notification".into()),
            count => Some(format!("{count} unread notifications")),
        }
    }
}

struct Placed {
    icon: Option<Icon>,
    state: State,
    _appearance: Task<()>,
}

pub struct Tray {
    session: Entity<Session>,
    events: Sender<Event>,
    placed: Option<Placed>,
    available: Option<bool>,
}

impl Global for Tray {}

impl Tray {
    pub fn init(session: Entity<Session>, cx: &mut App) {
        let (events, received) = async_channel::unbounded();
        cx.set_global(Self {
            session: session.clone(),
            events,
            placed: None,
            available: None,
        });
        cx.spawn(async move |cx| {
            while let Ok(event) = received.recv().await {
                cx.update(|cx| match event {
                    Event::Open => background::show(cx),
                    Event::Quit => cx.quit(),
                    #[cfg(target_os = "linux")]
                    Event::Available(available) => {
                        let tray = cx.global::<Self>();
                        if tray.placed.is_some() && tray.available != Some(available) {
                            cx.global_mut::<Self>().available = Some(available);
                        }
                    }
                });
            }
        })
        .detach();
        cx.observe_global::<UiPrefs>(Self::sync).detach();
        cx.observe(&session, |_, cx| Self::sync(cx)).detach();
        cx.on_app_quit(|cx| {
            cx.global_mut::<Self>().placed = None;
            async {}
        })
        .detach();
        Self::sync(cx);
    }

    pub fn available(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|tray| tray.available == Some(true))
    }

    pub fn missing(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|tray| tray.available == Some(false))
    }

    fn sync(cx: &mut App) {
        let tray = cx.global::<Self>();
        if !UiPrefs::state(cx).close_to_tray {
            if tray.placed.is_some() {
                let tray = cx.global_mut::<Self>();
                tray.placed = None;
                tray.available = None;
            }
            return;
        }
        let state = State::current(&tray.session, cx);
        match &tray.placed {
            Some(placed) if placed.state == state => {}
            Some(_) => {
                let renderer = cx.svg_renderer();
                if let Some(placed) = &mut cx.global_mut::<Self>().placed {
                    placed.state = state;
                    if let Some(icon) = &placed.icon {
                        icon.update(state, &renderer);
                    }
                }
            }
            None => {
                let icon = if cfg!(test) {
                    None
                } else {
                    Icon::new(state, &cx.svg_renderer(), tray.events.clone())
                        .inspect_err(
                            |error| tracing::warn!(%error, "could not create the tray icon"),
                        )
                        .ok()
                };
                let appearance = cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor().timer(APPEARANCE_INTERVAL).await;
                        cx.update(Self::sync);
                    }
                });
                let tray = cx.global_mut::<Self>();
                tray.available = cfg!(not(target_os = "linux")).then_some(icon.is_some());
                tray.placed = Some(Placed {
                    icon,
                    state,
                    _appearance: appearance,
                });
            }
        }
    }

    #[cfg(test)]
    pub fn set_available(available: bool, cx: &mut App) {
        cx.global_mut::<Self>().available = Some(available);
    }

    #[cfg(test)]
    pub fn unread(cx: &App) -> Option<usize> {
        let placed = cx.global::<Self>().placed.as_ref()?;
        Some(placed.state.unread)
    }
}

#[cfg(target_os = "windows")]
fn prefers_light_icon(cx: &App) -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .map_or_else(|_| is_dark(cx), |light| light == 0)
}

#[cfg(target_os = "macos")]
fn prefers_light_icon(cx: &App) -> bool {
    is_dark(cx)
}

#[cfg(target_os = "linux")]
fn prefers_light_icon(cx: &App) -> bool {
    static GNOME: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|desktops| desktops.split(':').any(|desktop| desktop == "GNOME"))
    });
    *GNOME || is_dark(cx)
}

fn is_dark(cx: &App) -> bool {
    use gpui_kit::WindowAppearance;
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn render(state: State, side: u32, renderer: &SvgRenderer) -> anyhow::Result<Vec<u8>> {
    use anyhow::Context;

    let path = if state.unread > 0 {
        "brand/icon-ping.svg"
    } else {
        "brand/icon.svg"
    };
    let svg = std::str::from_utf8(AppAssets::get(path).context("Missing tray icon")?)?;
    let svg = if state.light {
        svg.to_owned()
    } else {
        svg.replace("fill:white", "fill:black")
    };
    let side = DevicePixels(side as i32);
    let image = renderer.render_parsed(
        &renderer.parse_svg(svg.as_bytes())?,
        SvgSize::ExactSize(size(side, side)),
    )?;
    let mut pixels = image
        .as_bytes(0)
        .context("The tray icon has no pixels")?
        .to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn icon_follows_its_color_and_shows_a_red_dot_for_unread_pings() {
        let renderer = SvgRenderer::new(Arc::new(AppAssets));
        let pixels = |unread, light| {
            let state = State {
                unread,
                light,
                automatic: false,
            };
            let pixels = render(state, 64, &renderer).unwrap();
            assert_eq!(pixels.len(), 64 * 64 * 4);
            let count = |color: [u8; 4]| {
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| **pixel == color)
                    .count()
            };
            (
                count([255, 255, 255, 255]) > 0,
                count([0, 0, 0, 255]) > 0,
                count([255, 0, 0, 255]) > 0,
            )
        };
        assert_eq!(pixels(0, true), (true, false, false));
        assert_eq!(pixels(0, false), (false, true, false));
        assert_eq!(pixels(2, true), (true, false, true));
        assert_eq!(pixels(2, false), (false, true, true));
    }
}
