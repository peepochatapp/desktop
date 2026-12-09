use std::collections::BTreeSet;

use peepochat_model::normalize_login;

use crate::modes::join_english_list;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChatParticipant {
    pub user_id: String,
    pub login: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChatSourceProfile {
    pub user_id: String,
    pub login: String,
    pub display_name: String,
    pub profile_image_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChatSession {
    pub session_id: String,
    pub host_user_id: String,
    pub participants: Vec<SharedChatParticipant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedChatNoticeVariant {
    Active,
    Now,
}

pub fn shared_chat_notice_id(channel_login: &str, suffix: &str) -> String {
    let channel = normalize_login(channel_login);
    format!("shared-chat:{channel}:{suffix}")
}

pub fn other_shared_chat_participants(
    participants: &[SharedChatParticipant],
    current_user_id: Option<&str>,
) -> Vec<SharedChatParticipant> {
    let current = current_user_id.map(str::trim).unwrap_or("");
    if current.is_empty() {
        return participants.to_vec();
    }

    participants
        .iter()
        .filter(|participant| participant.user_id != current)
        .cloned()
        .collect()
}

pub fn format_shared_chat_participants_notice(
    participants: &[SharedChatParticipant],
    current_user_id: Option<&str>,
    variant: SharedChatNoticeVariant,
) -> Option<String> {
    let names: Vec<String> = other_shared_chat_participants(participants, current_user_id)
        .into_iter()
        .filter_map(|participant| {
            let trimmed = participant.display_name.trim();
            if !trimmed.is_empty() {
                Some(trimmed.to_owned())
            } else if !participant.login.is_empty() {
                Some(participant.login)
            } else {
                None
            }
        })
        .collect();

    if names.is_empty() {
        return None;
    }

    let verb = match variant {
        SharedChatNoticeVariant::Now => "is now sharing chat",
        SharedChatNoticeVariant::Active => "is sharing chat",
    };
    Some(format!(
        "This room {verb} with {}.",
        join_english_list(&names)
    ))
}

pub fn format_shared_chat_ended_notice() -> &'static str {
    "This room is no longer sharing a chat."
}

pub fn shared_chat_participant_key(participants: &[SharedChatParticipant]) -> String {
    let unique: BTreeSet<&str> = participants
        .iter()
        .map(|participant| participant.user_id.as_str())
        .filter(|id| !id.is_empty())
        .collect();
    unique.into_iter().collect::<Vec<_>>().join(",")
}

pub fn shared_chat_sessions_equal(
    left: Option<&SharedChatSession>,
    right: Option<&SharedChatSession>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(l), Some(r)) => {
            l.session_id == r.session_id
                && shared_chat_participant_key(&l.participants)
                    == shared_chat_participant_key(&r.participants)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::{
        SharedChatNoticeVariant, SharedChatParticipant, SharedChatSession,
        format_shared_chat_ended_notice, format_shared_chat_participants_notice,
        other_shared_chat_participants, shared_chat_notice_id, shared_chat_participant_key,
        shared_chat_sessions_equal,
    };

    fn participant(user_id: &str, login: &str, display_name: &str) -> SharedChatParticipant {
        SharedChatParticipant {
            user_id: user_id.to_owned(),
            login: login.to_owned(),
            display_name: display_name.to_owned(),
        }
    }

    #[test]
    fn other_shared_chat_participants_filters_current_channel() {
        let host = participant("1", "host", "Host");
        let guest = participant("2", "guest", "Guest");

        assert_eq!(
            other_shared_chat_participants(&[host.clone(), guest.clone()], Some("1")),
            vec![guest.clone()]
        );
        assert_eq!(
            other_shared_chat_participants(&[host.clone(), guest.clone()], None),
            vec![host.clone(), guest.clone()]
        );
        assert_eq!(
            other_shared_chat_participants(&[host.clone(), guest.clone()], Some("  ")),
            vec![host, guest]
        );
    }

    #[test]
    fn format_shared_chat_participants_notice_lists_others_and_falls_back() {
        let host = participant("1", "host", "Host");
        let guest = participant("2", "guest", "Guest");
        let third = participant("3", "third", "ThirdOne");
        let fourth = participant("4", "fourth", "Fourth");

        assert_eq!(
            format_shared_chat_participants_notice(
                &[host.clone(), guest.clone(), third.clone()],
                Some("1"),
                SharedChatNoticeVariant::Active
            ),
            Some("This room is sharing chat with Guest and ThirdOne.".to_owned())
        );
        assert_eq!(
            format_shared_chat_participants_notice(
                &[host.clone(), guest.clone(), third, fourth],
                Some("1"),
                SharedChatNoticeVariant::Now
            ),
            Some("This room is now sharing chat with Guest, ThirdOne, and Fourth.".to_owned())
        );
        assert_eq!(
            format_shared_chat_participants_notice(
                &[host.clone(), participant("2", "guest", "   ")],
                Some("1"),
                SharedChatNoticeVariant::Active
            ),
            Some("This room is sharing chat with guest.".to_owned())
        );
        assert_eq!(
            format_shared_chat_participants_notice(
                std::slice::from_ref(&host),
                Some("1"),
                SharedChatNoticeVariant::Now
            ),
            None
        );
        assert_eq!(
            format_shared_chat_participants_notice(
                &[host, participant("2", "", "")],
                Some("1"),
                SharedChatNoticeVariant::Now
            ),
            None
        );
        assert_eq!(
            format_shared_chat_ended_notice(),
            "This room is no longer sharing a chat."
        );
    }

    #[test]
    fn shared_chat_participant_key_and_session_equality() {
        let host = participant("1", "host", "Host");
        let guest = participant("2", "guest", "Guest");
        let third = participant("3", "third", "ThirdOne");

        assert_eq!(
            shared_chat_participant_key(&[
                third.clone(),
                host.clone(),
                guest.clone(),
                host.clone()
            ]),
            "1,2,3"
        );
        assert_eq!(
            shared_chat_participant_key(&[participant("", "ghost", "ghost"), guest.clone()]),
            "2"
        );

        let session = SharedChatSession {
            session_id: "s".to_owned(),
            host_user_id: "1".to_owned(),
            participants: vec![host.clone(), guest.clone()],
        };
        let reordered = SharedChatSession {
            session_id: "s".to_owned(),
            host_user_id: "1".to_owned(),
            participants: vec![participant("2", "guest", "Renamed"), host.clone()],
        };
        let extra = SharedChatSession {
            session_id: "s".to_owned(),
            host_user_id: "1".to_owned(),
            participants: vec![host, guest, third],
        };
        let other_id = SharedChatSession {
            session_id: "t".to_owned(),
            ..session.clone()
        };

        assert!(shared_chat_sessions_equal(Some(&session), Some(&session)));
        assert!(shared_chat_sessions_equal(Some(&session), Some(&reordered)));
        assert!(!shared_chat_sessions_equal(Some(&session), Some(&extra)));
        assert!(!shared_chat_sessions_equal(Some(&session), Some(&other_id)));
        assert!(shared_chat_sessions_equal(None, None));
        assert!(!shared_chat_sessions_equal(Some(&session), None));
        assert!(!shared_chat_sessions_equal(None, Some(&session)));
        assert_eq!(
            shared_chat_notice_id(" #Host ", "ended"),
            "shared-chat:host:ended"
        );
    }
}
