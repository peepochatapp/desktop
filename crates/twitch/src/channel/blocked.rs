use std::collections::HashSet;

use peepochat_model::ChatReply;

pub const BLOCKED_USER_DISPLAY_NAME: &str = "Blocked User";

pub fn is_blocked_user(
    blocked_ids: &HashSet<String>,
    blocked_logins: &HashSet<String>,
    user_id: Option<&str>,
    login: Option<&str>,
) -> bool {
    if let Some(uid) = user_id.filter(|id| !id.is_empty())
        && blocked_ids.contains(uid)
    {
        return true;
    }

    if let Some(raw_login) = login {
        let normalized = raw_login
            .strip_prefix('@')
            .unwrap_or(raw_login)
            .trim()
            .to_lowercase();
        if !normalized.is_empty() && blocked_logins.contains(&normalized) {
            return true;
        }
    }

    false
}

pub fn mask_reply_for_blocked_user(reply: &ChatReply) -> ChatReply {
    let mut masked = reply.clone();
    masked.parent_display_name = BLOCKED_USER_DISPLAY_NAME.to_string();
    masked.parent_color = None;
    masked
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn detects_blocked_users_and_masks_replies() {
        let ids: HashSet<String> = ["42".to_string()].into_iter().collect();
        let logins: HashSet<String> = ["troll".to_string()].into_iter().collect();

        assert!(is_blocked_user(&ids, &logins, Some("42"), None));
        assert!(is_blocked_user(&ids, &logins, None, Some("@Troll ")));
        assert!(!is_blocked_user(&ids, &logins, Some("99"), Some("nice")));

        let reply = ChatReply {
            parent_message_id: "m1".to_string(),
            thread_root_message_id: "m0".to_string(),
            parent_display_name: "Troll".to_string(),
            parent_user_name: "troll".to_string(),
            parent_body: "hi".to_string(),
            parent_color: Some("#ff0000".to_string()),
        };
        let masked = mask_reply_for_blocked_user(&reply);
        assert_eq!(masked.parent_display_name, BLOCKED_USER_DISPLAY_NAME);
        assert_eq!(masked.parent_color, None);
        assert_eq!(masked.parent_message_id, "m1");
    }
}
