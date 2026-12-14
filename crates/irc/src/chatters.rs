use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

pub const CHATTER_STORE_CAP: usize = 4096;
pub const CHATTER_COMPLETION_MAX: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chatter {
    pub flags: peepochat_model::MessageFlags,
    pub user_id: Option<String>,
    pub login: String,
    pub display_name: String,
    pub color: Option<String>,
    pub last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatterSighting<'a> {
    pub flags: peepochat_model::MessageFlags,
    pub user_id: Option<&'a str>,
    pub login: &'a str,
    pub display_name: &'a str,
    pub color: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct ChatterIndex {
    cap: usize,
    entries: Vec<Option<Chatter>>,
    free_slots: Vec<usize>,
    by_login: HashMap<String, usize>,
    by_user_id: HashMap<String, usize>,
    order: BTreeMap<i64, usize>,
    next_live_seq: i64,
    next_historical_seq: i64,
}

impl Default for ChatterIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatterIndex {
    pub fn new() -> Self {
        Self::with_cap(CHATTER_STORE_CAP)
    }

    pub fn with_cap(cap: usize) -> Self {
        Self {
            cap,
            entries: Vec::new(),
            free_slots: Vec::new(),
            by_login: HashMap::new(),
            by_user_id: HashMap::new(),
            order: BTreeMap::new(),
            next_live_seq: 0,
            next_historical_seq: -1,
        }
    }

    pub fn len(&self) -> usize {
        self.by_login.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_login.is_empty()
    }

    pub fn get(&self, login: &str) -> Option<&Chatter> {
        let normalized = normalize_query_cow(login);
        if normalized.is_empty() {
            return None;
        }
        let &slot = self.by_login.get(normalized.as_ref())?;
        self.entries[slot].as_ref()
    }

    fn alloc_slot(&mut self, chatter: Chatter) -> usize {
        if let Some(slot) = self.free_slots.pop() {
            self.entries[slot] = Some(chatter);
            slot
        } else {
            let slot = self.entries.len();
            self.entries.push(Some(chatter));
            slot
        }
    }

    pub fn note(&mut self, sighting: ChatterSighting<'_>) {
        if self.cap == 0 {
            return;
        }

        let login = normalize_query_cow(sighting.login);
        if login.is_empty() {
            return;
        }

        let display_name_str = normalize_display_name_str(sighting.display_name, &login);
        let user_id_str = normalize_optional_str_ref(sighting.user_id);
        let color_str = normalize_optional_str_ref(sighting.color);

        if let Some(uid) = user_id_str
            && let Some(&prev_slot) = self.by_user_id.get(uid)
            && self.entries[prev_slot]
                .as_ref()
                .is_some_and(|chatter| chatter.login != login.as_ref())
        {
            self.remove_slot(prev_slot);
        }

        let seq = self.next_live_seq;
        self.next_live_seq += 1;

        if let Some(&slot) = self.by_login.get(login.as_ref()) {
            let existing = self.entries[slot]
                .as_mut()
                .expect("indexed slot must be occupied");
            self.order.remove(&existing.last_seen);
            existing.last_seen = seq;
            existing.flags = sighting.flags;
            if existing.display_name != display_name_str {
                existing.display_name.clear();
                existing.display_name.push_str(display_name_str);
            }

            if let Some(new_uid) = user_id_str
                && existing.user_id.as_deref() != Some(new_uid)
            {
                if let Some(ref prev_uid) = existing.user_id
                    && self.by_user_id.get(prev_uid).copied() == Some(slot)
                {
                    self.by_user_id.remove(prev_uid);
                }
                existing.user_id = Some(new_uid.to_owned());
                self.by_user_id.insert(new_uid.to_owned(), slot);
            }

            if let Some(new_color) = color_str
                && existing.color.as_deref() != Some(new_color)
            {
                existing.color = Some(new_color.to_owned());
            }

            self.order.insert(seq, slot);
        } else {
            let display_name = display_name_str.to_owned();
            let login_owned = login.into_owned();
            let user_id = user_id_str.map(str::to_owned);
            let slot = self.alloc_slot(Chatter {
                user_id: user_id.clone(),
                login: login_owned.clone(),
                display_name,
                color: color_str.map(str::to_owned),
                flags: sighting.flags,
                last_seen: seq,
            });
            if let Some(uid) = user_id {
                self.by_user_id.insert(uid, slot);
            }
            self.order.insert(seq, slot);
            self.by_login.insert(login_owned, slot);
            self.evict_excess();
        }
    }

    pub fn note_historical<'a>(
        &mut self,
        sightings: impl IntoIterator<Item = ChatterSighting<'a>>,
    ) {
        if self.cap == 0 || self.by_login.len() >= self.cap {
            return;
        }

        let mut normalized = Vec::new();
        for sighting in sightings {
            let login = normalize_query(sighting.login);
            if login.is_empty() {
                continue;
            }
            let display_name = normalize_display_name(sighting.display_name, &login);
            let user_id = normalize_optional_str(sighting.user_id);
            let color = normalize_optional_str(sighting.color);
            normalized.push(Chatter {
                login,
                display_name,
                user_id,
                color,
                flags: sighting.flags,
                last_seen: 0,
            });
        }

        let mut deduped: Vec<Chatter> = Vec::new();
        let mut seen_idx: HashMap<String, usize> = HashMap::new();
        for chatter in normalized.into_iter().rev() {
            if let Some(&idx) = seen_idx.get(&chatter.login) {
                let entry = &mut deduped[idx];
                if entry.user_id.is_none() {
                    entry.user_id = chatter.user_id;
                }
                if entry.color.is_none() {
                    entry.color = chatter.color;
                }
            } else {
                let idx = deduped.len();
                seen_idx.insert(chatter.login.clone(), idx);
                deduped.push(chatter);
            }
        }

        for mut chatter in deduped {
            if self.by_login.len() >= self.cap {
                break;
            }
            if self.by_login.contains_key(&chatter.login) {
                continue;
            }
            if let Some(ref uid) = chatter.user_id
                && self.by_user_id.contains_key(uid)
            {
                continue;
            }

            let seq = self.next_historical_seq;
            self.next_historical_seq -= 1;

            let login_key = chatter.login.clone();
            let uid_key = chatter.user_id.clone();
            chatter.last_seen = seq;
            let slot = self.alloc_slot(chatter);

            if let Some(uid) = uid_key {
                self.by_user_id.insert(uid, slot);
            }
            self.order.insert(seq, slot);
            self.by_login.insert(login_key, slot);
        }
    }

    pub fn recent(&self) -> Vec<&Chatter> {
        self.recent_matching("").collect()
    }

    pub fn recent_matching(&self, query: &str) -> impl Iterator<Item = &Chatter> {
        let normalized = normalize_query(query);
        self.order
            .values()
            .rev()
            .filter_map(|&slot| self.entries[slot].as_ref())
            .filter(move |chatter| matches_prefix(chatter, &normalized))
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
        is_excluded: impl Fn(&Chatter) -> bool,
    ) -> Vec<Chatter> {
        if limit == 0 || self.by_login.is_empty() {
            return Vec::new();
        }

        let normalized = normalize_query_cow(query);
        let mut results = Vec::with_capacity(limit.min(self.by_login.len()));
        let mut exact_slot = None;

        if !normalized.is_empty()
            && let Some(&slot) = self.by_login.get(normalized.as_ref())
            && let Some(exact) = self.entries[slot].as_ref()
            && !is_excluded(exact)
        {
            exact_slot = Some(slot);
            results.push(exact.clone());
            if results.len() == limit {
                return results;
            }
        }

        for &slot in self.order.values().rev() {
            if exact_slot == Some(slot) {
                continue;
            }
            let Some(chatter) = self.entries[slot].as_ref() else {
                continue;
            };
            if !normalized.is_empty() && chatter.login == normalized.as_ref() {
                continue;
            }
            if is_excluded(chatter) {
                continue;
            }
            if matches_prefix(chatter, &normalized) {
                results.push(chatter.clone());
                if results.len() == limit {
                    break;
                }
            }
        }

        results
    }

    fn remove_slot(&mut self, slot: usize) {
        if let Some(removed) = self.entries[slot].take() {
            self.free_slots.push(slot);
            self.order.remove(&removed.last_seen);
            if self.by_login.get(&removed.login).copied() == Some(slot) {
                self.by_login.remove(&removed.login);
            }
            if let Some(ref uid) = removed.user_id
                && self.by_user_id.get(uid).copied() == Some(slot)
            {
                self.by_user_id.remove(uid);
            }
        }
    }

    fn evict_excess(&mut self) {
        while self.by_login.len() > self.cap {
            let Some((_, oldest_slot)) = self.order.pop_first() else {
                break;
            };
            if let Some(removed) = self.entries[oldest_slot].take() {
                self.free_slots.push(oldest_slot);
                if self.by_login.get(&removed.login).copied() == Some(oldest_slot) {
                    self.by_login.remove(&removed.login);
                }
                if let Some(ref uid) = removed.user_id
                    && self.by_user_id.get(uid).copied() == Some(oldest_slot)
                {
                    self.by_user_id.remove(uid);
                }
            }
        }
    }
}

