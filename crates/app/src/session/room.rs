use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use std::time::Instant;

use chrono::Utc;
use gpui_kit::{Context, EventEmitter};
use indexmap::IndexMap;
use peepochat_config::AppConfig;
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_emotes::picker::EmotePickerPlatform;
use peepochat_irc::chatters::{ChatterIndex, ChatterSighting};
use peepochat_irc::modes::format_chat_modes_notice;
use peepochat_irc::parse::is_anonymous_ban_timeout_system_message;
use peepochat_irc::timeline::{
    ClearChatOptions, DeletedMessagesBehavior as TimelineDeletedBehavior, DisconnectTimelineAnchor,
    Timeline,
};
use peepochat_model::{
    AutomodHeldMessage, AutomodHeldStatus, ChatMessage, ChatModes, ClearChatEvent,
    ClearMessageEvent, LiveStream, RoomStateUpdate, SelfChatState, SuspiciousUserMessage,
    SystemMessage, TimelineEntry, TimelineItem,
};
use peepochat_twitch::badges::BadgeCatalog;

use super::notices::{ComposerNotice, ComposerNoticeKind, ComposerNotices, PendingSend, SendBlock};

const MAX_CHATTER_COLORS: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomStatus {
    Connecting,
    Joined,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomEvent {
    MessageReceived { mentions_self: bool },
    RoomIdResolved,
    ComposerChanged,
    SendRejected { restore: Box<PendingSend> },
}

pub struct Room {
    pub login: String,
    pub room_id: Option<String>,
    pub timeline: Timeline,
    pub modes: ChatModes,
    pub modes_known: bool,
    pub self_state: Option<SelfChatState>,
    pub status: RoomStatus,
    pub catalog: Arc<EmoteCatalog>,
    pub picker: Arc<Vec<EmotePickerPlatform>>,
    pub badges: Arc<BadgeCatalog>,
    pub stream: Option<LiveStream>,
    pub recent_requested: bool,
    pub disconnect_anchor: Option<DisconnectTimelineAnchor>,
    pub has_unread: bool,
    pub has_mention: bool,
    pub chatters: ChatterIndex,
    pub chatter_colors: Rc<RefCell<IndexMap<String, String>>>,
    pub composer_notices: ComposerNotices,
    pub pending_send: Option<PendingSend>,
    pub send_block: Option<SendBlock>,
    modes_notice_pending: bool,
}

impl EventEmitter<RoomEvent> for Room {}

fn sighting(message: &ChatMessage) -> ChatterSighting<'_> {
    ChatterSighting {
        user_id: message.user_id.as_deref(),
        login: &message.user_name,
        display_name: &message.display_name,
        color: message.color.as_deref(),
    }
}

pub fn timeline_behavior(
    behavior: peepochat_config::DeletedMessagesBehavior,
) -> TimelineDeletedBehavior {
    match behavior {
        peepochat_config::DeletedMessagesBehavior::Remove => TimelineDeletedBehavior::Remove,
        peepochat_config::DeletedMessagesBehavior::Strikethrough => {
            TimelineDeletedBehavior::Strikethrough
        }
        peepochat_config::DeletedMessagesBehavior::ShowOnHover => {
            TimelineDeletedBehavior::ShowOnHover
        }
    }
}

impl Room {
    pub fn new(login: String, limit: usize) -> Self {
        Self {
            login,
            room_id: None,
            timeline: Timeline::new(limit),
            modes: ChatModes::default(),
            modes_known: false,
            self_state: None,
            status: RoomStatus::Connecting,
            catalog: Arc::new(EmoteCatalog::empty()),
            picker: Arc::default(),
            badges: Arc::new(BadgeCatalog::default()),
            stream: None,
            recent_requested: false,
            disconnect_anchor: None,
            has_unread: false,
            has_mention: false,
            chatters: ChatterIndex::new(),
            chatter_colors: Rc::default(),
            composer_notices: ComposerNotices::default(),
            pending_send: None,
            send_block: None,
            modes_notice_pending: true,
        }
    }

    pub fn can_moderate(&self) -> bool {
        self.self_state
            .as_ref()
            .is_some_and(SelfChatState::can_moderate)
    }

    pub fn push_message(
        &mut self,
        message: ChatMessage,
        self_login: Option<&str>,
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        let mentions_self = self_login.is_some_and(|login| message_mentions(&message, login));
        if let (Some(pending), Some(login)) = (&self.pending_send, self_login)
            && pending.matches_echo(&message, login)
        {
            self.pending_send = None;
        }
        self.chatters.note(sighting(&message));
        self.note_color(&message.user_name, message.color.as_deref());
        let result = self.timeline.push_live(TimelineItem::chat(message, false));
        if result.added_count == 0 {
            return;
        }
        if announce {
            cx.emit(RoomEvent::MessageReceived { mentions_self });
        }
        cx.notify();
    }

