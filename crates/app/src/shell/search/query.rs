use std::ops::Range;

use peepochat_config::{
    AppConfig, DeletedMessagesBehavior, GifMessageAppearance, TwitchChannel,
    nicknames::find_nickname_by_login,
};
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_emotes::tokens::{find_message_urls, text_has_chat_mention};
use peepochat_model::{BlockedUsers, ModActionKind, SystemEventKind, TimelineEntry, TimelineItem};
use regex::{Regex, RegexBuilder};

type FilterValue = (&'static [&'static str], &'static str);

pub(super) const ROLES: &[FilterValue] = &[
    (&["mod", "mods", "moderator", "moderators"], "Moderators"),
    (&["vip", "vips"], "VIPs"),
    (&["subscriber", "subscribers", "sub", "subs"], "Subscribers"),
    (&["broadcaster", "streamer"], "Broadcaster"),
];
pub(super) const CONTENT: &[FilterValue] = &[
    (&["link", "links", "url", "urls"], "Contains a link"),
    (&["emote", "emotes"], "Contains an emote"),
    (&["gif", "gifs"], "Contains a GIF message"),
    (&["mention", "mentions"], "Contains an @mention"),
    (&["reply", "replies"], "Is a reply"),
    (&["bits", "bit", "cheer", "cheers"], "Contains a cheer"),
    (&["first", "firstmessage"], "First-time chatter"),
];
pub(super) const TYPES: &[FilterValue] = &[
    (&["chat", "message", "messages"], "Chat messages"),
    (&["event", "events"], "Any channel event"),
    (
        &["sub", "subs", "subscription", "subscriptions"],
        "Any subscription event",
    ),
    (&["newsub", "newsubs"], "New subscriptions"),
    (&["resub", "resubs"], "Resubscriptions"),
    (
        &["gift", "gifts", "subgift", "subgifts"],
        "Gifted subscriptions",
    ),
    (&["upgrade", "upgrades"], "Subscription upgrades"),
    (&["raid", "raids"], "Raids"),
    (&["announcement", "announcements"], "Announcements"),
    (&["notice", "notices"], "Chat notices and status messages"),
    (
        &["modaction", "modactions", "mod_action", "moderation"],
        "Moderation actions",
    ),
    (&["ban", "bans"], "Bans"),
    (&["timeout", "timeouts"], "Timeouts"),
];

fn canonical(group: &[FilterValue], value: &str) -> Option<&'static str> {
    group
        .iter()
        .find(|(aliases, _)| aliases.contains(&value))
        .map(|(aliases, _)| aliases[0])
}

#[derive(Default)]
struct Filters {
    include: Vec<String>,
    exclude: Vec<String>,
}

impl Filters {
    fn add(&mut self, value: &str, negative: bool) {
        if negative {
            &mut self.exclude
        } else {
            &mut self.include
        }
        .push(value.to_owned());
    }

    fn accepts(&self, default: bool, matches: impl Fn(&str) -> bool) -> bool {
        (if self.include.is_empty() {
            default
        } else {
            self.include.iter().any(|s| matches(s))
        }) && !self.exclude.iter().any(|s| matches(s))
    }
}

#[derive(Default)]
pub(super) struct Query {
    channels: Filters,
    senders: Filters,
    roles: Filters,
    types: Filters,
    content: Filters,
    keywords: Vec<Regex>,
    pub committed: Vec<Range<usize>>,
    pub active: bool,
    invalid: bool,
}

fn filter(token: &str) -> Option<(String, &str, bool)> {
    let (key, value) = token.strip_prefix('!').unwrap_or(token).split_once(':')?;
    let key = key.to_ascii_lowercase();
    matches!(key.as_str(), "in" | "from" | "role" | "has").then_some((
        key,
        value,
        token.starts_with('!'),
    ))
}

pub(super) fn tokens(input: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let rest = input[offset..].trim_start();
        if rest.is_empty() {
            return None;
        }
        let start = input.len() - rest.len();
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let value = filter(&rest[..end]).map_or(rest, |(_, value, _)| &rest[end - value.len()..]);
        offset = if let Some(quoted) = value.strip_prefix('"') {
            quoted
                .find('"')
                .map_or(input.len(), |at| input.len() - quoted.len() + at + 1)
        } else {
            start + end
        };
        Some(start..offset)
    })
}

