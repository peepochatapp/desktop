use std::time::{Duration, Instant};

use peepochat_irc::send::{ChannelSendBlock, SendBlockKind};
use peepochat_model::{ChatMessage, ChatReply, Timestamp};

const MAX_COMPOSER_NOTICES: usize = 20;
pub const PENDING_SEND_REJECT_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerNoticeKind {
    General,
    AutomodHold,
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerNotice {
    pub id: String,
    pub message: String,
    pub kind: ComposerNoticeKind,
}

impl ComposerNotice {
    pub fn new(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
            kind: ComposerNoticeKind::General,
        }
    }

    pub fn kind(mut self, kind: ComposerNoticeKind) -> Self {
        self.kind = kind;
        self
    }
}

#[derive(Debug, Default, Clone)]
pub struct ComposerNotices {
    queue: Vec<ComposerNotice>,
    next_id: u64,
}

impl ComposerNotices {
    pub fn front(&self) -> Option<&ComposerNotice> {
        self.queue.first()
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn next_local_id(&mut self, prefix: &str) -> String {
        self.next_id = self.next_id.wrapping_add(1);
        format!("{prefix}:{}", self.next_id)
    }

    pub fn push(&mut self, notice: ComposerNotice) -> bool {
        let before = self.queue.clone();
        if notice.kind != ComposerNoticeKind::General {
            self.queue
                .retain(|entry| entry.kind != notice.kind || entry.id == notice.id);
        }
        match self.queue.iter_mut().find(|entry| entry.id == notice.id) {
            Some(existing) => {
                existing.message = notice.message;
                existing.kind = notice.kind;
            }
            None => {
                self.queue.push(notice);
                if self.queue.len() > MAX_COMPOSER_NOTICES {
                    let excess = self.queue.len() - MAX_COMPOSER_NOTICES;
                    self.queue.drain(..excess);
                }
            }
        }
        self.queue != before
    }

    pub fn push_unless_kind_present(&mut self, notice: ComposerNotice) -> bool {
        if self.queue.iter().any(|entry| entry.kind == notice.kind) {
            return false;
        }
        self.push(notice)
    }

    pub fn dismiss(&mut self, id: &str) -> bool {
        let before = self.queue.len();
        self.queue.retain(|entry| entry.id != id);
        self.queue.len() != before
    }

    pub fn dismiss_kind(&mut self, kind: ComposerNoticeKind) -> bool {
        let before = self.queue.len();
        self.queue.retain(|entry| entry.kind != kind);
        self.queue.len() != before
    }

    pub fn dismiss_account_notices(&mut self) -> bool {
        let before = self.queue.len();
        self.queue.retain(|entry| {
            entry.kind == ComposerNoticeKind::General && !entry.id.starts_with("rejected:")
        });
        self.queue.len() != before
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSend {
    pub composed: String,
    pub sent_text: String,
    pub is_action: bool,
    pub reply: Option<ChatReply>,
    pub sent_at: Instant,
}

impl PendingSend {
    pub fn is_recent(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.sent_at) < PENDING_SEND_REJECT_WINDOW
    }

    pub fn matches_echo(&self, message: &ChatMessage, self_login: &str) -> bool {
        message.user_name.eq_ignore_ascii_case(self_login)
            && message.flags.is_action == self.is_action
            && message.text.trim() == self.sent_text
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendBlock {
    pub kind: SendBlockKind,
    pub message: String,
    pub expires_at: Option<Timestamp>,
}

impl From<ChannelSendBlock> for SendBlock {
    fn from(block: ChannelSendBlock) -> Self {
        Self {
            kind: block.kind,
            message: block.message,
            expires_at: block.expires_at,
        }
    }
}

impl SendBlock {
    pub fn is_active(&self, now: Timestamp) -> bool {
        self.expires_at.is_none_or(|expires_at| expires_at > now)
    }
}

#[cfg(test)]
mod tests {
    use super::{ComposerNotice, ComposerNoticeKind, ComposerNotices};

    fn ids(notices: &ComposerNotices) -> Vec<String> {
        notices
            .queue
            .iter()
            .map(|notice| notice.id.clone())
            .collect()
    }

    #[test]
    fn queues_and_dedupes_general_notices() {
        let mut notices = ComposerNotices::default();
        assert!(notices.push(ComposerNotice::new("a", "first")));
        assert!(notices.push(ComposerNotice::new("b", "second")));
        assert!(!notices.push(ComposerNotice::new("a", "first")));
        assert!(notices.push(ComposerNotice::new("a", "updated")));
        assert_eq!(ids(&notices), vec!["a", "b"]);
        assert_eq!(notices.front().unwrap().message, "updated");
        assert!(notices.dismiss("a"));
        assert!(!notices.dismiss("a"));
        assert_eq!(notices.front().unwrap().id, "b");
    }

    #[test]
    fn special_kinds_replace_previous_notices_of_the_same_kind() {
        let mut notices = ComposerNotices::default();
        notices.push(ComposerNotice::new("g", "general"));
        notices.push(ComposerNotice::new("t1", "timed out").kind(ComposerNoticeKind::Timeout));
        notices.push(ComposerNotice::new("h1", "held").kind(ComposerNoticeKind::AutomodHold));
        notices.push(ComposerNotice::new("t2", "timed out").kind(ComposerNoticeKind::Timeout));
        assert_eq!(ids(&notices), vec!["g", "h1", "t2"]);

        assert!(!notices.push_unless_kind_present(
            ComposerNotice::new("h2", "held").kind(ComposerNoticeKind::AutomodHold)
        ));
        assert!(notices.dismiss_kind(ComposerNoticeKind::AutomodHold));
        assert_eq!(ids(&notices), vec!["g", "t2"]);
    }

    #[test]
    fn caps_the_queue_and_generates_unique_local_ids() {
        let mut notices = ComposerNotices::default();
        for index in 0..30 {
            let id = notices.next_local_id("rejected");
            assert_eq!(id, format!("rejected:{}", index + 1));
            notices.push(ComposerNotice::new(id, "x"));
        }
        assert_eq!(notices.len(), 20);
        assert_eq!(notices.front().unwrap().id, "rejected:11");
    }
}