    fn note_color(&mut self, login: &str, color: Option<&str>) {
        let Some(color) = color.filter(|color| !color.is_empty()) else {
            return;
        };
        let mut colors = self.chatter_colors.borrow_mut();
        let login = login.to_lowercase();
        if colors.get(&login).is_some_and(|existing| existing == color) {
            return;
        }
        colors.shift_remove(&login);
        colors.insert(login, color.to_owned());
        if colors.len() > MAX_CHATTER_COLORS {
            colors.shift_remove_index(0);
        }
    }

    pub fn note_historical_chatters(&mut self, items: &[TimelineItem]) {
        let messages: Vec<&ChatMessage> =
            items.iter().filter_map(TimelineItem::chat_like).collect();
        for message in messages.iter().rev() {
            if !self
                .chatter_colors
                .borrow()
                .contains_key(&message.user_name)
            {
                self.note_color(&message.user_name, message.color.as_deref());
            }
        }
        self.chatters
            .note_historical(messages.iter().map(|message| sighting(message)));
    }

    pub fn push_system(&mut self, message: SystemMessage, cx: &mut Context<Self>) {
        let result = self
            .timeline
            .push_live(TimelineItem::system(message, false));
        if result.added_count > 0 {
            cx.notify();
        }
    }

    pub fn apply_room_state(&mut self, update: &RoomStateUpdate, cx: &mut Context<Self>) {
        self.modes.apply(&update.modes);
        self.modes_known = true;
        if self.modes_notice_pending && update.is_complete {
            self.modes_notice_pending = false;
            if let Some(text) = format_chat_modes_notice(&self.modes) {
                let id = format!("{}:modes:{text}", self.login);
                self.composer_notices.push(ComposerNotice::new(id, text));
            }
        }
        cx.emit(RoomEvent::ComposerChanged);
        if let Some(room_id) = update.room_id.as_ref().filter(|id| !id.is_empty())
            && self.room_id.as_deref() != Some(room_id.as_str())
        {
            self.room_id = Some(room_id.clone());
            cx.emit(RoomEvent::RoomIdResolved);
        }
        cx.notify();
    }

    pub fn apply_clear_message(
        &mut self,
        event: &ClearMessageEvent,
        config: &AppConfig,
        cx: &mut Context<Self>,
    ) {
        let behavior = timeline_behavior(config.chat.deleted_messages_behavior);
        let deleted = self.timeline.apply_clear_msg(event, Utc::now(), behavior);
        if !deleted.is_empty() {
            cx.notify();
        }
    }

    pub fn apply_clear_chat(
        &mut self,
        event: &ClearChatEvent,
        config: &AppConfig,
        cx: &mut Context<Self>,
    ) {
        let options = ClearChatOptions {
            behavior: timeline_behavior(config.chat.deleted_messages_behavior),
            clear_chat_when_instructed: config.chat.clear_chat_when_instructed,
            self_can_moderate: self.can_moderate(),
        };
        let outcome = self.timeline.apply_clear_chat(event, Utc::now(), options);
        if let Some(message) = outcome.mod_action_message {
            self.timeline
                .push_live(TimelineItem::system(message, false));
        }
        cx.notify();
    }

    pub fn replace_anonymous_mod_actions(
        &mut self,
        targets: &[String],
        message: SystemMessage,
        cx: &mut Context<Self>,
    ) {
        let removed = !targets.is_empty()
            && self.timeline.remove_matching(|item| {
                matches!(&item.entry, TimelineEntry::System(system) if targets
                    .iter()
                    .any(|target| is_anonymous_ban_timeout_system_message(system, target)))
            });
        let added = self
            .timeline
            .push_live(TimelineItem::system(message, false))
            .added_count
            > 0;
        if removed || added {
            cx.notify();
        }
    }

    pub fn upsert_automod(&mut self, message: AutomodHeldMessage, cx: &mut Context<Self>) {
        if self.timeline.upsert_automod(message) {
            cx.notify();
        }
    }

    pub fn upsert_suspicious(&mut self, message: SuspiciousUserMessage, cx: &mut Context<Self>) {
        if self.timeline.upsert_suspicious(message) {
            cx.notify();
        }
    }

    pub fn remove_timeline_entry(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.timeline.remove_id(id) {
            cx.notify();
        }
    }

    pub fn resolve_automod(&mut self, id: &str, status: AutomodHeldStatus, cx: &mut Context<Self>) {
        if self.timeline.resolve_automod(id, status) {
            cx.notify();
        }
    }

    pub fn mark_deleted(&mut self, message_id: &str, config: &AppConfig, cx: &mut Context<Self>) {
        let behavior = timeline_behavior(config.chat.deleted_messages_behavior);
        let deleted = self.timeline.apply_deleted_behavior(
            |message| message.id == message_id,
            Utc::now(),
            behavior,
        );
        if !deleted.is_empty() {
            cx.notify();
        }
    }