impl Query {
    pub fn parse(input: &str) -> Self {
        let mut query = Self::default();
        for range in tokens(input) {
            let token = &input[range.clone()];
            if let Some((key, raw, negative)) = filter(token) {
                let value = raw.trim_matches('"').trim().to_lowercase();
                if value.is_empty() {
                    continue;
                }
                query.active = true;
                if range.end < input.len() {
                    query.committed.push(range);
                }
                match key.as_str() {
                    "in" => query.channels.add(value.trim_start_matches('#'), negative),
                    "from" => query.senders.add(value.trim_start_matches('@'), negative),
                    "role" => query
                        .roles
                        .add(canonical(ROLES, &value).unwrap_or(""), negative),
                    _ => {
                        if let Some(kind) = canonical(TYPES, &value) {
                            query.types.add(kind, negative);
                        } else if let Some(content) = canonical(CONTENT, &value) {
                            query.content.add(content, negative);
                        } else if !negative {
                            query.invalid = true;
                        }
                    }
                }
                continue;
            }
            let word = token.trim_matches('"').trim();
            if word.is_empty() {
                continue;
            }
            query.active = true;
            match RegexBuilder::new(&regex::escape(word))
                .case_insensitive(true)
                .build()
            {
                Ok(pattern) => query.keywords.push(pattern),
                Err(_) => query.invalid = true,
            }
        }
        query
    }

