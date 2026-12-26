use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, AppContext, Global};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::link_previews::LinkPreviewSettings;
use crate::player::PlayerPrefs;
use crate::session::write_private_atomic;
use crate::spellcheck::SpellcheckSettings;
use crate::theme::{ColorScheme, ThemeMode};
use crate::tray::TrayIconStyle;
use crate::uploads::UploaderSettings;

const UI_STATE_FILE_NAME: &str = "ui-state.json";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    #[serde(deserialize_with = "deserialize_keybindings")]
    pub keybindings: crate::shell::hotkeys::Overrides,
    pub automatic_update_checks: bool,
    pub update_channel: crate::updates::Channel,
    pub theme_mode: ThemeMode,
    pub color_scheme: ColorScheme,
    pub custom_theme: Option<String>,
    pub sidebar_visible: bool,
    pub window: Option<WindowGeometry>,
    pub stream_tooltip_preview: bool,
    pub emote_tooltip_preview: bool,
    pub emote_tooltip_details: bool,
    pub link_previews: LinkPreviewSettings,
    pub file_uploader: UploaderSettings,
    pub spellcheck: SpellcheckSettings,
    pub player: PlayerPrefs,
    pub close_to_tray: bool,
    pub tray_icon: TrayIconStyle,
}

fn deserialize_keybindings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<crate::shell::hotkeys::Overrides, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Binding {
        Single(Option<String>),
        Legacy(Vec<String>),
    }
    let bindings = std::collections::BTreeMap::<String, Binding>::deserialize(deserializer)?;
    Ok(bindings
        .into_iter()
        .filter(|(id, _)| id != "MarkChannelRead")
        .map(|(id, binding)| {
            let key = match binding {
                Binding::Single(key) => key,
                Binding::Legacy(keys) => keys.into_iter().next(),
            };
            (id, key)
        })
        .collect())
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            keybindings: Default::default(),
            automatic_update_checks: true,
            update_channel: crate::updates::Channel::installed(),
            theme_mode: ThemeMode::System,
            color_scheme: ColorScheme::Gray,
            custom_theme: None,
            sidebar_visible: true,
            window: None,
            stream_tooltip_preview: false,
            emote_tooltip_preview: false,
            emote_tooltip_details: false,
            link_previews: LinkPreviewSettings::default(),
            file_uploader: UploaderSettings::default(),
            spellcheck: SpellcheckSettings::default(),
            player: PlayerPrefs::default(),
            close_to_tray: false,
            tray_icon: TrayIconStyle::Auto,
        }
    }
}

pub struct UiStateStore {
    dir: PathBuf,
    write_lock: Mutex<()>,
}

impl UiStateStore {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            write_lock: Mutex::new(()),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(UI_STATE_FILE_NAME)
    }

    pub fn load(&self) -> UiState {
        fs::read(self.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, state: &UiState) -> io::Result<()> {
        let payload = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
        write_private_atomic(&self.dir, UI_STATE_FILE_NAME, &payload)
    }
}

pub struct UiPrefs {
    store: Arc<UiStateStore>,
    pending: Arc<Mutex<Option<UiState>>>,
    state: UiState,
}

impl Global for UiPrefs {}

impl UiPrefs {
    pub fn init(store: UiStateStore, cx: &mut App) -> UiState {
        let state = store.load();
        cx.set_global(UiPrefs {
            store: Arc::new(store),
            pending: Arc::default(),
            state: state.clone(),
        });
        state
    }

    pub fn state(cx: &App) -> &UiState {
        &cx.global::<UiPrefs>().state
    }

    pub fn update(cx: &mut App, update: impl FnOnce(&mut UiState)) {
        let prefs = cx.global_mut::<UiPrefs>();
        let mut next = prefs.state.clone();
        update(&mut next);
        if next == prefs.state {
            return;
        }
        prefs.state = next.clone();
        *prefs.pending.lock() = Some(next);
        let store = prefs.store.clone();
        let pending = prefs.pending.clone();
        cx.background_spawn(async move {
            let _guard = store.write_lock.lock();
            let Some(state) = pending.lock().take() else {
                return;
            };
            if let Err(error) = store.save(&state) {
                tracing::error!(%error, "failed to save ui state");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link_previews::CustomSite;

    #[test]
    fn legacy_bindings_keep_only_the_first_shortcut_and_explicit_unbinds() {
        let state: UiState = serde_json::from_str(
            r#"{"keybindings":{"SearchMessages":["f8","f9"],"ToggleSidebar":[],"MarkChannelRead":"f10"}}"#,
        )
        .unwrap();
        assert_eq!(state.keybindings["SearchMessages"].as_deref(), Some("f8"));
        assert_eq!(state.keybindings["ToggleSidebar"], None);
        assert_eq!(state.keybindings.len(), 2);
    }

    #[test]
    fn round_trips_and_tolerates_missing_fields() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = UiStateStore::new(dir.path().to_path_buf());
        assert_eq!(store.load(), UiState::default());
        let state = UiState {
            keybindings: [
                ("ToggleSidebar".into(), Some("f8".into())),
                ("AddChannel".into(), None),
            ]
            .into(),
            automatic_update_checks: false,
            update_channel: crate::updates::Channel::Nightly,
            theme_mode: ThemeMode::Dark,
            color_scheme: ColorScheme::Purple,
            custom_theme: Some("rose-pine".into()),
            sidebar_visible: false,
            window: Some(WindowGeometry {
                x: 10.0,
                y: 20.0,
                width: 1200.0,
                height: 800.0,
                maximized: false,
            }),
            stream_tooltip_preview: true,
            emote_tooltip_preview: true,
            emote_tooltip_details: true,
            link_previews: LinkPreviewSettings {
                enabled: true,
                creator: false,
                disabled_sites: ["youtube".to_owned()].into(),
                custom_sites: vec![CustomSite::new("example.com, *.example.net").unwrap()],
                ..Default::default()
            },
            file_uploader: UploaderSettings {
                enabled: true,
                request_url: "https://example.com/upload".into(),
                form_field: "file".into(),
                headers: "Authorization: token".into(),
                link: "{url}".into(),
                deletion_link: "{delete}".into(),
            },
            spellcheck: SpellcheckSettings {
                enabled: false,
                words: ["zorp".to_owned()].into(),
            },
            player: PlayerPrefs::default(),
            close_to_tray: true,
            tray_icon: TrayIconStyle::Dark,
        };
        store.save(&state).expect("save");
        assert_eq!(store.load(), state);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::write(
            dir.path().join(UI_STATE_FILE_NAME),
            br#"{"themeMode":"light"}"#,
        )
        .expect("write");
        let partial = store.load();
        assert_eq!(partial.theme_mode, ThemeMode::Light);
        assert_eq!(partial.custom_theme, None);
        assert!(partial.sidebar_visible);
        assert!(partial.automatic_update_checks);
        assert!(!partial.stream_tooltip_preview);
        assert!(!partial.emote_tooltip_preview);
        assert!(!partial.emote_tooltip_details);
        assert_eq!(partial.link_previews, LinkPreviewSettings::default());
        assert!(!partial.link_previews.enabled);
        assert_eq!(partial.file_uploader, UploaderSettings::default());
        assert_eq!(partial.spellcheck, SpellcheckSettings::default());
        assert_eq!(partial.player, PlayerPrefs::default());
        assert!(!partial.close_to_tray);
        assert_eq!(partial.tray_icon, TrayIconStyle::Auto);
    }
}
