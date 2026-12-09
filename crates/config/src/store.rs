use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::{
    AppConfig, create_default_config, now_iso_string, parse_stored_config, serialize_config,
};

pub const CONFIG_FILE_NAME: &str = "config.json";
pub const CONFIG_BACKUP_FILE_NAME: &str = "config-backup.json";

#[derive(Debug, Clone)]
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn primary_path(&self) -> PathBuf {
        self.dir.join(CONFIG_FILE_NAME)
    }

    pub fn backup_path(&self) -> PathBuf {
        self.dir.join(CONFIG_BACKUP_FILE_NAME)
    }

    pub fn has_stored_config(&self) -> bool {
        fs::metadata(self.primary_path())
            .map(|meta| meta.is_file())
            .unwrap_or(false)
    }

    pub fn load(&self) -> AppConfig {
        let primary_path = self.primary_path();
        let primary_raw = match fs::read_to_string(&primary_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return create_default_config(),
            Err(_) => {
                if !self.has_stored_config() {
                    return create_default_config();
                }
                String::new()
            }
        };

        if let Some(config) = parse_stored_config(&primary_raw) {
            return config;
        }

        if let Ok(backup_raw) = fs::read_to_string(self.backup_path())
            && let Some(config) = parse_stored_config(&backup_raw)
        {
            return config;
        }

        create_default_config()
    }

    pub fn save(&self, config: &AppConfig) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;

        let primary_path = self.primary_path();
        let previous_raw = fs::read_to_string(&primary_path)
            .ok()
            .filter(|raw| parse_stored_config(raw).is_some());

        let mut next = config.clone();
        next.updated_at = now_iso_string();
        let serialized = serialize_config(&next);

        write_atomic(&self.dir, &primary_path, serialized.as_bytes())?;

        if let Some(previous) = previous_raw {
            let _ = write_atomic(&self.dir, &self.backup_path(), previous.as_bytes());
        }

        Ok(())
    }
}