    pub fn scope<'a>(
        &self,
        channels: impl Iterator<Item = &'a TwitchChannel>,
        defaults: &[String],
    ) -> Vec<String> {
        channels
            .filter(|channel| {
                self.channels.accepts(
                    !self.channels.exclude.is_empty() || defaults.contains(&channel.login),
                    |value| {
                        value == "*"
                            || channel.login.eq_ignore_ascii_case(value)
                            || channel
                                .display_name
                                .as_ref()
                                .is_some_and(|name| name.to_lowercase() == value)
                    },
                )
            })
            .map(|channel| channel.login.clone())
            .collect()
    }

    pub fn matches(
        &self,
        item: &TimelineItem,
        config: &AppConfig,
        hidden: Option<&BlockedUsers>,
        catalog: &EmoteCatalog,
    ) -> bool {
        if !self.active || self.invalid || !visible(item, config, hidden) {
            return false;
        }
        let chat = item.as_chat();
        let system = match &item.entry {
            TimelineEntry::System(m) => Some(m),
            _ => None,
        };
        let kind = |value: &str| {
            if value == "chat" {
                return chat.is_some();
            }
            let Some(m) = system else { return false };
            use SystemEventKind::*;
            let id = m.msg_id.as_deref().unwrap_or_default().to_ascii_lowercase();
            match value {
                "event" => {
                    matches!(m.event, Subscription | Raid | Announcement)
                        || (m.event == Status && m.msg_id.is_some())
                }
                "sub" => m.event == Subscription,
                "newsub" => id == "sub",
                "resub" => id == "resub",
                "gift" => matches!(
                    id.as_str(),
                    "subgift" | "submysterygift" | "anonsubgift" | "anonsubmysterygift"
                ),
                "upgrade" => matches!(
                    id.as_str(),
                    "giftpaidupgrade" | "anongiftpaidupgrade" | "primepaidupgrade"
                ),
                "raid" => m.event == Raid,
                "announcement" => m.event == Announcement,
                "notice" => {
                    matches!(m.event, Notice | Connection)
                        || (m.event == Status && m.msg_id.is_none())
                }
                "modaction" => m.event == ModAction,
                "ban" => {
                    m.event == ModAction
                        && matches!(
                            m.mod_action_kind,
                            Some(ModActionKind::Ban | ModActionKind::AnonymousBan)
                        )
                }
                "timeout" => {
                    m.event == ModAction
                        && matches!(
                            m.mod_action_kind,
                            Some(ModActionKind::Timeout | ModActionKind::AnonymousTimeout)
                        )
                }
                _ => false,
            }
        };
        if !self.types.accepts(
            chat.is_some() || self.types.exclude.iter().any(|s| s == "chat"),
            kind,
        ) {
            return false;
        }
        let users = || {
            chat.into_iter()
                .map(|m| (&m.user_name, &m.display_name))
                .chain(
                    system
                        .into_iter()
                        .flat_map(|m| m.actor.iter().chain(&m.target))
                        .map(|u| (&u.user_name, &u.display_name)),
                )
        };
        if !self.senders.accepts(true, |value| {
            !value.is_empty()
                && users().any(|(login, name)| {
                    login.eq_ignore_ascii_case(value) || name.to_lowercase() == value
                })
        }) {
            return false;
        }
        if !self.roles.accepts(true, |role| {
            if let Some(m) = chat {
                match role {
                    "mod" => m.flags.is_moderator,
                    "vip" => m.flags.is_vip,
                    "subscriber" => m.flags.is_subscriber,
                    "broadcaster" => m.flags.is_broadcaster,
                    _ => false,
                }
            } else {
                system.is_some_and(|m| {
                    m.badges.iter().any(|badge| match role {
                        "mod" => &*badge.set == "moderator",
                        "subscriber" => matches!(&*badge.set, "subscriber" | "founder"),
                        _ => !role.is_empty() && &*badge.set == role,
                    })
                })
            }
        }) {
            return false;
        }
        let text = body(item);
        let has = |key: &String| match key.as_str() {
            "link" => !find_message_urls(text).is_empty(),
            "mention" => text_has_chat_mention(text),
            "emote" => {
                chat.is_some_and(|m| {
                    !m.emotes.is_empty()
                        || !crate::chat::row::chat_emotes(
                            m,
                            catalog,
                            config.chat.emotes.zero_width_emotes_enabled,
                        )
                        .is_empty()
                }) || system.is_some_and(|m| !m.details_emotes.is_empty())
            }
            "gif" => chat.is_some_and(|m| !m.gifs.is_empty()),
            "reply" => chat.is_some_and(|m| m.reply.is_some()),
            "bits" => chat.is_some_and(|m| m.bits.unwrap_or_default() > 0),
            "first" => chat.is_some_and(|m| m.flags.is_first),
            _ => false,
        };
        self.content.include.iter().all(has)
            && !self.content.exclude.iter().any(has)
            && self.keywords.iter().all(|pattern| {
                pattern.is_match(text)
                    || users().any(|(login, name)| {
                        pattern.is_match(login)
                            || pattern.is_match(name)
                            || find_nickname_by_login(&config.nicknames.entries, Some(login))
                                .is_some_and(|nick| pattern.is_match(nick))
                    })
            })
    }

    pub fn highlights(&self, text: &str) -> Vec<Range<usize>> {
        let mut ranges: Vec<_> = self
            .keywords
            .iter()
            .flat_map(|pattern| pattern.find_iter(text).map(|m| m.range()))
            .collect();
        ranges.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && last.end >= range.start
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        merged
    }
}

pub(super) fn body(item: &TimelineItem) -> &str {
    match &item.entry {
        TimelineEntry::Chat(m) => &m.text,
        TimelineEntry::System(m) => &m.text,
        _ => "",
    }
}

