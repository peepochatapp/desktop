use std::collections::HashSet;

use crate::{ChatMessage, ChatReply};

pub const BLOCKED_USER_DISPLAY_NAME: &str = "Blocked User";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockedUsers {
    ids: HashSet<String>,
    logins: HashSet<String>,
}

fn normalize_blocked_login(login: &str) -> String {
    let trimmed = login.trim();
    trimmed.strip_prefix('@').unwrap_or(trimmed).to_lowercase()
}

impl BlockedUsers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut blocked = Self::new();
        for (user_id, login) in entries {
            blocked.insert(user_id, login);
        }
        blocked
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.logins.is_empty()
    }

    pub fn contains(&self, user_id: Option<&str>, login: &str) -> bool {
        if user_id.is_some_and(|id| !id.is_empty() && self.ids.contains(id)) {
            return true;
        }
        self.contains_login(login)
    }

    pub fn contains_login(&self, login: &str) -> bool {
        let login = normalize_blocked_login(login);
        !login.is_empty() && self.logins.contains(&login)
    }

    pub fn matches_message(&self, message: &ChatMessage) -> bool {
        self.contains(message.user_id.as_deref(), &message.user_name)
    }

    pub fn insert(&mut self, user_id: &str, login: &str) -> bool {
        let user_id = user_id.trim();
        let login = normalize_blocked_login(login);
        let mut changed = false;
        if !user_id.is_empty() {
            changed |= self.ids.insert(user_id.to_owned());
        }
        if !login.is_empty() {
            changed |= self.logins.insert(login);
        }
        changed
    }

    pub fn remove(&mut self, user_id: &str, login: &str) -> bool {
        let removed_id = self.ids.remove(user_id.trim());
        let removed_login = self.logins.remove(&normalize_blocked_login(login));
        removed_id || removed_login
    }
}

pub fn mask_blocked_reply(reply: &ChatReply) -> ChatReply {
    ChatReply {
        parent_display_name: BLOCKED_USER_DISPLAY_NAME.to_owned(),
        parent_color: None,
        ..reply.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_by_id_or_normalized_login() {
        let blocked = BlockedUsers::from_entries([("42", "Nightbot")]);
        assert!(blocked.contains(Some("42"), "renamed"));
        assert!(blocked.contains(None, " @NightBot "));
        assert!(blocked.contains(Some("7"), "nightbot"));
        assert!(!blocked.contains(Some("7"), "someone"));
        assert!(!blocked.contains(Some(""), ""));
        assert!(!blocked.contains_login("@"));
    }

    #[test]
    fn insert_and_remove_report_changes() {
        let mut blocked = BlockedUsers::new();
        assert!(blocked.is_empty());
        assert!(blocked.insert("1", "Alpha"));
        assert!(!blocked.insert("1", "alpha"));
        assert!(!blocked.is_empty());
        assert!(blocked.remove("1", "ALPHA"));
        assert!(!blocked.remove("1", "alpha"));
        assert!(blocked.is_empty());
        assert!(!blocked.insert(" ", " "));
    }

    #[test]
    fn masks_reply_parent_identity() {
        let reply = ChatReply {
            parent_message_id: "m".into(),
            thread_root_message_id: "r".into(),
            parent_display_name: "Nightbot".into(),
            parent_user_name: "nightbot".into(),
            parent_body: "hello".into(),
            parent_color: Some("#ff0000".into()),
        };
        let masked = mask_blocked_reply(&reply);
        assert_eq!(masked.parent_display_name, BLOCKED_USER_DISPLAY_NAME);
        assert_eq!(masked.parent_color, None);
        assert_eq!(masked.parent_user_name, "nightbot");
        assert_eq!(masked.parent_body, "hello");
    }
}
