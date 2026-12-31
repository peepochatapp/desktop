use peepochat_model::{MessageFlags, NoticeActor, TwitchUser};
use serde::{Deserialize, Serialize};

use crate::util::encode_uri_component;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserCardTarget {
    pub user_id: Option<String>,
    pub user_name: String,
    pub display_name: String,
    pub color: Option<String>,
    pub flags: MessageFlags,
    pub channel_login: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatterTargetInput {
    pub user_id: Option<String>,
    pub login: String,
    pub display_name: String,
    pub color: Option<String>,
    pub flags: MessageFlags,
}

pub fn user_card_target_key(target: &UserCardTarget) -> String {
    if let Some(user_id) = target.user_id.as_deref().filter(|id| !id.is_empty()) {
        return format!("id:{user_id}");
    }
    format!("login:{}", target.user_name.to_lowercase())
}

pub fn create_empty_user_card_flags() -> MessageFlags {
    MessageFlags::default()
}

pub fn create_user_card_target_from_notice_actor(
    actor: &NoticeActor,
    channel_login: Option<&str>,
) -> UserCardTarget {
    UserCardTarget {
        user_id: actor.user_id.clone(),
        user_name: actor.user_name.clone(),
        display_name: actor.display_name.clone(),
        color: actor.color.clone(),
        flags: create_empty_user_card_flags(),
        channel_login: channel_login.map(str::to_string),
    }
}

pub fn create_user_card_target_from_twitch_user(
    user: &TwitchUser,
    channel_login: &str,
) -> UserCardTarget {
    let mut flags = create_empty_user_card_flags();
    flags.is_broadcaster = user.login.eq_ignore_ascii_case(channel_login);
    UserCardTarget {
        user_id: Some(user.id.clone()),
        user_name: user.login.clone(),
        display_name: user.display_name.clone(),
        color: None,
        flags,
        channel_login: None,
    }
}

pub fn create_user_card_target_from_chatter(
    chatter: &ChatterTargetInput,
    channel_login: &str,
) -> UserCardTarget {
    UserCardTarget {
        user_id: chatter.user_id.clone(),
        user_name: chatter.login.clone(),
        display_name: chatter.display_name.clone(),
        color: chatter.color.clone(),
        flags: chatter.flags,
        channel_login: Some(channel_login.to_string()),
    }
}

pub fn twitch_channel_url(login: &str) -> String {
    format!("https://www.twitch.tv/{}", encode_uri_component(login))
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn builds_keys_targets_and_urls() {
        let user = TwitchUser {
            id: "42".to_string(),
            login: "Streamer".to_string(),
            display_name: "Streamer".to_string(),
            profile_image_url: String::new(),
            offline_image_url: String::new(),
            description: String::new(),
            created_at: None,
            broadcaster_type: String::new(),
        };
        let target = create_user_card_target_from_twitch_user(&user, "streamer");
        assert!(target.flags.is_broadcaster);
        assert_eq!(user_card_target_key(&target), "id:42");

        let login_only = UserCardTarget {
            user_id: None,
            user_name: "Viewer".to_string(),
            display_name: "Viewer".to_string(),
            color: None,
            flags: create_empty_user_card_flags(),
            channel_login: None,
        };
        assert_eq!(user_card_target_key(&login_only), "login:viewer");
        assert_eq!(twitch_channel_url("a/b"), "https://www.twitch.tv/a%2Fb");
    }
}
