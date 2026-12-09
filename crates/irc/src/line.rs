use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrcMessage {
    pub tags: HashMap<String, String>,
    pub prefix: Option<String>,
    pub command: String,
    pub params: Vec<String>,
}

impl IrcMessage {
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.get(key).map(String::as_str)
    }

    pub fn nick(&self) -> Option<&str> {
        let prefix = self.prefix.as_deref()?;
        let nick = prefix.split(['!', '@']).next()?;
        (!nick.is_empty()).then_some(nick)
    }

    pub fn channel(&self) -> Option<&str> {
        let param = self.params.first()?;
        let channel = param.strip_prefix('#')?;
        (!channel.is_empty()).then_some(channel)
    }

    pub fn trailing(&self) -> Option<&str> {
        self.params.last().map(String::as_str)
    }

    pub fn is_welcome(&self) -> bool {
        self.prefix.is_some() && self.command == "001" && self.params.len() >= 2
    }

    pub fn is_ping(&self) -> bool {
        self.command.eq_ignore_ascii_case("PING")
    }

    pub fn is_pong(&self) -> bool {
        self.command.eq_ignore_ascii_case("PONG")
    }

    pub fn is_reconnect(&self) -> bool {
        self.command.eq_ignore_ascii_case("RECONNECT")
    }

    pub fn is_join(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("JOIN")
            && self.channel().is_some()
    }

    pub fn is_part(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("PART")
            && self.channel().is_some()
    }

    pub fn is_roomstate(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("ROOMSTATE")
            && self.channel().is_some()
    }

    pub fn is_userstate(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("USERSTATE")
            && self.channel().is_some()
    }

    pub fn is_globaluserstate(&self) -> bool {
        self.prefix.is_some() && self.command.eq_ignore_ascii_case("GLOBALUSERSTATE")
    }

    pub fn is_privmsg(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("PRIVMSG")
            && self.channel().is_some()
    }

    pub fn is_usernotice(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("USERNOTICE")
            && self.channel().is_some()
    }

    pub fn is_notice(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("NOTICE")
            && self.channel().is_some()
    }

    pub fn is_clearmsg(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("CLEARMSG")
            && self.channel().is_some()
    }

    pub fn is_clearchat(&self) -> bool {
        self.prefix.is_some()
            && self.command.eq_ignore_ascii_case("CLEARCHAT")
            && self.channel().is_some()
    }

    pub fn auth_failure_notice(&self) -> Option<&str> {
        if self.prefix.is_none()
            || !self.command.eq_ignore_ascii_case("NOTICE")
            || self.params.first().map(String::as_str) != Some("*")
        {
            return None;
        }

        let text = self.params.get(1).map(String::as_str)?;
        let lower = text.to_ascii_lowercase();
        if lower.contains("login authentication failed")
            || lower.contains("invalid oauth token")
            || lower.contains("failed to authenticate")
        {
            Some(text)
        } else {
            None
        }
    }
}

pub fn decode_tag_value(value: &str) -> String {
    if !value.contains('\\') {
        return value.to_owned();
    }

    let mut decoded = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            decoded.push(ch);
            continue;
        }

        let Some(escaped) = chars.next() else {
            break;
        };

        match escaped {
            ':' => decoded.push(';'),
            's' => decoded.push(' '),
            '\\' => decoded.push('\\'),
            'r' => decoded.push('\r'),
            'n' => decoded.push('\n'),
            other => decoded.push(other),
        }
    }
    decoded
}

