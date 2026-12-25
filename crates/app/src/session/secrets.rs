#[cfg(test)]
use std::collections::HashMap;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use futures::channel::oneshot;
#[cfg(test)]
use parking_lot::Mutex;
use peepochat_config::AppConfig;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::roster::{AccountRoster, AccountRosterWriter};

#[cfg_attr(test, allow(dead_code))]
const KEYCHAIN_SERVICE: &str = "peepochat-desktop";
const SECRETS_FILE_NAME: &str = "secrets.json";
const LEGACY_CREDENTIALS_FILE_NAME: &str = "credentials.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSecrets {
    #[serde(default)]
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

impl AccountSecrets {
    pub fn is_empty(&self) -> bool {
        self.access_token.trim().is_empty()
            && self
                .refresh_token
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
    }
}

#[derive(Debug, Error)]
pub enum KeychainError {
    #[error("{0}")]
    Failed(String),
}

pub trait Keychain: Send + Sync {
    fn get(&self, account_id: &str) -> Result<Option<String>, KeychainError>;
    fn set(&self, account_id: &str, secret: &str) -> Result<(), KeychainError>;
    fn delete(&self, account_id: &str) -> Result<(), KeychainError>;
}

#[cfg_attr(test, allow(dead_code))]
pub struct OsKeychain;