    pub fn set_status(&mut self, status: RoomStatus, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    pub fn mark_unread(&mut self, unread: bool, mention: bool, cx: &mut Context<Self>) {
        let has_unread = self.has_unread || unread;
        let has_mention = self.has_mention || mention;
        if has_unread != self.has_unread || has_mention != self.has_mention {
            self.has_unread = has_unread;
            self.has_mention = has_mention;
            cx.notify();
        }
    }

    pub fn clear_unread(&mut self, cx: &mut Context<Self>) {
        if self.has_unread || self.has_mention {
            self.has_unread = false;
            self.has_mention = false;
            cx.notify();
        }
    }

    pub fn handle_disconnect(&mut self, cx: &mut Context<Self>) {
        if self.disconnect_anchor.is_none() && !self.timeline.is_empty() {
            self.disconnect_anchor = Some(self.timeline.capture_disconnect_anchor(Utc::now()));
        }
        self.set_status(RoomStatus::Connecting, cx);
    }

    pub fn apply_self_state(&mut self, state: SelfChatState, cx: &mut Context<Self>) {
        if self.self_state.as_ref() == Some(&state) {
            return;
        }
        self.self_state = Some(state);
        cx.emit(RoomEvent::ComposerChanged);
        cx.notify();
    }

    pub fn push_composer_notice(&mut self, notice: ComposerNotice, cx: &mut Context<Self>) {
        if self.composer_notices.push(notice) {
            cx.emit(RoomEvent::ComposerChanged);
        }
    }

    pub fn push_composer_notice_unless_kind_present(
        &mut self,
        notice: ComposerNotice,
        cx: &mut Context<Self>,
    ) {
        if self.composer_notices.push_unless_kind_present(notice) {
            cx.emit(RoomEvent::ComposerChanged);
        }
    }

    pub fn push_local_composer_notice(
        &mut self,
        prefix: &str,
        message: impl Into<String>,
        kind: ComposerNoticeKind,
        cx: &mut Context<Self>,
    ) {
        let id = self.composer_notices.next_local_id(prefix);
        self.push_composer_notice(ComposerNotice::new(id, message).kind(kind), cx);
    }

    pub fn dismiss_composer_notice(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.composer_notices.dismiss(id) {
            cx.emit(RoomEvent::ComposerChanged);
        }
    }

    pub fn dismiss_composer_notice_kind(
        &mut self,
        kind: ComposerNoticeKind,
        cx: &mut Context<Self>,
    ) {
        if self.composer_notices.dismiss_kind(kind) {
            cx.emit(RoomEvent::ComposerChanged);
        }
    }

    pub fn set_pending_send(&mut self, pending: Option<PendingSend>) {
        self.pending_send = pending;
    }

    pub fn take_recent_pending_send(&mut self, now: Instant) -> Option<PendingSend> {
        let pending = self.pending_send.take()?;
        pending.is_recent(now).then_some(pending)
    }

    pub fn reject_pending_send(&mut self, pending: PendingSend, cx: &mut Context<Self>) {
        cx.emit(RoomEvent::SendRejected {
            restore: Box::new(pending),
        });
    }

    pub fn active_send_block(&self) -> Option<&SendBlock> {
        self.send_block
            .as_ref()
            .filter(|block| block.is_active(Utc::now()))
    }

    pub fn set_send_block(&mut self, block: Option<SendBlock>, cx: &mut Context<Self>) {
        if self.send_block == block {
            return;
        }
        self.send_block = block;
        cx.emit(RoomEvent::ComposerChanged);
        cx.notify();
    }

    pub fn clear_account_state(&mut self, cx: &mut Context<Self>) {
        let mut composer_changed = false;
        let mut changed = false;
        if self.self_state.take().is_some() {
            composer_changed = true;
            changed = true;
        }
        if self.pending_send.take().is_some() {
            changed = true;
        }
        if self.send_block.take().is_some() {
            composer_changed = true;
            changed = true;
        }
        if self.composer_notices.dismiss_account_notices() {
            composer_changed = true;
            changed = true;
        }
        if composer_changed {
            cx.emit(RoomEvent::ComposerChanged);
        }
        if changed {
            cx.notify();
        }
    }
}

pub fn message_mentions(message: &ChatMessage, login: &str) -> bool {
    if login.is_empty() || message.user_name.eq_ignore_ascii_case(login) {
        return false;
    }
    if message
        .reply
        .as_ref()
        .is_some_and(|reply| reply.parent_user_name.eq_ignore_ascii_case(login))
    {
        return true;
    }
    contains_login_word(&message.text, login)
}

pub fn contains_login_word(text: &str, login: &str) -> bool {
    let lower = text.to_lowercase();
    let needle = login.to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut search_from = 0;
    while let Some(found) = lower[search_from..].find(&needle) {
        let start = search_from + found;
        let end = start + needle.len();
        let before_ok = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_word(c));
        let after_ok = lower[end..].chars().next().is_none_or(|c| !is_word(c));
        if before_ok && after_ok {
            return true;
        }
        search_from = end;
        if search_from >= lower.len() {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::contains_login_word;

    #[test]
    fn matches_login_as_whole_word() {
        assert!(contains_login_word("hey @Forsen hi", "forsen"));
        assert!(contains_login_word("forsen", "forsen"));
        assert!(!contains_login_word("forsenE", "forsen"));
        assert!(!contains_login_word("xforsen", "forsen"));
        assert!(contains_login_word("a forsen, b", "forsen"));
    }
}
