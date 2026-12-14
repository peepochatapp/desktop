use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Badge, ChatGif, Emote, Timestamp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatReply {
    pub parent_message_id: String,
    pub thread_root_message_id: String,
    pub parent_display_name: String,
    pub parent_user_name: String,
    pub parent_body: String,
    pub parent_color: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageFlags {
    pub is_broadcaster: bool,
    pub is_moderator: bool,
    pub is_subscriber: bool,
    pub is_vip: bool,
    pub is_first: bool,
    pub is_action: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub channel: Arc<str>,
    pub room_id: Option<Arc<str>>,
    pub source_room_id: Option<Arc<str>>,
    pub user_id: Option<String>,
    pub user_name: String,
    pub display_name: String,
    pub text: String,
    pub color: Option<Arc<str>>,
    pub received_at: Timestamp,
    pub badges: Vec<Badge>,
    pub badge_info: Vec<Badge>,
    pub emotes: Vec<Emote>,
    pub gifs: Vec<ChatGif>,
    pub reply: Option<Box<ChatReply>>,
    pub bits: Option<u64>,
    pub deleted_at: Option<Timestamp>,
    pub flags: MessageFlags,
}

impl ChatMessage {
    pub fn is_shared_from_other_room(&self) -> bool {
        match (&self.source_room_id, &self.room_id) {
            (Some(source), Some(room)) => source != room,
            _ => false,
        }
    }

    pub fn shrink_to_fit(&mut self) {
        self.id.shrink_to_fit();
        if let Some(user_id) = &mut self.user_id {
            user_id.shrink_to_fit();
        }
        self.user_name.shrink_to_fit();
        self.display_name.shrink_to_fit();
        self.text.shrink_to_fit();
        self.badges.shrink_to_fit();
        self.badge_info.shrink_to_fit();
        for emote in &mut self.emotes {
            emote.shrink_to_fit();
        }
        self.emotes.shrink_to_fit();
        self.gifs.shrink_to_fit();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeActor {
    pub user_id: Option<String>,
    pub user_name: String,
    pub display_name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemEventKind {
    Subscription,
    Raid,
    Announcement,
    ModAction,
    Connection,
    Notice,
    Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModActionKind {
    Timeout,
    Ban,
    Untimeout,
    Unban,
    AnonymousTimeout,
    AnonymousBan,
    SuspiciousMonitored,
    SuspiciousRestricted,
    SuspiciousRemoved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemMessage {
    pub id: String,
    pub channel: Option<String>,
    pub room_id: Option<String>,
    pub text: String,
    pub headline: String,
    pub details: Option<String>,
    pub details_emotes: Vec<Emote>,
    pub received_at: Timestamp,
    pub event: SystemEventKind,
    pub level: SystemLevel,
    pub accent_color: Option<String>,
    pub msg_id: Option<String>,
    pub ban_duration_seconds: Option<u64>,
    pub actor: Option<NoticeActor>,
    pub target: Option<NoticeActor>,
    pub badges: Vec<Badge>,
    pub mod_action_kind: Option<ModActionKind>,
    pub viewer_count: Option<u64>,
    pub cumulative_months: Option<u64>,
    pub streak_months: Option<u64>,
    pub gift_count: Option<u64>,
    pub sub_plan: Option<String>,
    pub announcement_theme: Option<String>,
}

impl SystemMessage {
    pub fn shrink_to_fit(&mut self) {
        self.id.shrink_to_fit();
        self.text.shrink_to_fit();
        self.headline.shrink_to_fit();
        if let Some(details) = &mut self.details {
            details.shrink_to_fit();
        }
        for emote in &mut self.details_emotes {
            emote.shrink_to_fit();
        }
        self.details_emotes.shrink_to_fit();
        self.badges.shrink_to_fit();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomodHeldStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomodHeldMessage {
    pub id: String,
    pub message: ChatMessage,
    pub held_at: Timestamp,
    pub status: AutomodHeldStatus,
}

pub fn automod_held_timeline_id(channel: &str, message_id: &str) -> String {
    format!(
        "{}:automod:{}",
        crate::normalize_login(channel),
        message_id.trim()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuspiciousUserStatus {
    Monitored,
    Restricted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuspiciousUserMessage {
    pub message: ChatMessage,
    pub status: SuspiciousUserStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineEntry {
    Chat(Arc<ChatMessage>),
    System(Arc<SystemMessage>),
    Automod(Arc<AutomodHeldMessage>),
    Suspicious(Arc<SuspiciousUserMessage>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineItem {
    pub entry: TimelineEntry,
    pub is_historical: bool,
}

impl TimelineItem {
    pub fn chat(message: ChatMessage, is_historical: bool) -> Self {
        Self {
            entry: TimelineEntry::Chat(Arc::new(message)),
            is_historical,
        }
    }

    pub fn system(message: SystemMessage, is_historical: bool) -> Self {
        Self {
            entry: TimelineEntry::System(Arc::new(message)),
            is_historical,
        }
    }

    pub fn automod(message: AutomodHeldMessage, is_historical: bool) -> Self {
        Self {
            entry: TimelineEntry::Automod(Arc::new(message)),
            is_historical,
        }
    }

    pub fn suspicious(message: SuspiciousUserMessage, is_historical: bool) -> Self {
        Self {
            entry: TimelineEntry::Suspicious(Arc::new(message)),
            is_historical,
        }
    }

    pub fn id(&self) -> &str {
        match &self.entry {
            TimelineEntry::Chat(message) => &message.id,
            TimelineEntry::System(message) => &message.id,
            TimelineEntry::Automod(message) => &message.id,
            TimelineEntry::Suspicious(message) => &message.message.id,
        }
    }

    pub fn received_at(&self) -> Timestamp {
        match &self.entry {
            TimelineEntry::Chat(message) => message.received_at,
            TimelineEntry::System(message) => message.received_at,
            TimelineEntry::Automod(message) => message.message.received_at,
            TimelineEntry::Suspicious(message) => message.message.received_at,
        }
    }

    pub fn as_chat(&self) -> Option<&Arc<ChatMessage>> {
        match &self.entry {
            TimelineEntry::Chat(message) => Some(message),
            _ => None,
        }
    }

    pub fn chat_like(&self) -> Option<&ChatMessage> {
        match &self.entry {
            TimelineEntry::Chat(message) => Some(message),
            TimelineEntry::Suspicious(message) => Some(&message.message),
            TimelineEntry::System(_) | TimelineEntry::Automod(_) => None,
        }
    }
}
