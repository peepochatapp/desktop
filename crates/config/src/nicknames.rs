use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::NicknameEntry;

pub const NICKNAME_MAX_LENGTH: usize = 25;

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub fn is_valid_nickname(value: &str) -> bool {
    !value.is_empty() && value.len() <= NICKNAME_MAX_LENGTH && value.bytes().all(is_word_byte)
}

pub fn is_valid_twitch_login(value: &str) -> bool {
    (3..=NICKNAME_MAX_LENGTH).contains(&value.len()) && value.bytes().all(is_word_byte)
}

pub fn find_nickname_by_login<'a>(
    entries: &'a [NicknameEntry],
    login: Option<&str>,
) -> Option<&'a str> {
    if entries.is_empty() {
        return None;
    }
    let trimmed = login?.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.is_ascii() {
        let query_bytes = trimmed.as_bytes();
        return entries
            .iter()
            .find(|entry| {
                let entry_bytes = entry.login.as_bytes();
                entry_bytes.len() == query_bytes.len()
                    && entry_bytes
                        .iter()
                        .zip(query_bytes.iter())
                        .all(|(&e, &q)| e == q.to_ascii_lowercase())
            })
            .map(|entry| entry.nickname.as_str());
    }

    let normalized = trimmed.to_lowercase();
    entries
        .iter()
        .find(|entry| entry.login == normalized)
        .map(|entry| entry.nickname.as_str())
}

pub fn create_nickname_by_login_map(entries: &[NicknameEntry]) -> IndexMap<String, String> {
    let mut map = IndexMap::new();
    for entry in entries {
        let login = entry.login.trim().to_lowercase();
        if !login.is_empty() {
            map.insert(login, entry.nickname.clone());
        }
    }
    map
}

pub fn create_nickname_mention_map(entries: &[NicknameEntry]) -> IndexMap<String, String> {
    let mut map = IndexMap::new();
    for entry in entries {
        let nickname = entry.nickname.to_lowercase();
        if !nickname.is_empty() {
            map.insert(nickname, entry.login.to_lowercase());
        }
    }
    map
}

pub fn apply_nickname_mentions(text: &str, mentions: &IndexMap<String, String>) -> String {
    if text.is_empty() || mentions.is_empty() {
        return text.to_string();
    }

    let bytes = text.as_bytes();
    let mut result = String::new();
    let mut last_index = 0;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }

        let name_start = i + 1;
        let mut name_end = name_start;
        while name_end < bytes.len() && is_word_byte(bytes[name_end]) {
            name_end += 1;
        }

        if name_end == name_start {
            i += 1;
            continue;
        }

        let start = i;
        i = name_end;

        if start > 0 && is_word_byte(bytes[start - 1]) {
            continue;
        }

        if name_end < bytes.len() && is_word_byte(bytes[name_end]) {
            continue;
        }

        let token = &text[name_start..name_end];
        let Some(login) = mentions.get(&token.to_lowercase()) else {
            continue;
        };

        result.push_str(&text[last_index..start]);
        result.push('@');
        result.push_str(login);
        last_index = name_end;
    }

    if last_index == 0 {
        return text.to_string();
    }

    result.push_str(&text[last_index..]);
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NicknameSubscriptionId(u64);

type NicknameListener = Arc<dyn Fn() + Send + Sync>;

pub struct NicknameStore {
    nicknames: IndexMap<String, String>,
    listeners_by_login: HashMap<String, Vec<(NicknameSubscriptionId, NicknameListener)>>,
    next_id: u64,
}

impl Default for NicknameStore {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl NicknameStore {
    pub fn new(initial_entries: &[NicknameEntry]) -> Self {
        Self {
            nicknames: create_nickname_by_login_map(initial_entries),
            listeners_by_login: HashMap::new(),
            next_id: 1,
        }
    }

    pub fn get_nickname(&self, login: Option<&str>) -> Option<&str> {
        if self.nicknames.is_empty() {
            return None;
        }
        let normalized = Self::normalize_cow(login?);
        if normalized.is_empty() {
            return None;
        }
        self.nicknames.get(normalized.as_ref()).map(String::as_str)
    }

