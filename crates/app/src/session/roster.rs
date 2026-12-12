use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use parking_lot::Mutex;
use peepochat_config::TwitchAccount;
use peepochat_model::TwitchUser;
use serde::{Deserialize, Serialize};

use super::secrets::write_private_atomic;

const ACCOUNTS_FILE_NAME: &str = "accounts.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAccount {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
    pub expired: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAccount {
    pub id: String,
    pub login: String,
    pub display_name: String,
    #[serde(default)]
    pub profile_image_url: String,
    #[serde(default)]
    pub banner_image_url: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_expires_at: Option<f64>,
    #[serde(default)]
    pub expired: bool,
}

impl StoredAccount {
    pub fn from_twitch_account(account: &TwitchAccount, expired: bool) -> Self {
        Self {
            id: account.id.clone(),
            login: account.login.clone(),
            display_name: account.display_name.clone(),
            profile_image_url: account.profile_image_url.clone(),
            banner_image_url: account.banner_image_url.clone(),
            client_id: account.client_id.clone(),
            scopes: account.scopes.clone(),
            access_token_expires_at: account.access_token_expires_at.filter(|n| n.is_finite()),
            expired,
        }
    }

    pub fn to_twitch_account(&self, access_token: String) -> TwitchAccount {
        TwitchAccount {
            id: self.id.clone(),
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            profile_image_url: self.profile_image_url.clone(),
            banner_image_url: self.banner_image_url.clone(),
            access_token,
            client_id: self.client_id.clone(),
            scopes: self.scopes.clone(),
            access_token_expires_at: self.access_token_expires_at.filter(|n| n.is_finite()),
        }
    }

