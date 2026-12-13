use std::borrow::Cow;
use std::ops::Range;

use peepochat_config::AppConfig;
use peepochat_model::{ChatGif, ChatMessage};
use regex::{Regex, RegexBuilder};

const MAX_PATTERN_SIZE: usize = 1 << 20;

struct CompiledRule {
    regex: Regex,
    notify: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PingMatch {
    pub range: Option<Range<usize>>,
    pub notify: bool,
}

pub struct PingMatcher {
    rules: Vec<CompiledRule>,
    login: Option<String>,
    ping_on_mention: bool,
}

impl PingMatcher {
    pub fn from_config(config: &AppConfig) -> Self {
        let rules = config
            .highlights
            .pings
            .iter()
            .filter(|rule| rule.enabled && !rule.pattern.trim().is_empty())
            .filter_map(|rule| {
                RegexBuilder::new(rule.pattern.trim())
                    .case_insensitive(true)
                    .size_limit(MAX_PATTERN_SIZE)
                    .build()
                    .ok()
                    .map(|regex| CompiledRule {
                        regex,
                        notify: rule.notify,
                    })
            })
            .collect();
        let login = config
            .twitch
            .account
            .as_ref()
            .map(|account| account.login.trim().trim_start_matches('@').to_lowercase())
            .filter(|login| !login.is_empty());
        Self {
            rules,
            login,
            ping_on_mention: config.highlights.ping_on_username_mention,
        }
    }

    pub fn for_row_highlights(config: &AppConfig) -> Self {
        if config.highlights.highlight_pinged_messages {
            Self::from_config(config)
        } else {
            Self {
                rules: Vec::new(),
                login: None,
                ping_on_mention: false,
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && (self.login.is_none() || !self.ping_on_mention)
    }

    pub fn match_message(&self, message: &ChatMessage) -> Option<PingMatch> {
        if self.is_empty() {
            return None;
        }
        if self
            .login
            .as_deref()
            .is_some_and(|login| message.user_name.eq_ignore_ascii_case(login))
        {
            return None;
        }
        let haystack = mask_gif_captions(&message.text, &message.gifs);
        for rule in &self.rules {
            if let Some(found) = rule.regex.find(&haystack) {
                return Some(PingMatch {
                    range: (!found.range().is_empty()).then(|| found.range()),
                    notify: rule.notify,
                });
            }
        }
        if self.ping_on_mention
            && let Some(login) = &self.login
            && let Some(range) = find_username_mention(&haystack, login)
        {
            return Some(PingMatch {
                range: Some(range),
                notify: true,
            });
        }
        None
    }
}

fn mask_gif_captions<'a>(text: &'a str, gifs: &[ChatGif]) -> Cow<'a, str> {
    if gifs.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut bytes = text.as_bytes().to_vec();
    for gif in gifs {
        let start = gif.range.start.min(bytes.len());
        let end = gif.range.end.min(bytes.len());
        if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
            bytes[start..end].fill(b' ');
        }
    }
    String::from_utf8(bytes)
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(text))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn find_username_mention(haystack: &str, login: &str) -> Option<Range<usize>> {
    if login.is_empty() {
        return None;
    }
    let lower = haystack.to_ascii_lowercase();
    let needle = login.to_ascii_lowercase();
    let mut from = 0;
    while let Some(offset) = lower[from..].find(&needle) {
        let start = from + offset;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        let after_ok = after.is_none_or(|c| !is_word_char(c) && c != '-');
        if after_ok {
            if before == Some('@') {
                let at = start - 1;
                let before_at = haystack[..at].chars().next_back();
                if before_at.is_none_or(|c| !is_word_char(c)) {
                    return Some(at..end);
                }
            } else if before.is_none_or(|c| !is_word_char(c) && c != '-' && c != '@') {
                return Some(start..end);
            }
        }
        from = start + lower[start..].chars().next().map_or(1, char::len_utf8);
        if from >= lower.len() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{PingMatcher, find_username_mention};
    use peepochat_config::{AppConfig, HighlightPingRule};

    #[test]
    fn row_highlights_respect_highlight_toggle() {
        let mut config = AppConfig::default();
        config.highlights.pings.push(HighlightPingRule {
            id: "ping-a".to_owned(),
            pattern: "hello".to_owned(),
            enabled: true,
            notify: true,
        });
        assert!(!PingMatcher::for_row_highlights(&config).is_empty());
        config.highlights.highlight_pinged_messages = false;
        assert!(PingMatcher::for_row_highlights(&config).is_empty());
    }

    #[test]
    fn matches_mentions_like_web_pattern() {
        assert_eq!(find_username_mention("hi @Forsen!", "forsen"), Some(3..10));
        assert_eq!(find_username_mention("forsen hi", "forsen"), Some(0..6));
        assert_eq!(find_username_mention("forsen_x", "forsen"), None);
        assert_eq!(find_username_mention("a-forsen", "forsen"), None);
        assert_eq!(find_username_mention("forsen-x", "forsen"), None);
        assert_eq!(find_username_mention("x@forsen", "forsen"), None);
        assert_eq!(
            find_username_mention("xforsen forsen", "forsen"),
            Some(8..14)
        );
    }
}
