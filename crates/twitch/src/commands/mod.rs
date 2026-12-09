pub mod completion;
pub mod definitions;
pub mod durations;
pub mod parse;
pub mod scopes;

use peepochat_model::SelfChatState;
use serde::{Deserialize, Serialize};

pub use completion::*;
pub use definitions::*;
pub use durations::*;
pub use parse::*;
pub use scopes::*;

use crate::helix::{ChatSettingsUpdate, HelixClient};
use crate::ivr;
use crate::moderation::AccountContext;
use crate::user_card::{UserCardTarget, create_user_card_target_from_twitch_user};

pub const DEFAULT_TIMEOUT_SECONDS: u64 = 10 * 60;
pub const DEFAULT_COMMERCIAL_SECONDS: u32 = 30;
pub const DEFAULT_SLOW_SECONDS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandFeedbackLevel {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatCommandResult {
    NotHandled,
    Feedback {
        level: CommandFeedbackLevel,
        message: String,
    },
    Me {
        text: String,
    },
    OpenUserCard {
        target: UserCardTarget,
    },
    BlockedUserChanged {
        user_id: String,
        login: String,
        blocked: bool,
        message: String,
    },
}

impl ChatCommandResult {
    pub fn info(message: impl Into<String>) -> Self {
        Self::Feedback {
            level: CommandFeedbackLevel::Info,
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::Feedback {
            level: CommandFeedbackLevel::Error,
            message: message.into(),
        }
    }

    pub fn feedback_message(&self) -> Option<&str> {
        match self {
            ChatCommandResult::Feedback { message, .. }
            | ChatCommandResult::BlockedUserChanged { message, .. } => Some(message.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatCommandContext<'a> {
    pub account: Option<&'a AccountContext>,
    pub channel_login: &'a str,
    pub broadcaster_id: Option<&'a str>,
    pub self_state: Option<&'a SelfChatState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedCommand {
    ListMods {
        channel_login: String,
    },
    ListVips {
        channel_login: String,
    },
    OpenUserCard {
        login: String,
        channel_login: String,
    },
    BlockUser {
        account_id: String,
        login: String,
    },
    UnblockUser {
        account_id: String,
        login: String,
    },
    Announce {
        broadcaster_id: String,
        moderator_id: String,
        message: String,
        color: Option<String>,
    },
    Ban {
        broadcaster_id: String,
        moderator_id: String,
        login: String,
        display_login: String,
        reason: Option<String>,
    },
    Timeout {
        broadcaster_id: String,
        moderator_id: String,
        login: String,
        display_login: String,
        duration_seconds: u64,
        reason: Option<String>,
    },
    Unban {
        broadcaster_id: String,
        moderator_id: String,
        login: String,
        display_login: String,
    },
    ClearChat {
        broadcaster_id: String,
        moderator_id: String,
    },
    UpdateChatSettings {
        broadcaster_id: String,
        moderator_id: String,
        command_name: String,
        settings: ChatSettingsUpdate,
    },
    Commercial {
        broadcaster_id: String,
        length: u32,
    },
    Marker {
        broadcaster_id: String,
        description: Option<String>,
    },
    SetModerator {
        broadcaster_id: String,
        login: String,
        display_login: String,
        moderated: bool,
    },
    StartRaid {
        broadcaster_id: String,
        login: String,
        display_login: String,
    },
    CancelRaid {
        broadcaster_id: String,
    },
    SetVip {
        broadcaster_id: String,
        login: String,
        display_login: String,
        is_vip: bool,
    },
    Shoutout {
        broadcaster_id: String,
        moderator_id: String,
        login: String,
        display_login: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatCommandPlan {
    Immediate(ChatCommandResult),
    Execute(PlannedCommand),
}

fn has_scope(account: &AccountContext, scope: &str) -> bool {
    account.scopes.iter().any(|s| s == scope)
}

fn missing_scope_result(scope: &str) -> ChatCommandPlan {
    ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
        "Missing permission ({scope}). Sign out and sign back in to grant updated scopes."
    )))
}

fn actor_is_broadcaster(account: &AccountContext, broadcaster_id: &str) -> bool {
    !broadcaster_id.is_empty() && account.id == broadcaster_id
}

fn actor_can_moderate(
    account: &AccountContext,
    broadcaster_id: &str,
    self_state: Option<&SelfChatState>,
) -> bool {
    actor_is_broadcaster(account, broadcaster_id)
        || self_state.is_some_and(|state| state.is_moderator)
}

fn require_login(login: &str) -> Result<String, String> {
    let normalized = login.strip_prefix('@').unwrap_or(login).trim();
    if normalized.is_empty() {
        return Err("A username is required.".to_string());
    }
    Ok(normalized.to_string())
}

fn parse_optional_positive_u32(value: Option<&str>, fallback: u32) -> Result<u32, String> {
    let Some(raw) = value.filter(|s| !s.is_empty()) else {
        return Ok(fallback);
    };
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("\"{raw}\" is not a valid number."));
    }
    match raw.parse::<u32>() {
        Ok(parsed) if parsed > 0 => Ok(parsed),
        _ => Err(format!("\"{raw}\" is not a valid number.")),
    }
}

pub fn format_user_list(label: &str, logins: &[&str]) -> String {
    if logins.is_empty() {
        return format!("{label}: (none)");
    }
    format!("{label}: {}", logins.join(", "))
}

pub fn plan_chat_command(input: &str, context: &ChatCommandContext<'_>) -> ChatCommandPlan {
    let Some(command) = parse_slash_command(input) else {
        return ChatCommandPlan::Immediate(ChatCommandResult::NotHandled);
    };

    if !is_known_command(&command.name) {
        return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
            "Unknown command: /{}",
            command.name
        )));
    }

    let Some(account) = context.account else {
        return ChatCommandPlan::Immediate(ChatCommandResult::error(
            "Sign in with Twitch to use chat commands.",
        ));
    };

    match command.name.as_str() {
        "mods" => {
            return ChatCommandPlan::Execute(PlannedCommand::ListMods {
                channel_login: context.channel_login.to_string(),
            });
        }
        "vips" => {
            return ChatCommandPlan::Execute(PlannedCommand::ListVips {
                channel_login: context.channel_login.to_string(),
            });
        }
        "user" => {
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Usage: /user <username>",
                ));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            return ChatCommandPlan::Execute(PlannedCommand::OpenUserCard {
                login: normalized,
                channel_login: context.channel_login.to_string(),
            });
        }
        "block" | "unblock" => {
            if !has_scope(account, SCOPE_BLOCKED_USERS_MANAGE) {
                return missing_scope_result(SCOPE_BLOCKED_USERS_MANAGE);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
                    "Usage: /{} <username>",
                    command.name
                )));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            return if command.name == "block" {
                ChatCommandPlan::Execute(PlannedCommand::BlockUser {
                    account_id: account.id.clone(),
                    login: normalized,
                })
            } else {
                ChatCommandPlan::Execute(PlannedCommand::UnblockUser {
                    account_id: account.id.clone(),
                    login: normalized,
                })
            };
        }
        _ => {}
    }

    let Some(broadcaster_id) = context.broadcaster_id.filter(|id| !id.is_empty()) else {
        return ChatCommandPlan::Immediate(ChatCommandResult::error(
            "Channel information is not available yet.",
        ));
    };
    let moderator_id = account.id.clone();

    match command.name.as_str() {
        "me" => {
            if command.raw_args.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error("Usage: /me <action>"));
            }
            ChatCommandPlan::Immediate(ChatCommandResult::Me {
                text: command.raw_args,
            })
        }

        "announce" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to send announcements.",
                ));
            }
            if !has_scope(account, SCOPE_ANNOUNCEMENTS) {
                return missing_scope_result(SCOPE_ANNOUNCEMENTS);
            }
            if command.raw_args.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Usage: /announce [color] <message>",
                ));
            }

            let mut color = None;
            let mut message = command.raw_args.clone();
            let (first_token, rest) = split_first_token(&command.raw_args);
            if is_announcement_color(first_token) {
                if rest.is_empty() {
                    return ChatCommandPlan::Immediate(ChatCommandResult::error(
                        "Usage: /announce [color] <message>",
                    ));
                }
                color = Some(first_token.to_ascii_lowercase());
                message = rest.to_string();
            }

            ChatCommandPlan::Execute(PlannedCommand::Announce {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
                message,
                color,
            })
        }

        "ban" | "timeout" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to use this command.",
                ));
            }
            if !has_scope(account, SCOPE_BANNED_USERS) {
                return missing_scope_result(SCOPE_BANNED_USERS);
            }

            let (login, reason_and_duration) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    if command.name == "ban" {
                        "Usage: /ban <username> [reason]"
                    } else {
                        "Usage: /timeout <username> [duration] [reason]"
                    },
                ));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();

            if command.name == "ban" {
                let reason = if reason_and_duration.is_empty() {
                    None
                } else {
                    Some(reason_and_duration.to_string())
                };
                return ChatCommandPlan::Execute(PlannedCommand::Ban {
                    broadcaster_id: broadcaster_id.to_string(),
                    moderator_id,
                    login: normalized,
                    display_login,
                    reason,
                });
            }

            let mut duration_seconds = None;
            let mut reason = reason_and_duration;
            if !reason_and_duration.is_empty() {
                let (duration_token, rest) = split_first_token(reason_and_duration);
                if looks_like_duration(duration_token) {
                    match parse_timeout_duration(duration_token) {
                        Ok(secs) => {
                            duration_seconds = Some(secs);
                            reason = rest;
                        }
                        Err(DurationParseError::Invalid) => {
                            return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
                                "\"{duration_token}\" is not a valid duration. Use seconds or a number with a unit (s, m, h, d, w), e.g. 10m."
                            )));
                        }
                        Err(DurationParseError::OutOfRange) => {
                            return ChatCommandPlan::Immediate(ChatCommandResult::error(
                                "Timeout duration must be between 1 second and 2 weeks.",
                            ));
                        }
                    }
                }
            }

            ChatCommandPlan::Execute(PlannedCommand::Timeout {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
                login: normalized,
                display_login,
                duration_seconds: duration_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS),
                reason: if reason.is_empty() {
                    None
                } else {
                    Some(reason.to_string())
                },
            })
        }

        "untimeout" | "unban" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to use this command.",
                ));
            }
            if !has_scope(account, SCOPE_BANNED_USERS) {
                return missing_scope_result(SCOPE_BANNED_USERS);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
                    "Usage: /{} <username>",
                    command.name
                )));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();
            ChatCommandPlan::Execute(PlannedCommand::Unban {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
                login: normalized,
                display_login,
            })
        }

        "clear" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to clear chat.",
                ));
            }
            if !has_scope(account, SCOPE_CHAT_MESSAGES) {
                return missing_scope_result(SCOPE_CHAT_MESSAGES);
            }
            ChatCommandPlan::Execute(PlannedCommand::ClearChat {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
            })
        }

        "emoteonly" | "emoteonlyoff" | "followers" | "followersoff" | "slow" | "slowoff"
        | "subscribers" | "subscribersoff" | "uniquechat" | "uniquechatoff" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to update chat settings.",
                ));
            }
            if !has_scope(account, SCOPE_CHAT_SETTINGS) {
                return missing_scope_result(SCOPE_CHAT_SETTINGS);
            }

            let mut settings = ChatSettingsUpdate::default();
            match command.name.as_str() {
                "emoteonly" => settings.emote_mode = Some(true),
                "emoteonlyoff" => settings.emote_mode = Some(false),
                "subscribers" => settings.subscriber_mode = Some(true),
                "subscribersoff" => settings.subscriber_mode = Some(false),
                "uniquechat" => settings.unique_chat_mode = Some(true),
                "uniquechatoff" => settings.unique_chat_mode = Some(false),
                "followers" => {
                    settings.follower_mode = Some(true);
                    if command.raw_args.is_empty() {
                        settings.follower_mode_duration = Some(0);
                    } else {
                        match parse_followers_duration(&command.raw_args) {
                            Ok(minutes) => settings.follower_mode_duration = Some(minutes),
                            Err(DurationParseError::Invalid) => {
                                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                                    format!(
                                        "\"{}\" is not a valid duration. Use minutes or a number with a unit (m, h, d, w, mo), e.g. 1w.",
                                        command.raw_args
                                    ),
                                ));
                            }
                            Err(DurationParseError::OutOfRange) => {
                                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                                    "Followers-only duration must be between 0 minutes and 3 months.",
                                ));
                            }
                        }
                    }
                }
                "followersoff" => settings.follower_mode = Some(false),
                "slow" => {
                    settings.slow_mode = Some(true);
                    let (seconds_token, _) = split_first_token(&command.raw_args);
                    if seconds_token.is_empty() {
                        settings.slow_mode_wait_time = Some(DEFAULT_SLOW_SECONDS);
                    } else {
                        match parse_slow_mode_wait_time(seconds_token) {
                            Ok(secs) => settings.slow_mode_wait_time = Some(secs),
                            Err(DurationParseError::Invalid) => {
                                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                                    format!("\"{seconds_token}\" is not a valid number."),
                                ));
                            }
                            Err(DurationParseError::OutOfRange) => {
                                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                                    "Slow mode wait time must be between 3 and 120 seconds.",
                                ));
                            }
                        }
                    }
                }
                "slowoff" => settings.slow_mode = Some(false),
                _ => {}
            }

            ChatCommandPlan::Execute(PlannedCommand::UpdateChatSettings {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
                command_name: command.name,
                settings,
            })
        }

        "commercial" => {
            if !actor_is_broadcaster(account, broadcaster_id) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Only the broadcaster can start a commercial.",
                ));
            }
            if !has_scope(account, SCOPE_COMMERCIAL) {
                return missing_scope_result(SCOPE_COMMERCIAL);
            }
            let (length_token, _) = split_first_token(&command.raw_args);
            let length = match parse_optional_positive_u32(
                if length_token.is_empty() {
                    None
                } else {
                    Some(length_token)
                },
                DEFAULT_COMMERCIAL_SECONDS,
            ) {
                Ok(v) => v.min(180),
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            ChatCommandPlan::Execute(PlannedCommand::Commercial {
                broadcaster_id: broadcaster_id.to_string(),
                length,
            })
        }

        "marker" => {
            if !actor_is_broadcaster(account, broadcaster_id)
                && !actor_can_moderate(account, broadcaster_id, context.self_state)
            {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be the broadcaster or a moderator to add a marker.",
                ));
            }
            if !has_scope(account, SCOPE_BROADCAST) {
                return missing_scope_result(SCOPE_BROADCAST);
            }
            let description = if command.raw_args.is_empty() {
                None
            } else {
                Some(command.raw_args)
            };
            ChatCommandPlan::Execute(PlannedCommand::Marker {
                broadcaster_id: broadcaster_id.to_string(),
                description,
            })
        }

        "mod" | "unmod" => {
            if !actor_is_broadcaster(account, broadcaster_id) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Only the broadcaster can manage moderators.",
                ));
            }
            if !has_scope(account, SCOPE_MODERATORS) {
                return missing_scope_result(SCOPE_MODERATORS);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
                    "Usage: /{} <username>",
                    command.name
                )));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();
            ChatCommandPlan::Execute(PlannedCommand::SetModerator {
                broadcaster_id: broadcaster_id.to_string(),
                login: normalized,
                display_login,
                moderated: command.name == "mod",
            })
        }

        "raid" => {
            if !actor_is_broadcaster(account, broadcaster_id) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Only the broadcaster can start a raid.",
                ));
            }
            if !has_scope(account, SCOPE_RAIDS) {
                return missing_scope_result(SCOPE_RAIDS);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Usage: /raid <username>",
                ));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();
            ChatCommandPlan::Execute(PlannedCommand::StartRaid {
                broadcaster_id: broadcaster_id.to_string(),
                login: normalized,
                display_login,
            })
        }

        "unraid" => {
            if !actor_is_broadcaster(account, broadcaster_id) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Only the broadcaster can cancel a raid.",
                ));
            }
            if !has_scope(account, SCOPE_RAIDS) {
                return missing_scope_result(SCOPE_RAIDS);
            }
            ChatCommandPlan::Execute(PlannedCommand::CancelRaid {
                broadcaster_id: broadcaster_id.to_string(),
            })
        }

        "vip" | "unvip" => {
            if !actor_is_broadcaster(account, broadcaster_id) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Only the broadcaster can manage VIPs.",
                ));
            }
            if !has_scope(account, SCOPE_VIPS) {
                return missing_scope_result(SCOPE_VIPS);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
                    "Usage: /{} <username>",
                    command.name
                )));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();
            ChatCommandPlan::Execute(PlannedCommand::SetVip {
                broadcaster_id: broadcaster_id.to_string(),
                login: normalized,
                display_login,
                is_vip: command.name == "vip",
            })
        }

        "shoutout" | "so" => {
            if !actor_can_moderate(account, broadcaster_id, context.self_state) {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "You must be a moderator to send a shoutout.",
                ));
            }
            if !has_scope(account, SCOPE_SHOUTOUTS) {
                return missing_scope_result(SCOPE_SHOUTOUTS);
            }
            let (login, _) = split_first_token(&command.raw_args);
            if login.is_empty() {
                return ChatCommandPlan::Immediate(ChatCommandResult::error(
                    "Usage: /shoutout <username>",
                ));
            }
            let normalized = match require_login(login) {
                Ok(v) => v,
                Err(msg) => return ChatCommandPlan::Immediate(ChatCommandResult::error(msg)),
            };
            let display_login = login.strip_prefix('@').unwrap_or(login).to_string();
            ChatCommandPlan::Execute(PlannedCommand::Shoutout {
                broadcaster_id: broadcaster_id.to_string(),
                moderator_id,
                login: normalized,
                display_login,
            })
        }

        _ => ChatCommandPlan::Immediate(ChatCommandResult::error(format!(
            "Unknown command: /{}",
            command.name
        ))),
    }
}

