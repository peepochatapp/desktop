pub const SCOPE_ANNOUNCEMENTS: &str = "moderator:manage:announcements";
pub const SCOPE_CHAT_SETTINGS: &str = "moderator:manage:chat_settings";
pub const SCOPE_CHAT_MESSAGES: &str = "moderator:manage:chat_messages";
pub const SCOPE_SHOUTOUTS: &str = "moderator:manage:shoutouts";
pub const SCOPE_BANNED_USERS: &str = "moderator:manage:banned_users";
pub const SCOPE_MODERATORS: &str = "channel:manage:moderators";
pub const SCOPE_MODERATION_READ: &str = "moderation:read";
pub const SCOPE_VIPS: &str = "channel:manage:vips";
pub const SCOPE_COMMERCIAL: &str = "channel:edit:commercial";
pub const SCOPE_RAIDS: &str = "channel:manage:raids";
pub const SCOPE_BROADCAST: &str = "channel:manage:broadcast";
pub const SCOPE_BLOCKED_USERS_READ: &str = "user:read:blocked_users";
pub const SCOPE_BLOCKED_USERS_MANAGE: &str = "user:manage:blocked_users";

pub const ALL_COMMAND_SCOPES: &[&str] = &[
    SCOPE_ANNOUNCEMENTS,
    SCOPE_CHAT_SETTINGS,
    SCOPE_CHAT_MESSAGES,
    SCOPE_SHOUTOUTS,
    SCOPE_BANNED_USERS,
    SCOPE_MODERATORS,
    SCOPE_MODERATION_READ,
    SCOPE_VIPS,
    SCOPE_COMMERCIAL,
    SCOPE_RAIDS,
    SCOPE_BROADCAST,
    SCOPE_BLOCKED_USERS_READ,
    SCOPE_BLOCKED_USERS_MANAGE,
];