pub fn parse_line(raw: &str) -> Option<IrcMessage> {
    let mut rest = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .or_else(|| raw.strip_suffix('\r'))
        .unwrap_or(raw);

    if rest.is_empty() {
        return None;
    }

    let mut tags = HashMap::new();
    if let Some(after_at) = rest.strip_prefix('@') {
        let space_idx = after_at.find(' ')?;
        let tags_section = &after_at[..space_idx];
        rest = after_at[space_idx + 1..].trim_start_matches(' ');

        for pair in tags_section.split(';') {
            if pair.is_empty() {
                continue;
            }
            if let Some((key, value)) = pair.split_once('=') {
                if !key.is_empty() {
                    tags.insert(key.to_owned(), decode_tag_value(value));
                }
            } else {
                tags.insert(pair.to_owned(), String::new());
            }
        }
    }

    let mut prefix = None;
    if let Some(after_colon) = rest.strip_prefix(':') {
        let space_idx = after_colon.find(' ')?;
        let prefix_slice = &after_colon[..space_idx];
        if prefix_slice.is_empty() {
            return None;
        }
        prefix = Some(prefix_slice.to_owned());
        rest = after_colon[space_idx + 1..].trim_start_matches(' ');
    }

    if rest.is_empty() {
        return None;
    }

    let command;
    if let Some(space_idx) = rest.find(' ') {
        command = rest[..space_idx].to_owned();
        rest = rest[space_idx + 1..].trim_start_matches(' ');
    } else {
        command = rest.to_owned();
        rest = "";
    }

    let mut params = Vec::new();
    while !rest.is_empty() {
        if let Some(trailing) = rest.strip_prefix(':') {
            params.push(trailing.to_owned());
            break;
        }
        if let Some(space_idx) = rest.find(' ') {
            params.push(rest[..space_idx].to_owned());
            rest = rest[space_idx + 1..].trim_start_matches(' ');
        } else {
            params.push(rest.to_owned());
            break;
        }
    }

    Some(IrcMessage {
        tags,
        prefix,
        command,
        params,
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::{decode_tag_value, parse_line};

    #[test]
    fn parses_tags_prefix_command_and_params() {
        let parsed = parse_line(
            "@badge-info=;badges=broadcaster/1;color=#FF0000;display-name=Streamer :streamer!streamer@streamer.tmi.twitch.tv PRIVMSG #streamer :hello world",
        )
        .unwrap();

        assert_eq!(parsed.tag("badges"), Some("broadcaster/1"));
        assert_eq!(parsed.tag("color"), Some("#FF0000"));
        assert_eq!(parsed.tag("badge-info"), Some(""));
        assert_eq!(parsed.tag("missing"), None);
        assert_eq!(
            parsed.prefix.as_deref(),
            Some("streamer!streamer@streamer.tmi.twitch.tv")
        );
        assert_eq!(parsed.nick(), Some("streamer"));
        assert_eq!(parsed.command, "PRIVMSG");
        assert_eq!(parsed.channel(), Some("streamer"));
        assert_eq!(parsed.trailing(), Some("hello world"));
    }

    #[test]
    fn unescapes_ircv3_tags_in_a_single_pass() {
        let parsed = parse_line(r"@system-msg=a\sb\:c\\d :tmi.twitch.tv USERNOTICE #chan").unwrap();
        assert_eq!(parsed.tag("system-msg"), Some("a b;c\\d"));

        assert_eq!(
            decode_tag_value(r"a\\\\b\\:c\\\:d\\r\\n\x\:\s\r\n\\end\"),
            "a\\\\b\\:c\\;d\\r\\nx; \r\n\\end"
        );
    }

    #[test]
    fn splits_only_on_first_equals_and_handles_valueless_tags() {
        let parsed = parse_line(
            "@reply-parent-msg-body=a=b=c;vip;mod=1 :tmi.twitch.tv PRIVMSG #chan :one : two  三 😀",
        )
        .unwrap();

        assert_eq!(parsed.tag("reply-parent-msg-body"), Some("a=b=c"));
        assert_eq!(parsed.tag("vip"), Some(""));
        assert_eq!(parsed.tag("mod"), Some("1"));
        assert_eq!(parsed.trailing(), Some("one : two  三 😀"));
    }

    #[test]
    fn rejects_empty_or_bodyless_lines() {
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("\r\n"), None);
        assert_eq!(parse_line("@id=1;mod=0"), None);
        assert_eq!(parse_line(":tmi.twitch.tv"), None);
    }

    #[test]
    fn classifies_welcome_lines_without_matching_tags_or_body() {
        assert!(
            parse_line(":tmi.twitch.tv 001 justinfan123 :Welcome, GLHF!")
                .unwrap()
                .is_welcome()
        );
        assert!(
            !parse_line(
                "@user-id=100135110;room-id=1001 :a!a@a PRIVMSG #chan :001 is my favourite number"
            )
            .unwrap()
            .is_welcome()
        );
        assert!(
            !parse_line(":tmi.twitch.tv 002 justinfan123 :Your host")
                .unwrap()
                .is_welcome()
        );
    }

    #[test]
    fn classifies_pong_and_join_lines() {
        assert!(
            parse_line(":tmi.twitch.tv PONG tmi.twitch.tv :tmi.twitch.tv")
                .unwrap()
                .is_pong()
        );
        assert!(parse_line("PONG :tmi.twitch.tv").unwrap().is_pong());
        assert!(parse_line("PONG").unwrap().is_pong());
        assert!(!parse_line(":a!a@a PRIVMSG #chan :PONG").unwrap().is_pong());
        assert!(!parse_line("PONGS").unwrap().is_pong());

        let join = parse_line(":justinfan123!justinfan123@justinfan123.tmi.twitch.tv JOIN #forsen")
            .unwrap();
        assert!(join.is_join());
        assert_eq!(join.channel(), Some("forsen"));

        let fake_join = parse_line(":a!a@a PRIVMSG #chan :JOIN #other").unwrap();
        assert!(!fake_join.is_join());
    }

    #[test]
    fn classifies_commands_exclusively() {
        let cases: [(&str, &str); 7] = [
            (":tmi.twitch.tv ROOMSTATE #chan", "roomstate"),
            (":tmi.twitch.tv USERSTATE #chan", "userstate"),
            (":a!a@a.tmi.twitch.tv PRIVMSG #chan :hi", "privmsg"),
            (
                ":tmi.twitch.tv USERNOTICE #chan :resub message",
                "usernotice",
            ),
            (
                ":tmi.twitch.tv NOTICE #chan :This room is in slow mode.",
                "notice",
            ),
            (":tmi.twitch.tv CLEARMSG #chan :bad words", "clearmsg"),
            (":tmi.twitch.tv CLEARCHAT #chan :someone", "clearchat"),
        ];

        for (raw, expected) in cases {
            let msg = parse_line(raw).unwrap();
            assert_eq!(msg.is_roomstate(), expected == "roomstate");
            assert_eq!(msg.is_userstate(), expected == "userstate");
            assert_eq!(msg.is_privmsg(), expected == "privmsg");
            assert_eq!(msg.is_usernotice(), expected == "usernotice");
            assert_eq!(msg.is_notice(), expected == "notice");
            assert_eq!(msg.is_clearmsg(), expected == "clearmsg");
            assert_eq!(msg.is_clearchat(), expected == "clearchat");
        }

        let tricky =
            parse_line(":a!a@a PRIVMSG #chan :USERNOTICE #chan CLEARCHAT #chan NOTICE #chan")
                .unwrap();
        assert!(tricky.is_privmsg());
        assert!(!tricky.is_usernotice());
        assert!(!tricky.is_clearchat());
        assert!(!tricky.is_notice());

        assert!(
            !parse_line(":tmi.twitch.tv NOTICE * :Improperly formatted auth")
                .unwrap()
                .is_notice()
        );
        assert!(
            !parse_line(":tmi.twitch.tv CLEARCHAT")
                .unwrap()
                .is_clearchat()
        );
    }

    #[test]
    fn detects_auth_failure_notices_only_for_global_target() {
        assert_eq!(
            parse_line(":tmi.twitch.tv NOTICE * :Login authentication failed")
                .unwrap()
                .auth_failure_notice(),
            Some("Login authentication failed")
        );
        assert_eq!(
            parse_line(":tmi.twitch.tv NOTICE * :Invalid OAuth token")
                .unwrap()
                .auth_failure_notice(),
            Some("Invalid OAuth token")
        );
        assert_eq!(
            parse_line(":tmi.twitch.tv NOTICE * :Improperly formatted auth")
                .unwrap()
                .auth_failure_notice(),
            None
        );
        assert_eq!(
            parse_line(":tmi.twitch.tv NOTICE #chan :Login authentication failed")
                .unwrap()
                .auth_failure_notice(),
            None
        );
        assert_eq!(
            parse_line(":tmi.twitch.tv 001 nick :Welcome")
                .unwrap()
                .auth_failure_notice(),
            None
        );
    }
}
