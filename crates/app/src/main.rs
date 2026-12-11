#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod chat;
mod dialogs;
mod images;
mod runtime;
#[cfg(test)]
mod screenshots;
mod session;
mod settings;
mod shell;
mod theme;
mod ui;
mod ui_state;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::assets::AppAssets;
use crate::session::Session;
use crate::shell::Workspace;
use crate::ui_state::{UiPrefs, UiStateStore};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,peepochat=info")),
        )
        .init();
    runtime::init()?;
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        shell::hotkeys::bind_keys(cx);
        if let Err(error) = cx.text_system().add_fonts(AppAssets::fonts()) {
            tracing::error!(%error, "failed to load bundled fonts");
        }
        let ui_state = UiPrefs::init(UiStateStore::new(runtime::config_dir()), cx);
        theme::apply_theme(
            ui_state.theme_mode,
            ui_state.color_scheme,
            cx.window_appearance(),
            None,
            cx,
        );
        images::ImageStore::init(cx);
        let session = Session::init(cx);
        let window_bounds = match ui_state.window {
            Some(geometry) if geometry.width >= 480. && geometry.height >= 360. => {
                let bounds = Bounds::new(
                    point(px(geometry.x), px(geometry.y)),
                    size(px(geometry.width), px(geometry.height)),
                );
                if geometry.maximized {
                    WindowBounds::Maximized(bounds)
                } else {
                    WindowBounds::Windowed(bounds)
                }
            }
            _ => WindowBounds::centered(None, size(px(1280.), px(800.)), cx),
        };
        let sidebar_visible = ui_state.sidebar_visible;
        let options = WindowOptions {
            icon: assets::window_icon(),
            window_bounds: Some(window_bounds),
            window_min_size: Some(size(px(480.), px(360.))),
            app_id: Some("lol.rcw.peepochat".into()),
            window_decorations: Some(WindowDecorations::Client),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Workspace::new(session, sidebar_visible, window, cx))
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}
