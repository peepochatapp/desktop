use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, AppContext, Global};

use super::custom::{CustomTheme, starter};
use super::{ColorScheme, resync_theme};
use crate::ui_state::UiPrefs;

const EXTENSION: &str = "toml";
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const SETTLE_DELAY: Duration = Duration::from_millis(120);

type Loaded = BTreeMap<String, Result<CustomTheme, String>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeEntry {
    pub theme: Option<Arc<CustomTheme>>,
    pub error: Option<String>,
}

pub struct ThemeLibrary {
    dir: PathBuf,
    entries: BTreeMap<String, ThemeEntry>,
}

impl Global for ThemeLibrary {}

impl ThemeLibrary {
    pub fn init(dir: PathBuf, cx: &mut App) {
        if let Err(error) = fs::create_dir_all(&dir) {
            tracing::error!(%error, "failed to create the themes folder");
        }
        Self::open(dir.clone(), cx);
        watch(dir, cx);
    }

    pub fn open(dir: PathBuf, cx: &mut App) {
        let loaded = read_themes(&dir);
        cx.set_global(Self {
            dir,
            entries: BTreeMap::new(),
        });
        Self::install(loaded, cx);
    }

    pub fn dir(cx: &App) -> Option<&Path> {
        cx.try_global::<Self>().map(|library| library.dir.as_path())
    }

    pub fn entries(cx: &App) -> Vec<(String, ThemeEntry)> {
        cx.try_global::<Self>()
            .map(|library| {
                library
                    .entries
                    .iter()
                    .map(|(id, entry)| (id.clone(), entry.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn selected(cx: &App) -> Option<Arc<CustomTheme>> {
        let id = UiPrefs::state(cx).custom_theme.as_ref()?;
        cx.try_global::<Self>()?.entries.get(id)?.theme.clone()
    }

    pub fn refresh(cx: &mut App) {
        let Some(dir) = Self::dir(cx).map(Path::to_path_buf) else {
            return;
        };
        cx.spawn(async move |cx| {
            let loaded = cx.background_spawn(async move { read_themes(&dir) }).await;
            cx.update(|cx| Self::install(loaded, cx));
        })
        .detach();
    }

    pub fn create(base: ColorScheme, cx: &mut App) -> io::Result<(String, PathBuf)> {
        let dir = Self::dir(cx)
            .map(Path::to_path_buf)
            .ok_or_else(|| io::Error::other("the themes folder is unavailable"))?;
        let created = create_theme(&dir, base)?;
        Self::install(read_themes(&dir), cx);
        Ok(created)
    }

    fn install(loaded: Loaded, cx: &mut App) {
        let library = cx.global::<Self>();
        let entries = merge(&library.entries, loaded);
        if entries == library.entries {
            return;
        }
        for (id, entry) in &entries {
            if let Some(error) = &entry.error
                && library.entries.get(id) != Some(entry)
            {
                tracing::warn!(theme = %id, %error, "failed to load theme");
            }
        }
        let before = Self::selected(cx);
        cx.global_mut::<Self>().entries = entries;
        if Self::selected(cx) != before {
            resync_theme(cx);
        }
    }
}

fn merge(current: &BTreeMap<String, ThemeEntry>, loaded: Loaded) -> BTreeMap<String, ThemeEntry> {
    loaded
        .into_iter()
        .map(|(id, result)| {
            let entry = match result {
                Ok(theme) => ThemeEntry {
                    theme: Some(Arc::new(theme)),
                    error: None,
                },
                Err(error) => ThemeEntry {
                    theme: current.get(&id).and_then(|entry| entry.theme.clone()),
                    error: Some(error),
                },
            };
            (id, entry)
        })
        .collect()
}

fn read_themes(dir: &Path) -> Loaded {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::debug!(%error, "failed to read the themes folder");
            }
            return Loaded::new();
        }
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?.to_owned();
            if id.starts_with('.') || path.extension()? != EXTENSION || path.is_dir() {
                return None;
            }
            let theme = read_theme(&path).and_then(|source| CustomTheme::parse(&id, &source));
            Some((id, theme))
        })
        .collect()
}

fn read_theme(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("not a regular file".into());
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err("the file is larger than 1 MB".into());
    }
    fs::read_to_string(path).map_err(|error| error.to_string())
}