    pub fn subscribe(
        &mut self,
        login: Option<&str>,
        listener: impl Fn() + Send + Sync + 'static,
    ) -> Option<NicknameSubscriptionId> {
        let normalized = Self::normalize(login);
        if normalized.is_empty() {
            return None;
        }

        let id = NicknameSubscriptionId(self.next_id);
        self.next_id += 1;
        self.listeners_by_login
            .entry(normalized)
            .or_default()
            .push((id, Arc::new(listener)));
        Some(id)
    }

    pub fn unsubscribe(&mut self, id: NicknameSubscriptionId) {
        self.listeners_by_login.retain(|_, listeners| {
            listeners.retain(|(listener_id, _)| *listener_id != id);
            !listeners.is_empty()
        });
    }

    pub fn set_entries(&mut self, entries: &[NicknameEntry]) {
        let next = create_nickname_by_login_map(entries);
        let mut changed_logins = Vec::new();

        for (login, value) in &next {
            if self.nicknames.get(login) != Some(value) {
                changed_logins.push(login.clone());
            }
        }
        for login in self.nicknames.keys() {
            if !next.contains_key(login) {
                changed_logins.push(login.clone());
            }
        }

        self.nicknames = next;

        for login in changed_logins {
            let Some(listeners) = self.listeners_by_login.get(&login) else {
                continue;
            };
            let snapshot: Vec<NicknameListener> = listeners
                .iter()
                .map(|(_, listener)| Arc::clone(listener))
                .collect();
            for listener in snapshot {
                listener();
            }
        }
    }

    fn normalize(login: Option<&str>) -> String {
        match login {
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        }
    }

