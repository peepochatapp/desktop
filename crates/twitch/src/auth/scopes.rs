use std::collections::HashSet;

pub const SCOPE_READ_FOLLOWERS: &str = "moderator:read:followers";

pub const TWITCH_OAUTH_SCOPES: &[&str] = &[
    "user:read:emotes",
    "user:read:chat",
    "chat:read",
    "chat:edit",
    "moderation:read",
    "moderator:manage:banned_users",
    "moderator:manage:automod",
    SCOPE_READ_FOLLOWERS,
    "moderator:read:blocked_terms",
    "moderator:read:unban_requests",
    "moderator:read:moderators",
    "moderator:read:vips",
    "moderator:read:suspicious_users",
    "moderator:read:warnings",
    "channel:manage:moderators",
    "moderator:manage:announcements",
    "moderator:manage:chat_settings",
    "moderator:manage:chat_messages",
    "moderator:manage:shoutouts",
    "channel:edit:commercial",
    "channel:manage:raids",
    "channel:manage:broadcast",
    "channel:manage:vips",
    "user:read:follows",
    "user:read:blocked_users",
    "user:manage:blocked_users",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeInfo {
    pub scope: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeGroup {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub scopes: &'static [ScopeInfo],
}

pub const TWITCH_OAUTH_SCOPE_GROUPS: &[ScopeGroup] = &[
    ScopeGroup {
        id: "chat",
        title: "Chat",
        description: "Core permissions for reading and sending messages.",
        scopes: &[
            ScopeInfo {
                scope: "chat:read",
                label: "Read chat",
                description: "Connect to channels and display live chat messages.",
            },
            ScopeInfo {
                scope: "chat:edit",
                label: "Send messages",
                description: "Send messages, replies, and chat commands from your account.",
            },
            ScopeInfo {
                scope: "user:read:chat",
                label: "Chat events",
                description: "Read chat messages and related moderation activity.",
            },
            ScopeInfo {
                scope: "user:read:emotes",
                label: "Subscribed emotes",
                description: "Load emotes from channels you are subscribed to.",
            },
        ],
    },
    ScopeGroup {
        id: "moderation",
        title: "Moderation",
        description: "Tools for moderating chat when you have mod permissions.",
        scopes: &[
            ScopeInfo {
                scope: "moderation:read",
                label: "View moderation info",
                description: "See moderator status on user cards.",
            },
            ScopeInfo {
                scope: "moderator:manage:banned_users",
                label: "Ban & timeout users",
                description: "Timeout, ban, and unban users from chat.",
            },
            ScopeInfo {
                scope: "moderator:manage:chat_messages",
                label: "Delete messages",
                description: "Remove individual chat messages as a moderator.",
            },
            ScopeInfo {
                scope: "moderator:manage:chat_settings",
                label: "Chat settings",
                description: "Change slow mode, follower mode, and other chat settings.",
            },
            ScopeInfo {
                scope: "moderator:manage:automod",
                label: "Automod queue",
                description: "Review and manage held Automod messages as a moderator.",
            },
            ScopeInfo {
                scope: SCOPE_READ_FOLLOWERS,
                label: "View followers",
                description: "Show follow dates on user cards in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:blocked_terms",
                label: "Blocked terms",
                description: "View blocked terms in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:unban_requests",
                label: "Unban requests",
                description: "View unban requests in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:moderators",
                label: "View moderators",
                description: "View moderators in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:vips",
                label: "View VIPs",
                description: "View VIPs in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:suspicious_users",
                label: "Suspicious users",
                description: "View suspicious user status in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:read:warnings",
                label: "Chat warnings",
                description: "View chat warnings in channels you moderate.",
            },
            ScopeInfo {
                scope: "moderator:manage:announcements",
                label: "Announcements",
                description: "Send highlighted announcement messages in chat.",
            },
            ScopeInfo {
                scope: "moderator:manage:shoutouts",
                label: "Shoutouts",
                description: "Give shoutouts to other channels from chat.",
            },
            ScopeInfo {
                scope: "channel:manage:moderators",
                label: "Manage moderators",
                description: "Add or remove moderators for a channel you manage.",
            },
            ScopeInfo {
                scope: "channel:manage:vips",
                label: "Manage VIPs",
                description: "Add or remove VIP badges for a channel you manage.",
            },
        ],
    },
    ScopeGroup {
        id: "broadcast",
        title: "Broadcast & channel",
        description: "Stream and channel management actions from chat.",
        scopes: &[
            ScopeInfo {
                scope: "channel:edit:commercial",
                label: "Run commercials",
                description: "Start ad breaks when you are streaming.",
            },
            ScopeInfo {
                scope: "channel:manage:raids",
                label: "Start raids",
                description: "Raid another channel from chat.",
            },
            ScopeInfo {
                scope: "channel:manage:broadcast",
                label: "Edit stream info",
                description: "Update your stream title and category.",
            },
            ScopeInfo {
                scope: "user:read:follows",
                label: "Following list",
                description: "Load the channels you follow when adding a channel.",
            },
            ScopeInfo {
                scope: "user:read:blocked_users",
                label: "View blocked users",
                description: "Load your Twitch block list to hide blocked chatters.",
            },
            ScopeInfo {
                scope: "user:manage:blocked_users",
                label: "Block users",
                description: "Block and unblock users from your Twitch account.",
            },
        ],
    },
];

pub fn missing_required_scopes<S: AsRef<str>>(granted_scopes: &[S]) -> Vec<&'static str> {
    let granted: HashSet<&str> = granted_scopes.iter().map(AsRef::as_ref).collect();
    TWITCH_OAUTH_SCOPES
        .iter()
        .copied()
        .filter(|scope| !granted.contains(scope))
        .collect()
}

pub fn has_required_scopes<S: AsRef<str>>(granted_scopes: &[S]) -> bool {
    missing_required_scopes(granted_scopes).is_empty()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn describes_every_requested_scope_exactly_once() {
        let mut described: Vec<&str> = TWITCH_OAUTH_SCOPE_GROUPS
            .iter()
            .flat_map(|group| group.scopes.iter().map(|info| info.scope))
            .collect();
        let unique: HashSet<&str> = described.iter().copied().collect();
        assert_eq!(unique.len(), described.len());

        described.sort_unstable();
        let mut expected: Vec<&str> = TWITCH_OAUTH_SCOPES.to_vec();
        expected.sort_unstable();
        assert_eq!(described, expected);
    }

    #[test]
    fn has_unique_group_ids_and_non_empty_copy() {
        let ids: HashSet<&str> = TWITCH_OAUTH_SCOPE_GROUPS
            .iter()
            .map(|group| group.id)
            .collect();
        assert_eq!(ids.len(), TWITCH_OAUTH_SCOPE_GROUPS.len());

        for group in TWITCH_OAUTH_SCOPE_GROUPS {
            assert!(!group.title.trim().is_empty());
            assert!(!group.scopes.is_empty());
            for info in group.scopes {
                assert!(!info.label.trim().is_empty());
                assert!(!info.description.trim().is_empty());
            }
        }
    }

    #[test]
    fn checks_required_scopes() {
        assert!(has_required_scopes(TWITCH_OAUTH_SCOPES));
        assert!(!has_required_scopes(&["chat:read", "chat:edit"]));
        let missing = missing_required_scopes(&["chat:read"]);
        assert!(!missing.contains(&"chat:read"));
        assert!(missing.contains(&"chat:edit"));
        assert_eq!(missing.len(), TWITCH_OAUTH_SCOPES.len() - 1);
    }
}