fn create_theme(dir: &Path, base: ColorScheme) -> io::Result<(String, PathBuf)> {
    fs::create_dir_all(dir)?;
    let mut number = 1;
    loop {
        let (id, name) = match number {
            1 => ("my-theme".to_owned(), "My theme".to_owned()),
            _ => (format!("my-theme-{number}"), format!("My theme {number}")),
        };
        let path = dir.join(format!("{id}.{EXTENSION}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(starter(&name, base).as_bytes())?;
                return Ok((id, path));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

fn watch(dir: PathBuf, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut settled = None;
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let read = || {
                let dir = dir.clone();
                cx.background_spawn(async move { read_themes(&dir) })
            };
            let loaded = read().await;
            if settled.as_ref() != Some(&loaded) {
                cx.background_executor().timer(SETTLE_DELAY).await;
                if read().await != loaded {
                    continue;
                }
                settled = Some(loaded.clone());
            }
            cx.update(|cx| ThemeLibrary::install(loaded, cx));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, WindowAppearance, px};

    use super::*;
    use crate::theme::{ActivePalette, ThemeMode, missing_fonts, radius, sync_theme};
    use crate::ui_state::UiStateStore;

    #[test]
    fn only_theme_files_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.toml", ".hidden.toml", "notes.txt", "b.toml.tmp"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        fs::create_dir(dir.path().join("folder.toml")).unwrap();
        fs::write(dir.path().join("bytes.toml"), [0xff, 0xfe]).unwrap();
        let loaded = read_themes(dir.path());
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["a", "bytes"]);
        assert!(loaded["a"].is_ok());
        assert!(loaded["bytes"].is_err());
        assert!(read_themes(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn new_themes_never_replace_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let (first, path) = create_theme(dir.path(), ColorScheme::Gray).unwrap();
        fs::write(&path, "name = \"kept\"").unwrap();
        let (second, _) = create_theme(dir.path(), ColorScheme::Gray).unwrap();
        assert_eq!(
            (first.as_str(), second.as_str()),
            ("my-theme", "my-theme-2")
        );
        assert_eq!(fs::read_to_string(path).unwrap(), "name = \"kept\"");
    }

    #[gpui_kit::test]
    fn edits_reach_the_app_and_broken_files_keep_the_last_good_look(cx: &mut TestAppContext) {
        let state = tempfile::tempdir().unwrap();
        let themes = tempfile::tempdir().unwrap();
        let path = themes.path().join("mine.toml");
        fs::write(&path, "radius = 0\n[dark]\nbackground = \"#112233\"").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            UiPrefs::init(UiStateStore::new(state.path().into()), cx);
            UiPrefs::update(cx, |state| {
                state.theme_mode = ThemeMode::Light;
                state.custom_theme = Some("mine".into());
            });
            ThemeLibrary::open(themes.path().into(), cx);
            sync_theme(WindowAppearance::Light, cx);
            assert!(cx.palette().is_dark);
            assert_eq!(radius(8.), px(0.));
            let first = *cx.palette();

            let mut reload = |source: &str| {
                fs::write(&path, source).unwrap();
                ThemeLibrary::install(read_themes(themes.path()), cx);
                (
                    *cx.palette(),
                    ThemeLibrary::entries(cx)[0].1.error.is_some(),
                )
            };
            assert_eq!(reload("[dark]\nbackground = "), (first, true));
            let (second, failed) = reload("[dark]\nbackground = \"#332211\"");
            assert_ne!(second, first);
            assert!(!failed);
            assert_eq!(radius(8.), px(8.));

            reload("[fonts]\nui = \"No Such Font\"");
            assert_eq!(missing_fonts(cx), ["No Such Font"]);
            assert_eq!(cx.look().ui_font, None);

            fs::remove_file(&path).unwrap();
            ThemeLibrary::install(read_themes(themes.path()), cx);
            assert!(!cx.palette().is_dark);
            assert_eq!(UiPrefs::state(cx).custom_theme.as_deref(), Some("mine"));
        });
    }

    #[gpui_kit::test]
    fn saved_files_reload_through_links_and_recreated_folders(cx: &mut TestAppContext) {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        let file = themes.join("live.toml");
        cx.update(|cx| {
            gpui_kit::init(cx);
            UiPrefs::init(UiStateStore::new(state.path().into()), cx);
            UiPrefs::update(cx, |state| state.custom_theme = Some("live".into()));
            ThemeLibrary::init(themes.clone(), cx);
            sync_theme(WindowAppearance::Dark, cx);
        });
        let reloaded = || {
            for step in [POLL_INTERVAL, SETTLE_DELAY] {
                cx.executor().advance_clock(step);
                cx.run_until_parked();
            }
            cx.update(|cx| cx.look().radius)
        };
        fs::write(&file, "radius = 5").unwrap();
        assert_eq!(reloaded(), 5.);

        fs::remove_dir_all(&themes).unwrap();
        assert_eq!(reloaded(), 10.);
        fs::create_dir(&themes).unwrap();
        fs::write(&file, "radius = 6").unwrap();
        assert_eq!(reloaded(), 6.);

        #[cfg(unix)]
        {
            let target = root.path().join("dotfile.toml");
            fs::write(&target, "radius = 7").unwrap();
            fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            assert_eq!(reloaded(), 7.);
            fs::write(&target, "radius = 8").unwrap();
            assert_eq!(reloaded(), 8.);
        }
    }
}