    pub fn to_saved_account(&self) -> SavedAccount {
        SavedAccount {
            id: self.id.clone(),
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            profile_image_url: self.profile_image_url.clone(),
            expired: self.expired,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRoster {
    #[serde(default)]
    pub accounts: Vec<StoredAccount>,
}

impl AccountRoster {
    fn normalize(mut self) -> Self {
        let mut seen = HashSet::new();
        self.accounts.retain_mut(|account| {
            account.access_token_expires_at = account
                .access_token_expires_at
                .filter(|value| value.is_finite());
            !account.id.trim().is_empty()
                && !account.login.trim().is_empty()
                && seen.insert(account.id.clone())
        });
        self
    }

    pub fn contains(&self, id: &str) -> bool {
        self.accounts.iter().any(|account| account.id == id)
    }

    pub fn get(&self, id: &str) -> Option<&StoredAccount> {
        self.accounts.iter().find(|account| account.id == id)
    }

    pub fn upsert(&mut self, account: StoredAccount) {
        if let Some(existing) = self
            .accounts
            .iter_mut()
            .find(|entry| entry.id == account.id)
        {
            *existing = account;
        } else {
            self.accounts.push(account);
        }
    }

    pub fn sync_from_twitch_account(
        &mut self,
        account: &TwitchAccount,
        expired: Option<bool>,
    ) -> bool {
        if let Some(existing) = self
            .accounts
            .iter_mut()
            .find(|entry| entry.id == account.id)
        {
            let next =
                StoredAccount::from_twitch_account(account, expired.unwrap_or(existing.expired));
            if *existing != next {
                *existing = next;
                return true;
            }
            return false;
        }
        if account.id.trim().is_empty() || account.login.trim().is_empty() {
            return false;
        }
        self.accounts.push(StoredAccount::from_twitch_account(
            account,
            expired.unwrap_or(false),
        ));
        true
    }

    pub fn set_expired(&mut self, id: &str, expired: bool) -> bool {
        let Some(entry) = self.accounts.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.expired == expired {
            return false;
        }
        entry.expired = expired;
        true
    }

    pub fn update_profile(&mut self, user: &TwitchUser) -> bool {
        let Some(entry) = self.accounts.iter_mut().find(|entry| entry.id == user.id) else {
            return false;
        };
        let mut changed = false;
        if !user.login.is_empty() && entry.login != user.login {
            entry.login = user.login.clone();
            changed = true;
        }
        if !user.display_name.is_empty() && entry.display_name != user.display_name {
            entry.display_name = user.display_name.clone();
            changed = true;
        }
        if !user.profile_image_url.is_empty() && entry.profile_image_url != user.profile_image_url {
            entry.profile_image_url = user.profile_image_url.clone();
            changed = true;
        }
        changed
    }

    pub fn remove(&mut self, id: &str) -> Option<(usize, StoredAccount)> {
        let index = self.accounts.iter().position(|entry| entry.id == id)?;
        Some((index, self.accounts.remove(index)))
    }

    pub fn next_after_removal(&self, removed_index: usize) -> Option<&StoredAccount> {
        self.accounts.get(removed_index).or_else(|| {
            removed_index
                .checked_sub(1)
                .and_then(|previous| self.accounts.get(previous))
        })
    }

    pub fn to_saved_accounts(&self) -> Vec<SavedAccount> {
        self.accounts
            .iter()
            .map(StoredAccount::to_saved_account)
            .collect()
    }
}

pub struct AccountRosterStore {
    dir: PathBuf,
}

impl AccountRosterStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(ACCOUNTS_FILE_NAME)
    }

    pub fn exists(&self) -> bool {
        self.path().is_file()
    }

    pub fn load(&self) -> AccountRoster {
        fs::read_to_string(self.path())
            .ok()
            .and_then(|raw| serde_json::from_str::<AccountRoster>(&raw).ok())
            .map(AccountRoster::normalize)
            .unwrap_or_default()
    }

    pub fn save(&self, roster: &AccountRoster) -> io::Result<()> {
        let payload = serde_json::to_vec_pretty(roster).map_err(io::Error::other)?;
        write_private_atomic(&self.dir, ACCOUNTS_FILE_NAME, &payload)
    }

    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_file(self.path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

enum RosterWrite {
    Save(AccountRoster),
    Clear,
}

pub struct AccountRosterWriter {
    store: AccountRosterStore,
    pending: Mutex<Option<RosterWrite>>,
    write_lock: Mutex<()>,
}

impl AccountRosterWriter {
    pub fn new(store: AccountRosterStore) -> Self {
        Self {
            store,
            pending: Mutex::new(None),
            write_lock: Mutex::new(()),
        }
    }

    pub fn stage_save(&self, roster: AccountRoster) {
        *self.pending.lock() = Some(RosterWrite::Save(roster));
    }

    pub fn stage_clear(&self) {
        *self.pending.lock() = Some(RosterWrite::Clear);
    }

    pub fn flush(&self) -> io::Result<()> {
        let _guard = self.write_lock.lock();
        let Some(write) = self.pending.lock().take() else {
            return Ok(());
        };
        match write {
            RosterWrite::Save(roster) => self.store.save(&roster),
            RosterWrite::Clear => self.store.clear(),
        }
    }

    pub fn save_if_unmodified(&self, fallback: &AccountRoster) -> io::Result<()> {
        let _guard = self.write_lock.lock();
        match self.pending.lock().take() {
            Some(RosterWrite::Save(roster)) => self.store.save(&roster),
            Some(RosterWrite::Clear) => self.store.clear(),
            None => self.store.save(fallback),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(id: &str, login: &str) -> StoredAccount {
        StoredAccount {
            id: id.into(),
            login: login.into(),
            display_name: login.to_uppercase(),
            profile_image_url: format!("https://example.com/{login}.png"),
            banner_image_url: String::new(),
            client_id: "cid".into(),
            scopes: vec!["chat:read".into()],
            access_token_expires_at: Some(1_700_000_000_000.0),
            expired: false,
        }
    }

    #[test]
    fn round_trips_and_preserves_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountRosterStore::new(dir.path().to_path_buf());
        assert!(!store.exists());
        assert!(store.load().accounts.is_empty());

        let mut roster = AccountRoster::default();
        roster.upsert(stored("3", "charlie"));
        roster.upsert(stored("1", "alice"));
        roster.upsert(stored("2", "bob"));
        store.save(&roster).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = store.load();
        assert_eq!(loaded, roster);
        let ids: Vec<&str> = loaded.accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["3", "1", "2"]);
    }

    #[test]
    fn upsert_keeps_position_and_replaces_fields() {
        let mut roster = AccountRoster::default();
        roster.upsert(stored("1", "alice"));
        let mut bob = stored("2", "bob");
        bob.expired = true;
        roster.upsert(bob);
        roster.upsert(stored("3", "charlie"));

        let mut updated_bob = stored("2", "bob");
        updated_bob.display_name = "Robert".into();
        updated_bob.expired = false;
        roster.upsert(updated_bob.clone());

        let ids: Vec<&str> = roster.accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3"]);
        assert_eq!(roster.accounts[1], updated_bob);
    }

    #[test]
    fn next_after_removal_picks_next_then_previous_then_none() {
        let mut roster = AccountRoster::default();
        roster.upsert(stored("1", "alice"));
        roster.upsert(stored("2", "bob"));
        roster.upsert(stored("3", "charlie"));

        let (idx, _) = roster.remove("1").unwrap();
        assert_eq!(
            roster.next_after_removal(idx).map(|a| a.id.as_str()),
            Some("2")
        );

        let (idx, _) = roster.remove("3").unwrap();
        assert_eq!(
            roster.next_after_removal(idx).map(|a| a.id.as_str()),
            Some("2")
        );

        let (idx, _) = roster.remove("2").unwrap();
        assert!(roster.next_after_removal(idx).is_none());
    }
}
