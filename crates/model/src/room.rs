use serde::{Deserialize, Serialize};

use crate::Badge;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatModes {
    pub emote_only: bool,
    pub subscribers_only: bool,
    pub followers_only: bool,
    pub followers_only_minutes: u64,
    pub slow_mode: bool,
    pub slow_mode_seconds: u64,
    pub unique_mode: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatModesPatch {
    pub emote_only: Option<bool>,
    pub subscribers_only: Option<bool>,
    pub followers_only: Option<bool>,
    pub followers_only_minutes: Option<u64>,
    pub slow_mode: Option<bool>,
    pub slow_mode_seconds: Option<u64>,
    pub unique_mode: Option<bool>,
}

impl ChatModes {
    pub fn apply(&mut self, patch: &ChatModesPatch) {
        if let Some(value) = patch.emote_only {
            self.emote_only = value;
        }
        if let Some(value) = patch.subscribers_only {
            self.subscribers_only = value;
        }
        if let Some(value) = patch.followers_only {
            self.followers_only = value;
        }
        if let Some(value) = patch.followers_only_minutes {
            self.followers_only_minutes = value;
        }
        if let Some(value) = patch.slow_mode {
            self.slow_mode = value;
        }
        if let Some(value) = patch.slow_mode_seconds {
            self.slow_mode_seconds = value;
        }
        if let Some(value) = patch.unique_mode {
            self.unique_mode = value;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfChatState {
    pub channel: String,
    pub room_id: Option<String>,
    pub display_name: String,
    pub color: Option<String>,
    pub badges: Vec<Badge>,
    pub is_broadcaster: bool,
    pub is_moderator: bool,
    pub is_subscriber: bool,
    pub is_vip: bool,
}

impl SelfChatState {
    pub fn can_moderate(&self) -> bool {
        self.is_broadcaster || self.is_moderator
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveStream {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
    pub title: String,
    pub game_name: String,
    pub viewer_count: u64,
    pub started_at: crate::Timestamp,
    pub thumbnail_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwitchUser {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
    #[serde(default)]
    pub offline_image_url: String,
    pub description: String,
    pub created_at: Option<crate::Timestamp>,
    pub broadcaster_type: String,
}
