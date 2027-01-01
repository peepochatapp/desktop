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
use crate::theme::{ThemeChoice, ThemeMode};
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
    pub last_version: Option<String>,
    pub theme_mode: ThemeMode,
    pub light_theme: ThemeChoice,
    pub dark_theme: ThemeChoice,
    pub link_themes: bool,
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
            last_version: None,
            theme_mode: ThemeMode::System,
            light_theme: ThemeChoice::default(),
            dark_theme: ThemeChoice::default(),
            link_themes: true,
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

impl UiState {
    pub fn reset_preferences(&mut self) {
        *self = Self {
            automatic_update_checks: self.automatic_update_checks,
            update_channel: self.update_channel,
            last_version: self.last_version.take(),
            sidebar_visible: self.sidebar_visible,
            window: self.window,
            ..Self::default()
        };
    }

    pub fn theme(&self, is_dark: bool) -> &ThemeChoice {
        if is_dark {
            &self.dark_theme
        } else {
            &self.light_theme
        }
    }

    pub fn set_theme(&mut self, is_dark: bool, choice: ThemeChoice) {
        if is_dark {
            self.dark_theme = choice;
        } else {
            self.light_theme = choice;
        }
    }

    pub fn choose_theme(&mut self, is_dark: bool, choice: ThemeChoice, both: bool) {
        if self.link_themes && both {
            self.link_themes(choice);
        } else {
            self.link_themes = false;
            self.set_theme(is_dark, choice);
        }
    }

    pub fn link_themes(&mut self, choice: ThemeChoice) {
        self.light_theme = choice.clone();
        self.dark_theme = choice;
        self.link_themes = true;
    }
}

fn migrate_single_theme(state: &mut serde_json::Value) {
    let Some(state) = state.as_object_mut() else {
        return;
    };
    if state.contains_key("lightTheme") || state.contains_key("darkTheme") {
        return;
    }
    let choice = match (state.get("customTheme"), state.get("colorScheme")) {
        (Some(serde_json::Value::String(id)), _) => serde_json::json!({ "custom": id }),
        (_, Some(scheme)) => serde_json::json!({ "builtIn": scheme }),
        _ => return,
    };
    state.insert("lightTheme".into(), choice.clone());
    state.insert("darkTheme".into(), choice);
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
            .and_then(|mut state| {
                migrate_single_theme(&mut state);
                serde_json::from_value(state).ok()
            })
            .map(|mut state: UiState| {
                state.link_themes &= state.light_theme == state.dark_theme;
                state
            })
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
    had_saved_state: bool,
}

impl Global for UiPrefs {}

impl UiPrefs {
    pub fn init(store: UiStateStore, cx: &mut App) -> UiState {
        let had_saved_state = store.path().exists();
        let state = store.load();
        cx.set_global(UiPrefs {
            store: Arc::new(store),
            pending: Arc::default(),
            state: state.clone(),
            had_saved_state,
        });
        state
    }

    pub fn state(cx: &App) -> &UiState {
        &cx.global::<UiPrefs>().state
    }

    pub fn had_saved_state(cx: &App) -> bool {
        cx.global::<UiPrefs>().had_saved_state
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
    use crate::theme::ColorScheme;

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
    fn a_single_saved_theme_becomes_the_light_and_dark_theme() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiStateStore::new(dir.path().to_path_buf());
        let load = |source: &str| {
            fs::write(store.path(), source).unwrap();
            let state = store.load();
            (state.light_theme, state.dark_theme)
        };
        let blue = ThemeChoice::BuiltIn(ColorScheme::Blue);
        let mine = ThemeChoice::Custom("mine".into());
        assert_eq!(
            load(r#"{"colorScheme":"blue","customTheme":null}"#),
            (blue.clone(), blue.clone())
        );
        assert_eq!(
            load(r#"{"colorScheme":"blue","customTheme":"mine"}"#),
            (mine.clone(), mine.clone())
        );
        assert_eq!(
            load(
                r#"{"colorScheme":"red","lightTheme":{"builtIn":"blue"},"darkTheme":{"custom":"mine"}}"#
            ),
            (blue, mine)
        );
    }

    #[test]
    fn linked_themes_change_together_until_one_has_no_counterpart() {
        let blue = ThemeChoice::BuiltIn(ColorScheme::Blue);
        let night = ThemeChoice::Custom("night".into());
        let mut state = UiState::default();
        state.choose_theme(false, blue.clone(), true);
        assert_eq!((&state.light_theme, &state.dark_theme), (&blue, &blue));
        assert!(state.link_themes);

        state.choose_theme(true, night.clone(), false);
        assert_eq!((&state.light_theme, &state.dark_theme), (&blue, &night));
        assert!(!state.link_themes);

        state.choose_theme(true, ThemeChoice::default(), true);
        assert_eq!(state.light_theme, blue);

        state.link_themes(blue.clone());
        assert_eq!((&state.light_theme, &state.dark_theme), (&blue, &blue));
        assert!(state.link_themes);
    }

    #[test]
    fn saved_themes_that_differ_are_not_linked() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiStateStore::new(dir.path().to_path_buf());
        for (source, linked) in [
            (r#"{"colorScheme":"blue"}"#, true),
            (r#"{"lightTheme":{"builtIn":"blue"}}"#, false),
            (
                r#"{"lightTheme":{"builtIn":"blue"},"darkTheme":{"builtIn":"blue"}}"#,
                true,
            ),
            (r#"{"linkThemes":false}"#, false),
        ] {
            fs::write(store.path(), source).unwrap();
            assert_eq!(store.load().link_themes, linked, "{source}");
        }
    }

    #[test]
    fn resetting_preferences_keeps_the_last_version() {
        let mut state = UiState {
            last_version: Some("1.0.0".into()),
            ..UiState::default()
        };
        state.reset_preferences();
        assert_eq!(state.last_version.as_deref(), Some("1.0.0"));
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
            last_version: Some("1.0.0".into()),
            theme_mode: ThemeMode::Dark,
            light_theme: ThemeChoice::BuiltIn(ColorScheme::Purple),
            dark_theme: ThemeChoice::Custom("rose-pine".into()),
            link_themes: false,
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
        assert_eq!(partial.light_theme, ThemeChoice::default());
        assert_eq!(partial.dark_theme, ThemeChoice::default());
        assert!(partial.sidebar_visible);
        assert!(partial.automatic_update_checks);
        assert_eq!(partial.last_version, None);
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
