use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Result, ensure};
use parking_lot::Mutex;
use tempfile::TempDir;

use super::Language;

const STAGING_PREFIX: &str = ".download-";
const ABANDONED_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Default)]
pub struct Cancelled(Arc<AtomicBool>);

impl Cancelled {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub struct Storage {
    root: PathBuf,
    files: Mutex<()>,
}

impl Storage {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: Mutex::new(()),
        }
    }

    fn directory(&self, language: &Language) -> PathBuf {
        self.root.join(&language.code)
    }

    pub fn installed(&self) -> Vec<&'static Language> {
        self.remove_staging(ABANDONED_AFTER);
        Language::all()
            .iter()
            .filter(|language| self.directory(language).join("index.dic").is_file())
            .collect()
    }

    pub fn read(&self, language: &Language) -> io::Result<(String, String)> {
        let _files = self.files.lock();
        let directory = self.directory(language);
        Ok((
            std::fs::read_to_string(directory.join("index.aff"))?,
            std::fs::read_to_string(directory.join("index.dic"))?,
        ))
    }

    pub fn staging(&self) -> io::Result<TempDir> {
        std::fs::create_dir_all(&self.root)?;
        tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(&self.root)
    }

    pub fn install(
        &self,
        language: &Language,
        staging: &TempDir,
        cancelled: &Cancelled,
    ) -> Result<()> {
        let _files = self.files.lock();
        ensure!(!cancelled.0.load(Ordering::SeqCst), "Download cancelled");
        remove_directory(&self.directory(language))?;
        std::fs::rename(staging.path(), self.directory(language))?;
        Ok(())
    }

    pub fn remove(&self, language: &Language) -> io::Result<()> {
        let _files = self.files.lock();
        remove_directory(&self.directory(language))
    }

    pub fn remove_all(&self) {
        let _files = self.files.lock();
        for language in Language::all() {
            if let Err(error) = remove_directory(&self.directory(language)) {
                tracing::error!(%error, language.code, "failed to remove a dictionary");
            }
        }
        self.remove_staging(Duration::ZERO);
        let _ = std::fs::remove_dir(&self.root);
    }

    fn remove_staging(&self, older_than: Duration) {
        let now = SystemTime::now();
        for entry in std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
        {
            let staging = entry
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX);
            let abandoned = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .is_ok_and(|modified| {
                    now.duration_since(modified).unwrap_or_default() >= older_than
                });
            if staging
                && abandoned
                && let Err(error) = remove_directory(&entry.path())
            {
                tracing::warn!(%error, "failed to remove an unfinished dictionary download");
            }
        }
    }
}

fn remove_directory(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spellcheck::fixtures;

    #[test]
    fn only_abandoned_downloads_are_cleaned_up_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dictionaries");
        let storage = Storage::new(root.clone());
        assert!(storage.installed().is_empty());

        fixtures::install(&root, "en", fixtures::ENGLISH);
        let staging = storage.staging().unwrap();
        std::fs::write(staging.path().join("index.aff"), "partial").unwrap();
        assert_eq!(storage.installed().len(), 1);
        assert!(staging.path().exists());
        storage.remove_staging(Duration::ZERO);
        assert!(!staging.path().exists());
        assert_eq!(storage.installed().len(), 1);
    }

    #[test]
    fn removal_is_repeatable_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dictionaries");
        let storage = Storage::new(root.clone());
        fixtures::install(&root, "en", fixtures::ENGLISH);
        fixtures::install(&root, "de", fixtures::GERMAN);
        let german = Language::for_locale("de").unwrap();
        storage.remove(german).unwrap();
        storage.remove(german).unwrap();
        assert_eq!(storage.installed().len(), 1);

        let staging = storage.staging().unwrap();
        storage.remove_all();
        assert!(!staging.path().exists());
        assert!(!root.exists());
        storage.remove_all();
    }

    #[test]
    fn a_cancelled_download_is_never_installed() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::new(dir.path().to_owned());
        let language = Language::for_locale("de").unwrap();
        let staging = storage.staging().unwrap();
        std::fs::write(staging.path().join("index.dic"), "1\nund\n").unwrap();
        let cancelled = Cancelled::default();
        cancelled.cancel();
        assert!(storage.install(language, &staging, &cancelled).is_err());
        assert!(storage.installed().is_empty());
        storage
            .install(language, &staging, &Cancelled::default())
            .unwrap();
        assert_eq!(storage.installed().len(), 1);
    }
}
