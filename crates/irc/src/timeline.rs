use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use peepochat_model::{
    AutomodHeldMessage, AutomodHeldStatus, Badge, ChatMessage, ClearChatEvent, ClearMessageEvent,
    SelfChatState, SuspiciousUserMessage, SystemMessage, TimelineEntry, TimelineItem, Timestamp,
    normalize_login,
};

use crate::parse::create_clear_chat_mod_action_message;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeletedMessagesBehavior {
    Remove,
    #[default]
    Strikethrough,
    ShowOnHover,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendLiveResult {
    pub added_count: usize,
    pub promoted_ids: Vec<String>,
    pub skipped_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisconnectTimelineAnchor {
    pub last_live_message_id: Option<String>,
    pub last_live_timestamp: Option<Timestamp>,
    pub disconnected_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReconnectGapResult {
    pub inserted_items: Vec<TimelineItem>,
    pub inserted_messages: Vec<Arc<ChatMessage>>,
    pub missing_messages_possible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearChatOptions {
    pub behavior: DeletedMessagesBehavior,
    pub clear_chat_when_instructed: bool,
    pub self_can_moderate: bool,
}

impl Default for ClearChatOptions {
    fn default() -> Self {
        Self {
            behavior: DeletedMessagesBehavior::Strikethrough,
            clear_chat_when_instructed: true,
            self_can_moderate: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearChatOutcome {
    pub deleted_message_ids: Vec<String>,
    pub mod_action_message: Option<SystemMessage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SenderState {
    pub color: Option<String>,
    pub badges: Vec<Badge>,
    pub display_name: Option<String>,
    pub is_broadcaster: bool,
    pub is_moderator: bool,
    pub is_subscriber: bool,
    pub is_vip: bool,
}

pub fn build_sync_channels_key(channel_logins: &[String]) -> String {
    channel_logins.join("\0")
}

pub fn self_state_from_message(message: &ChatMessage) -> SelfChatState {
    SelfChatState {
        channel: normalize_login(&message.channel),
        room_id: message.room_id.as_deref().map(str::to_owned),
        display_name: message.display_name.clone(),
        color: message.color.as_deref().map(str::to_owned),
        badges: message.badges.clone(),
        is_broadcaster: message.flags.is_broadcaster,
        is_moderator: message.flags.is_moderator,
        is_subscriber: message.flags.is_subscriber,
        is_vip: message.flags.is_vip,
    }
}

pub fn partition_timeline(timeline: &[TimelineItem]) -> (Vec<TimelineItem>, Vec<TimelineItem>) {
    let mut historical = Vec::new();
    let mut live = Vec::new();

    for entry in timeline {
        if entry.is_historical {
            historical.push(entry.clone());
        } else {
            live.push(entry.clone());
        }
    }

    (historical, live)
}

pub fn trim_timeline(mut timeline: Vec<TimelineItem>, limit: usize) -> Vec<TimelineItem> {
    if timeline.len() <= limit {
        return timeline;
    }

    let excess = timeline.len() - limit;
    timeline.drain(..excess);
    timeline
}

pub fn append_timeline_within_limit(
    mut timeline: Vec<TimelineItem>,
    items: Vec<TimelineItem>,
    limit: usize,
) -> Vec<TimelineItem> {
    if limit == 0 {
        return Vec::new();
    }

    let combined_len = timeline.len() + items.len();
    if combined_len <= limit {
        timeline.extend(items);
        return timeline;
    }

    if items.len() >= limit {
        let skip = items.len() - limit;
        return items.into_iter().skip(skip).collect();
    }

    let drop_count = combined_len - limit;
    timeline.drain(..drop_count);
    timeline.extend(items);
    timeline
}

pub fn get_timeline_message_ids(timeline: &[TimelineItem]) -> HashSet<String> {
    timeline.iter().map(|entry| entry.id().to_owned()).collect()
}

pub fn capture_disconnect_timeline_anchor(
    timeline: &[TimelineItem],
    disconnected_at: Timestamp,
) -> DisconnectTimelineAnchor {
    for entry in timeline.iter().rev() {
        if !entry.is_historical
            && let Some(chat) = entry.as_chat()
        {
            return DisconnectTimelineAnchor {
                last_live_message_id: Some(chat.id.clone()),
                last_live_timestamp: Some(chat.received_at),
                disconnected_at,
            };
        }
    }

    for entry in timeline.iter().rev() {
        if let Some(chat) = entry.as_chat() {
            return DisconnectTimelineAnchor {
                last_live_message_id: Some(chat.id.clone()),
                last_live_timestamp: Some(chat.received_at),
                disconnected_at,
            };
        }
    }

    DisconnectTimelineAnchor {
        last_live_message_id: None,
        last_live_timestamp: None,
        disconnected_at,
    }
}

fn find_disconnect_insert_boundary(
    timeline: &[TimelineItem],
    anchor: &DisconnectTimelineAnchor,
) -> usize {
    if let Some(ref anchor_id) = anchor.last_live_message_id {
        for (index, entry) in timeline.iter().enumerate().rev() {
            if entry.id() == anchor_id {
                return index + 1;
            }
        }
    }

    let cutoff = anchor.last_live_timestamp.unwrap_or(anchor.disconnected_at);
    for (index, entry) in timeline.iter().enumerate().rev() {
        if entry.received_at() <= cutoff {
            return index + 1;
        }
    }

    0
}

#[derive(Debug, Clone)]
struct TimelineEntryKey(TimelineEntry);

impl TimelineEntryKey {
    fn id(&self) -> &str {
        match &self.0 {
            TimelineEntry::Chat(message) => &message.id,
            TimelineEntry::System(message) => &message.id,
            TimelineEntry::Automod(message) => &message.id,
            TimelineEntry::Suspicious(message) => &message.message.id,
        }
    }
}

impl PartialEq for TimelineEntryKey {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for TimelineEntryKey {}

impl Hash for TimelineEntryKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id().hash(state);
    }
}

impl Borrow<str> for TimelineEntryKey {
    fn borrow(&self) -> &str {
        self.id()
    }
}

#[derive(Debug, Clone)]
pub struct Timeline {
    items: Vec<TimelineItem>,
    ids: HashMap<TimelineEntryKey, bool>,
    limit: usize,
    revision: u64,
}

impl Timeline {
    pub fn new(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            ids: HashMap::new(),
            limit,
            revision: 0,
        }
    }

    pub fn items(&self) -> &[TimelineItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn contains_id(&self, id: &str) -> bool {
        self.ids.contains_key(id)
    }

    pub fn message_ids(&self) -> HashSet<String> {
        self.ids.keys().map(|key| key.id().to_owned()).collect()
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        if self.items.len() > limit {
            let excess = self.items.len() - limit;
            for dropped in self.items.drain(..excess) {
                self.ids.remove(dropped.id());
            }
            if self.items.capacity() > limit.saturating_mul(2).max(16) {
                self.items.shrink_to_fit();
                self.ids.shrink_to_fit();
            }
            self.revision = self.revision.saturating_add(1);
        }
    }

    pub fn push_live(&mut self, mut item: TimelineItem) -> AppendLiveResult {
        item.is_historical = false;
        let existing = self.ids.get(item.id()).copied();

        match existing {
            Some(false) => {
                return AppendLiveResult {
                    added_count: 0,
                    promoted_ids: Vec::new(),
                    skipped_ids: vec![item.id().to_owned()],
                };
            }
            Some(true) => {
                let promoted_id = item.id().to_owned();
                self.items
                    .retain(|entry| !(entry.is_historical && entry.id() == promoted_id));
                self.ids.remove(promoted_id.as_str());
                self.ids
                    .insert(TimelineEntryKey(item.entry.clone()), false);
                self.items.push(item);
                self.trim_excess();
                self.revision = self.revision.saturating_add(1);
                return AppendLiveResult {
                    added_count: 1,
                    promoted_ids: vec![promoted_id],
                    skipped_ids: Vec::new(),
                };
            }
            None => {}
        }

        self.ids
            .insert(TimelineEntryKey(item.entry.clone()), false);
        self.items.push(item);
        self.trim_excess();
        self.revision = self.revision.saturating_add(1);

        AppendLiveResult {
            added_count: 1,
            promoted_ids: Vec::new(),
            skipped_ids: Vec::new(),
        }
    }

    pub fn append_live(&mut self, live_items: Vec<TimelineItem>) -> AppendLiveResult {
        if live_items.len() == 1 {
            return self.push_live(live_items.into_iter().next().unwrap());
        }

        let mut to_add = Vec::with_capacity(live_items.len());
        let mut promoted_ids = Vec::new();
        let mut promoted_set: HashSet<String> = HashSet::new();
        let mut skipped_ids = Vec::new();

        for mut item in live_items {
            item.is_historical = false;
            match self.ids.get(item.id()).copied() {
                Some(true) => {
                    let message_id = item.id().to_owned();
                    self.ids.remove(message_id.as_str());
                    self.ids
                        .insert(TimelineEntryKey(item.entry.clone()), false);
                    promoted_set.insert(message_id.clone());
                    promoted_ids.push(message_id);
                    to_add.push(item);
                }
                Some(false) => {
                    skipped_ids.push(item.id().to_owned());
                }
                None => {
                    self.ids
                        .insert(TimelineEntryKey(item.entry.clone()), false);
                    to_add.push(item);
                }
            }
        }

        let added_count = to_add.len();
        if added_count == 0 {
            return AppendLiveResult {
                added_count: 0,
                promoted_ids,
                skipped_ids,
            };
        }

        if !promoted_set.is_empty() {
            self.items
                .retain(|entry| !(entry.is_historical && promoted_set.contains(entry.id())));
        }

        self.items.extend(to_add);
        self.trim_excess();
        self.revision = self.revision.saturating_add(1);

        AppendLiveResult {
            added_count,
            promoted_ids,
            skipped_ids,
        }
    }

    pub fn prepend_historical(&mut self, items: Vec<TimelineItem>) -> usize {
        if items.is_empty() {
            return 0;
        }

        let (mut historical, live) = partition_timeline(&self.items);
        let initial_historical_len = historical.len();
        let mut known_ids: HashSet<String> = self.ids.keys().map(|k| k.id().to_owned()).collect();

        for mut item in items {
            let message_id = item.id().to_owned();
            if !known_ids.insert(message_id) {
                continue;
            }
            item.is_historical = true;
            historical.push(item);
        }

        let added = historical.len() - initial_historical_len;
        if added == 0 {
            return 0;
        }

        historical.extend(live);
        self.items = trim_timeline(historical, self.limit);
        self.rebuild_index();
        self.revision = self.revision.saturating_add(1);
        added
    }

    pub fn clear_historical(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|entry| !entry.is_historical);
        let removed = before - self.items.len();
        if removed > 0 {
            self.rebuild_index();
            self.revision = self.revision.saturating_add(1);
        }
        removed
    }

    pub fn clear(&mut self) {
        if self.items.is_empty() {
            return;
        }
        self.items.clear();
        self.ids.clear();
        if self.items.capacity() > 64 {
            self.items.shrink_to_fit();
            self.ids.shrink_to_fit();
        }
        self.revision = self.revision.saturating_add(1);
    }

    pub fn capture_disconnect_anchor(
        &self,
        disconnected_at: Timestamp,
    ) -> DisconnectTimelineAnchor {
        capture_disconnect_timeline_anchor(&self.items, disconnected_at)
    }

    pub fn merge_reconnect_gap<F>(
        &mut self,
        fetched_messages: Vec<TimelineItem>,
        anchor: &DisconnectTimelineAnchor,
        create_gap_divider: Option<F>,
    ) -> MergeReconnectGapResult
    where
        F: FnOnce() -> TimelineItem,
    {
        let mut known_ids: HashSet<String> = self.ids.keys().map(|k| k.id().to_owned()).collect();
        let insert_boundary = find_disconnect_insert_boundary(&self.items, anchor);
        let prefix = self.items[..insert_boundary].to_vec();
        let suffix = self.items[insert_boundary..].to_vec();

        let mut deduped_fetched = Vec::new();
        let mut seen_fetched_ids = HashSet::new();
        for item in fetched_messages {
            if seen_fetched_ids.insert(item.id().to_owned()) {
                deduped_fetched.push(item);
            }
        }

        let mut candidates = Vec::new();
        let mut missing_messages_possible = false;

        let anchor_index = anchor
            .last_live_message_id
            .as_deref()
            .and_then(|anchor_id| {
                deduped_fetched
                    .iter()
                    .position(|item| item.id() == anchor_id)
            });

        if let Some(index) = anchor_index {
            candidates = deduped_fetched.into_iter().skip(index + 1).collect();
        } else {
            let prefix_chat_ids: HashSet<&str> = prefix
                .iter()
                .filter_map(|item| item.as_chat().map(|chat| chat.id.as_str()))
                .collect();

            let last_overlap_index = if !prefix_chat_ids.is_empty() {
                deduped_fetched
                    .iter()
                    .rposition(|item| prefix_chat_ids.contains(item.id()))
            } else {
                None
            };

            if let Some(index) = last_overlap_index {
                candidates = deduped_fetched.into_iter().skip(index + 1).collect();
            } else if deduped_fetched.is_empty() {
                if anchor.last_live_message_id.is_some() || !prefix_chat_ids.is_empty() {
                    missing_messages_possible = true;
                }
            } else if let Some(last_live_ts) = anchor.last_live_timestamp {
                if let Some(oldest_fetched) =
                    deduped_fetched.iter().map(TimelineItem::received_at).min()
                    && oldest_fetched > last_live_ts
                {
                    missing_messages_possible = true;
                }
                candidates = deduped_fetched
                    .into_iter()
                    .filter(|item| item.received_at() > last_live_ts)
                    .collect();
            } else if anchor.last_live_message_id.is_none() && prefix_chat_ids.is_empty() {
                candidates = deduped_fetched
                    .into_iter()
                    .filter(|item| item.received_at() >= anchor.disconnected_at)
                    .collect();
            } else {
                missing_messages_possible = true;
            }
        }

        let mut inserted_items = Vec::new();
        let mut inserted_messages = Vec::new();
        for mut item in candidates {
            if known_ids.contains(item.id()) {
                continue;
            }
            if let Some(last_live_ts) = anchor.last_live_timestamp
                && item.received_at() < last_live_ts
            {
                continue;
            }

            known_ids.insert(item.id().to_owned());
            item.is_historical = false;
            if let Some(chat) = item.as_chat() {
                inserted_messages.push(Arc::clone(chat));
            }
            inserted_items.push(item);
        }

        let mut indexed: Vec<(usize, TimelineItem)> =
            inserted_items.into_iter().enumerate().collect();
        indexed.sort_by(|(left_idx, left_item), (right_idx, right_item)| {
            left_item
                .received_at()
                .cmp(&right_item.received_at())
                .then_with(|| left_idx.cmp(right_idx))
        });
        let ordered_inserted: Vec<TimelineItem> =
            indexed.into_iter().map(|(_, item)| item).collect();

        if ordered_inserted.is_empty() && !missing_messages_possible {
            return MergeReconnectGapResult {
                inserted_items: Vec::new(),
                inserted_messages: Vec::new(),
                missing_messages_possible: false,
            };
        }

        let mut merged_post_disconnect = Vec::with_capacity(
            ordered_inserted.len() + suffix.len() + usize::from(missing_messages_possible),
        );
        if missing_messages_possible && let Some(make_divider) = create_gap_divider {
            let mut divider = make_divider();
            divider.is_historical = false;
            merged_post_disconnect.push(divider);
        }

        let mut candidate_index = 0;
        let mut suffix_index = 0;
        while candidate_index < ordered_inserted.len() && suffix_index < suffix.len() {
            let candidate = &ordered_inserted[candidate_index];
            let suffix_entry = &suffix[suffix_index];
            if candidate.received_at() <= suffix_entry.received_at() {
                merged_post_disconnect.push(candidate.clone());
                candidate_index += 1;
            } else {
                merged_post_disconnect.push(suffix_entry.clone());
                suffix_index += 1;
            }
        }
        while candidate_index < ordered_inserted.len() {
            merged_post_disconnect.push(ordered_inserted[candidate_index].clone());
            candidate_index += 1;
        }
        while suffix_index < suffix.len() {
            merged_post_disconnect.push(suffix[suffix_index].clone());
            suffix_index += 1;
        }

        let mut combined = prefix;
        combined.extend(merged_post_disconnect);
        self.items = trim_timeline(combined, self.limit);
        self.rebuild_index();
        self.revision = self.revision.saturating_add(1);

        MergeReconnectGapResult {
            inserted_items: ordered_inserted,
            inserted_messages,
            missing_messages_possible,
        }
    }

    pub fn insert_disconnect_gap_divider(
        &mut self,
        anchor: &DisconnectTimelineAnchor,
        divider: TimelineItem,
    ) {
        let effective_anchor = DisconnectTimelineAnchor {
            last_live_message_id: Some(
                anchor
                    .last_live_message_id
                    .clone()
                    .unwrap_or_else(|| "__disconnect__".to_owned()),
            ),
            last_live_timestamp: anchor.last_live_timestamp,
            disconnected_at: anchor.disconnected_at,
        };
        self.merge_reconnect_gap(Vec::new(), &effective_anchor, Some(|| divider));
    }

    pub fn apply_deleted_behavior<F>(
        &mut self,
        matches: F,
        deleted_at: Timestamp,
        behavior: DeletedMessagesBehavior,
    ) -> Vec<String>
    where
        F: Fn(&ChatMessage) -> bool,
    {
        let mut deleted_message_ids = Vec::new();
        let mut changed = false;

        if behavior == DeletedMessagesBehavior::Remove {
            let ids = &mut self.ids;
            self.items.retain(|entry| {
                let Some(message) = entry.chat_like().filter(|message| matches(message)) else {
                    return true;
                };
                deleted_message_ids.push(message.id.clone());
                if message.deleted_at.is_some() {
                    return true;
                }
                changed = true;
                ids.remove(message.id.as_str());
                false
            });
        } else {
            for entry in &mut self.items {
                let Some(message) = entry.chat_like().filter(|message| matches(message)) else {
                    continue;
                };
                deleted_message_ids.push(message.id.clone());
                if message.deleted_at.is_some() {
                    continue;
                }

                changed = true;
                let updated = match &entry.entry {
                    TimelineEntry::Suspicious(suspicious) => {
                        let mut updated = (**suspicious).clone();
                        updated.message.deleted_at = Some(deleted_at);
                        TimelineItem::suspicious(updated, entry.is_historical)
                    }
                    _ => {
                        let mut updated = message.clone();
                        updated.deleted_at = Some(deleted_at);
                        TimelineItem::chat(updated, entry.is_historical)
                    }
                };
                let is_historical = updated.is_historical;
                self.ids.remove(updated.id());
                self.ids
                    .insert(TimelineEntryKey(updated.entry.clone()), is_historical);
                *entry = updated;
            }
        }

        if changed {
            self.revision = self.revision.saturating_add(1);
        }

        deleted_message_ids
    }

    pub fn apply_clear_msg(
        &mut self,
        event: &ClearMessageEvent,
        deleted_at: Timestamp,
        behavior: DeletedMessagesBehavior,
    ) -> Vec<String> {
        if !self.ids.contains_key(event.message_id.as_str()) {
            return Vec::new();
        }
        self.apply_deleted_behavior(
            |message| message.id == event.message_id,
            deleted_at,
            behavior,
        )
    }

    pub fn apply_clear_chat(
        &mut self,
        event: &ClearChatEvent,
        deleted_at: Timestamp,
        options: ClearChatOptions,
    ) -> ClearChatOutcome {
        let has_target = event.target_user_id.is_some() || event.target_user_name.is_some();

        if has_target {
            let target_login = event.target_user_name.as_deref();
            let target_id = event.target_user_id.as_deref();
            let deleted_message_ids = self.apply_deleted_behavior(
                |message| {
                    if let Some(id) = target_id
                        && message.user_id.as_deref() == Some(id)
                    {
                        return true;
                    }
                    if let Some(login) = target_login
                        && message.user_name.eq_ignore_ascii_case(login)
                    {
                        return true;
                    }
                    false
                },
                deleted_at,
                options.behavior,
            );
            let mod_action_message = create_clear_chat_mod_action_message(event, deleted_at);
            return ClearChatOutcome {
                deleted_message_ids,
                mod_action_message,
            };
        }

        if !options.clear_chat_when_instructed || options.self_can_moderate {
            return ClearChatOutcome {
                deleted_message_ids: Vec::new(),
                mod_action_message: None,
            };
        }

        let mut cleared_ids = Vec::new();
        let ids = &mut self.ids;
        self.items.retain(|entry| match entry.chat_like() {
            Some(message) => {
                ids.remove(message.id.as_str());
                cleared_ids.push(message.id.clone());
                false
            }
            None => true,
        });

        if !cleared_ids.is_empty() {
            self.revision = self.revision.saturating_add(1);
        }

        ClearChatOutcome {
            deleted_message_ids: cleared_ids,
            mod_action_message: None,
        }
    }

    pub fn purge_deleted(&mut self) -> usize {
        let before = self.items.len();
        let ids = &mut self.ids;
        self.items.retain(|entry| {
            let keep = entry
                .chat_like()
                .is_none_or(|message| message.deleted_at.is_none());
            if !keep {
                ids.remove(entry.id());
            }
            keep
        });
        let removed = before - self.items.len();
        if removed > 0 {
            self.revision = self.revision.saturating_add(1);
        }
        removed
    }

    pub fn purge_messages_matching<F>(&mut self, matches: F) -> usize
    where
        F: Fn(&ChatMessage) -> bool,
    {
        let before = self.items.len();
        let ids = &mut self.ids;
        self.items.retain(|entry| {
            let keep = entry.chat_like().is_none_or(|message| !matches(message));
            if !keep {
                ids.remove(entry.id());
            }
            keep
        });
        let removed = before - self.items.len();
        if removed > 0 {
            self.revision = self.revision.saturating_add(1);
        }
        removed
    }

    pub fn purge_messages_from_user(&mut self, user_id: &str, login: &str) -> usize {
        self.purge_messages_matching(|message| {
            (!user_id.is_empty() && message.user_id.as_deref() == Some(user_id))
                || (!login.is_empty() && message.user_name.eq_ignore_ascii_case(login))
        })
    }

    pub fn replace_item(&mut self, id: &str, item: TimelineItem) -> bool {
        if item.id() != id || !self.ids.contains_key(id) {
            return false;
        }
        let Some(index) = self.items.iter().position(|entry| entry.id() == id) else {
            return false;
        };
        let is_historical = self.items[index].is_historical;
        let replacement = TimelineItem {
            is_historical,
            ..item
        };
        self.ids.remove(id);
        self.ids
            .insert(TimelineEntryKey(replacement.entry.clone()), is_historical);
        self.items[index] = replacement;
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub fn remove_id(&mut self, id: &str) -> bool {
        if !self.ids.contains_key(id) {
            return false;
        }
        self.remove_matching(|entry| entry.id() == id)
    }

    pub fn remove_matching(&mut self, predicate: impl Fn(&TimelineItem) -> bool) -> bool {
        let before = self.items.len();
        let ids = &mut self.ids;
        self.items.retain(|entry| {
            let keep = !predicate(entry);
            if !keep {
                ids.remove(entry.id());
            }
            keep
        });
        if self.items.len() == before {
            return false;
        }
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub fn upsert_automod(&mut self, message: AutomodHeldMessage) -> bool {
        let id = message.id.clone();
        if self.ids.contains_key(id.as_str())
            && let Some(existing) = self.items.iter().find(|entry| entry.id() == id)
        {
            let pending = matches!(
                &existing.entry,
                TimelineEntry::Automod(held) if held.status == AutomodHeldStatus::Pending
            );
            return pending && self.replace_item(&id, TimelineItem::automod(message, false));
        }
        self.push_live(TimelineItem::automod(message, false))
            .added_count
            > 0
    }

    pub fn resolve_automod(&mut self, id: &str, status: AutomodHeldStatus) -> bool {
        if !self.ids.contains_key(id) {
            return false;
        }
        let Some(TimelineEntry::Automod(held)) = self
            .items
            .iter()
            .find(|entry| entry.id() == id)
            .map(|entry| &entry.entry)
        else {
            return false;
        };
        if held.status != AutomodHeldStatus::Pending || status == AutomodHeldStatus::Pending {
            return false;
        }
        let mut updated = (**held).clone();
        updated.status = status;
        self.replace_item(id, TimelineItem::automod(updated, false))
    }

    pub fn upsert_suspicious(&mut self, mut message: SuspiciousUserMessage) -> bool {
        let id = message.message.id.clone();
        if self.ids.contains_key(id.as_str()) {
            if let Some(existing) = self
                .items
                .iter()
                .find(|entry| entry.id() == id)
                .and_then(TimelineItem::chat_like)
            {
                if message.message.color.is_none() {
                    message.message.color = existing.color.clone();
                }
                if existing.deleted_at.is_some() {
                    message.message.deleted_at = existing.deleted_at;
                }
                if message.message.reply.is_none() {
                    message.message.reply = existing.reply.clone();
                }
                return self.replace_item(&id, TimelineItem::suspicious(message, false));
            }
            return false;
        }
        self.push_live(TimelineItem::suspicious(message, false))
            .added_count
            > 0
    }

    fn trim_excess(&mut self) {
        if self.items.len() > self.limit {
            let excess = self.items.len() - self.limit;
            for dropped in self.items.drain(..excess) {
                self.ids.remove(dropped.id());
            }
        }
    }

    fn rebuild_index(&mut self) {
        self.ids.clear();
        for entry in &self.items {
            self.ids
                .insert(TimelineEntryKey(entry.entry.clone()), entry.is_historical);
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use peepochat_model::{
        AutomodHeldMessage, AutomodHeldStatus, Badge, ClearChatEvent, ClearMessageEvent,
        SelfChatState, SuspiciousUserMessage, SuspiciousUserStatus, TimelineEntry, TimelineItem,
        Timestamp, automod_held_timeline_id,
    };
    use pretty_assertions::assert_eq;

    use super::{
        ClearChatOptions, DeletedMessagesBehavior, Timeline, append_timeline_within_limit,
        build_sync_channels_key, partition_timeline, self_state_from_message, trim_timeline,
    };
    use crate::line::parse_line;
    use crate::parse::{create_chat_modes_system_message, parse_privmsg};

    const BASE_TS: i64 = 1_700_000_000_000;

    fn ts(millis: i64) -> Timestamp {
        DateTime::from_timestamp_millis(millis).unwrap()
    }

    fn chat(
        id: &str,
        user_name: &str,
        user_id: Option<&str>,
        is_historical: bool,
        ts_ms: i64,
    ) -> TimelineItem {
        let user_id_tag = user_id.map(|u| format!(";user-id={u}")).unwrap_or_default();
        let raw = format!(
            "@id={id};tmi-sent-ts={ts_ms}{user_id_tag} :{user_name}!{user_name}@{user_name}.tmi.twitch.tv PRIVMSG #chan :message {id}"
        );
        let msg = parse_privmsg(&parse_line(&raw).unwrap(), ts(ts_ms)).unwrap();
        TimelineItem::chat(msg, is_historical)
    }

    fn system(id: &str, text: &str, is_historical: bool, ts_ms: i64) -> TimelineItem {
        let mut msg =
            create_chat_modes_system_message("chan", Some("1".to_owned()), text, ts(ts_ms));
        msg.id = id.to_owned();
        TimelineItem::system(msg, is_historical)
    }

    fn ids(items: &[TimelineItem]) -> Vec<&str> {
        items.iter().map(TimelineItem::id).collect()
    }

    #[test]
    fn clearmsg_and_deleted_behaviors_preserve_immutability_and_original_timestamp() {
        let mut timeline = Timeline::new(50);
        let original = chat("1", "spammer", None, false, BASE_TS);
        let original_arc = original.as_chat().unwrap().clone();
        timeline.append_live(vec![
            original,
            chat("2", "friend", None, false, BASE_TS + 1),
            system("s1", "spammer joined", false, BASE_TS + 2),
        ]);
        let rev_before = timeline.revision();

        let deleted = timeline.apply_clear_msg(
            &ClearMessageEvent {
                channel: "chan".to_owned(),
                message_id: "1".to_owned(),
                login: Some("spammer".to_owned()),
                text: None,
            },
            ts(BASE_TS + 100),
            DeletedMessagesBehavior::Strikethrough,
        );
        assert_eq!(deleted, vec!["1"]);
        assert_eq!(original_arc.deleted_at, None);
        assert_eq!(
            timeline.items()[0].as_chat().unwrap().deleted_at,
            Some(ts(BASE_TS + 100))
        );
        assert_eq!(timeline.items()[1].as_chat().unwrap().deleted_at, None);
        assert_eq!(timeline.revision(), rev_before + 1);

        let rev_after_first = timeline.revision();
        let second = timeline.apply_clear_msg(
            &ClearMessageEvent {
                channel: "chan".to_owned(),
                message_id: "1".to_owned(),
                login: Some("spammer".to_owned()),
                text: None,
            },
            ts(BASE_TS + 200),
            DeletedMessagesBehavior::Remove,
        );
        assert_eq!(second, vec!["1"]);
        assert_eq!(timeline.len(), 3);
        assert_eq!(
            timeline.items()[0].as_chat().unwrap().deleted_at,
            Some(ts(BASE_TS + 100))
        );
        assert_eq!(timeline.revision(), rev_after_first);

        let removed = timeline.purge_deleted();
        assert_eq!(removed, 1);
        assert_eq!(ids(timeline.items()), vec!["2", "s1"]);
    }

    #[test]
    fn clearchat_handles_per_user_and_full_clear_flags() {
        let mut timeline = Timeline::new(50);
        timeline.append_live(vec![
            chat("1", "spammer", Some("99"), false, BASE_TS),
            chat("2", "friend", Some("88"), false, BASE_TS + 1),
            system("s1", "notice", false, BASE_TS + 2),
        ]);

        let per_user = timeline.apply_clear_chat(
            &ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: Some("SPAMMER".to_owned()),
                target_user_id: Some("99".to_owned()),
                ban_duration_seconds: Some(60),
            },
            ts(BASE_TS + 10),
            ClearChatOptions {
                behavior: DeletedMessagesBehavior::Remove,
                clear_chat_when_instructed: false,
                self_can_moderate: false,
            },
        );
        assert_eq!(per_user.deleted_message_ids, vec!["1"]);
        assert_eq!(
            per_user.mod_action_message.unwrap().text,
            "SPAMMER was timed out for 60s."
        );
        assert_eq!(ids(timeline.items()), vec!["2", "s1"]);

        let ignored_setting = timeline.apply_clear_chat(
            &ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: None,
                target_user_id: None,
                ban_duration_seconds: None,
            },
            ts(BASE_TS + 20),
            ClearChatOptions {
                clear_chat_when_instructed: false,
                self_can_moderate: false,
                ..Default::default()
            },
        );
        assert!(ignored_setting.deleted_message_ids.is_empty());
        assert_eq!(ids(timeline.items()), vec!["2", "s1"]);

        let ignored_mod = timeline.apply_clear_chat(
            &ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: None,
                target_user_id: None,
                ban_duration_seconds: None,
            },
            ts(BASE_TS + 20),
            ClearChatOptions {
                clear_chat_when_instructed: true,
                self_can_moderate: true,
                ..Default::default()
            },
        );
        assert!(ignored_mod.deleted_message_ids.is_empty());
        assert_eq!(ids(timeline.items()), vec!["2", "s1"]);

        let full_clear = timeline.apply_clear_chat(
            &ClearChatEvent {
                channel: "chan".to_owned(),
                target_user_name: None,
                target_user_id: None,
                ban_duration_seconds: None,
            },
            ts(BASE_TS + 30),
            ClearChatOptions {
                clear_chat_when_instructed: true,
                self_can_moderate: false,
                ..Default::default()
            },
        );
        assert_eq!(full_clear.deleted_message_ids, vec!["2"]);
        assert_eq!(ids(timeline.items()), vec!["s1"]);
    }

    #[test]
    fn purge_messages_from_user_only_removes_chat_entries() {
        let mut timeline = Timeline::new(50);
        timeline.append_live(vec![
            chat("1", "blocked", Some("9"), false, BASE_TS),
            chat("2", "friend", Some("8"), false, BASE_TS + 1),
            system("s1", "blocked was banned.", false, BASE_TS + 2),
        ]);

        let removed = timeline.purge_messages_from_user("9", "blocked");
        assert_eq!(removed, 1);
        assert_eq!(ids(timeline.items()), vec!["2", "s1"]);
    }

    #[test]
    fn trim_append_and_partition_helpers_behave_as_expected() {
        let items = vec![
            chat("h1", "a", None, true, BASE_TS),
            chat("h2", "a", None, true, BASE_TS + 1),
            chat("l1", "a", None, false, BASE_TS + 2),
            chat("l2", "a", None, false, BASE_TS + 3),
            chat("l3", "a", None, false, BASE_TS + 4),
        ];
        assert_eq!(
            ids(&trim_timeline(items.clone(), 4)),
            vec!["h2", "l1", "l2", "l3"]
        );
        assert_eq!(ids(&trim_timeline(items.clone(), 2)), vec!["l2", "l3"]);
        assert!(trim_timeline(items, 0).is_empty());

        let appended = append_timeline_within_limit(
            vec![
                chat("a", "u", None, false, BASE_TS),
                chat("b", "u", None, false, BASE_TS),
                chat("c", "u", None, false, BASE_TS),
            ],
            vec![
                chat("d", "u", None, false, BASE_TS),
                chat("e", "u", None, false, BASE_TS),
            ],
            3,
        );
        assert_eq!(ids(&appended), vec!["c", "d", "e"]);

        let batch_exceeds = append_timeline_within_limit(
            vec![chat("a", "u", None, false, BASE_TS)],
            ["c", "d", "e", "f", "g"]
                .into_iter()
                .map(|id| chat(id, "u", None, false, BASE_TS))
                .collect(),
            3,
        );
        assert_eq!(ids(&batch_exceeds), vec!["e", "f", "g"]);

        let mixed = vec![
            chat("h1", "a", None, true, BASE_TS),
            system("s1", "live", false, BASE_TS),
            chat("l1", "a", None, false, BASE_TS),
            system("s2", "old", true, BASE_TS),
        ];
        let (historical, live) = partition_timeline(&mixed);
        assert_eq!(ids(&historical), vec!["h1", "s2"]);
        assert_eq!(ids(&live), vec!["s1", "l1"]);
    }

    #[test]
    fn dedupes_promotes_historical_evicts_and_tracks_revisions() {
        let mut timeline = Timeline::new(4);
        assert_eq!(timeline.revision(), 0);

        assert_eq!(
            timeline.prepend_historical(vec![
                chat("h1", "a", None, true, BASE_TS),
                chat("h2", "a", None, true, BASE_TS + 1),
            ]),
            2
        );
        timeline.push_live(chat("l1", "b", None, false, BASE_TS + 2));

        let first = timeline.append_live(vec![
            chat("l1", "b", None, false, BASE_TS + 2),
            chat("l2", "b", None, false, BASE_TS + 3),
            chat("l2", "b", None, false, BASE_TS + 3),
        ]);
        assert_eq!(ids(timeline.items()), vec!["h1", "h2", "l1", "l2"]);
        assert_eq!(first.added_count, 1);
        assert_eq!(first.skipped_ids, vec!["l1", "l2"]);

        let promoted = timeline.append_live(vec![
            chat("h2", "a", None, false, BASE_TS + 4),
            chat("l3", "c", None, false, BASE_TS + 5),
        ]);
        assert_eq!(ids(timeline.items()), vec!["l1", "l2", "h2", "l3"]);
        assert_eq!(promoted.promoted_ids, vec!["h2"]);
        assert!(!timeline.items().iter().any(|entry| entry.is_historical));

        timeline.push_live(chat("h1", "a", None, false, BASE_TS + 6));
        assert_eq!(ids(timeline.items()), vec!["l2", "h2", "l3", "h1"]);
    }

    #[test]
    fn merge_reconnect_gap_orders_backfill_before_newer_live_when_anchor_was_evicted() {
        let mut timeline = Timeline::new(3);
        timeline.push_live(chat("l1", "a", None, false, BASE_TS + 1_000));
        let anchor = timeline.capture_disconnect_anchor(ts(BASE_TS + 1_500));
        timeline.append_live(vec![
            chat("l2", "b", None, false, BASE_TS + 5_000),
            chat("l3", "b", None, false, BASE_TS + 6_000),
            chat("l4", "b", None, false, BASE_TS + 7_000),
        ]);
        assert_eq!(ids(timeline.items()), vec!["l2", "l3", "l4"]);

        timeline.merge_reconnect_gap(
            vec![chat("g1", "c", None, true, BASE_TS + 3_000)],
            &anchor,
            None::<fn() -> TimelineItem>,
        );
        assert_eq!(ids(timeline.items()), vec!["l2", "l3", "l4"]);
    }

    #[test]
    fn merge_reconnect_gap_inserts_in_order_and_handles_missing_overlap() {
        let divider = || {
            system(
                "gap-divider",
                "Some messages may be missing from while you were disconnected.",
                false,
                BASE_TS + 2_500,
            )
        };

        let mut timeline = Timeline::new(50);
        timeline.prepend_historical(vec![chat("h1", "a", None, true, BASE_TS + 100)]);
        timeline.append_live(vec![
            chat("l1", "a", None, false, BASE_TS + 1_000),
            chat("l2", "a", None, false, BASE_TS + 2_000),
        ]);
        let anchor = timeline.capture_disconnect_anchor(ts(BASE_TS + 2_100));
        timeline.append_live(vec![
            chat("l3", "b", None, false, BASE_TS + 5_000),
            chat("l4", "b", None, false, BASE_TS + 6_000),
        ]);

        let fetched = vec![
            chat("old", "a", None, true, BASE_TS + 500),
            chat("l1", "a", None, true, BASE_TS + 1_000),
            chat("l2", "a", None, true, BASE_TS + 2_000),
            chat("g2", "c", None, true, BASE_TS + 4_000),
            chat("g1", "c", None, true, BASE_TS + 3_000),
            chat("g1", "c", None, true, BASE_TS + 3_000),
            chat("l3", "b", None, true, BASE_TS + 5_000),
        ];

        let merged = timeline.merge_reconnect_gap(fetched, &anchor, Some(divider));
        assert!(!merged.missing_messages_possible);
        assert_eq!(
            ids(timeline.items()),
            vec!["h1", "l1", "l2", "g1", "g2", "l3", "l4"]
        );
        let inserted_msg_ids: Vec<&str> = merged
            .inserted_messages
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(inserted_msg_ids, vec!["g2", "g1"]);
        let historical_ids: Vec<&str> = timeline
            .items()
            .iter()
            .filter(|e| e.is_historical)
            .map(TimelineItem::id)
            .collect();
        assert_eq!(historical_ids, vec!["h1"]);

        let mut no_overlap = Timeline::new(50);
        no_overlap.append_live(vec![
            chat("l1", "a", None, false, BASE_TS + 1_000),
            chat("l2", "a", None, false, BASE_TS + 2_000),
        ]);
        let anchor2 = no_overlap.capture_disconnect_anchor(ts(BASE_TS + 2_100));
        no_overlap.push_live(chat("l3", "b", None, false, BASE_TS + 9_000));
        let merged2 = no_overlap.merge_reconnect_gap(
            vec![
                chat("g10", "c", None, true, BASE_TS + 7_000),
                chat("g11", "c", None, true, BASE_TS + 8_000),
            ],
            &anchor2,
            Some(divider),
        );
        assert!(merged2.missing_messages_possible);
        assert_eq!(
            ids(no_overlap.items()),
            vec!["l1", "l2", "gap-divider", "g10", "g11", "l3"]
        );

        let mut empty_fetch = Timeline::new(50);
        empty_fetch.push_live(chat("l1", "a", None, false, BASE_TS + 1_000));
        let anchor3 = empty_fetch.capture_disconnect_anchor(ts(BASE_TS + 1_500));
        empty_fetch.push_live(chat("l2", "b", None, false, BASE_TS + 4_000));
        let merged3 = empty_fetch.merge_reconnect_gap(Vec::new(), &anchor3, Some(divider));
        assert!(merged3.missing_messages_possible);
        assert_eq!(ids(empty_fetch.items()), vec!["l1", "gap-divider", "l2"]);

        let mut limited = Timeline::new(3);
        limited.append_live(vec![
            chat("l1", "a", None, false, BASE_TS + 1_000),
            chat("l2", "a", None, false, BASE_TS + 2_000),
        ]);
        let anchor4 = limited.capture_disconnect_anchor(ts(BASE_TS + 2_100));
        limited.merge_reconnect_gap(
            vec![
                chat("l2", "a", None, true, BASE_TS + 2_000),
                chat("g1", "c", None, true, BASE_TS + 3_000),
                chat("g2", "c", None, true, BASE_TS + 4_000),
            ],
            &anchor4,
            Some(divider),
        );
        assert_eq!(ids(limited.items()), vec!["l2", "g1", "g2"]);

        let mut deleted_anchor = Timeline::new(50);
        deleted_anchor.append_live(vec![
            chat("l1", "a", None, false, BASE_TS + 1_000),
            chat("l2", "a", None, false, BASE_TS + 2_000),
        ]);
        let anchor5 = deleted_anchor.capture_disconnect_anchor(ts(BASE_TS + 2_100));
        deleted_anchor.apply_clear_msg(
            &ClearMessageEvent {
                channel: "chan".to_owned(),
                message_id: "l2".to_owned(),
                login: None,
                text: None,
            },
            ts(BASE_TS + 2_200),
            DeletedMessagesBehavior::Remove,
        );
        deleted_anchor.push_live(chat("l3", "b", None, false, BASE_TS + 5_000));
        let merged5 = deleted_anchor.merge_reconnect_gap(
            vec![
                chat("l1", "a", None, true, BASE_TS + 1_000),
                chat("g1", "c", None, true, BASE_TS + 3_000),
            ],
            &anchor5,
            Some(divider),
        );
        assert!(!merged5.missing_messages_possible);
        assert_eq!(ids(deleted_anchor.items()), vec!["l1", "g1", "l3"]);

        let mut divider_only = Timeline::new(50);
        divider_only.push_live(chat("l1", "a", None, false, BASE_TS + 1_000));
        let anchor6 = divider_only.capture_disconnect_anchor(ts(BASE_TS + 1_500));
        divider_only.push_live(chat("l2", "b", None, false, BASE_TS + 4_000));
        divider_only.insert_disconnect_gap_divider(&anchor6, divider());
        assert_eq!(ids(divider_only.items()), vec!["l1", "gap-divider", "l2"]);

        divider_only.set_limit(2);
        assert_eq!(ids(divider_only.items()), vec!["gap-divider", "l2"]);
        divider_only.prepend_historical(vec![chat("h0", "a", None, true, BASE_TS)]);
        divider_only.set_limit(5);
        divider_only.prepend_historical(vec![chat("h1", "a", None, true, BASE_TS + 10)]);
        assert_eq!(divider_only.clear_historical(), 1);
        assert_eq!(ids(divider_only.items()), vec!["gap-divider", "l2"]);
    }

    #[test]
    fn sync_channels_key_and_self_state_from_message() {
        assert_ne!(
            build_sync_channels_key(&["a,b".to_owned()]),
            build_sync_channels_key(&["a".to_owned(), "b".to_owned()])
        );
        assert_ne!(
            build_sync_channels_key(&["a".to_owned(), "b".to_owned()]),
            build_sync_channels_key(&["b".to_owned(), "a".to_owned()])
        );

        let msg = parse_privmsg(
            &parse_line(
                "@badges=moderator/1;color=#FF0000;display-name=Me;id=1;mod=1;room-id=55;subscriber=1 :me!me@me.tmi.twitch.tv PRIVMSG #Chan :hi",
            )
            .unwrap(),
            ts(BASE_TS),
        )
        .unwrap();
        assert_eq!(
            self_state_from_message(&msg),
            SelfChatState {
                channel: "chan".to_owned(),
                room_id: Some("55".to_owned()),
                display_name: "Me".to_owned(),
                color: Some("#FF0000".to_owned()),
                badges: vec![Badge::new("moderator", "1")],
                is_broadcaster: false,
                is_moderator: true,
                is_subscriber: true,
                is_vip: false,
            }
        );
    }

    fn held(id: &str, status: AutomodHeldStatus) -> AutomodHeldMessage {
        let TimelineEntry::Chat(message) = chat(id, "spammer", Some("9"), false, BASE_TS).entry
        else {
            unreachable!()
        };
        AutomodHeldMessage {
            id: automod_held_timeline_id("chan", id),
            message: (*message).clone(),
            held_at: ts(BASE_TS),
            status,
        }
    }

    #[test]
    fn automod_upsert_only_replaces_pending_entries_and_resolves_once() {
        let mut timeline = Timeline::new(50);
        assert!(timeline.upsert_automod(held("a", AutomodHeldStatus::Pending)));
        let id = automod_held_timeline_id("chan", "a");
        assert_eq!(id, "chan:automod:a");

        assert!(timeline.upsert_automod(held("a", AutomodHeldStatus::Pending)));
        assert_eq!(timeline.len(), 1);

        assert!(!timeline.resolve_automod(&id, AutomodHeldStatus::Pending));
        assert!(timeline.resolve_automod(&id, AutomodHeldStatus::Expired));
        assert!(!timeline.resolve_automod(&id, AutomodHeldStatus::Approved));
        assert!(!timeline.upsert_automod(held("a", AutomodHeldStatus::Pending)));
        let TimelineEntry::Automod(stored) = &timeline.items()[0].entry else {
            panic!("expected automod entry");
        };
        assert_eq!(stored.status, AutomodHeldStatus::Expired);

        let revision = timeline.revision();
        assert!(timeline.remove_id(&id));
        assert!(timeline.is_empty());
        assert!(!timeline.contains_id(&id));
        assert!(timeline.revision() > revision);
        assert!(!timeline.remove_id(&id));
    }

    #[test]
    fn suspicious_upsert_replaces_chat_entry_and_keeps_deletion_state() {
        let mut timeline = Timeline::new(50);
        timeline.push_live(chat("m1", "sus", Some("7"), false, BASE_TS));
        timeline.push_live(chat("m2", "other", Some("8"), false, BASE_TS + 1));
        timeline.apply_deleted_behavior(
            |message| message.id == "m1",
            ts(BASE_TS + 5),
            DeletedMessagesBehavior::Strikethrough,
        );

        let TimelineEntry::Chat(base) = chat("m1", "sus", Some("7"), false, BASE_TS).entry else {
            unreachable!()
        };
        let mut message = (*base).clone();
        message.color = None;
        assert!(timeline.upsert_suspicious(SuspiciousUserMessage {
            message,
            status: SuspiciousUserStatus::Restricted,
        }));
        assert_eq!(ids(timeline.items()), vec!["m1", "m2"]);
        let TimelineEntry::Suspicious(stored) = &timeline.items()[0].entry else {
            panic!("expected suspicious entry");
        };
        assert_eq!(stored.message.deleted_at, Some(ts(BASE_TS + 5)));

        assert_eq!(
            timeline
                .push_live(chat("m1", "sus", Some("7"), false, BASE_TS))
                .added_count,
            0
        );

        assert_eq!(timeline.purge_deleted(), 1);
        assert_eq!(ids(timeline.items()), vec!["m2"]);

        let TimelineEntry::Chat(fresh) = chat("m3", "sus", Some("7"), false, BASE_TS).entry else {
            unreachable!()
        };
        assert!(timeline.upsert_suspicious(SuspiciousUserMessage {
            message: (*fresh).clone(),
            status: SuspiciousUserStatus::Monitored,
        }));
        assert_eq!(ids(timeline.items()), vec!["m2", "m3"]);
        assert_eq!(timeline.purge_messages_from_user("7", "sus"), 1);
    }

    #[test]
    fn releases_evicted_replaced_and_cleared_message_arcs_immediately() {
        use std::sync::Arc;

        let mut timeline = Timeline::new(2);
        let first = chat("m1", "alice", Some("1"), false, BASE_TS);
        let first_weak = Arc::downgrade(first.as_chat().unwrap());
        let second = chat("m2", "bob", Some("2"), false, BASE_TS + 1);
        let second_weak = Arc::downgrade(second.as_chat().unwrap());

        timeline.push_live(first);
        timeline.push_live(second);
        assert_eq!(first_weak.strong_count(), 2);

        timeline.apply_clear_msg(
            &ClearMessageEvent {
                channel: "chan".to_owned(),
                message_id: "m1".to_owned(),
                login: Some("alice".to_owned()),
                text: None,
            },
            ts(BASE_TS + 5),
            DeletedMessagesBehavior::Strikethrough,
        );
        assert_eq!(first_weak.strong_count(), 0);

        let third = chat("m3", "carol", Some("3"), false, BASE_TS + 2);
        let third_weak = Arc::downgrade(third.as_chat().unwrap());
        timeline.push_live(third);
        timeline.set_limit(1);
        assert_eq!(second_weak.strong_count(), 0);
        assert_eq!(third_weak.strong_count(), 2);

        timeline.clear();
        assert_eq!(third_weak.strong_count(), 0);
    }
}
