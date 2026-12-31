#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod alerts;
mod assets;
mod autostart;
mod background;
mod backup_extras;
mod chat;
mod clock;
mod dialogs;
mod download;
mod images;
mod instance;
mod link_previews;
mod menus;
mod player;
mod runtime;
#[cfg(test)]
mod screenshots;
mod session;
mod settings;
mod shell;
mod spellcheck;
mod theme;
mod tray;
mod ui;
mod ui_state;
mod updates;
mod uploads;
mod windows;

use crate::assets::AppAssets;
use crate::autostart::Autostart;
use crate::instance::Instance;
use crate::session::Session;
use crate::ui_state::{UiPrefs, UiStateStore};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,peepochat=info")),
        )
        .init();
    runtime::init()?;
    let Instance::Primary { _lock, launches } = instance::claim(&runtime::config_dir()) else {
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    menus::prepare();
    let app = gpui_kit::application().with_assets(AppAssets);
    app.on_reopen(|cx| {
        cx.spawn(async |cx| cx.update(background::show)).detach();
    });
    app.run(|cx| {
        gpui_kit::init(cx);
        cx.set_app_identity("lol.rcw.peepochat", "Peepochat");
        if let Err(error) = cx.text_system().add_fonts(AppAssets::fonts()) {
            tracing::error!(%error, "failed to load bundled fonts");
        }
        UiPrefs::init(UiStateStore::new(runtime::config_dir()), cx);
        theme::ThemeLibrary::init(runtime::config_dir().join("themes"), cx);
        spellcheck::init(runtime::config_dir().join("dictionaries"), cx);
        shell::hotkeys::bind_keys(cx);
        updates::init(cx);
        images::ImageStore::init(cx);
        clock::init(cx);
        let session = Session::init(cx);
        Autostart::init(cx);
        background::init(session, cx);
        if cfg!(target_os = "macos") {
            menus::init(cx);
        }
        background::show(cx);
        cx.on_app_quit({
            let launches = launches.clone();
            move |_| {
                launches.close();
                async {}
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while launches.recv().await.is_ok() {
                cx.update(background::show);
            }
        })
        .detach();
    });
    Ok(())
}