fn write_atomic(dir: &Path, target: &Path, data: &[u8]) -> io::Result<()> {
    let tmp_name = format!(".{}.tmp", Uuid::new_v4());
    let tmp_path = dir.join(tmp_name);

    let write_result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use tempfile::tempdir;

    use crate::{
        AppConfig, ConfigStore, TwitchAccount, TwitchChannel, create_default_config,
        parse_config_value,
    };

    fn sample_account() -> TwitchAccount {
        TwitchAccount {
            id: "1001".into(),
            login: "viewer".into(),
            display_name: "Viewer".into(),
            profile_image_url: "https://example.com/p.png".into(),
            banner_image_url: String::new(),
            access_token: "token-abc".into(),
            client_id: "client-xyz".into(),
            scopes: vec!["chat:read".into(), "chat:edit".into()],
            access_token_expires_at: None,
        }
    }

    fn custom_config() -> AppConfig {
        parse_config_value(&json!({
            "updatedAt": "2026-02-01T00:00:00.000Z",
            "twitch": {
                "account": sample_account(),
                "channels": [
                    { "login": "alpha", "displayName": "Alpha", "liveNotificationsEnabled": true },
                    { "login": "beta" },
                    { "login": "gamma", "unreadIndicatorEnabled": false },
                ],
                "activeChannelLogin": "alpha",
            },
            "chat": {
                "fontSizePx": 16,
                "linkEmoteScaleToFontSize": false,
                "emoteScale": 20,
            },
            "layout": {
                "activeSplitId": "split-1",
                "splits": [{ "id": "split-1", "channels": ["beta", "gamma"] }],
                "sidebarOrder": ["channel:alpha", "split:split-1"],
            },
        }))
        .expect("custom config parses")
    }

    #[test]
    fn returns_default_config_when_nothing_stored() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        assert!(!store.has_stored_config());
        let loaded = store.load();
        let mut defaults = create_default_config();
        defaults.updated_at = loaded.updated_at.clone();
        assert_eq!(loaded, defaults);
    }

    #[test]
    fn creates_missing_directory_and_round_trips_saved_config() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("nested").join("peepochat");
        let store = ConfigStore::new(nested);

        let config = custom_config();
        store.save(&config).unwrap();

        assert!(store.has_stored_config());
        let loaded = store.load();
        let mut expected = config;
        expected.updated_at = loaded.updated_at.clone();
        assert_eq!(loaded, expected);
        assert!(loaded.updated_at.ends_with('Z'));
    }

    #[test]
    fn keeps_previous_saved_copy_as_backup_on_every_save() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        let first = custom_config();
        store.save(&first).unwrap();
        assert!(!store.backup_path().exists());

        let first_raw = fs::read_to_string(store.primary_path()).unwrap();
        let mut second = first;
        second.chat.font_size_px = 20;
        store.save(&second).unwrap();

        let backup_raw = fs::read_to_string(store.backup_path()).unwrap();
        assert_eq!(backup_raw, first_raw);
    }

    #[test]
    fn recovers_from_backup_when_primary_is_corrupt() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        for corrupt in ["{not json", "null", "", "5", "[]", "\"text\""] {
            let config = custom_config();
            store.save(&config).unwrap();
            let mut updated = config.clone();
            updated.chat.font_size_px = 22;
            store.save(&updated).unwrap();

            fs::write(store.primary_path(), corrupt).unwrap();

            let loaded = store.load();
            assert_eq!(loaded.chat.font_size_px, 16, "corrupt={corrupt}");
            assert_eq!(loaded.twitch.account, config.twitch.account);
            let logins: Vec<&str> = loaded
                .twitch
                .channels
                .iter()
                .map(|c| c.login.as_str())
                .collect();
            assert_eq!(logins, vec!["alpha", "beta", "gamma"]);
        }
    }

    #[test]
    fn saving_over_a_corrupt_primary_keeps_the_existing_backup() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let config = custom_config();
        store.save(&config).unwrap();
        store.save(&config).unwrap();

        fs::write(store.primary_path(), "{not json").unwrap();
        let recovered = store.load();
        store.save(&recovered).unwrap();

        let backup = fs::read_to_string(store.backup_path()).unwrap();
        assert!(crate::parse_stored_config(&backup).is_some());
    }

    #[test]
    fn falls_back_to_defaults_when_primary_and_backup_are_unusable() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        for (primary, backup) in [
            ("{oops", "also not json"),
            ("[]", "[]"),
            ("[]", "5"),
            ("[]", ""),
        ] {
            fs::write(store.primary_path(), primary).unwrap();
            fs::write(store.backup_path(), backup).unwrap();

            let loaded = store.load();
            let mut defaults = create_default_config();
            defaults.updated_at = loaded.updated_at.clone();
            assert_eq!(loaded, defaults);
        }
    }

    #[test]
    fn drops_unusable_stored_account_and_keeps_rest() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        let config = custom_config();
        store.save(&config).unwrap();
        let mut stored: Value =
            serde_json::from_str(&fs::read_to_string(store.primary_path()).unwrap()).unwrap();
        stored["twitch"]["account"]["id"] = json!(1001);
        fs::write(
            store.primary_path(),
            serde_json::to_string(&stored).unwrap(),
        )
        .unwrap();

        let loaded = store.load();
        assert_eq!(loaded.twitch.account, None);
        let mut expected = config;
        expected.updated_at = loaded.updated_at.clone();
        expected.twitch.account = None;
        assert_eq!(loaded, expected);
    }

    #[test]
    fn normalizes_values_while_saving() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());

        let mut config = create_default_config();
        config.twitch.channels = vec![TwitchChannel {
            login: " #Streamer ".into(),
            display_name: None,
            profile_image_url: None,
            unread_indicator_enabled: None,
            live_notifications_enabled: None,
        }];
        config.twitch.active_channel_login = "#STREAMER".into();
        store.save(&config).unwrap();

        let stored: AppConfig =
            serde_json::from_str(&fs::read_to_string(store.primary_path()).unwrap()).unwrap();
        let logins: Vec<&str> = stored
            .twitch
            .channels
            .iter()
            .map(|c| c.login.as_str())
            .collect();
        assert_eq!(logins, vec!["streamer"]);
        assert_eq!(stored.twitch.active_channel_login, "streamer");
        assert_eq!(stored.layout.sidebar_order, vec!["channel:streamer"]);
        assert!(!stored.updated_at.is_empty());
    }
}
