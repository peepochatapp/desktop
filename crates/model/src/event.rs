use serde::{Deserialize, Serialize};

use crate::{ChatMessage, ChatModesPatch, SelfChatState, SystemMessage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectionRole {
    Read,
    Send,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomStateUpdate {
    pub channel: String,
    pub room_id: Option<String>,
    pub modes: ChatModesPatch,
    pub is_complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearMessageEvent {
    pub channel: String,
    pub message_id: String,
    pub login: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearChatEvent {
    pub channel: String,
    pub target_user_name: Option<String>,
    pub target_user_id: Option<String>,
    pub ban_duration_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatEvent {
    Connected,
    ConnectionLost { reason: String },
    Disconnected { reason: Option<String> },
    ChannelJoined { channel: String },
    ChannelParted { channel: String },
    ChannelJoinFailed { channel: String },
    RoomState(RoomStateUpdate),
    SelfState(SelfChatState),
    Message(Box<ChatMessage>),
    ClearMessage(ClearMessageEvent),
    ClearChat(ClearChatEvent),
    System(Box<SystemMessage>),
    AuthFailure,
    Error { text: String },
}
