#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatCommandDefinition {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    pub aliases: &'static [&'static str],
    pub usage_detail: Option<&'static str>,
}

pub const ANNOUNCEMENT_COLORS: &[&str] = &["primary", "blue", "green", "orange", "purple"];

pub fn is_announcement_color(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    ANNOUNCEMENT_COLORS.contains(&lower.as_str())
}

pub const CHAT_COMMAND_DEFINITIONS: &[ChatCommandDefinition] = &[
    ChatCommandDefinition {
        name: "announce",
        usage: "[color] <message>",
        description: "Send a chat announcement",
        aliases: &[],
        usage_detail: Some(
            "Colors: primary, blue, green, orange, purple (if no color or invalid color, primary is used)",
        ),
    },
    ChatCommandDefinition {
        name: "ban",
        usage: "<username> [reason]",
        description: "Permanently ban a user",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "block",
        usage: "<username>",
        description: "Block a user on Twitch",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "commercial",
        usage: "[seconds]",
        description: "Start a commercial (broadcaster only)",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "clear",
        usage: "",
        description: "Clear all chat messages",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "emoteonly",
        usage: "",
        description: "Emote-only mode on",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "emoteonlyoff",
        usage: "",
        description: "Emote-only mode off",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "followers",
        usage: "[duration]",
        description: "Followers-only mode on",
        aliases: &[],
        usage_detail: Some(
            "Plain numbers are minutes. Units m, h, d, w and mo are also accepted (e.g. 30m, 1 week). Max 3 months.",
        ),
    },
    ChatCommandDefinition {
        name: "followersoff",
        usage: "",
        description: "Followers-only mode off",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "marker",
        usage: "[description]",
        description: "Add a stream marker",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "me",
        usage: "<action>",
        description: "Send an action message",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "mod",
        usage: "<username>",
        description: "Grant moderator",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "mods",
        usage: "",
        description: "List channel moderators",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "raid",
        usage: "<username>",
        description: "Raid another channel",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "unraid",
        usage: "",
        description: "Cancel a pending raid",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "slow",
        usage: "[seconds]",
        description: "Slow mode on",
        aliases: &[],
        usage_detail: Some("Between 3 and 120 seconds. Defaults to 30 seconds."),
    },
    ChatCommandDefinition {
        name: "slowoff",
        usage: "",
        description: "Slow mode off",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "subscribers",
        usage: "",
        description: "Subscribers-only mode on",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "subscribersoff",
        usage: "",
        description: "Subscribers-only mode off",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "timeout",
        usage: "<username> [duration] [reason]",
        description: "Timeout a user",
        aliases: &[],
        usage_detail: Some(
            "Plain numbers are seconds. Units s, m, h, d and w are also accepted (e.g. 10m, 1d2h). Defaults to 10 minutes, max 2 weeks.",
        ),
    },
    ChatCommandDefinition {
        name: "untimeout",
        usage: "<username>",
        description: "Remove a timeout",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "unban",
        usage: "<username>",
        description: "Unban a user",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "unblock",
        usage: "<username>",
        description: "Unblock a user on Twitch",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "unmod",
        usage: "<username>",
        description: "Remove moderator",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "uniquechat",
        usage: "",
        description: "Unique chat mode on",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "uniquechatoff",
        usage: "",
        description: "Unique chat mode off",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "vip",
        usage: "<username>",
        description: "Grant VIP",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "vips",
        usage: "",
        description: "List channel VIPs",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "unvip",
        usage: "<username>",
        description: "Remove VIP",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "user",
        usage: "<username>",
        description: "Open a user card",
        aliases: &[],
        usage_detail: None,
    },
    ChatCommandDefinition {
        name: "shoutout",
        usage: "<username>",
        description: "Send a shoutout",
        aliases: &["so"],
        usage_detail: None,
    },
];

pub fn resolve_command_definition(token: &str) -> Option<&'static ChatCommandDefinition> {
    let normalized = token.to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    CHAT_COMMAND_DEFINITIONS.iter().find(|command| {
        command.name == normalized || command.aliases.iter().any(|alias| *alias == normalized)
    })
}

pub fn is_known_command(token: &str) -> bool {
    resolve_command_definition(token).is_some()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn resolves_names_and_aliases_case_insensitively() {
        assert_eq!(
            resolve_command_definition("BAN").map(|c| c.name),
            Some("ban")
        );
        assert_eq!(
            resolve_command_definition("So").map(|c| c.name),
            Some("shoutout")
        );
        assert_eq!(resolve_command_definition(""), None);
        assert_eq!(resolve_command_definition("ba"), None);
    }
}
