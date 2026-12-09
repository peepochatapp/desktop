use peepochat_model::SelfChatState;
use serde::{Deserialize, Serialize};

use crate::commands::scopes::{
    SCOPE_BANNED_USERS, SCOPE_CHAT_MESSAGES, SCOPE_MODERATORS, SCOPE_VIPS,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContext {
    pub id: String,
    pub login: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModerationTarget {
    pub user_id: Option<String>,
    pub user_name: String,
    pub is_broadcaster: bool,
    pub is_moderator: bool,
}

pub fn has_moderation_scope(account: Option<&AccountContext>, scope: &str) -> bool {
    account.is_some_and(|acc| acc.scopes.iter().any(|granted| granted == scope))
}

pub fn actor_is_broadcaster(
    account: Option<&AccountContext>,
    broadcaster_id: Option<&str>,
) -> bool {
    match (account, broadcaster_id) {
        (Some(acc), Some(bid)) if !bid.is_empty() => acc.id == bid,
        _ => false,
    }
}

pub fn actor_is_broadcaster_in_channel(
    account: Option<&AccountContext>,
    broadcaster_id: Option<&str>,
    channel_login: Option<&str>,
    self_state: Option<&SelfChatState>,
) -> bool {
    let Some(acc) = account else {
        return false;
    };

    actor_is_broadcaster(Some(acc), broadcaster_id)
        || self_state.is_some_and(|state| state.is_broadcaster)
        || channel_login
            .is_some_and(|login| !login.is_empty() && acc.login.eq_ignore_ascii_case(login))
}

pub fn actor_can_moderate(
    account: Option<&AccountContext>,
    broadcaster_id: Option<&str>,
    self_state: Option<&SelfChatState>,
    channel_login: Option<&str>,
) -> bool {
    let Some(acc) = account else {
        return false;
    };

    let is_broadcaster =
        actor_is_broadcaster_in_channel(Some(acc), broadcaster_id, channel_login, self_state);
    is_broadcaster || self_state.is_some_and(|state| state.is_moderator)
}

pub fn can_delete_chat_messages(account: Option<&AccountContext>) -> bool {
    has_moderation_scope(account, SCOPE_CHAT_MESSAGES)
}

pub fn can_ban_or_timeout_users(account: Option<&AccountContext>) -> bool {
    has_moderation_scope(account, SCOPE_BANNED_USERS)
}

pub fn can_manage_moderators(account: Option<&AccountContext>) -> bool {
    has_moderation_scope(account, SCOPE_MODERATORS)
}

pub fn can_manage_vips(account: Option<&AccountContext>) -> bool {
    has_moderation_scope(account, SCOPE_VIPS)
}

pub fn can_moderate_target(
    account: Option<&AccountContext>,
    broadcaster_id: Option<&str>,
    channel_login: &str,
    self_state: Option<&SelfChatState>,
    target: &ModerationTarget,
) -> bool {
    if !can_ban_or_timeout_users(account) {
        return false;
    }
    if !actor_can_moderate(account, broadcaster_id, self_state, None) {
        return false;
    }
    let (Some(acc), Some(bid)) = (account, broadcaster_id.filter(|id| !id.is_empty())) else {
        return false;
    };

    let is_self = target
        .user_id
        .as_deref()
        .is_some_and(|uid| !uid.is_empty() && acc.id == uid)
        || acc.login.eq_ignore_ascii_case(&target.user_name);
    if is_self {
        return false;
    }

    let is_target_broadcaster = target.is_broadcaster
        || target
            .user_id
            .as_deref()
            .is_some_and(|uid| !uid.is_empty() && uid == bid)
        || target.user_name.eq_ignore_ascii_case(channel_login);
    if is_target_broadcaster {
        return false;
    }

    actor_is_broadcaster(Some(acc), Some(bid))
        || (self_state.is_some_and(|state| state.is_moderator) && !target.is_moderator)
}

pub fn can_delete_message_in_channel(
    account: Option<&AccountContext>,
    broadcaster_id: Option<&str>,
    channel_login: Option<&str>,
    self_state: Option<&SelfChatState>,
) -> bool {
    can_delete_chat_messages(account)
        && actor_can_moderate(account, broadcaster_id, self_state, channel_login)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BROADCASTER_ID: &str = "1";
    const CHANNEL: &str = "streamer";

    fn account(id: &str, login: &str, scopes: &[&str]) -> AccountContext {
        AccountContext {
            id: id.to_string(),
            login: login.to_string(),
            scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    fn default_account() -> AccountContext {
        account("100", "modder", &[SCOPE_BANNED_USERS, SCOPE_CHAT_MESSAGES])
    }

    fn self_state(is_broadcaster: bool, is_moderator: bool, is_vip: bool) -> SelfChatState {
        SelfChatState {
            channel: CHANNEL.to_string(),
            room_id: Some(BROADCASTER_ID.to_string()),
            display_name: "Modder".to_string(),
            color: None,
            badges: Vec::new(),
            is_broadcaster,
            is_moderator,
            is_subscriber: false,
            is_vip,
        }
    }

    fn viewer() -> ModerationTarget {
        ModerationTarget {
            user_id: Some("200".to_string()),
            user_name: "viewer".to_string(),
            is_broadcaster: false,
            is_moderator: false,
        }
    }

    #[test]
    fn actor_can_moderate_checks_account_broadcaster_and_mod_signals() {
        assert!(!actor_can_moderate(
            None,
            Some(BROADCASTER_ID),
            Some(&self_state(false, true, false)),
            None
        ));
        assert!(actor_can_moderate(
            Some(&account(BROADCASTER_ID, "modder", &[])),
            Some(BROADCASTER_ID),
            None,
            None
        ));
        assert!(actor_can_moderate(
            Some(&default_account()),
            None,
            Some(&self_state(true, false, false)),
            None
        ));
        assert!(actor_can_moderate(
            Some(&account("100", "Streamer", &[])),
            None,
            None,
            Some("STREAMER")
        ));
        assert!(actor_can_moderate(
            Some(&default_account()),
            Some(BROADCASTER_ID),
            Some(&self_state(false, true, false)),
            None
        ));
        assert!(!actor_can_moderate(
            Some(&default_account()),
            Some(BROADCASTER_ID),
            Some(&self_state(false, false, true)),
            None
        ));
        assert!(!actor_can_moderate(
            Some(&default_account()),
            Some(BROADCASTER_ID),
            None,
            Some("elsewhere")
        ));
    }

    #[test]
    fn actor_is_broadcaster_in_channel_excludes_moderators() {
        assert!(actor_is_broadcaster_in_channel(
            Some(&account("100", "streamer", &[])),
            None,
            Some("Streamer"),
            None
        ));
        assert!(!actor_is_broadcaster_in_channel(
            Some(&default_account()),
            Some(BROADCASTER_ID),
            None,
            Some(&self_state(false, true, false))
        ));
        assert!(!actor_is_broadcaster_in_channel(
            None,
            Some(BROADCASTER_ID),
            None,
            Some(&self_state(true, false, false))
        ));
    }

    #[test]
    fn can_moderate_target_enforces_scope_hierarchy_and_self_broadcaster_guards() {
        let mod_state = self_state(false, true, false);
        let acc = default_account();

        assert!(can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &viewer()
        ));
        assert!(!can_moderate_target(
            Some(&account("100", "modder", &[SCOPE_CHAT_MESSAGES])),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &viewer()
        ));
        assert!(!can_moderate_target(
            Some(&acc),
            None,
            CHANNEL,
            Some(&mod_state),
            &viewer()
        ));
        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&self_state(false, false, false)),
            &viewer()
        ));
        assert!(!can_moderate_target(
            None,
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &viewer()
        ));

        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &ModerationTarget {
                user_id: Some("100".to_string()),
                user_name: "someone".to_string(),
                is_broadcaster: false,
                is_moderator: false,
            }
        ));
        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &ModerationTarget {
                user_id: None,
                user_name: "MODDER".to_string(),
                is_broadcaster: false,
                is_moderator: false,
            }
        ));

        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &ModerationTarget {
                user_id: Some(BROADCASTER_ID.to_string()),
                user_name: "renamed".to_string(),
                is_broadcaster: false,
                is_moderator: false,
            }
        ));
        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &ModerationTarget {
                user_id: None,
                user_name: "STREAMER".to_string(),
                is_broadcaster: false,
                is_moderator: false,
            }
        ));
        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &ModerationTarget {
                user_id: Some("300".to_string()),
                user_name: "other".to_string(),
                is_broadcaster: true,
                is_moderator: false,
            }
        ));

        let other_mod = ModerationTarget {
            user_id: Some("300".to_string()),
            user_name: "othermod".to_string(),
            is_broadcaster: false,
            is_moderator: true,
        };
        assert!(!can_moderate_target(
            Some(&acc),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&mod_state),
            &other_mod
        ));
        assert!(can_moderate_target(
            Some(&account(
                BROADCASTER_ID,
                CHANNEL,
                &[SCOPE_BANNED_USERS, SCOPE_CHAT_MESSAGES]
            )),
            Some(BROADCASTER_ID),
            CHANNEL,
            Some(&self_state(true, false, false)),
            &other_mod
        ));
    }

    #[test]
    fn can_delete_message_in_channel_checks_scope_and_rights() {
        let acc = default_account();
        let mod_state = self_state(false, true, false);
        assert!(can_delete_message_in_channel(
            Some(&acc),
            Some(BROADCASTER_ID),
            None,
            Some(&mod_state)
        ));
        assert!(!can_delete_message_in_channel(
            Some(&account("100", "modder", &[SCOPE_BANNED_USERS])),
            Some(BROADCASTER_ID),
            None,
            Some(&mod_state)
        ));
        assert!(!can_delete_message_in_channel(
            Some(&acc),
            Some(BROADCASTER_ID),
            None,
            None
        ));
        assert!(can_delete_message_in_channel(
            Some(&account("100", "Streamer", &[SCOPE_CHAT_MESSAGES])),
            None,
            Some("streamer"),
            None
        ));
    }
}