pub fn mention_token(chatter: &Chatter) -> &str {
    let matches_login = if chatter.display_name.is_ascii() {
        chatter.display_name.eq_ignore_ascii_case(&chatter.login)
    } else {
        chatter.display_name.to_lowercase() == chatter.login
    };
    if matches_login {
        &chatter.display_name
    } else {
        &chatter.login
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatterSuggestion {
    pub login: String,
    pub display_name: String,
    pub color: Option<String>,
    pub nickname: Option<String>,
    pub mention: String,
}

impl ChatterSuggestion {
    pub fn from_chatter(chatter: &Chatter, nickname: Option<&str>) -> Self {
        let cleaned_nickname = normalize_optional_str(nickname);
        let mention = cleaned_nickname
            .clone()
            .unwrap_or_else(|| mention_token(chatter).to_owned());

        Self {
            login: chatter.login.clone(),
            display_name: chatter.display_name.clone(),
            color: chatter.color.clone(),
            nickname: cleaned_nickname,
            mention,
        }
    }

    pub fn mention_value(&self) -> String {
        format!("@{}", self.mention)
    }
}

pub fn find_nickname_matches(
    index: &ChatterIndex,
    query: &str,
    nicknames: &HashMap<String, String>,
    is_excluded: impl Fn(&Chatter) -> bool,
) -> Vec<Chatter> {
    if nicknames.is_empty() || index.is_empty() {
        return Vec::new();
    }

    let normalized = normalize_query(query);
    let mut matches: Vec<(&Chatter, String)> = Vec::new();

    for (login, nickname) in nicknames {
        let trimmed_nick = nickname.trim();
        if trimmed_nick.is_empty() {
            continue;
        }
        let Some(&slot) = index.by_login.get(login) else {
            continue;
        };
        let Some(chatter) = index.entries[slot].as_ref() else {
            continue;
        };
        if is_excluded(chatter) {
            continue;
        }
        let nick_lower = trimmed_nick.to_lowercase();
        if normalized.is_empty() || nick_lower.starts_with(&normalized) {
            matches.push((chatter, nick_lower));
        }
    }

    matches.sort_by(|(left, left_nick), (right, right_nick)| {
        let left_exact = !normalized.is_empty() && left_nick == &normalized;
        let right_exact = !normalized.is_empty() && right_nick == &normalized;
        right_exact
            .cmp(&left_exact)
            .then_with(|| right.last_seen.cmp(&left.last_seen))
            .then_with(|| left_nick.cmp(right_nick))
            .then_with(|| left.login.cmp(&right.login))
    });

    matches
        .into_iter()
        .map(|(chatter, _)| chatter.clone())
        .collect()
}

pub fn chatter_suggestions(
    index: &ChatterIndex,
    query: &str,
    nicknames: &HashMap<String, String>,
    is_excluded: impl Fn(&Chatter) -> bool,
    limit: usize,
) -> Vec<ChatterSuggestion> {
    if limit == 0 || index.is_empty() {
        return Vec::new();
    }

    let nickname_matches = find_nickname_matches(index, query, nicknames, &is_excluded);
    let mut suggestions = Vec::with_capacity(limit.min(index.len()));
    let mut seen_logins = HashSet::new();

    for chatter in nickname_matches.into_iter().take(limit) {
        let nickname = nicknames.get(&chatter.login).map(String::as_str);
        seen_logins.insert(chatter.login.clone());
        suggestions.push(ChatterSuggestion::from_chatter(&chatter, nickname));
    }

    if suggestions.len() < limit {
        let remaining = limit - suggestions.len();
        let search_matches = index.search(query, remaining, |chatter| {
            seen_logins.contains(&chatter.login) || is_excluded(chatter)
        });
        for chatter in search_matches {
            let nickname = nicknames.get(&chatter.login).map(String::as_str);
            suggestions.push(ChatterSuggestion::from_chatter(&chatter, nickname));
        }
    }

    suggestions
}

fn matches_prefix(chatter: &Chatter, normalized: &str) -> bool {
    if normalized.is_empty() || chatter.login.starts_with(normalized) {
        return true;
    }
    if chatter.display_name.is_ascii() && normalized.is_ascii() {
        chatter.display_name.len() >= normalized.len()
            && chatter.display_name.as_bytes()[..normalized.len()]
                .eq_ignore_ascii_case(normalized.as_bytes())
    } else {
        chatter.display_name.to_lowercase().starts_with(normalized)
    }
}

fn normalize_query_cow(input: &str) -> Cow<'_, str> {
    let trimmed = input.trim();
    let stripped = trimmed.strip_prefix('@').unwrap_or(trimmed);
    if stripped
        .bytes()
        .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
    {
        Cow::Borrowed(stripped)
    } else {
        Cow::Owned(stripped.to_lowercase())
    }
}

fn normalize_query(input: &str) -> String {
    normalize_query_cow(input).into_owned()
}

fn normalize_display_name_str<'a>(display_name: &'a str, normalized_login: &'a str) -> &'a str {
    let trimmed = display_name.trim();
    if trimmed.is_empty() {
        normalized_login
    } else {
        trimmed
    }
}

fn normalize_display_name(display_name: &str, normalized_login: &str) -> String {
    normalize_display_name_str(display_name, normalized_login).to_owned()
}

fn normalize_optional_str_ref(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn normalize_optional_str(value: Option<&str>) -> Option<String> {
    normalize_optional_str_ref(value).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use pretty_assertions::assert_eq;

    use super::{
        CHATTER_COMPLETION_MAX, CHATTER_STORE_CAP, Chatter, ChatterIndex, ChatterSighting,
        ChatterSuggestion, chatter_suggestions, find_nickname_matches, mention_token,
    };

    fn sighting<'a>(
        login: &'a str,
        display_name: &'a str,
        user_id: Option<&'a str>,
        color: Option<&'a str>,
    ) -> ChatterSighting<'a> {
        ChatterSighting {
            flags: Default::default(),
            user_id,
            login,
            display_name,
            color,
        }
    }

    fn logins<'a>(chatters: &[&'a Chatter]) -> Vec<&'a str> {
        chatters.iter().map(|c| c.login.as_str()).collect()
    }

    fn owned_logins(chatters: &[Chatter]) -> Vec<&str> {
        chatters.iter().map(|c| c.login.as_str()).collect()
    }

    #[test]
    fn default_and_constants() {
        assert_eq!(CHATTER_STORE_CAP, 4096);
        assert_eq!(CHATTER_COMPLETION_MAX, 25);

        let mut index = ChatterIndex::default();
        assert!(index.is_empty());
        assert_eq!(index.len(), 0);
        index.note(sighting("Alice", "Alice", Some("1"), Some("#FF0000")));
        assert_eq!(index.len(), 1);
        assert!(!index.is_empty());
    }

    #[test]
    fn normalizes_login_display_name_and_ignores_empty() {
        let mut index = ChatterIndex::new();
        index.note(sighting("", "NoOne", Some("1"), None));
        index.note(sighting("   ", "NoOne", Some("2"), None));
        index.note(sighting("@", "NoOne", Some("3"), None));
        assert!(index.is_empty());

        index.note(sighting("  @FoRsEn  ", "", None, None));
        let chatter = index.get("FORSEN").unwrap();
        assert_eq!(chatter.login, "forsen");
        assert_eq!(chatter.display_name, "forsen");
        assert_eq!(index.get("@forsen"), Some(chatter));
        assert_eq!(index.get("  "), None);
    }

    #[test]
    fn recency_ordering_updates_and_bumps() {
        let mut index = ChatterIndex::new();
        index.note(sighting("alice", "Alice", Some("1"), Some("#111111")));
        index.note(sighting("bob", "Bob", Some("2"), Some("#222222")));
        index.note(sighting("charlie", "Charlie", Some("3"), Some("#333333")));

        assert_eq!(logins(&index.recent()), vec!["charlie", "bob", "alice"]);

        index.note(sighting("ALICE", "AliceRenamedDisplay", None, None));
        assert_eq!(logins(&index.recent()), vec!["alice", "charlie", "bob"]);

        let alice = index.get("alice").unwrap();
        assert_eq!(alice.display_name, "AliceRenamedDisplay");
        assert_eq!(alice.user_id.as_deref(), Some("1"));
        assert_eq!(alice.color.as_deref(), Some("#111111"));
        assert!(alice.last_seen > index.get("charlie").unwrap().last_seen);
    }

    #[test]
    fn color_retention_and_overwrite() {
        let mut index = ChatterIndex::new();
        index.note(sighting("alice", "Alice", None, Some("#AA0000")));
        assert_eq!(
            index.get("alice").unwrap().color.as_deref(),
            Some("#AA0000")
        );

        index.note(sighting("alice", "Alice", None, None));
        assert_eq!(
            index.get("alice").unwrap().color.as_deref(),
            Some("#AA0000")
        );

        index.note(sighting("alice", "Alice", None, Some("")));
        assert_eq!(
            index.get("alice").unwrap().color.as_deref(),
            Some("#AA0000")
        );

        index.note(sighting("alice", "Alice", None, Some("   ")));
        assert_eq!(
            index.get("alice").unwrap().color.as_deref(),
            Some("#AA0000")
        );

        index.note(sighting("alice", "Alice", None, Some("#00BB00")));
        assert_eq!(
            index.get("alice").unwrap().color.as_deref(),
            Some("#00BB00")
        );
    }

    #[test]
    fn rename_via_user_id_removes_old_login_and_keeps_index_consistent() {
        let mut index = ChatterIndex::new();
        index.note(sighting("oldname", "OldName", Some("42"), Some("#123456")));
        index.note(sighting("other", "Other", Some("99"), None));
        assert_eq!(index.len(), 2);

        index.note(sighting("newname", "NewName", Some("42"), Some("#654321")));
        assert_eq!(index.len(), 2);
        assert_eq!(index.get("oldname"), None);
        assert_eq!(logins(&index.recent()), vec!["newname", "other"]);

        let renamed = index.get("newname").unwrap();
        assert_eq!(renamed.user_id.as_deref(), Some("42"));
        assert_eq!(renamed.color.as_deref(), Some("#654321"));

        index.note(sighting("thirdname", "ThirdName", Some("42"), None));
        assert_eq!(index.len(), 2);
        assert_eq!(index.get("newname"), None);
        assert_eq!(logins(&index.recent()), vec!["thirdname", "other"]);
    }

    #[test]
    fn historical_ordering_deduplication_and_non_bumping() {
        let mut index = ChatterIndex::new();
        index.note(sighting(
            "live_user",
            "LiveUser",
            Some("1"),
            Some("#FFFFFF"),
        ));
        let live_snapshot = index.get("live_user").unwrap().clone();

        index.note_historical([
            sighting("oldest", "Oldest", Some("10"), Some("#101010")),
            sighting("middle", "Middle", Some("20"), Some("#202020")),
            sighting("live_user", "StaleLiveDisplay", Some("1"), Some("#000000")),
            sighting("oldest", "OldestNewer", None, None),
            sighting("newest_hist", "NewestHist", Some("30"), Some("#303030")),
        ]);

        assert_eq!(
            logins(&index.recent()),
            vec!["live_user", "newest_hist", "oldest", "middle"]
        );

        assert_eq!(index.get("live_user").unwrap(), &live_snapshot);

        let oldest = index.get("oldest").unwrap();
        assert_eq!(oldest.display_name, "OldestNewer");
        assert_eq!(oldest.user_id.as_deref(), Some("10"));
        assert_eq!(oldest.color.as_deref(), Some("#101010"));

        assert!(
            index.get("live_user").unwrap().last_seen > index.get("newest_hist").unwrap().last_seen
        );
        assert!(
            index.get("newest_hist").unwrap().last_seen > index.get("oldest").unwrap().last_seen
        );
        assert!(index.get("oldest").unwrap().last_seen > index.get("middle").unwrap().last_seen);

        index.note_historical([
            sighting("even_older_1", "EvenOlder1", None, None),
            sighting("even_older_2", "EvenOlder2", None, None),
        ]);
        assert_eq!(
            logins(&index.recent()),
            vec![
                "live_user",
                "newest_hist",
                "oldest",
                "middle",
                "even_older_2",
                "even_older_1",
            ]
        );
    }

    #[test]
    fn historical_does_not_resurrect_renamed_user_id() {
        let mut index = ChatterIndex::new();
        index.note(sighting("new_login", "NewLogin", Some("42"), None));

        index.note_historical([
            sighting("old_login", "OldLogin", Some("42"), Some("#111111")),
            sighting("other", "Other", Some("43"), None),
        ]);

        assert_eq!(index.get("old_login"), None);
        assert_eq!(logins(&index.recent()), vec!["new_login", "other"]);
    }

    #[test]
    fn cap_eviction_live_and_historical() {
        let mut index = ChatterIndex::with_cap(3);
        index.note(sighting("a", "A", Some("1"), None));
        index.note(sighting("b", "B", Some("2"), None));
        index.note(sighting("c", "C", Some("3"), None));
        assert_eq!(index.len(), 3);

        index.note(sighting("d", "D", Some("4"), None));
        assert_eq!(index.len(), 3);
        assert_eq!(index.get("a"), None);
        assert_eq!(logins(&index.recent()), vec!["d", "c", "b"]);

        index.note_historical([
            sighting("h1", "H1", None, None),
            sighting("h2", "H2", None, None),
        ]);
        assert_eq!(index.len(), 3);
        assert_eq!(logins(&index.recent()), vec!["d", "c", "b"]);

        let mut partial = ChatterIndex::with_cap(3);
        partial.note(sighting("live1", "Live1", None, None));
        partial.note_historical([
            sighting("h1", "H1", None, None),
            sighting("h2", "H2", None, None),
            sighting("h3", "H3", None, None),
            sighting("h4", "H4", None, None),
        ]);
        assert_eq!(partial.len(), 3);
        assert_eq!(logins(&partial.recent()), vec!["live1", "h4", "h3"]);

        partial.note(sighting("live2", "Live2", None, None));
        assert_eq!(partial.len(), 3);
        assert_eq!(logins(&partial.recent()), vec!["live2", "live1", "h4"]);
    }

    #[test]
    fn zero_cap_stores_nothing() {
        let mut index = ChatterIndex::with_cap(0);
        index.note(sighting("alice", "Alice", Some("1"), None));
        index.note_historical([sighting("bob", "Bob", Some("2"), None)]);
        assert!(index.is_empty());
        assert_eq!(index.recent().len(), 0);
        assert_eq!(index.search("", 10, |_| false).len(), 0);
    }

    #[test]
    fn evicted_user_id_can_be_readded_cleanly() {
        let mut index = ChatterIndex::with_cap(2);
        index.note(sighting("first", "First", Some("1"), None));
        index.note(sighting("second", "Second", Some("2"), None));
        index.note(sighting("third", "Third", Some("3"), None));
        assert_eq!(index.get("first"), None);

        index.note(sighting("first_reborn", "FirstReborn", Some("1"), None));
        assert_eq!(index.len(), 2);
        assert_eq!(logins(&index.recent()), vec!["first_reborn", "third"]);
    }

    #[test]
    fn search_matches_login_and_display_name_with_exact_priority_exclusion_and_limit() {
        let mut index = ChatterIndex::new();
        index.note(sighting("al", "Al", None, None));
        index.note(sighting("alice", "Alice", None, None));
        index.note(sighting("albert", "Albert", None, None));
        index.note(sighting("korean_user", "알렉스", None, None));
        index.note(sighting("bob", "Alphonse", None, None));
        index.note(sighting("charlie", "Charlie", None, None));

        let matches = index.search("al", 10, |_| false);
        assert_eq!(owned_logins(&matches), vec!["al", "bob", "albert", "alice"]);

        let at_matches = index.search("  @AL  ", 10, |_| false);
        assert_eq!(
            owned_logins(&at_matches),
            vec!["al", "bob", "albert", "alice"]
        );

        let excluded = index.search("al", 10, |c| c.login == "al" || c.login == "albert");
        assert_eq!(owned_logins(&excluded), vec!["bob", "alice"]);

        let limited = index.search("al", 2, |_| false);
        assert_eq!(owned_logins(&limited), vec!["al", "bob"]);

        assert!(index.search("al", 0, |_| false).is_empty());

        let cjk_matches = index.search("알", 10, |_| false);
        assert_eq!(owned_logins(&cjk_matches), vec!["korean_user"]);

        let empty_query = index.search(" @ ", 3, |_| false);
        assert_eq!(
            owned_logins(&empty_query),
            vec!["charlie", "bob", "korean_user"]
        );
    }

    #[test]
    fn mention_token_handles_case_and_cjk_display_names() {
        let ascii = Chatter {
            user_id: None,
            login: "forsen".to_owned(),
            display_name: "Forsen".to_owned(),
            color: None,
            flags: Default::default(),
            last_seen: 1,
        };
        assert_eq!(mention_token(&ascii), "Forsen");

        let cjk = Chatter {
            user_id: None,
            login: "faker".to_owned(),
            display_name: "페이커".to_owned(),
            color: None,
            flags: Default::default(),
            last_seen: 2,
        };
        assert_eq!(mention_token(&cjk), "faker");

        let jp = Chatter {
            user_id: None,
            login: "kato_junichi0817".to_owned(),
            display_name: "加藤純一です".to_owned(),
            color: None,
            flags: Default::default(),
            last_seen: 3,
        };
        assert_eq!(mention_token(&jp), "kato_junichi0817");
    }

    #[test]
    fn suggestion_from_chatter_uses_nickname_or_mention_token() {
        let cjk = Chatter {
            user_id: Some("1".to_owned()),
            login: "faker".to_owned(),
            display_name: "페이커".to_owned(),
            color: Some("#FF0000".to_owned()),
            flags: Default::default(),
            last_seen: 1,
        };

        let without_nick = ChatterSuggestion::from_chatter(&cjk, None);
        assert_eq!(
            without_nick,
            ChatterSuggestion {
                login: "faker".to_owned(),
                display_name: "페이커".to_owned(),
                color: Some("#FF0000".to_owned()),
                nickname: None,
                mention: "faker".to_owned(),
            }
        );
        assert_eq!(without_nick.mention_value(), "@faker");

        let with_nick = ChatterSuggestion::from_chatter(&cjk, Some("Goat"));
        assert_eq!(
            with_nick,
            ChatterSuggestion {
                login: "faker".to_owned(),
                display_name: "페이커".to_owned(),
                color: Some("#FF0000".to_owned()),
                nickname: Some("Goat".to_owned()),
                mention: "Goat".to_owned(),
            }
        );
        assert_eq!(with_nick.mention_value(), "@Goat");
    }

    #[test]
    fn nickname_matches_and_merged_suggestions_deduplicate_and_order_correctly() {
        let mut index = ChatterIndex::new();
        index.note(sighting("user1", "User1", Some("1"), Some("#111111")));
        index.note(sighting(
            "best_login",
            "BestLogin",
            Some("2"),
            Some("#222222"),
        ));
        index.note(sighting("user2", "User2", Some("3"), Some("#333333")));
        index.note(sighting(
            "bestfriend",
            "BestFriend",
            Some("4"),
            Some("#444444"),
        ));
        index.note(sighting("excluded_user", "ExcludedUser", Some("5"), None));

        let nicknames = HashMap::from([
            ("user1".to_owned(), "best".to_owned()),
            ("user2".to_owned(), "Bestie".to_owned()),
            ("best_login".to_owned(), "Buddy".to_owned()),
            ("excluded_user".to_owned(), "best".to_owned()),
            ("not_in_index".to_owned(), "best".to_owned()),
        ]);

        let nick_matches =
            find_nickname_matches(&index, "@BEST", &nicknames, |c| c.login == "excluded_user");
        assert_eq!(owned_logins(&nick_matches), vec!["user1", "user2"]);

        let all_nick_matches =
            find_nickname_matches(&index, "", &nicknames, |c| c.login == "excluded_user");
        assert_eq!(
            owned_logins(&all_nick_matches),
            vec!["user2", "best_login", "user1"]
        );

        let suggestions = chatter_suggestions(
            &index,
            "best",
            &nicknames,
            |c| c.login == "excluded_user",
            10,
        );
        assert_eq!(
            suggestions
                .iter()
                .map(|s| (s.login.as_str(), s.mention.as_str(), s.nickname.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("user1", "best", Some("best")),
                ("user2", "Bestie", Some("Bestie")),
                ("bestfriend", "BestFriend", None),
                ("best_login", "Buddy", Some("Buddy")),
            ]
        );

        let limited = chatter_suggestions(
            &index,
            "best",
            &nicknames,
            |c| c.login == "excluded_user",
            3,
        );
        assert_eq!(
            limited.iter().map(|s| s.login.as_str()).collect::<Vec<_>>(),
            vec!["user1", "user2", "bestfriend"]
        );

        let dedup_same_user = chatter_suggestions(
            &index,
            "b",
            &HashMap::from([("bestfriend".to_owned(), "Bestie".to_owned())]),
            |_| false,
            10,
        );
        assert_eq!(
            dedup_same_user
                .iter()
                .map(|s| s.login.as_str())
                .collect::<Vec<_>>(),
            vec!["bestfriend", "best_login"]
        );
        assert_eq!(dedup_same_user[0].mention_value(), "@Bestie");

        assert!(chatter_suggestions(&index, "best", &nicknames, |_| false, 0).is_empty());
    }

    #[test]
    fn reuses_slots_under_eviction_churn() {
        let mut index = ChatterIndex::with_cap(4);
        for i in 0..40 {
            let login = format!("user_{i}");
            let uid = format!("id_{i}");
            index.note(ChatterSighting {
                user_id: Some(&uid),
                login: &login,
                display_name: &login,
                color: Some("#FF0000"),
                flags: Default::default(),
            });
        }

        assert_eq!(index.len(), 4);
        assert!(index.entries.len() <= 5);
        assert_eq!(index.by_login.len(), 4);
        assert_eq!(index.by_user_id.len(), 4);
        assert_eq!(index.order.len(), 4);
        assert!(index.get("user_39").is_some());
        assert!(index.get("user_0").is_none());
    }
}
