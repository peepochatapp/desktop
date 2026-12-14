use std::collections::HashSet;
use std::sync::Arc;

use peepochat_model::{ChatMessage, ChatReply, TimelineItem};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyThreadSnapshot {
    pub id: String,
    pub display_name: String,
    pub user_name: String,
    pub body: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyThreadRoot {
    Message(Arc<ChatMessage>),
    Snapshot(ReplyThreadSnapshot),
}

impl ReplyThreadRoot {
    pub fn id(&self) -> &str {
        match self {
            Self::Message(message) => &message.id,
            Self::Snapshot(snapshot) => &snapshot.id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyThread {
    pub thread_id: String,
    pub root: ReplyThreadRoot,
    pub replies: Vec<Arc<ChatMessage>>,
    pub selected_id: String,
}

impl ReplyThread {
    pub fn find_message(&self, message_id: &str) -> Option<&Arc<ChatMessage>> {
        if let ReplyThreadRoot::Message(root) = &self.root
            && root.id == message_id
        {
            return Some(root);
        }
        self.replies.iter().find(|message| message.id == message_id)
    }

    pub fn root_reply(&self) -> ChatReply {
        match &self.root {
            ReplyThreadRoot::Message(message) => reply_in_thread(message, &self.thread_id),
            ReplyThreadRoot::Snapshot(snapshot) => ChatReply {
                parent_message_id: snapshot.id.clone(),
                thread_root_message_id: self.thread_id.clone(),
                parent_display_name: snapshot.display_name.clone(),
                parent_user_name: snapshot.user_name.clone(),
                parent_body: snapshot.body.clone(),
                parent_color: snapshot.color.clone(),
            },
        }
    }

    pub fn reply_target(&self) -> ReplyThreadSnapshot {
        if let Some(selected) = self.find_message(&self.selected_id) {
            return snapshot_from_message(selected);
        }
        match &self.root {
            ReplyThreadRoot::Message(message) => snapshot_from_message(message),
            ReplyThreadRoot::Snapshot(snapshot) => snapshot.clone(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.replies.is_empty()
    }
}

pub fn thread_id_for_reply(reply: &ChatReply) -> &str {
    if reply.thread_root_message_id.is_empty() {
        &reply.parent_message_id
    } else {
        &reply.thread_root_message_id
    }
}

pub fn thread_id_for_message(message: &ChatMessage) -> &str {
    match message.reply.as_ref() {
        Some(reply) => thread_id_for_reply(reply),
        None => &message.id,
    }
}

pub fn reply_for_message(message: &ChatMessage) -> ChatReply {
    reply_in_thread(message, thread_id_for_message(message))
}

pub fn reply_in_thread(message: &ChatMessage, thread_id: &str) -> ChatReply {
    ChatReply {
        parent_message_id: message.id.clone(),
        thread_root_message_id: thread_id.to_owned(),
        parent_display_name: message.display_name.clone(),
        parent_user_name: message.user_name.clone(),
        parent_body: message.text.clone(),
        parent_color: message.color.as_deref().map(str::to_owned),
    }
}

pub fn build_reply_thread(items: &[TimelineItem], reply: &ChatReply) -> ReplyThread {
    let thread_id = thread_id_for_reply(reply);
    let mut members: Vec<Arc<ChatMessage>> = items
        .iter()
        .filter_map(TimelineItem::as_chat)
        .filter(|message| is_thread_member(message, thread_id))
        .cloned()
        .collect();

    members.sort_by(|left, right| {
        left.received_at
            .cmp(&right.received_at)
            .then_with(|| left.id.cmp(&right.id))
    });

    let mut seen_ids = HashSet::with_capacity(members.len());
    members.retain(|message| seen_ids.insert(message.id.clone()));

    let root = if let Some(index) = members.iter().position(|message| message.id == thread_id) {
        ReplyThreadRoot::Message(members.remove(index))
    } else {
        let source_reply = members
            .iter()
            .filter_map(|message| message.reply.as_deref())
            .find(|member_reply| member_reply.parent_message_id == thread_id)
            .unwrap_or(reply);
        ReplyThreadRoot::Snapshot(snapshot_from_reply(thread_id, source_reply))
    };

    ReplyThread {
        thread_id: thread_id.to_owned(),
        root,
        replies: members,
        selected_id: reply.parent_message_id.clone(),
    }
}

fn is_thread_member(message: &ChatMessage, thread_id: &str) -> bool {
    if message.id == thread_id {
        return true;
    }
    let Some(reply) = message.reply.as_ref() else {
        return false;
    };
    reply.thread_root_message_id == thread_id || reply.parent_message_id == thread_id
}

fn snapshot_from_message(message: &ChatMessage) -> ReplyThreadSnapshot {
    ReplyThreadSnapshot {
        id: message.id.clone(),
        display_name: message.display_name.clone(),
        user_name: message.user_name.clone(),
        body: message.text.clone(),
        color: message.color.as_deref().map(str::to_owned),
    }
}

fn snapshot_from_reply(thread_id: &str, reply: &ChatReply) -> ReplyThreadSnapshot {
    ReplyThreadSnapshot {
        id: thread_id.to_owned(),
        display_name: reply.parent_display_name.clone(),
        user_name: reply.parent_user_name.clone(),
        body: reply.parent_body.clone(),
        color: reply.parent_color.clone(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use peepochat_model::{
        ChatMessage, ChatReply, MessageFlags, SystemEventKind, SystemLevel, SystemMessage,
        TimelineItem, Timestamp,
    };
    use pretty_assertions::assert_eq;

    use super::{
        ReplyThreadRoot, ReplyThreadSnapshot, build_reply_thread, reply_for_message,
        reply_in_thread, thread_id_for_message, thread_id_for_reply,
    };

    const BASE_TS: i64 = 1_700_000_000_000;

    fn ts(millis: i64) -> Timestamp {
        DateTime::from_timestamp_millis(millis).unwrap()
    }

    fn make_reply(
        parent_id: &str,
        thread_root_id: &str,
        parent_user: &str,
        parent_display: &str,
        parent_body: &str,
        parent_color: Option<&str>,
    ) -> ChatReply {
        ChatReply {
            parent_message_id: parent_id.to_owned(),
            thread_root_message_id: thread_root_id.to_owned(),
            parent_display_name: parent_display.to_owned(),
            parent_user_name: parent_user.to_owned(),
            parent_body: parent_body.to_owned(),
            parent_color: parent_color.map(str::to_owned),
        }
    }

    fn make_chat(
        id: &str,
        user_name: &str,
        display_name: &str,
        text: &str,
        color: Option<&str>,
        ts_ms: i64,
        reply: Option<ChatReply>,
    ) -> ChatMessage {
        ChatMessage {
            id: id.to_owned(),
            channel: "chan".into(),
            room_id: Some("1".into()),
            source_room_id: None,
            user_id: Some(format!("uid-{user_name}")),
            user_name: user_name.to_owned(),
            display_name: display_name.to_owned(),
            text: text.to_owned(),
            color: color.map(Into::into),
            received_at: ts(ts_ms),
            badges: Vec::new(),
            badge_info: Vec::new(),
            emotes: Vec::new(),
            gifs: Vec::new(),
            reply: reply.map(Box::new),
            bits: None,
            deleted_at: None,
            flags: MessageFlags::default(),
        }
    }

    fn make_system(id: &str, text: &str, ts_ms: i64) -> TimelineItem {
        TimelineItem::system(
            SystemMessage {
                id: id.to_owned(),
                channel: Some("chan".to_owned()),
                room_id: Some("1".to_owned()),
                text: text.to_owned(),
                headline: "Notice".to_owned(),
                details: None,
                details_emotes: Vec::new(),
                received_at: ts(ts_ms),
                event: SystemEventKind::Notice,
                level: SystemLevel::Info,
                accent_color: None,
                msg_id: None,
                ban_duration_seconds: None,
                actor: None,
                target: None,
                badges: Vec::new(),
                mod_action_kind: None,
                viewer_count: None,
                cumulative_months: None,
                streak_months: None,
                gift_count: None,
                sub_plan: None,
                announcement_theme: None,
            },
            false,
        )
    }

    #[test]
    fn thread_id_helpers_resolve_root_and_empty_fallback() {
        let with_root = make_reply("m2", "m1", "bob", "Bob", "second", Some("#112233"));
        assert_eq!(thread_id_for_reply(&with_root), "m1");

        let empty_root = make_reply("m2", "", "bob", "Bob", "second", None);
        assert_eq!(thread_id_for_reply(&empty_root), "m2");

        let standalone = make_chat(
            "m1",
            "alice",
            "Alice",
            "hello",
            Some("#ff0000"),
            BASE_TS,
            None,
        );
        assert_eq!(thread_id_for_message(&standalone), "m1");

        let nested = make_chat(
            "m3",
            "carol",
            "Carol",
            "third",
            None,
            BASE_TS + 2,
            Some(with_root),
        );
        assert_eq!(thread_id_for_message(&nested), "m1");

        let fallback_msg = make_chat(
            "m4",
            "dave",
            "Dave",
            "fourth",
            None,
            BASE_TS + 3,
            Some(empty_root),
        );
        assert_eq!(thread_id_for_message(&fallback_msg), "m2");
    }

    #[test]
    fn reply_builders_populate_expected_fields() {
        let root = make_chat(
            "m1",
            "alice",
            "Alice",
            "hello",
            Some("#ff0000"),
            BASE_TS,
            None,
        );
        assert_eq!(
            reply_for_message(&root),
            ChatReply {
                parent_message_id: "m1".to_owned(),
                thread_root_message_id: "m1".to_owned(),
                parent_display_name: "Alice".to_owned(),
                parent_user_name: "alice".to_owned(),
                parent_body: "hello".to_owned(),
                parent_color: Some("#ff0000".to_owned()),
            }
        );

        let nested = make_chat(
            "m2",
            "bob",
            "Bob",
            "replying",
            None,
            BASE_TS + 1,
            Some(make_reply(
                "m1",
                "root-0",
                "alice",
                "Alice",
                "hello",
                Some("#ff0000"),
            )),
        );
        assert_eq!(
            reply_for_message(&nested),
            ChatReply {
                parent_message_id: "m2".to_owned(),
                thread_root_message_id: "root-0".to_owned(),
                parent_display_name: "Bob".to_owned(),
                parent_user_name: "bob".to_owned(),
                parent_body: "replying".to_owned(),
                parent_color: None,
            }
        );

        assert_eq!(
            reply_in_thread(&nested, "custom-root"),
            ChatReply {
                parent_message_id: "m2".to_owned(),
                thread_root_message_id: "custom-root".to_owned(),
                parent_display_name: "Bob".to_owned(),
                parent_user_name: "bob".to_owned(),
                parent_body: "replying".to_owned(),
                parent_color: None,
            }
        );
    }

    #[test]
    fn build_reply_thread_with_root_present_and_membership_rules() {
        let root = make_chat(
            "root-1",
            "alice",
            "Alice",
            "root body",
            Some("#00ff00"),
            BASE_TS,
            None,
        );
        let direct_reply = make_chat(
            "r1",
            "bob",
            "Bob",
            "direct",
            Some("#0000ff"),
            BASE_TS + 10,
            Some(make_reply(
                "root-1",
                "root-1",
                "alice",
                "Alice",
                "root body",
                Some("#00ff00"),
            )),
        );
        let nested_via_thread_root = make_chat(
            "r2",
            "carol",
            "Carol",
            "nested",
            None,
            BASE_TS + 20,
            Some(make_reply(
                "r1",
                "root-1",
                "bob",
                "Bob",
                "direct",
                Some("#0000ff"),
            )),
        );
        let direct_via_parent_only = make_chat(
            "r3",
            "dave",
            "Dave",
            "parent match",
            None,
            BASE_TS + 30,
            Some(make_reply(
                "root-1",
                "",
                "alice",
                "Alice",
                "root body",
                Some("#00ff00"),
            )),
        );
        let unrelated = make_chat("other", "eve", "Eve", "noise", None, BASE_TS + 15, None);
        let unrelated_reply = make_chat(
            "other-r",
            "frank",
            "Frank",
            "other thread",
            None,
            BASE_TS + 25,
            Some(make_reply("other", "other", "eve", "Eve", "noise", None)),
        );

        let items = vec![
            TimelineItem::chat(unrelated, false),
            TimelineItem::chat(nested_via_thread_root.clone(), false),
            TimelineItem::chat(root.clone(), true),
            TimelineItem::chat(unrelated_reply, false),
            TimelineItem::chat(direct_via_parent_only.clone(), false),
            TimelineItem::chat(direct_reply.clone(), false),
        ];

        let trigger = make_reply("r1", "root-1", "bob", "Bob", "direct", Some("#0000ff"));
        let thread = build_reply_thread(&items, &trigger);

        assert_eq!(thread.thread_id, "root-1");
        assert_eq!(thread.selected_id, "r1");
        assert_eq!(thread.root.id(), "root-1");
        assert!(!thread.is_empty());

        match &thread.root {
            ReplyThreadRoot::Message(msg) => assert_eq!(msg.as_ref(), &root),
            ReplyThreadRoot::Snapshot(_) => panic!("expected message root"),
        }

        let reply_ids: Vec<&str> = thread.replies.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(reply_ids, vec!["r1", "r2", "r3"]);
    }

    #[test]
    fn build_reply_thread_root_only_is_empty() {
        let root = make_chat(
            "root-1",
            "alice",
            "Alice",
            "solo",
            Some("#abcdef"),
            BASE_TS,
            None,
        );
        let items = vec![TimelineItem::chat(root.clone(), false)];
        let trigger = reply_for_message(&root);

        let thread = build_reply_thread(&items, &trigger);
        assert!(thread.is_empty());
        assert_eq!(thread.root.id(), "root-1");
        assert_eq!(
            thread.find_message("root-1").map(|m| m.as_ref()),
            Some(&root)
        );
    }

    #[test]
    fn build_reply_thread_snapshot_fallback_precedence() {
        let r1 = make_chat(
            "r1",
            "bob",
            "Bob",
            "first reply",
            None,
            BASE_TS + 10,
            Some(make_reply(
                "root-missing",
                "root-missing",
                "alice",
                "Alice",
                "original root text",
                Some("#123456"),
            )),
        );
        let r2 = make_chat(
            "r2",
            "carol",
            "Carol",
            "second reply",
            None,
            BASE_TS + 20,
            Some(make_reply(
                "root-missing",
                "root-missing",
                "alice_later",
                "AliceLater",
                "later snapshot",
                None,
            )),
        );

        let trigger_from_nested = make_reply(
            "r1",
            "root-missing",
            "bob",
            "Bob",
            "first reply",
            Some("#999999"),
        );

        let thread = build_reply_thread(
            &[TimelineItem::chat(r2, false), TimelineItem::chat(r1, false)],
            &trigger_from_nested,
        );

        assert_eq!(thread.thread_id, "root-missing");
        assert_eq!(thread.selected_id, "r1");
        assert_eq!(
            thread.root,
            ReplyThreadRoot::Snapshot(ReplyThreadSnapshot {
                id: "root-missing".to_owned(),
                display_name: "Alice".to_owned(),
                user_name: "alice".to_owned(),
                body: "original root text".to_owned(),
                color: Some("#123456".to_owned()),
            })
        );
        assert_eq!(thread.root.id(), "root-missing");
        assert_eq!(thread.replies.len(), 2);

        let trigger_direct = make_reply(
            "root-missing",
            "root-missing",
            "alice",
            "Alice",
            "direct trigger body",
            Some("#654321"),
        );
        let empty_timeline_thread = build_reply_thread(&[], &trigger_direct);
        assert!(empty_timeline_thread.is_empty());
        assert_eq!(
            empty_timeline_thread.root,
            ReplyThreadRoot::Snapshot(ReplyThreadSnapshot {
                id: "root-missing".to_owned(),
                display_name: "Alice".to_owned(),
                user_name: "alice".to_owned(),
                body: "direct trigger body".to_owned(),
                color: Some("#654321".to_owned()),
            })
        );

        let deep_reply_only = make_chat(
            "r3",
            "dave",
            "Dave",
            "deep reply",
            None,
            BASE_TS + 30,
            Some(make_reply(
                "r-gone",
                "root-missing",
                "ghost",
                "Ghost",
                "missing middle",
                None,
            )),
        );
        let trigger_deep = make_reply(
            "r-gone",
            "root-missing",
            "ghost",
            "Ghost",
            "missing middle",
            Some("#aaaaaa"),
        );
        let deep_thread =
            build_reply_thread(&[TimelineItem::chat(deep_reply_only, false)], &trigger_deep);
        assert_eq!(
            deep_thread.root,
            ReplyThreadRoot::Snapshot(ReplyThreadSnapshot {
                id: "root-missing".to_owned(),
                display_name: "Ghost".to_owned(),
                user_name: "ghost".to_owned(),
                body: "missing middle".to_owned(),
                color: Some("#aaaaaa".to_owned()),
            })
        );
        assert_eq!(deep_thread.replies.len(), 1);
    }

    #[test]
    fn build_reply_thread_sorts_by_timestamp_then_id_and_deduplicates() {
        let root_early = make_chat(
            "m-root",
            "alice",
            "Alice",
            "early root",
            None,
            BASE_TS,
            None,
        );
        let root_late_dup = make_chat(
            "m-root",
            "alice",
            "Alice",
            "late dup root",
            None,
            BASE_TS + 50,
            None,
        );

        let reply_b = make_chat(
            "m-b",
            "bob",
            "Bob",
            "b first",
            None,
            BASE_TS + 10,
            Some(make_reply(
                "m-root",
                "m-root",
                "alice",
                "Alice",
                "early root",
                None,
            )),
        );
        let reply_b_dup_same_ts = make_chat(
            "m-b",
            "bob",
            "Bob",
            "b second",
            None,
            BASE_TS + 10,
            Some(make_reply(
                "m-root",
                "m-root",
                "alice",
                "Alice",
                "early root",
                None,
            )),
        );
        let reply_a = make_chat(
            "m-a",
            "carol",
            "Carol",
            "a tie-break",
            None,
            BASE_TS + 10,
            Some(make_reply(
                "m-root",
                "m-root",
                "alice",
                "Alice",
                "early root",
                None,
            )),
        );
        let reply_c_late = make_chat(
            "m-c",
            "dave",
            "Dave",
            "c late",
            None,
            BASE_TS + 30,
            Some(make_reply(
                "m-root",
                "m-root",
                "alice",
                "Alice",
                "early root",
                None,
            )),
        );
        let reply_c_early = make_chat(
            "m-c",
            "dave",
            "Dave",
            "c early",
            None,
            BASE_TS + 5,
            Some(make_reply(
                "m-root",
                "m-root",
                "alice",
                "Alice",
                "early root",
                None,
            )),
        );

        let items = vec![
            TimelineItem::chat(reply_c_late, false),
            TimelineItem::chat(reply_b, false),
            TimelineItem::chat(root_late_dup, false),
            TimelineItem::chat(reply_b_dup_same_ts, false),
            TimelineItem::chat(reply_a, false),
            TimelineItem::chat(reply_c_early, false),
            TimelineItem::chat(root_early, false),
        ];

        let trigger = make_reply("m-root", "m-root", "alice", "Alice", "early root", None);
        let thread = build_reply_thread(&items, &trigger);

        match &thread.root {
            ReplyThreadRoot::Message(msg) => assert_eq!(msg.text, "early root"),
            ReplyThreadRoot::Snapshot(_) => panic!("expected message root"),
        }

        let ordered: Vec<(&str, &str)> = thread
            .replies
            .iter()
            .map(|m| (m.id.as_str(), m.text.as_str()))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("m-c", "c early"),
                ("m-a", "a tie-break"),
                ("m-b", "b first"),
            ]
        );
    }

    #[test]
    fn build_reply_thread_ignores_system_entries() {
        let items = vec![
            make_system("root-1", "system with same id as root", BASE_TS),
            make_system("sys-2", "another system notice", BASE_TS + 5),
            TimelineItem::chat(
                make_chat(
                    "r1",
                    "bob",
                    "Bob",
                    "real reply",
                    None,
                    BASE_TS + 10,
                    Some(make_reply(
                        "root-1",
                        "root-1",
                        "alice",
                        "Alice",
                        "root text",
                        None,
                    )),
                ),
                false,
            ),
        ];

        let trigger = make_reply("r1", "root-1", "bob", "Bob", "real reply", None);
        let thread = build_reply_thread(&items, &trigger);

        assert!(matches!(thread.root, ReplyThreadRoot::Snapshot(_)));
        assert_eq!(thread.root.id(), "root-1");
        assert_eq!(thread.replies.len(), 1);
        assert_eq!(thread.replies[0].id, "r1");
    }

    #[test]
    fn build_reply_thread_empty_thread_root_falls_back_to_parent_id() {
        let root = make_chat(
            "p1",
            "alice",
            "Alice",
            "parent as root",
            Some("#111111"),
            BASE_TS,
            None,
        );
        let child = make_chat(
            "c1",
            "bob",
            "Bob",
            "child reply",
            None,
            BASE_TS + 10,
            Some(make_reply(
                "p1",
                "",
                "alice",
                "Alice",
                "parent as root",
                Some("#111111"),
            )),
        );
        let items = vec![
            TimelineItem::chat(root.clone(), false),
            TimelineItem::chat(child.clone(), false),
        ];
        let trigger = make_reply(
            "p1",
            "",
            "alice",
            "Alice",
            "parent as root",
            Some("#111111"),
        );

        let thread = build_reply_thread(&items, &trigger);
        assert_eq!(thread.thread_id, "p1");
        assert_eq!(thread.selected_id, "p1");
        assert_eq!(
            thread.root,
            ReplyThreadRoot::Message(std::sync::Arc::new(root))
        );
        assert_eq!(thread.replies.len(), 1);
        assert_eq!(thread.replies[0].as_ref(), &child);
    }

    #[test]
    fn find_message_root_reply_and_reply_target_cover_all_cases() {
        let root = make_chat(
            "root-1",
            "alice",
            "Alice",
            "root body",
            Some("#ff00ff"),
            BASE_TS,
            None,
        );
        let r1 = make_chat(
            "r1",
            "bob",
            "Bob",
            "reply body",
            Some("#00ffff"),
            BASE_TS + 10,
            Some(make_reply(
                "root-1",
                "root-1",
                "alice",
                "Alice",
                "root body",
                Some("#ff00ff"),
            )),
        );
        let items = vec![
            TimelineItem::chat(root.clone(), false),
            TimelineItem::chat(r1.clone(), false),
        ];

        let thread_selected_reply = build_reply_thread(
            &items,
            &make_reply("r1", "root-1", "bob", "Bob", "reply body", Some("#00ffff")),
        );
        assert_eq!(
            thread_selected_reply
                .find_message("root-1")
                .map(|m| m.as_ref()),
            Some(&root)
        );
        assert_eq!(
            thread_selected_reply.find_message("r1").map(|m| m.as_ref()),
            Some(&r1)
        );
        assert_eq!(thread_selected_reply.find_message("missing"), None);

        assert_eq!(
            thread_selected_reply.root_reply(),
            ChatReply {
                parent_message_id: "root-1".to_owned(),
                thread_root_message_id: "root-1".to_owned(),
                parent_display_name: "Alice".to_owned(),
                parent_user_name: "alice".to_owned(),
                parent_body: "root body".to_owned(),
                parent_color: Some("#ff00ff".to_owned()),
            }
        );

        assert_eq!(
            thread_selected_reply.reply_target(),
            ReplyThreadSnapshot {
                id: "r1".to_owned(),
                display_name: "Bob".to_owned(),
                user_name: "bob".to_owned(),
                body: "reply body".to_owned(),
                color: Some("#00ffff".to_owned()),
            }
        );

        let thread_missing_selection_msg_root = build_reply_thread(
            &items,
            &make_reply("gone", "root-1", "ghost", "Ghost", "gone", None),
        );
        assert_eq!(
            thread_missing_selection_msg_root.reply_target(),
            ReplyThreadSnapshot {
                id: "root-1".to_owned(),
                display_name: "Alice".to_owned(),
                user_name: "alice".to_owned(),
                body: "root body".to_owned(),
                color: Some("#ff00ff".to_owned()),
            }
        );

        let snapshot_thread = build_reply_thread(
            &[TimelineItem::chat(r1.clone(), false)],
            &make_reply(
                "root-1",
                "root-1",
                "alice",
                "Alice",
                "root body",
                Some("#ff00ff"),
            ),
        );
        assert_eq!(snapshot_thread.find_message("root-1"), None);
        assert_eq!(
            snapshot_thread.find_message("r1").map(|m| m.as_ref()),
            Some(&r1)
        );
        assert_eq!(
            snapshot_thread.root_reply(),
            ChatReply {
                parent_message_id: "root-1".to_owned(),
                thread_root_message_id: "root-1".to_owned(),
                parent_display_name: "Alice".to_owned(),
                parent_user_name: "alice".to_owned(),
                parent_body: "root body".to_owned(),
                parent_color: Some("#ff00ff".to_owned()),
            }
        );
        assert_eq!(
            snapshot_thread.reply_target(),
            ReplyThreadSnapshot {
                id: "root-1".to_owned(),
                display_name: "Alice".to_owned(),
                user_name: "alice".to_owned(),
                body: "root body".to_owned(),
                color: Some("#ff00ff".to_owned()),
            }
        );
    }
}