impl Keychain for OsKeychain {
    fn get(&self, account_id: &str) -> Result<Option<String>, KeychainError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account_id)
            .map_err(|error| KeychainError::Failed(error.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(KeychainError::Failed(error.to_string())),
        }
    }

    fn set(&self, account_id: &str, secret: &str) -> Result<(), KeychainError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account_id)
            .map_err(|error| KeychainError::Failed(error.to_string()))?;
        entry
            .set_password(secret)
            .map_err(|error| KeychainError::Failed(error.to_string()))
    }

    fn delete(&self, account_id: &str) -> Result<(), KeychainError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account_id)
            .map_err(|error| KeychainError::Failed(error.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(KeychainError::Failed(error.to_string())),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub struct MemoryKeychain {
    entries: Mutex<HashMap<String, String>>,
}

#[cfg(test)]
impl Keychain for MemoryKeychain {
    fn get(&self, account_id: &str) -> Result<Option<String>, KeychainError> {
        Ok(self.entries.lock().get(account_id).cloned())
    }

    fn set(&self, account_id: &str, secret: &str) -> Result<(), KeychainError> {
        self.entries
            .lock()
            .insert(account_id.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete(&self, account_id: &str) -> Result<(), KeychainError> {
        self.entries.lock().remove(account_id);
        Ok(())
    }
}

pub fn default_keychain() -> Arc<dyn Keychain> {
    #[cfg(test)]
    {
        Arc::new(MemoryKeychain::default())
    }
    #[cfg(not(test))]
    {
        Arc::new(OsKeychain)
    }
}

pub fn open_private(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

pub fn write_private_atomic(dir: &Path, file_name: &str, payload: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp_path = dir.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    let write_result = (|| -> io::Result<()> {
        let mut file = open_private(&tmp_path)?;
        file.write_all(payload)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    let target = dir.join(file_name);
    if let Err(error) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

pub struct SecretBackend {
    keychain: Arc<dyn Keychain>,
    dir: PathBuf,
}

impl SecretBackend {
    pub fn new(keychain: Arc<dyn Keychain>, dir: PathBuf) -> Self {
        Self { keychain, dir }
    }

    pub fn fallback_path(&self) -> PathBuf {
        self.dir.join(SECRETS_FILE_NAME)
    }

    fn read_fallback_map(&self) -> io::Result<BTreeMap<String, AccountSecrets>> {
        match fs::read_to_string(self.fallback_path()) {
            Ok(raw) => match serde_json::from_str::<BTreeMap<String, AccountSecrets>>(&raw) {
                Ok(map) => Ok(map),
                Err(error) => {
                    tracing::warn!(%error, "failed to parse fallback secrets file");
                    Ok(BTreeMap::new())
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error),
        }
    }

    fn write_fallback_map(&self, map: &BTreeMap<String, AccountSecrets>) -> io::Result<()> {
        if map.is_empty() {
            return match fs::remove_file(self.fallback_path()) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
        }
        let payload = serde_json::to_vec(map).map_err(io::Error::other)?;
        write_private_atomic(&self.dir, SECRETS_FILE_NAME, &payload)
    }

    fn remove_from_fallback(&self, account_id: &str) -> io::Result<()> {
        if !self.fallback_path().exists() {
            return Ok(());
        }
        let mut map = self.read_fallback_map()?;
        if map.remove(account_id).is_some() {
            self.write_fallback_map(&map)?;
        }
        Ok(())
    }

    pub fn get(&self, account_id: &str) -> io::Result<Option<AccountSecrets>> {
        match self.keychain.get(account_id) {
            Ok(Some(raw)) => match serde_json::from_str::<AccountSecrets>(&raw) {
                Ok(secrets) => return Ok(Some(secrets)),
                Err(error) => {
                    tracing::warn!(%error, "failed to parse keychain entry; checking fallback");
                }
            },
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "keychain read failed; checking fallback");
            }
        }
        Ok(self.read_fallback_map()?.remove(account_id))
    }

    pub fn set(&self, account_id: &str, secrets: &AccountSecrets) -> io::Result<()> {
        let payload = serde_json::to_string(secrets).map_err(io::Error::other)?;
        match self.keychain.set(account_id, &payload) {
            Ok(()) => {
                if let Err(error) = self.remove_from_fallback(account_id) {
                    tracing::warn!(%error, "failed to clean up fallback secret entry");
                }
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "keychain write failed; falling back to secrets file");
                let mut map = self.read_fallback_map()?;
                map.insert(account_id.to_owned(), secrets.clone());
                self.write_fallback_map(&map)
            }
        }
    }

    pub fn upsert_tokens(
        &self,
        account_id: &str,
        access_token: String,
        refresh_token: Option<String>,
    ) -> io::Result<()> {
        let existing = self.get(account_id).ok().flatten();
        let next = AccountSecrets {
            access_token,
            refresh_token: refresh_token
                .filter(|token| !token.trim().is_empty())
                .or_else(|| existing.as_ref().and_then(|s| s.refresh_token.clone())),
        };
        if existing.as_ref() == Some(&next) {
            return Ok(());
        }
        self.set(account_id, &next)
    }

    pub fn delete(&self, account_id: &str) -> io::Result<()> {
        if let Err(error) = self.keychain.delete(account_id) {
            tracing::warn!(%error, "failed to delete keychain entry");
        }
        self.remove_from_fallback(account_id)
    }

    pub fn take(&self, account_id: &str) -> io::Result<Option<AccountSecrets>> {
        let existing = self.get(account_id).ok().flatten();
        self.delete(account_id)?;
        Ok(existing)
    }

    pub fn take_all_and_clear(&self, account_ids: &[String]) -> Vec<(String, AccountSecrets)> {
        let mut all_ids = Vec::new();
        let mut seen = HashSet::new();
        for id in account_ids {
            if seen.insert(id.clone()) {
                all_ids.push(id.clone());
            }
        }
        let mut retained = BTreeMap::new();
        if let Ok(mut fallback) = self.read_fallback_map() {
            if let Some(token) = fallback.remove(WEB_PLAYER_TOKEN_KEY) {
                retained.insert(WEB_PLAYER_TOKEN_KEY.to_owned(), token);
            }
            for id in fallback.into_keys() {
                if seen.insert(id.clone()) {
                    all_ids.push(id);
                }
            }
        }
        let mut taken = Vec::new();
        for id in &all_ids {
            if let Ok(Some(secrets)) = self.get(id) {
                taken.push((id.clone(), secrets));
            }
            if let Err(error) = self.keychain.delete(id) {
                tracing::warn!(%error, account_id = %id, "failed to delete keychain entry");
            }
        }
        if let Err(error) = self.write_fallback_map(&retained) {
            tracing::warn!(%error, "failed to clear the fallback secrets file");
        }
        taken
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyCredentials {
    pub user_id: String,
    pub refresh_token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub migrated: bool,
}

pub fn legacy_credentials_path(dir: &Path) -> PathBuf {
    dir.join(LEGACY_CREDENTIALS_FILE_NAME)
}

pub fn remove_legacy_credentials(dir: &Path) {
    let path = legacy_credentials_path(dir);
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "failed to remove legacy credentials file");
    }
}

pub fn migrate_legacy_credentials(
    dir: &Path,
    config: &AppConfig,
    roster: &AccountRoster,
    roster_needs_save: bool,
    roster_writer: &AccountRosterWriter,
    secrets: &SecretBackend,
    strip_config: impl FnOnce() -> io::Result<()>,
) -> io::Result<MigrationOutcome> {
    let legacy_path = legacy_credentials_path(dir);
    let legacy_exists = legacy_path.is_file();
    let legacy_creds = if legacy_exists {
        fs::read_to_string(&legacy_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<LegacyCredentials>(&raw).ok())
    } else {
        None
    };

    let config_account = config.twitch.account.as_ref();
    let config_token = config_account
        .map(|account| account.access_token.trim())
        .filter(|token| !token.is_empty());

    if config_token.is_none() && !legacy_exists && !roster_needs_save {
        return Ok(MigrationOutcome { migrated: false });
    }

    let mut pending: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    if let Some(account) = config_account
        && let Some(token) = config_token
        && !account.id.trim().is_empty()
    {
        pending.insert(account.id.clone(), (Some(token.to_owned()), None));
    }
    if let Some(creds) = legacy_creds.as_ref() {
        let user_id = creds.user_id.trim();
        let refresh = creds.refresh_token.trim();
        let known_account =
            config_account.is_some_and(|account| account.id == user_id) || roster.contains(user_id);
        if !user_id.is_empty() && !refresh.is_empty() && known_account {
            pending.entry(user_id.to_owned()).or_insert((None, None)).1 = Some(refresh.to_owned());
        }
    }

    for (user_id, (new_access, new_refresh)) in pending {
        let existing = secrets.get(&user_id).ok().flatten();
        let merged = AccountSecrets {
            access_token: new_access
                .or_else(|| existing.as_ref().map(|entry| entry.access_token.clone()))
                .unwrap_or_default(),
            refresh_token: existing
                .as_ref()
                .and_then(|entry| entry.refresh_token.clone())
                .or(new_refresh),
        };
        if !merged.is_empty() && existing.as_ref() != Some(&merged) {
            secrets.set(&user_id, &merged)?;
        }
    }

    if roster_needs_save {
        roster_writer.save_if_unmodified(roster)?;
    }

    if legacy_exists {
        remove_legacy_credentials(dir);
    }

    if config_token.is_some() {
        strip_config()?;
    }

    Ok(MigrationOutcome { migrated: true })
}

pub const WEB_PLAYER_TOKEN_KEY: &str = "player-web-auth-token";

type SecretWork = Box<dyn FnOnce(&SecretBackend) + Send>;

pub struct SecretStore {
    tx: mpsc::Sender<SecretWork>,
}

impl SecretStore {
    pub fn new(keychain: Arc<dyn Keychain>, dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<SecretWork>();
        let backend = SecretBackend::new(keychain, dir);
        let _ = std::thread::Builder::new()
            .name("peepochat-secrets".into())
            .spawn(move || {
                while let Ok(work) = rx.recv() {
                    work(&backend);
                }
            });
        Self { tx }
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&SecretBackend) -> T + Send + 'static,
    ) -> Result<T, oneshot::Canceled> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let job: SecretWork = Box::new(move |backend| {
            let _ = reply_tx.send(work(backend));
        });
        if self.tx.send(job).is_err() {
            return Err(oneshot::Canceled);
        }
        reply_rx.await
    }

    pub async fn get(&self, account_id: String) -> io::Result<Option<AccountSecrets>> {
        self.run(move |backend| backend.get(&account_id))
            .await
            .map_err(|_| io::Error::other("secret worker stopped"))?
    }

    pub fn set_queued(&self, account_id: String, secrets: AccountSecrets) {
        let _ = self.tx.send(Box::new(move |backend| {
            if let Err(error) = backend.set(&account_id, &secrets) {
                tracing::error!(%error, account_id = %account_id, "failed to store account secrets");
            }
        }));
    }

    pub fn upsert_tokens_queued(
        &self,
        account_id: String,
        access_token: String,
        refresh_token: Option<String>,
    ) {
        let _ = self.tx.send(Box::new(move |backend| {
            if let Err(error) = backend.upsert_tokens(&account_id, access_token, refresh_token) {
                tracing::error!(%error, account_id = %account_id, "failed to update account secrets");
            }
        }));
    }

    pub fn take_queued(
        &self,
        account_id: String,
    ) -> oneshot::Receiver<io::Result<Option<AccountSecrets>>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(Box::new(move |backend| {
            let _ = reply_tx.send(backend.take(&account_id));
        }));
        reply_rx
    }

    pub fn take_all_and_clear_queued(
        &self,
        account_ids: Vec<String>,
    ) -> oneshot::Receiver<Vec<(String, AccountSecrets)>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(Box::new(move |backend| {
            let _ = reply_tx.send(backend.take_all_and_clear(&account_ids));
        }));
        reply_rx
    }

    pub async fn flush(&self) {
        let _ = self.run(|_| ()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::roster::{AccountRosterStore, StoredAccount};
    use peepochat_config::{ConfigStore, TwitchAccount, create_default_config};

    struct FailingKeychain;

    impl Keychain for FailingKeychain {
        fn get(&self, _account_id: &str) -> Result<Option<String>, KeychainError> {
            Err(KeychainError::Failed("keychain unavailable".into()))
        }

        fn set(&self, _account_id: &str, _secret: &str) -> Result<(), KeychainError> {
            Err(KeychainError::Failed("keychain unavailable".into()))
        }

        fn delete(&self, _account_id: &str) -> Result<(), KeychainError> {
            Err(KeychainError::Failed("keychain unavailable".into()))
        }
    }

    struct ToggleKeychain {
        inner: MemoryKeychain,
        fail: Mutex<bool>,
    }

    impl ToggleKeychain {
        fn new(fail: bool) -> Self {
            Self {
                inner: MemoryKeychain::default(),
                fail: Mutex::new(fail),
            }
        }

        fn set_fail(&self, fail: bool) {
            *self.fail.lock() = fail;
        }
    }

    impl Keychain for ToggleKeychain {
        fn get(&self, account_id: &str) -> Result<Option<String>, KeychainError> {
            if *self.fail.lock() {
                return Err(KeychainError::Failed("offline".into()));
            }
            self.inner.get(account_id)
        }

        fn set(&self, account_id: &str, secret: &str) -> Result<(), KeychainError> {
            if *self.fail.lock() {
                return Err(KeychainError::Failed("offline".into()));
            }
            self.inner.set(account_id, secret)
        }

        fn delete(&self, account_id: &str) -> Result<(), KeychainError> {
            if *self.fail.lock() {
                return Err(KeychainError::Failed("offline".into()));
            }
            self.inner.delete(account_id)
        }
    }

    fn sample_twitch_account(id: &str, login: &str, token: &str) -> TwitchAccount {
        TwitchAccount {
            id: id.into(),
            login: login.into(),
            display_name: login.to_uppercase(),
            profile_image_url: "https://example.com/avatar.png".into(),
            banner_image_url: String::new(),
            access_token: token.into(),
            client_id: "client-id".into(),
            scopes: vec!["chat:read".into(), "chat:edit".into()],
            access_token_expires_at: Some(1_800_000_000_000.0),
        }
    }

    #[test]
    fn keychain_failure_falls_back_to_private_secrets_file() {
        let dir = tempfile::tempdir().unwrap();
        let backend = SecretBackend::new(Arc::new(FailingKeychain), dir.path().to_path_buf());

        assert_eq!(backend.get("1").unwrap(), None);
        let secret = AccountSecrets {
            access_token: "acc-1".into(),
            refresh_token: Some("ref-1".into()),
        };
        backend.set("1", &secret).unwrap();
        assert!(backend.fallback_path().is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(backend.fallback_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert_eq!(backend.get("1").unwrap(), Some(secret.clone()));

        backend.delete("1").unwrap();
        assert_eq!(backend.get("1").unwrap(), None);
        assert!(!backend.fallback_path().exists());
    }

    #[test]
    fn signing_out_keeps_the_player_token_out_of_account_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let backend = SecretBackend::new(Arc::new(FailingKeychain), dir.path().to_path_buf());
        let secret = |token: &str| AccountSecrets {
            access_token: token.into(),
            refresh_token: None,
        };
        backend.set("1", &secret("account")).unwrap();
        backend
            .set(WEB_PLAYER_TOKEN_KEY, &secret("player"))
            .unwrap();
        let taken = backend.take_all_and_clear(&["1".into()]);
        assert_eq!(taken, [("1".to_owned(), secret("account"))]);
        assert_eq!(backend.get("1").unwrap(), None);
        assert_eq!(
            backend.get(WEB_PLAYER_TOKEN_KEY).unwrap(),
            Some(secret("player"))
        );
    }

    #[test]
    fn reads_keychain_then_fallback_and_cleans_fallback_when_keychain_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let keychain = Arc::new(ToggleKeychain::new(true));
        let backend = SecretBackend::new(keychain.clone(), dir.path().to_path_buf());

        let first = AccountSecrets {
            access_token: "fallback-token".into(),
            refresh_token: Some("fallback-refresh".into()),
        };
        backend.set("1", &first).unwrap();
        assert!(backend.fallback_path().is_file());

        keychain.set_fail(false);
        assert_eq!(backend.get("1").unwrap(), Some(first));

        let updated = AccountSecrets {
            access_token: "keychain-token".into(),
            refresh_token: Some("keychain-refresh".into()),
        };
        backend.set("1", &updated).unwrap();
        assert!(!backend.fallback_path().exists());
        assert_eq!(backend.get("1").unwrap(), Some(updated));
    }

    #[test]
    fn migrates_legacy_config_and_credentials_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let config_store = ConfigStore::new(dir.path().to_path_buf());
        let mut config = create_default_config();
        let account = sample_twitch_account("42", "alice", "legacy-access");
        config.twitch.account = Some(account.clone());
        config_store.save(&config).unwrap();

        let legacy = LegacyCredentials {
            user_id: "42".into(),
            refresh_token: "legacy-refresh".into(),
        };
        write_private_atomic(
            dir.path(),
            LEGACY_CREDENTIALS_FILE_NAME,
            &serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let roster_store = AccountRosterStore::new(dir.path().to_path_buf());
        let mut roster = roster_store.load();
        let roster_needs_save = !roster_store.exists() || !roster.contains(&account.id);
        roster.upsert(StoredAccount::from_twitch_account(&account, false));
        let roster_writer =
            AccountRosterWriter::new(AccountRosterStore::new(dir.path().to_path_buf()));
        let secrets = SecretBackend::new(
            Arc::new(MemoryKeychain::default()),
            dir.path().to_path_buf(),
        );

        let outcome = migrate_legacy_credentials(
            dir.path(),
            &config,
            &roster,
            roster_needs_save,
            &roster_writer,
            &secrets,
            || {
                let mut stripped = config.clone();
                if let Some(acc) = stripped.twitch.account.as_mut() {
                    acc.access_token.clear();
                }
                config_store.save(&stripped)
            },
        )
        .unwrap();
        assert!(outcome.migrated);
        assert!(!legacy_credentials_path(dir.path()).exists());
        assert_eq!(
            secrets.get("42").unwrap(),
            Some(AccountSecrets {
                access_token: "legacy-access".into(),
                refresh_token: Some("legacy-refresh".into()),
            })
        );

        let reloaded_config = config_store.load();
        assert_eq!(
            reloaded_config
                .twitch
                .account
                .as_ref()
                .map(|a| a.access_token.as_str()),
            Some("")
        );
        let reloaded_roster = roster_store.load();
        assert_eq!(reloaded_roster.accounts.len(), 1);
        assert_eq!(reloaded_roster.accounts[0].id, "42");

        let second = migrate_legacy_credentials(
            dir.path(),
            &reloaded_config,
            &reloaded_roster,
            false,
            &roster_writer,
            &secrets,
            || panic!("should not re-strip already migrated config"),
        )
        .unwrap();
        assert!(!second.migrated);
        assert_eq!(
            secrets.get("42").unwrap(),
            Some(AccountSecrets {
                access_token: "legacy-access".into(),
                refresh_token: Some("legacy-refresh".into()),
            })
        );
    }

    #[test]
    fn interrupted_migration_preserves_already_migrated_access_token() {
        let dir = tempfile::tempdir().unwrap();
        let config_store = ConfigStore::new(dir.path().to_path_buf());
        let mut config = create_default_config();
        let account = sample_twitch_account("42", "alice", "");
        config.twitch.account = Some(account.clone());
        config_store.save(&config).unwrap();

        let legacy = LegacyCredentials {
            user_id: "42".into(),
            refresh_token: "legacy-refresh".into(),
        };
        write_private_atomic(
            dir.path(),
            LEGACY_CREDENTIALS_FILE_NAME,
            &serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let roster_store = AccountRosterStore::new(dir.path().to_path_buf());
        let mut roster = AccountRoster::default();
        roster.upsert(StoredAccount::from_twitch_account(&account, false));
        roster_store.save(&roster).unwrap();

        let secrets = SecretBackend::new(
            Arc::new(MemoryKeychain::default()),
            dir.path().to_path_buf(),
        );
        secrets
            .set(
                "42",
                &AccountSecrets {
                    access_token: "already-migrated-token".into(),
                    refresh_token: Some("newer-refresh".into()),
                },
            )
            .unwrap();

        let roster_writer =
            AccountRosterWriter::new(AccountRosterStore::new(dir.path().to_path_buf()));
        let outcome = migrate_legacy_credentials(
            dir.path(),
            &config,
            &roster,
            false,
            &roster_writer,
            &secrets,
            || Ok(()),
        )
        .unwrap();
        assert!(outcome.migrated);
        assert!(!legacy_credentials_path(dir.path()).exists());
        assert_eq!(
            secrets.get("42").unwrap(),
            Some(AccountSecrets {
                access_token: "already-migrated-token".into(),
                refresh_token: Some("newer-refresh".into()),
            })
        );
    }

    #[test]
    fn migration_aborts_without_deleting_legacy_files_when_secret_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let config_store = ConfigStore::new(dir.path().to_path_buf());
        let mut config = create_default_config();
        let account = sample_twitch_account("42", "alice", "legacy-access");
        config.twitch.account = Some(account.clone());
        config_store.save(&config).unwrap();

        let legacy = LegacyCredentials {
            user_id: "42".into(),
            refresh_token: "legacy-refresh".into(),
        };
        write_private_atomic(
            dir.path(),
            LEGACY_CREDENTIALS_FILE_NAME,
            &serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let blocking_path = dir.path().join("not-a-dir");
        fs::write(&blocking_path, b"blocker").unwrap();

        let mut roster = AccountRoster::default();
        roster.upsert(StoredAccount::from_twitch_account(&account, false));
        let roster_writer =
            AccountRosterWriter::new(AccountRosterStore::new(dir.path().to_path_buf()));
        let secrets = SecretBackend::new(Arc::new(FailingKeychain), blocking_path);

        let mut stripped_called = false;
        let result = migrate_legacy_credentials(
            dir.path(),
            &config,
            &roster,
            true,
            &roster_writer,
            &secrets,
            || {
                stripped_called = true;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(!stripped_called);
        assert!(legacy_credentials_path(dir.path()).is_file());
        assert_eq!(
            config_store
                .load()
                .twitch
                .account
                .as_ref()
                .map(|a| a.access_token.as_str()),
            Some("legacy-access")
        );
    }

    #[test]
    fn secret_store_serializes_writes_in_fifo_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(
            Arc::new(MemoryKeychain::default()),
            dir.path().to_path_buf(),
        );
        for i in 0..50 {
            store.set_queued(
                "1".into(),
                AccountSecrets {
                    access_token: format!("token-{i}"),
                    refresh_token: Some(format!("refresh-{i}")),
                },
            );
        }
        let loaded = futures::executor::block_on(store.get("1".into())).unwrap();
        assert_eq!(
            loaded,
            Some(AccountSecrets {
                access_token: "token-49".into(),
                refresh_token: Some("refresh-49".into()),
            })
        );
    }
}