async fn resolve_user_by_login(
    helix: &HelixClient,
    login: &str,
) -> Result<peepochat_model::TwitchUser, String> {
    let users = helix
        .get_users_by_login(&[login])
        .await
        .map_err(|err| err.user_message())?;
    users
        .into_iter()
        .next()
        .ok_or_else(|| format!("User \"{login}\" was not found."))
}

pub async fn execute_planned_command(
    planned: PlannedCommand,
    helix: &HelixClient,
    http: &reqwest::Client,
) -> ChatCommandResult {
    match planned {
        PlannedCommand::ListMods { channel_login } => {
            match ivr::fetch_mod_vip(http, &channel_login).await {
                Ok(mod_vip) => {
                    let logins: Vec<&str> = mod_vip.mods.iter().map(|u| u.login.as_str()).collect();
                    ChatCommandResult::info(format_user_list("Moderators", &logins))
                }
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::ListVips { channel_login } => {
            match ivr::fetch_mod_vip(http, &channel_login).await {
                Ok(mod_vip) => {
                    let logins: Vec<&str> = mod_vip.vips.iter().map(|u| u.login.as_str()).collect();
                    ChatCommandResult::info(format_user_list("VIPs", &logins))
                }
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::OpenUserCard {
            login,
            channel_login,
        } => match resolve_user_by_login(helix, &login).await {
            Ok(user) => ChatCommandResult::OpenUserCard {
                target: create_user_card_target_from_twitch_user(&user, &channel_login),
            },
            Err(msg) => ChatCommandResult::error(msg),
        },
        PlannedCommand::BlockUser { account_id, login } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            if user.id == account_id {
                return ChatCommandResult::error("You cannot block yourself.");
            }
            match helix.block_user(&account_id, &user.id).await {
                Ok(()) => ChatCommandResult::BlockedUserChanged {
                    user_id: user.id,
                    message: format!("Blocked {}.", user.login),
                    login: user.login,
                    blocked: true,
                },
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::UnblockUser { account_id, login } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            if user.id == account_id {
                return ChatCommandResult::error("You cannot block yourself.");
            }
            match helix.unblock_user(&account_id, &user.id).await {
                Ok(()) => ChatCommandResult::BlockedUserChanged {
                    user_id: user.id,
                    message: format!("Unblocked {}.", user.login),
                    login: user.login,
                    blocked: false,
                },
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::Announce {
            broadcaster_id,
            moderator_id,
            message,
            color,
        } => match helix
            .send_announcement(&broadcaster_id, &moderator_id, &message, color.as_deref())
            .await
        {
            Ok(()) => ChatCommandResult::info("Announcement sent."),
            Err(err) => ChatCommandResult::error(err.user_message()),
        },
        PlannedCommand::Ban {
            broadcaster_id,
            moderator_id,
            login,
            display_login,
            reason,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .ban_user(
                    &broadcaster_id,
                    &moderator_id,
                    &user.id,
                    None,
                    reason.as_deref(),
                )
                .await
            {
                Ok(()) => ChatCommandResult::info(format!("Banned {display_login}.")),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::Timeout {
            broadcaster_id,
            moderator_id,
            login,
            display_login,
            duration_seconds,
            reason,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .ban_user(
                    &broadcaster_id,
                    &moderator_id,
                    &user.id,
                    Some(duration_seconds),
                    reason.as_deref(),
                )
                .await
            {
                Ok(()) => ChatCommandResult::info(format!("Timed out {display_login}.")),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::Unban {
            broadcaster_id,
            moderator_id,
            login,
            display_login,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .unban_user(&broadcaster_id, &moderator_id, &user.id)
                .await
            {
                Ok(()) => {
                    ChatCommandResult::info(format!("Removed timeout/ban for {display_login}."))
                }
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::ClearChat {
            broadcaster_id,
            moderator_id,
        } => match helix.clear_chat(&broadcaster_id, &moderator_id).await {
            Ok(()) => ChatCommandResult::info("Chat cleared."),
            Err(err) => ChatCommandResult::error(err.user_message()),
        },
        PlannedCommand::UpdateChatSettings {
            broadcaster_id,
            moderator_id,
            command_name,
            settings,
        } => match helix
            .update_chat_settings(&broadcaster_id, &moderator_id, &settings)
            .await
        {
            Ok(()) => ChatCommandResult::info(format!("Updated chat setting ({command_name}).")),
            Err(err) => ChatCommandResult::error(err.user_message()),
        },
        PlannedCommand::Commercial {
            broadcaster_id,
            length,
        } => match helix.start_commercial(&broadcaster_id, length).await {
            Ok(result) => {
                let retry_message = if result.retry_after > 0 {
                    format!(" Next commercial available in {}s.", result.retry_after)
                } else {
                    String::new()
                };
                ChatCommandResult::info(format!(
                    "Commercial started ({}s).{retry_message}",
                    result.length
                ))
            }
            Err(err) => ChatCommandResult::error(err.user_message()),
        },
        PlannedCommand::Marker {
            broadcaster_id,
            description,
        } => match helix
            .create_stream_marker(&broadcaster_id, description.as_deref())
            .await
        {
            Ok(marker) => ChatCommandResult::info(format!(
                "Stream marker created at {}s.",
                marker.position_seconds
            )),
            Err(err) => ChatCommandResult::error(err.user_message()),
        },
        PlannedCommand::SetModerator {
            broadcaster_id,
            login,
            display_login,
            moderated,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .set_moderator_status(&broadcaster_id, &user.id, moderated)
                .await
            {
                Ok(()) => ChatCommandResult::info(if moderated {
                    format!("Added {display_login} as a moderator.")
                } else {
                    format!("Removed {display_login} as a moderator.")
                }),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::StartRaid {
            broadcaster_id,
            login,
            display_login,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix.start_raid(&broadcaster_id, &user.id).await {
                Ok(()) => ChatCommandResult::info(format!("Raid started to {display_login}.")),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::CancelRaid { broadcaster_id } => {
            match helix.cancel_raid(&broadcaster_id).await {
                Ok(()) => ChatCommandResult::info("Raid cancelled."),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::SetVip {
            broadcaster_id,
            login,
            display_login,
            is_vip,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .set_vip_status(&broadcaster_id, &user.id, is_vip)
                .await
            {
                Ok(()) => ChatCommandResult::info(if is_vip {
                    format!("Added {display_login} as a VIP.")
                } else {
                    format!("Removed {display_login} as a VIP.")
                }),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
        PlannedCommand::Shoutout {
            broadcaster_id,
            moderator_id,
            login,
            display_login,
        } => {
            let user = match resolve_user_by_login(helix, &login).await {
                Ok(u) => u,
                Err(msg) => return ChatCommandResult::error(msg),
            };
            match helix
                .send_shoutout(&broadcaster_id, &user.id, &moderator_id)
                .await
            {
                Ok(()) => ChatCommandResult::info(format!("Shoutout sent to {display_login}.")),
                Err(err) => ChatCommandResult::error(err.user_message()),
            }
        }
    }
}

pub async fn execute_chat_command(
    input: &str,
    context: &ChatCommandContext<'_>,
    helix: &HelixClient,
    http: &reqwest::Client,
) -> ChatCommandResult {
    match plan_chat_command(input, context) {
        ChatCommandPlan::Immediate(result) => result,
        ChatCommandPlan::Execute(planned) => execute_planned_command(planned, helix, http).await,
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    const BROADCASTER_ID: &str = "500";

    fn account(scopes: &[&str], id: &str) -> AccountContext {
        AccountContext {
            id: id.to_string(),
            login: "tester".to_string(),
            scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    fn self_state(is_moderator: bool) -> SelfChatState {
        SelfChatState {
            channel: "channel".to_string(),
            room_id: Some(BROADCASTER_ID.to_string()),
            display_name: "Tester".to_string(),
            color: None,
            badges: Vec::new(),
            is_broadcaster: false,
            is_moderator,
            is_subscriber: false,
            is_vip: false,
        }
    }

    fn err_plan(message: &str) -> ChatCommandPlan {
        ChatCommandPlan::Immediate(ChatCommandResult::error(message))
    }

    fn missing_scope(scope: &str) -> ChatCommandPlan {
        err_plan(&format!(
            "Missing permission ({scope}). Sign out and sign back in to grant updated scopes."
        ))
    }

    #[test]
    fn handles_non_commands_unknown_account_and_channel_checks() {
        let acc = account(ALL_COMMAND_SCOPES, "100");
        let state = self_state(false);
        let ctx = ChatCommandContext {
            account: Some(&acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&state),
        };
        assert_eq!(
            plan_chat_command("hello /ban", &ctx),
            ChatCommandPlan::Immediate(ChatCommandResult::NotHandled)
        );

        let anon = ChatCommandContext {
            account: None,
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: None,
        };
        assert_eq!(
            plan_chat_command("/Frobnicate now", &anon),
            err_plan("Unknown command: /frobnicate")
        );
        assert_eq!(
            plan_chat_command("/ban someone", &anon),
            err_plan("Sign in with Twitch to use chat commands.")
        );

        let no_chan = ChatCommandContext {
            account: Some(&acc),
            channel_login: "channel",
            broadcaster_id: None,
            self_state: Some(&state),
        };
        assert_eq!(
            plan_chat_command("/me waves", &no_chan),
            err_plan("Channel information is not available yet.")
        );
        assert_eq!(
            plan_chat_command("/user", &no_chan),
            err_plan("Usage: /user <username>")
        );
        assert_eq!(
            plan_chat_command("/block", &no_chan),
            err_plan("Usage: /block <username>")
        );
        assert_eq!(
            plan_chat_command("/unblock   ", &no_chan),
            err_plan("Usage: /unblock <username>")
        );
        for input in ["/user @", "/block @", "/unblock @"] {
            assert_eq!(
                plan_chat_command(input, &no_chan),
                err_plan("A username is required.")
            );
        }

        let no_scope_acc = account(&[], "100");
        let no_scope_ctx = ChatCommandContext {
            account: Some(&no_scope_acc),
            channel_login: "channel",
            broadcaster_id: None,
            self_state: None,
        };
        assert_eq!(
            plan_chat_command("/block someone", &no_scope_ctx),
            missing_scope(SCOPE_BLOCKED_USERS_MANAGE)
        );
        assert_eq!(
            plan_chat_command("/unblock someone", &no_scope_ctx),
            missing_scope(SCOPE_BLOCKED_USERS_MANAGE)
        );
    }

    #[test]
    fn plans_me_and_announce_commands() {
        let acc = account(&[], "100");
        let mod_acc = account(ALL_COMMAND_SCOPES, "100");
        let viewer_state = self_state(false);
        let mod_state = self_state(true);

        let viewer_ctx = ChatCommandContext {
            account: Some(&acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };
        assert_eq!(
            plan_chat_command("/me", &viewer_ctx),
            err_plan("Usage: /me <action>")
        );
        assert_eq!(
            plan_chat_command("  /ME  waves   hello  ", &viewer_ctx),
            ChatCommandPlan::Immediate(ChatCommandResult::Me {
                text: "waves   hello".to_string()
            })
        );

        let mod_ctx = ChatCommandContext {
            account: Some(&mod_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&mod_state),
        };
        assert_eq!(
            plan_chat_command("/announce", &mod_ctx),
            err_plan("Usage: /announce [color] <message>")
        );
        assert_eq!(
            plan_chat_command("/announce BLUE  ", &mod_ctx),
            err_plan("Usage: /announce [color] <message>")
        );
        assert_eq!(
            plan_chat_command("/announce BLUE hello world", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Announce {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                message: "hello world".to_string(),
                color: Some("blue".to_string()),
            })
        );
        assert_eq!(
            plan_chat_command("/announce hello world", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Announce {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                message: "hello world".to_string(),
                color: None,
            })
        );
    }

    #[test]
    fn enforces_moderator_and_broadcaster_permissions_and_scopes() {
        let viewer_acc = account(ALL_COMMAND_SCOPES, "100");
        let viewer_no_scopes = account(&[], "100");
        let bcast_no_scopes = account(&[], BROADCASTER_ID);
        let bcast_acc = account(ALL_COMMAND_SCOPES, BROADCASTER_ID);
        let viewer_state = self_state(false);
        let mod_state = self_state(true);

        let viewer_ctx = ChatCommandContext {
            account: Some(&viewer_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };
        for (input, message) in [
            (
                "/announce hi",
                "You must be a moderator to send announcements.",
            ),
            (
                "/ban someone",
                "You must be a moderator to use this command.",
            ),
            (
                "/timeout someone 5",
                "You must be a moderator to use this command.",
            ),
            (
                "/unban someone",
                "You must be a moderator to use this command.",
            ),
            (
                "/untimeout someone",
                "You must be a moderator to use this command.",
            ),
            ("/clear", "You must be a moderator to clear chat."),
            (
                "/slow 5",
                "You must be a moderator to update chat settings.",
            ),
            (
                "/followers",
                "You must be a moderator to update chat settings.",
            ),
            (
                "/emoteonlyoff",
                "You must be a moderator to update chat settings.",
            ),
            (
                "/shoutout someone",
                "You must be a moderator to send a shoutout.",
            ),
            ("/so someone", "You must be a moderator to send a shoutout."),
            (
                "/marker clip",
                "You must be the broadcaster or a moderator to add a marker.",
            ),
        ] {
            assert_eq!(plan_chat_command(input, &viewer_ctx), err_plan(message));
        }

        let viewer_no_scope_ctx = ChatCommandContext {
            account: Some(&viewer_no_scopes),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };
        assert_eq!(
            plan_chat_command("/clear", &viewer_no_scope_ctx),
            err_plan("You must be a moderator to clear chat.")
        );

        let bcast_no_scope_ctx = ChatCommandContext {
            account: Some(&bcast_no_scopes),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };
        assert_eq!(
            plan_chat_command("/clear", &bcast_no_scope_ctx),
            missing_scope(SCOPE_CHAT_MESSAGES)
        );

        let mod_no_scope_ctx = ChatCommandContext {
            account: Some(&viewer_no_scopes),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&mod_state),
        };
        for (input, scope) in [
            ("/announce hi", SCOPE_ANNOUNCEMENTS),
            ("/ban someone", SCOPE_BANNED_USERS),
            ("/untimeout someone", SCOPE_BANNED_USERS),
            ("/clear", SCOPE_CHAT_MESSAGES),
            ("/uniquechat", SCOPE_CHAT_SETTINGS),
            ("/so someone", SCOPE_SHOUTOUTS),
            ("/marker", SCOPE_BROADCAST),
        ] {
            assert_eq!(
                plan_chat_command(input, &mod_no_scope_ctx),
                missing_scope(scope)
            );
        }

        let mod_ctx = ChatCommandContext {
            account: Some(&viewer_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&mod_state),
        };
        for (input, message) in [
            ("/ban", "Usage: /ban <username> [reason]"),
            ("/timeout", "Usage: /timeout <username> [duration] [reason]"),
            ("/unban", "Usage: /unban <username>"),
            ("/untimeout", "Usage: /untimeout <username>"),
            ("/shoutout", "Usage: /shoutout <username>"),
            ("/so", "Usage: /shoutout <username>"),
        ] {
            assert_eq!(plan_chat_command(input, &mod_ctx), err_plan(message));
        }
        for input in ["/ban @", "/timeout @ 60", "/unban @", "/so @"] {
            assert_eq!(
                plan_chat_command(input, &mod_ctx),
                err_plan("A username is required.")
            );
        }

        for (input, message) in [
            (
                "/commercial",
                "Only the broadcaster can start a commercial.",
            ),
            (
                "/mod someone",
                "Only the broadcaster can manage moderators.",
            ),
            (
                "/unmod someone",
                "Only the broadcaster can manage moderators.",
            ),
            ("/vip someone", "Only the broadcaster can manage VIPs."),
            ("/unvip someone", "Only the broadcaster can manage VIPs."),
            ("/raid someone", "Only the broadcaster can start a raid."),
            ("/unraid", "Only the broadcaster can cancel a raid."),
        ] {
            assert_eq!(plan_chat_command(input, &mod_ctx), err_plan(message));
        }

        for (input, scope) in [
            ("/commercial", SCOPE_COMMERCIAL),
            ("/mod someone", SCOPE_MODERATORS),
            ("/vip someone", SCOPE_VIPS),
            ("/raid someone", SCOPE_RAIDS),
            ("/unraid", SCOPE_RAIDS),
        ] {
            assert_eq!(
                plan_chat_command(input, &bcast_no_scope_ctx),
                missing_scope(scope)
            );
        }

        let bcast_ctx = ChatCommandContext {
            account: Some(&bcast_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };
        for (input, message) in [
            ("/mod", "Usage: /mod <username>"),
            ("/unmod", "Usage: /unmod <username>"),
            ("/vip", "Usage: /vip <username>"),
            ("/unvip", "Usage: /unvip <username>"),
            ("/raid", "Usage: /raid <username>"),
        ] {
            assert_eq!(plan_chat_command(input, &bcast_ctx), err_plan(message));
        }
        for input in ["/mod @", "/vip @", "/raid @"] {
            assert_eq!(
                plan_chat_command(input, &bcast_ctx),
                err_plan("A username is required.")
            );
        }
    }

    #[test]
    fn plans_slow_followers_commercial_timeout_and_ban_arguments() {
        let mod_acc = account(ALL_COMMAND_SCOPES, "100");
        let bcast_acc = account(ALL_COMMAND_SCOPES, BROADCASTER_ID);
        let mod_state = self_state(true);
        let viewer_state = self_state(false);
        let mod_ctx = ChatCommandContext {
            account: Some(&mod_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&mod_state),
        };
        let bcast_ctx = ChatCommandContext {
            account: Some(&bcast_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };

        for value in ["abc", "-5", "10abc", "1.5", "10s"] {
            assert_eq!(
                plan_chat_command(&format!("/slow {value}"), &mod_ctx),
                err_plan(&format!("\"{value}\" is not a valid number."))
            );
        }
        for value in ["0", "2", "121"] {
            assert_eq!(
                plan_chat_command(&format!("/slow {value}"), &mod_ctx),
                err_plan("Slow mode wait time must be between 3 and 120 seconds.")
            );
        }
        for (input, secs) in [("/slow", 30), ("/slow 3", 3), ("/slow 120", 120)] {
            assert_eq!(
                plan_chat_command(input, &mod_ctx),
                ChatCommandPlan::Execute(PlannedCommand::UpdateChatSettings {
                    broadcaster_id: BROADCASTER_ID.to_string(),
                    moderator_id: "100".to_string(),
                    command_name: "slow".to_string(),
                    settings: ChatSettingsUpdate {
                        slow_mode: Some(true),
                        slow_mode_wait_time: Some(secs),
                        ..Default::default()
                    },
                })
            );
        }

        for value in ["soon", "10x", "90s", "10 foo"] {
            assert_eq!(
                plan_chat_command(&format!("/followers {value}"), &mod_ctx),
                err_plan(&format!(
                    "\"{value}\" is not a valid duration. Use minutes or a number with a unit (m, h, d, w, mo), e.g. 1w."
                ))
            );
        }
        for value in ["129601", "4mo", "13w"] {
            assert_eq!(
                plan_chat_command(&format!("/followers {value}"), &mod_ctx),
                err_plan("Followers-only duration must be between 0 minutes and 3 months.")
            );
        }
        for (input, minutes) in [
            ("/followers", 0),
            ("/followers 0", 0),
            ("/followers 30", 30),
            ("/followers 1h", 60),
            ("/followers 1 week", 10_080),
            ("/followers 5 days 12 hours", 7920),
            ("/followers 3mo", 129_600),
        ] {
            assert_eq!(
                plan_chat_command(input, &mod_ctx),
                ChatCommandPlan::Execute(PlannedCommand::UpdateChatSettings {
                    broadcaster_id: BROADCASTER_ID.to_string(),
                    moderator_id: "100".to_string(),
                    command_name: "followers".to_string(),
                    settings: ChatSettingsUpdate {
                        follower_mode: Some(true),
                        follower_mode_duration: Some(minutes),
                        ..Default::default()
                    },
                })
            );
        }

        for value in ["zero", "30abc", "-30"] {
            assert_eq!(
                plan_chat_command(&format!("/commercial {value}"), &bcast_ctx),
                err_plan(&format!("\"{value}\" is not a valid number."))
            );
        }
        assert_eq!(
            plan_chat_command("/commercial 300", &bcast_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Commercial {
                broadcaster_id: BROADCASTER_ID.to_string(),
                length: 180,
            })
        );

        for value in ["10x", "1.5h", "-5", "+5", "10m5"] {
            assert_eq!(
                plan_chat_command(&format!("/timeout someone {value} spam"), &mod_ctx),
                err_plan(&format!(
                    "\"{value}\" is not a valid duration. Use seconds or a number with a unit (s, m, h, d, w), e.g. 10m."
                ))
            );
        }
        for value in ["0", "0s", "3w", "1209601", "15d"] {
            assert_eq!(
                plan_chat_command(&format!("/timeout someone {value}"), &mod_ctx),
                err_plan("Timeout duration must be between 1 second and 2 weeks.")
            );
        }
        assert_eq!(
            plan_chat_command("/timeout @ 10x", &mod_ctx),
            err_plan("A username is required.")
        );
        assert_eq!(
            plan_chat_command("/timeout @someone 1d2h being  rude", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Timeout {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "someone".to_string(),
                display_login: "someone".to_string(),
                duration_seconds: 93_600,
                reason: Some("being  rude".to_string()),
            })
        );
        assert_eq!(
            plan_chat_command("/timeout someone being rude", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Timeout {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "someone".to_string(),
                display_login: "someone".to_string(),
                duration_seconds: 600,
                reason: Some("being rude".to_string()),
            })
        );
        assert_eq!(
            plan_chat_command("/timeout someone", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Timeout {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "someone".to_string(),
                display_login: "someone".to_string(),
                duration_seconds: 600,
                reason: None,
            })
        );
        assert_eq!(
            plan_chat_command("/ban someone 10m spam", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Ban {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "someone".to_string(),
                display_login: "someone".to_string(),
                reason: Some("10m spam".to_string()),
            })
        );

        assert_eq!(format_user_list("Moderators", &[]), "Moderators: (none)");
        assert_eq!(
            format_user_list("VIPs", &["alice", "bob"]),
            "VIPs: alice, bob"
        );
    }

    #[test]
    fn plans_all_remaining_commands() {
        let mod_acc = account(ALL_COMMAND_SCOPES, "100");
        let bcast_acc = account(ALL_COMMAND_SCOPES, BROADCASTER_ID);
        let mod_state = self_state(true);
        let viewer_state = self_state(false);
        let mod_ctx = ChatCommandContext {
            account: Some(&mod_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&mod_state),
        };
        let bcast_ctx = ChatCommandContext {
            account: Some(&bcast_acc),
            channel_login: "channel",
            broadcaster_id: Some(BROADCASTER_ID),
            self_state: Some(&viewer_state),
        };

        assert_eq!(
            plan_chat_command("/mods", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::ListMods {
                channel_login: "channel".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/vips", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::ListVips {
                channel_login: "channel".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/user @Alice", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::OpenUserCard {
                login: "Alice".to_string(),
                channel_login: "channel".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/block @troll", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::BlockUser {
                account_id: "100".to_string(),
                login: "troll".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/unblock troll", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::UnblockUser {
                account_id: "100".to_string(),
                login: "troll".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/clear", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::ClearChat {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/unban @someone", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Unban {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "someone".to_string(),
                display_login: "someone".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/so @friend", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Shoutout {
                broadcaster_id: BROADCASTER_ID.to_string(),
                moderator_id: "100".to_string(),
                login: "friend".to_string(),
                display_login: "friend".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/marker big play", &mod_ctx),
            ChatCommandPlan::Execute(PlannedCommand::Marker {
                broadcaster_id: BROADCASTER_ID.to_string(),
                description: Some("big play".to_string()),
            })
        );
        assert_eq!(
            plan_chat_command("/mod @helper", &bcast_ctx),
            ChatCommandPlan::Execute(PlannedCommand::SetModerator {
                broadcaster_id: BROADCASTER_ID.to_string(),
                login: "helper".to_string(),
                display_login: "helper".to_string(),
                moderated: true,
            })
        );
        assert_eq!(
            plan_chat_command("/unvip @guest", &bcast_ctx),
            ChatCommandPlan::Execute(PlannedCommand::SetVip {
                broadcaster_id: BROADCASTER_ID.to_string(),
                login: "guest".to_string(),
                display_login: "guest".to_string(),
                is_vip: false,
            })
        );
        assert_eq!(
            plan_chat_command("/raid @friend", &bcast_ctx),
            ChatCommandPlan::Execute(PlannedCommand::StartRaid {
                broadcaster_id: BROADCASTER_ID.to_string(),
                login: "friend".to_string(),
                display_login: "friend".to_string(),
            })
        );
        assert_eq!(
            plan_chat_command("/unraid", &bcast_ctx),
            ChatCommandPlan::Execute(PlannedCommand::CancelRaid {
                broadcaster_id: BROADCASTER_ID.to_string(),
            })
        );
    }
}
