use std::collections::BTreeMap;

use peepochat_model::normalize_login;

use crate::moderation::permissions::AccountContext;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSubChannelTarget {
    pub login: String,
    pub room_id: String,
    pub can_moderate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredSubscription {
    pub kind: String,
    pub version: String,
    pub condition: BTreeMap<String, String>,
    pub channel_login: Option<String>,
}

fn has_scope(account: &AccountContext, scope: &str) -> bool {
    account.scopes.iter().any(|granted| granted == scope)
}

fn has_channel_moderate_scopes(account: &AccountContext) -> bool {
    let blocked_terms = has_scope(account, "moderator:read:blocked_terms")
        || has_scope(account, "moderator:manage:blocked_terms");
    let chat_settings = has_scope(account, "moderator:read:chat_settings")
        || has_scope(account, "moderator:manage:chat_settings");
    let unban_requests = has_scope(account, "moderator:read:unban_requests")
        || has_scope(account, "moderator:manage:unban_requests");
    let banned_users = has_scope(account, "moderator:read:banned_users")
        || has_scope(account, "moderator:manage:banned_users");
    let chat_messages = has_scope(account, "moderator:read:chat_messages")
        || has_scope(account, "moderator:manage:chat_messages");
    let warnings = has_scope(account, "moderator:read:warnings")
        || has_scope(account, "moderator:manage:warnings");

    blocked_terms
        && chat_settings
        && unban_requests
        && banned_users
        && chat_messages
        && has_scope(account, "moderator:read:moderators")
        && has_scope(account, "moderator:read:vips")
        && warnings
}

fn push_sub(
    out: &mut Vec<DesiredSubscription>,
    kind: &str,
    version: &str,
    condition: BTreeMap<String, String>,
    channel_login: &str,
) {
    out.push(DesiredSubscription {
        kind: kind.to_owned(),
        version: version.to_owned(),
        condition,
        channel_login: Some(normalize_login(channel_login)),
    });
}

pub fn build_desired_subscriptions(
    account: &AccountContext,
    channels: &[EventSubChannelTarget],
    show_suspicious_activity: bool,
) -> Vec<DesiredSubscription> {
    let moderator_user_id = account.id.trim();
    if moderator_user_id.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();

    for channel in channels {
        let login = normalize_login(&channel.login);
        let broadcaster_user_id = channel.room_id.trim();
        if login.is_empty() || broadcaster_user_id.is_empty() {
            continue;
        }

        if has_scope(account, "user:read:chat") {
            let user_condition = BTreeMap::from([
                (
                    "broadcaster_user_id".to_owned(),
                    broadcaster_user_id.to_owned(),
                ),
                ("user_id".to_owned(), moderator_user_id.to_owned()),
            ]);
            push_sub(
                &mut out,
                "channel.chat.user_message_hold",
                "1",
                user_condition.clone(),
                &login,
            );
            push_sub(
                &mut out,
                "channel.chat.user_message_update",
                "1",
                user_condition,
                &login,
            );
        }

        if !channel.can_moderate {
            continue;
        }

        let mod_condition = BTreeMap::from([
            (
                "broadcaster_user_id".to_owned(),
                broadcaster_user_id.to_owned(),
            ),
            ("moderator_user_id".to_owned(), moderator_user_id.to_owned()),
        ]);

        if has_channel_moderate_scopes(account) {
            push_sub(
                &mut out,
                "channel.moderate",
                "2",
                mod_condition.clone(),
                &login,
            );
        }

        if has_scope(account, "moderator:manage:automod") {
            push_sub(
                &mut out,
                "automod.message.hold",
                "2",
                mod_condition.clone(),
                &login,
            );
            push_sub(
                &mut out,
                "automod.message.update",
                "2",
                mod_condition.clone(),
                &login,
            );
        }

        if show_suspicious_activity && has_scope(account, "moderator:read:suspicious_users") {
            push_sub(
                &mut out,
                "channel.suspicious_user.message",
                "1",
                mod_condition.clone(),
                &login,
            );
            push_sub(
                &mut out,
                "channel.suspicious_user.update",
                "1",
                mod_condition,
                &login,
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn account_with_scopes(scopes: &[&str]) -> AccountContext {
        AccountContext {
            id: "mod-1".to_owned(),
            login: "modder".to_owned(),
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn full_moderate_scopes() -> Vec<&'static str> {
        vec![
            "moderator:read:blocked_terms",
            "moderator:read:chat_settings",
            "moderator:read:unban_requests",
            "moderator:read:banned_users",
            "moderator:read:chat_messages",
            "moderator:read:moderators",
            "moderator:read:vips",
            "moderator:read:warnings",
        ]
    }

    #[test]
    fn builds_all_cost_zero_subscriptions_when_authorized_and_moderator() {
        let mut scopes = full_moderate_scopes();
        scopes.extend([
            "user:read:chat",
            "moderator:manage:automod",
            "moderator:read:suspicious_users",
        ]);
        let account = account_with_scopes(&scopes);
        let channels = vec![EventSubChannelTarget {
            login: " #Streamer ".to_owned(),
            room_id: " 1001 ".to_owned(),
            can_moderate: true,
        }];

        let subs = build_desired_subscriptions(&account, &channels, true);
        let kinds: Vec<(&str, &str)> = subs
            .iter()
            .map(|s| (s.kind.as_str(), s.version.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("channel.chat.user_message_hold", "1"),
                ("channel.chat.user_message_update", "1"),
                ("channel.moderate", "2"),
                ("automod.message.hold", "2"),
                ("automod.message.update", "2"),
                ("channel.suspicious_user.message", "1"),
                ("channel.suspicious_user.update", "1"),
            ]
        );
        assert!(
            subs.iter()
                .all(|s| s.channel_login.as_deref() == Some("streamer"))
        );
        assert_eq!(
            subs[0].condition,
            BTreeMap::from([
                ("broadcaster_user_id".to_owned(), "1001".to_owned()),
                ("user_id".to_owned(), "mod-1".to_owned()),
            ])
        );
        assert_eq!(
            subs[2].condition,
            BTreeMap::from([
                ("broadcaster_user_id".to_owned(), "1001".to_owned()),
                ("moderator_user_id".to_owned(), "mod-1".to_owned()),
            ])
        );
    }

    #[test]
    fn respects_non_moderator_manage_variants_suspicious_toggle_and_blank_targets() {
        let manage_scopes = vec![
            "user:read:chat",
            "moderator:manage:blocked_terms",
            "moderator:manage:chat_settings",
            "moderator:manage:unban_requests",
            "moderator:manage:banned_users",
            "moderator:manage:chat_messages",
            "moderator:read:moderators",
            "moderator:read:vips",
            "moderator:manage:warnings",
            "moderator:read:suspicious_users",
        ];
        let account = account_with_scopes(&manage_scopes);
        let channels = vec![
            EventSubChannelTarget {
                login: "viewer_room".to_owned(),
                room_id: "1".to_owned(),
                can_moderate: false,
            },
            EventSubChannelTarget {
                login: "mod_room".to_owned(),
                room_id: "2".to_owned(),
                can_moderate: true,
            },
            EventSubChannelTarget {
                login: "#".to_owned(),
                room_id: "3".to_owned(),
                can_moderate: true,
            },
            EventSubChannelTarget {
                login: "missing_room".to_owned(),
                room_id: "   ".to_owned(),
                can_moderate: true,
            },
        ];

        let subs = build_desired_subscriptions(&account, &channels, false);
        let pairs: Vec<(&str, &str)> = subs
            .iter()
            .map(|s| (s.channel_login.as_deref().unwrap_or(""), s.kind.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("viewer_room", "channel.chat.user_message_hold"),
                ("viewer_room", "channel.chat.user_message_update"),
                ("mod_room", "channel.chat.user_message_hold"),
                ("mod_room", "channel.chat.user_message_update"),
                ("mod_room", "channel.moderate"),
            ]
        );
    }

    #[test]
    fn omits_channel_moderate_when_any_required_scope_is_missing() {
        let full = full_moderate_scopes();
        let channels = vec![EventSubChannelTarget {
            login: "room".to_owned(),
            room_id: "1".to_owned(),
            can_moderate: true,
        }];

        for omit_idx in 0..full.len() {
            let scopes: Vec<&str> = full
                .iter()
                .enumerate()
                .filter_map(|(i, s)| (i != omit_idx).then_some(*s))
                .collect();
            let account = account_with_scopes(&scopes);
            let subs = build_desired_subscriptions(&account, &channels, true);
            assert!(
                subs.is_empty(),
                "expected no subs when omitting {}",
                full[omit_idx]
            );
        }
    }
}