pub(super) fn visible(
    item: &TimelineItem,
    config: &AppConfig,
    hidden: Option<&BlockedUsers>,
) -> bool {
    match &item.entry {
        TimelineEntry::Chat(m) => {
            !hidden.is_some_and(|h| h.matches_message(m))
                && (m.deleted_at.is_none()
                    || config.chat.deleted_messages_behavior != DeletedMessagesBehavior::Remove)
                && (m.gifs.is_empty()
                    || config.chat.gif_message_appearance != GifMessageAppearance::Disabled)
        }
        TimelineEntry::System(m) => {
            m.channel
                .as_ref()
                .is_some_and(|channel| !channel.is_empty())
                && !m.actor.as_ref().is_some_and(|actor| {
                    hidden.is_some_and(|h| h.contains(actor.user_id.as_deref(), &actor.user_name))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use peepochat_config::{NicknameEntry, ops};
    use peepochat_irc::{parse::empty_system_message, recent::parse_recent_chat_messages};
    use peepochat_model::{Badge, NoticeActor, SystemLevel};

    fn chat() -> TimelineItem {
        let mut message = parse_recent_chat_messages(
            &["@id=test;display-name=Alice :alice!alice@alice.tmi.twitch.tv PRIVMSG #one :🦀 Hello world @bob https://example.com".into()],
            Utc::now(),
        ).remove(0);
        message.flags.is_moderator = true;
        message.flags.is_first = true;
        TimelineItem::chat(message, false)
    }

    #[test]
    fn scopes_default_to_split_and_allow_inclusions_and_exclusions() {
        let mut config = ops::open_split_view(
            &ops::set_active_channel(&AppConfig::default(), "other"),
            &["one", "two"],
        );
        config
            .twitch
            .channels
            .iter_mut()
            .find(|c| c.login == "other")
            .unwrap()
            .display_name = Some("Other Name".into());
        let scope = |text| {
            Query::parse(text).scope(
                config.twitch.channels.iter(),
                &super::super::super::hotkeys::visible_logins(&config),
            )
        };
        assert_eq!(scope("hello"), ["one", "two"]);
        assert_eq!(scope("in:#* !in:ONE"), ["two", "other"]);
        assert_eq!(scope("!in:two"), ["one", "other"]);
        assert_eq!(scope("IN:\"Other Name\" in:other in:missing"), ["other"]);
        assert!(scope("in:missing").is_empty());
        assert!(scope("in:one !in:*").is_empty());
    }

    #[test]
    fn phrases_and_filters_preserve_utf8_offsets() {
        let input = "🦀 FROM:\"Alice Smith\" !role:sub \"hello world";
        let query = Query::parse(input);
        assert_eq!(
            query
                .committed
                .iter()
                .map(|r| &input[r.clone()])
                .collect::<Vec<_>>(),
            ["FROM:\"Alice Smith\"", "!role:sub"]
        );
        assert_eq!(query.highlights("🦀 Hello world"), [0..4, 5..16]);
        assert_eq!(
            Query::parse("hell ello .").highlights("🦀 Hello."),
            vec![5..11]
        );
        assert!(!Query::parse("in: from: \"\"").active);
        assert!(Query::parse("a:b").highlights("a:b").contains(&(0..3)));
    }

    #[test]
    fn keywords_match_across_fields_and_content_conditions_are_conjunctive() {
        let item = chat();
        let mut config = AppConfig::default();
        config.nicknames.entries.push(NicknameEntry {
            login: "alice".into(),
            nickname: "Crab".into(),
        });
        for text in [
            "crab \"Hello World\" alice",
            "from:@ALICE role:vip role:mods has:links has:mentions has:first",
            "from:bob from:alice !has:reply",
            "!has:unknown",
        ] {
            assert!(
                Query::parse(text).matches(&item, &config, None, &EmoteCatalog::empty()),
                "{text}"
            );
        }
        for text in [
            "",
            "hello missing",
            "from:bob",
            "!from:alice",
            "role:subscriber",
            "!role:mod",
            "has:link has:reply",
            "has:unknown",
            "has:event",
        ] {
            assert!(
                !Query::parse(text).matches(&item, &config, None, &EmoteCatalog::empty()),
                "{text}"
            );
        }
        let hidden = BlockedUsers::from_entries([("123", "alice")]);
        assert!(!Query::parse("hello").matches(
            &item,
            &config,
            Some(&hidden),
            &EmoteCatalog::empty()
        ));
    }

    #[test]
    fn events_require_a_type_and_match_targets_badges_and_subtypes() {
        let mut message = empty_system_message(
            "id".into(),
            Some("one".into()),
            None,
            "gifted".into(),
            Utc::now(),
            SystemEventKind::Subscription,
            SystemLevel::Info,
        );
        message.msg_id = Some("anonsubgift".into());
        message.badges.push(Badge::new("founder", "1"));
        message.target = Some(NoticeActor {
            user_id: None,
            user_name: "alice".into(),
            display_name: "Alice".into(),
            color: None,
        });
        let item = TimelineItem::system(message, false);
        let matches = |text| {
            Query::parse(text).matches(&item, &AppConfig::default(), None, &EmoteCatalog::empty())
        };
        assert!(!matches("gifted"));
        assert!(matches("has:raid has:gift from:alice role:sub"));
        assert!(matches("!has:chat alice"));
        assert!(!matches("has:event !has:sub"));
        assert!(!matches("has:resub"));
    }
}