    fn normalize_cow(value: &str) -> Cow<'_, str> {
        let trimmed = value.trim();
        if trimmed.is_ascii() && !trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Borrowed(trimmed)
        } else {
            Cow::Owned(trimmed.to_lowercase())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;

    use crate::NicknameEntry;

    use super::{
        NicknameStore, apply_nickname_mentions, create_nickname_by_login_map,
        create_nickname_mention_map, find_nickname_by_login, is_valid_nickname,
        is_valid_twitch_login,
    };

    fn entry(login: &str, nickname: &str) -> NicknameEntry {
        NicknameEntry {
            login: login.to_string(),
            nickname: nickname.to_string(),
        }
    }

    #[test]
    fn validates_nicknames() {
        let max_valid = "a".repeat(25);
        let too_long = "a".repeat(26);
        let cases = [
            ("a", true),
            ("Cat_123", true),
            (max_valid.as_str(), true),
            ("", false),
            (too_long.as_str(), false),
            ("has space", false),
            ("dash-name", false),
            ("@cat", false),
            ("café", false),
        ];
        for (value, expected) in cases {
            assert_eq!(is_valid_nickname(value), expected, "nickname={value:?}");
        }
    }

    #[test]
    fn validates_twitch_logins() {
        let max_valid = "a".repeat(25);
        let too_long = "a".repeat(26);
        let cases = [
            ("abc", true),
            ("Some_User_1", true),
            (max_valid.as_str(), true),
            ("ab", false),
            (too_long.as_str(), false),
            ("bad-login", false),
            (" abc", false),
        ];
        for (value, expected) in cases {
            assert_eq!(is_valid_twitch_login(value), expected, "login={value:?}");
        }
    }

    #[test]
    fn find_nickname_normalizes_and_handles_missing() {
        let entries = vec![entry("alice", "Cat"), entry("bob", "Dog")];
        assert_eq!(
            find_nickname_by_login(&entries, Some("  ALICE ")),
            Some("Cat")
        );
        assert_eq!(find_nickname_by_login(&entries, Some("bob")), Some("Dog"));
        assert_eq!(find_nickname_by_login(&entries, Some("carol")), None);
        assert_eq!(find_nickname_by_login(&entries, Some("   ")), None);
        assert_eq!(find_nickname_by_login(&entries, None), None);
    }

    #[test]
    fn create_nickname_by_login_map_normalizes_keys_and_preserves_casing() {
        let map = create_nickname_by_login_map(&[entry(" Alice ", "Cat"), entry("  ", "Ignored")]);
        let items: Vec<(&str, &str)> = map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(items, vec![("alice", "Cat")]);
    }

    #[test]
    fn create_nickname_mention_map_lowercases_both() {
        let map = create_nickname_mention_map(&[entry("Alice", "Cat"), entry("bob", "")]);
        let items: Vec<(&str, &str)> = map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(items, vec![("cat", "alice")]);
    }

    #[test]
    fn apply_nickname_mentions_handles_case_punctuation_and_boundaries() {
        let mentions = create_nickname_mention_map(&[entry("alice", "Cat"), entry("bob", "dog_2")]);

        assert_eq!(
            apply_nickname_mentions("hi @CAT and @Dog_2", &mentions),
            "hi @alice and @bob"
        );
        assert_eq!(
            apply_nickname_mentions("@cat, @dog_2! (@cat)", &mentions),
            "@alice, @bob! (@alice)"
        );
        assert_eq!(
            apply_nickname_mentions("@catfish cat x@cat @cat_ me@dog_2", &mentions),
            "@catfish cat x@cat @cat_ me@dog_2"
        );
        assert_eq!(
            apply_nickname_mentions("hello @someone", &mentions),
            "hello @someone"
        );
        assert_eq!(
            apply_nickname_mentions("hello @someone", &IndexMap::new()),
            "hello @someone"
        );
        assert_eq!(apply_nickname_mentions("", &mentions), "");
        assert_eq!(
            apply_nickname_mentions("@cat @cat\n@dog_2", &mentions),
            "@alice @alice\n@bob"
        );
        assert_eq!(apply_nickname_mentions("@cat@cat", &mentions), "@alice@cat");
        assert_eq!(
            apply_nickname_mentions("café @cat!", &mentions),
            "café @alice!"
        );
    }

    #[test]
    fn nickname_store_notifies_only_changed_logins() {
        let mut store = NicknameStore::new(&[entry("alice", "Cat"), entry("bob", "Dog")]);

        let alice_calls = Arc::new(AtomicUsize::new(0));
        let bob_calls = Arc::new(AtomicUsize::new(0));
        let charlie_calls = Arc::new(AtomicUsize::new(0));

        let alice_counter = Arc::clone(&alice_calls);
        let unsub_alice = store
            .subscribe(Some("Alice"), move || {
                alice_counter.fetch_add(1, Ordering::SeqCst);
            })
            .expect("valid login");

        let bob_counter = Arc::clone(&bob_calls);
        let unsub_bob = store
            .subscribe(Some("bob"), move || {
                bob_counter.fetch_add(1, Ordering::SeqCst);
            })
            .expect("valid login");

        let charlie_counter = Arc::clone(&charlie_calls);
        let unsub_charlie = store
            .subscribe(Some("charlie"), move || {
                charlie_counter.fetch_add(1, Ordering::SeqCst);
            })
            .expect("valid login");

        assert_eq!(store.get_nickname(Some("ALICE")), Some("Cat"));
        assert_eq!(store.get_nickname(Some("charlie")), None);

        store.set_entries(&[entry("alice", "Kitten"), entry("bob", "Dog")]);

        assert_eq!(alice_calls.load(Ordering::SeqCst), 1);
        assert_eq!(bob_calls.load(Ordering::SeqCst), 0);
        assert_eq!(charlie_calls.load(Ordering::SeqCst), 0);
        assert_eq!(store.get_nickname(Some("alice")), Some("Kitten"));

        store.set_entries(&[entry("alice", "Kitten"), entry("charlie", "Bird")]);

        assert_eq!(alice_calls.load(Ordering::SeqCst), 1);
        assert_eq!(bob_calls.load(Ordering::SeqCst), 1);
        assert_eq!(charlie_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.get_nickname(Some("bob")), None);
        assert_eq!(store.get_nickname(Some("charlie")), Some("Bird"));

        store.unsubscribe(unsub_alice);
        store.unsubscribe(unsub_bob);
        store.unsubscribe(unsub_charlie);

        store.set_entries(&[]);
        assert_eq!(alice_calls.load(Ordering::SeqCst), 1);
        assert_eq!(bob_calls.load(Ordering::SeqCst), 1);
        assert_eq!(charlie_calls.load(Ordering::SeqCst), 1);
    }
}
