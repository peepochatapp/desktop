use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const CREDENTIALS_FILE_NAME: &str = "credentials.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCredentials {
    pub user_id: String,
    pub refresh_token: String,
}

pub struct CredentialStore {
    dir: PathBuf,
}

impl CredentialStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(CREDENTIALS_FILE_NAME)
    }

    pub fn load(&self) -> Option<StoredCredentials> {
        let raw = fs::read_to_string(self.path()).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, credentials: &StoredCredentials) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let payload = serde_json::to_vec(credentials).map_err(io::Error::other)?;
        let temp = self.dir.join(format!("{CREDENTIALS_FILE_NAME}.tmp"));
        {
            let mut file = open_private(&temp)?;
            file.write_all(&payload)?;
            file.sync_all()?;
        }
        fs::rename(&temp, self.path())
    }

    pub fn clear(&self) {
        let _ = fs::remove_file(self.path());
    }
}

pub fn open_private(path: &std::path::Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialStore::new(dir.path().to_path_buf());
        assert!(store.load().is_none());
        let credentials = StoredCredentials {
            user_id: "1".into(),
            refresh_token: "r".into(),
        };
        store.save(&credentials).unwrap();
        assert_eq!(store.load(), Some(credentials));
        store.clear();
        assert!(store.load().is_none());
    }
}
