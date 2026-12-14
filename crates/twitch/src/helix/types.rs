use std::collections::HashMap;

use peepochat_model::{
    CatalogEmote, ChatModes, EmoteImage, EmoteOwner, EmoteProvider, ImageSize, ResolvedBadge,
};
use serde::{Deserialize, Serialize};

use crate::util::encode_uri_component;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBadgeVersion {
    pub id: String,
    pub title: String,
    pub description: String,
    pub image_url_1x: String,
    pub image_url_2x: String,
    pub image_url_4x: String,
    pub click_url: Option<String>,
}

impl ChatBadgeVersion {
    pub fn to_resolved_badge(&self, set_id: &str) -> ResolvedBadge {
        let description = if self.description.trim().is_empty() {
            None
        } else {
            Some(self.description.clone())
        };
        let url_2x = if self.image_url_2x.is_empty() {
            None
        } else {
            Some(self.image_url_2x.clone())
        };
        let url_4x = if self.image_url_4x.is_empty() {
            None
        } else {
            Some(self.image_url_4x.clone())
        };
        ResolvedBadge {
            set: set_id.to_string(),
            version: self.id.clone(),
            title: self.title.clone(),
            description,
            image: EmoteImage {
                url_1x: self.image_url_1x.as_str().into(),
                url_2x: url_2x.map(Into::into),
                url_4x: url_4x.map(Into::into),
                size_1x: Some(ImageSize {
                    width: 18,
                    height: 18,
                }),
            },
            click_url: self.click_url.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBadgeSet {
    pub set_id: String,
    pub versions: Vec<ChatBadgeVersion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedChatParticipant {
    pub broadcaster_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedChatSession {
    pub session_id: String,
    pub host_broadcaster_id: String,
    pub participants: Vec<SharedChatParticipant>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeratorStatus {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VipStatus {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedUser {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TwitchEmoteFormat {
    Static,
    Animated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TwitchEmoteAnimationSetting {
    Default,
    Static,
    Animated,
}

impl TwitchEmoteAnimationSetting {
    pub fn as_str(self) -> &'static str {
        match self {
            TwitchEmoteAnimationSetting::Default => "default",
            TwitchEmoteAnimationSetting::Static => "static",
            TwitchEmoteAnimationSetting::Animated => "animated",
        }
    }
}

pub fn build_twitch_emote_cdn_url(
    emote_id: &str,
    format: TwitchEmoteAnimationSetting,
    theme_mode: &str,
    scale: &str,
) -> String {
    format!(
        "https://static-cdn.jtvnw.net/emoticons/v2/{}/{}/{}/{}",
        encode_uri_component(emote_id),
        format.as_str(),
        theme_mode,
        scale
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwitchEmote {
    pub id: String,
    pub name: String,
    pub image_url: String,
    pub formats: Vec<TwitchEmoteFormat>,
    pub tier: Option<String>,
    pub emote_type: Option<String>,
    pub owner_id: Option<String>,
}

impl TwitchEmote {
    pub fn is_animated(&self) -> bool {
        self.formats.contains(&TwitchEmoteFormat::Animated)
    }

    pub fn is_subscription_emote(&self) -> bool {
        self.emote_type.as_deref() == Some("subscriptions")
    }

    pub fn is_follower_emote(&self) -> bool {
        self.emote_type.as_deref() == Some("follower")
    }

    pub fn to_catalog_emote(&self) -> CatalogEmote {
        let owner = self.owner_id.as_ref().and_then(|id| {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(EmoteOwner {
                    id: Some(trimmed.to_string()),
                    login: None,
                    display_name: None,
                })
            }
        });
        self.to_catalog_emote_with_owner(owner)
    }

    pub fn to_catalog_emote_with_owner(&self, owner: Option<EmoteOwner>) -> CatalogEmote {
        CatalogEmote {
            id: self.id.clone(),
            code: self.name.clone(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage {
                url_1x: build_twitch_emote_cdn_url(
                    &self.id,
                    TwitchEmoteAnimationSetting::Default,
                    "dark",
                    "1.0",
                )
                .into(),
                url_2x: Some(
                    build_twitch_emote_cdn_url(
                        &self.id,
                        TwitchEmoteAnimationSetting::Default,
                        "dark",
                        "2.0",
                    )
                    .into(),
                ),
                url_4x: Some(
                    build_twitch_emote_cdn_url(
                        &self.id,
                        TwitchEmoteAnimationSetting::Default,
                        "dark",
                        "3.0",
                    )
                    .into(),
                ),
                size_1x: Some(ImageSize {
                    width: 28,
                    height: 28,
                }),
            },
            zero_width: false,
            listed: true,
            animated: Some(self.is_animated()),
            owner,
            aliases: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedChannel {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub followed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInformation {
    pub broadcaster_id: String,
    pub broadcaster_login: String,
    pub title: String,
    pub game_name: String,
    pub game_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchChannel {
    pub id: String,
    pub broadcaster_login: String,
    pub display_name: String,
    pub game_id: String,
    pub game_name: String,
    pub is_live: bool,
    pub title: String,
    pub thumbnail_url: String,
    pub started_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchChannelsPage {
    pub channels: Vec<SearchChannel>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSettings {
    pub broadcaster_id: String,
    pub slow_mode: bool,
    pub slow_mode_wait_time: Option<u64>,
    pub follower_mode: bool,
    pub follower_mode_duration: Option<u64>,
    pub subscriber_mode: bool,
    pub emote_mode: bool,
    pub unique_chat_mode: bool,
}

impl ChatSettings {
    pub fn to_chat_modes(&self) -> ChatModes {
        ChatModes {
            emote_only: self.emote_mode,
            subscribers_only: self.subscriber_mode,
            followers_only: self.follower_mode,
            followers_only_minutes: self.follower_mode_duration.unwrap_or(0),
            slow_mode: self.slow_mode,
            slow_mode_seconds: self.slow_mode_wait_time.unwrap_or(0),
            unique_mode: self.unique_chat_mode,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSettingsUpdate {
    pub slow_mode: Option<bool>,
    pub slow_mode_wait_time: Option<u64>,
    pub follower_mode: Option<bool>,
    pub follower_mode_duration: Option<u64>,
    pub subscriber_mode: Option<bool>,
    pub emote_mode: Option<bool>,
    pub unique_chat_mode: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommercialResult {
    pub length: u32,
    pub message: String,
    pub retry_after: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamMarker {
    pub id: String,
    pub created_at: String,
    pub position_seconds: u64,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteThemeImages {
    #[serde(default)]
    pub animated: HashMap<String, String>,
    #[serde(default)]
    pub r#static: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteImages {
    pub dark: Option<HelixCheermoteThemeImages>,
    pub light: Option<HelixCheermoteThemeImages>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteTier {
    pub min_bits: u64,
    pub id: String,
    pub color: String,
    #[serde(default)]
    pub images: HelixCheermoteImages,
    #[serde(default)]
    pub can_cheer: bool,
    #[serde(default)]
    pub show_in_bits_card: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermote {
    pub prefix: String,
    #[serde(default)]
    pub tiers: Vec<HelixCheermoteTier>,
    #[serde(rename = "type", default)]
    pub cheermote_type: String,
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub last_updated: String,
    #[serde(default)]
    pub is_charitable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chatter {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChattersPage {
    pub chatters: Vec<Chatter>,
    pub total: u64,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelFollower {
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
    pub followed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelFollowersPage {
    pub followers: Vec<ChannelFollower>,
    pub total: u64,
    pub cursor: Option<String>,
}
