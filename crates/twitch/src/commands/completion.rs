use std::ops::Range;

use crate::commands::definitions::{
    CHAT_COMMAND_DEFINITIONS, ChatCommandDefinition, is_known_command, resolve_command_definition,
};
use crate::commands::parse::parse_slash_command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub name: &'static str,
    pub display: String,
    pub usage: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandCompleterState {
    pub query: String,
    pub replace_range: Option<Range<usize>>,
    pub active: bool,
    pub current: usize,
    pub suggestions: Vec<CommandSuggestion>,
    pub usage_hint: Option<String>,
    pub usage_hint_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedCommandSuggestion {
    pub value: String,
    pub caret: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionDirection {
    Next,
    Prev,
}

pub fn create_command_completer_state() -> CommandCompleterState {
    CommandCompleterState::default()
}

fn to_suggestion(command: &ChatCommandDefinition) -> CommandSuggestion {
    CommandSuggestion {
        name: command.name,
        display: format!("/{}", command.name),
        usage: command.usage,
        description: command.description,
    }
}

fn clamp_char_boundary(text: &str, index: usize) -> usize {
    let mut pos = index.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn get_command_token_range(text: &str, cursor: usize) -> Option<Range<usize>> {
    if !text.starts_with('/') {
        return None;
    }
    let end = text.find(' ').unwrap_or(text.len());
    if cursor > end {
        return None;
    }
    Some(0..end)
}

pub fn find_command_suggestions(text: &str, cursor: usize) -> CommandCompleterState {
    if !text.starts_with('/') {
        return CommandCompleterState::default();
    }

    let safe_cursor = clamp_char_boundary(text, cursor);
    let Some(token_range) = get_command_token_range(text, safe_cursor) else {
        let parsed = parse_slash_command(text);
        let matched = parsed
            .as_ref()
            .filter(|p| !p.name.is_empty())
            .and_then(|p| resolve_command_definition(&p.name));
        let Some(matched) = matched else {
            return CommandCompleterState::default();
        };

        let usage_hint = if matched.usage.is_empty() {
            format!("Usage: /{}", matched.name)
        } else {
            format!("Usage: /{} {}", matched.name, matched.usage)
        };

        return CommandCompleterState {
            query: format!("/{}", matched.name),
            replace_range: None,
            active: true,
            current: 0,
            suggestions: Vec::new(),
            usage_hint: Some(usage_hint),
            usage_hint_detail: matched.usage_detail.map(str::to_string),
        };
    };

    let token = &text[token_range.clone()];
    let query = token[1..].to_lowercase();
    let suggestions = CHAT_COMMAND_DEFINITIONS
        .iter()
        .filter(|command| {
            query.is_empty()
                || command.name.starts_with(&query)
                || command
                    .aliases
                    .iter()
                    .any(|alias| alias.starts_with(&query))
        })
        .map(to_suggestion)
        .collect();

    CommandCompleterState {
        query: token.to_string(),
        replace_range: Some(token_range),
        active: true,
        current: 0,
        suggestions,
        usage_hint: None,
        usage_hint_detail: None,
    }
}

pub fn should_complete_command_on_submit(text: &str, state: &CommandCompleterState) -> bool {
    let Some(range) = state.replace_range.as_ref() else {
        return false;
    };
    if state.suggestions.is_empty() {
        return false;
    }
    let start = clamp_char_boundary(text, range.start);
    let end = clamp_char_boundary(text, range.end);
    if start > end {
        return false;
    }
    let Some(name) = text[start..end].strip_prefix('/') else {
        return false;
    };
    !is_known_command(name)
}

pub fn apply_command_suggestion(
    text: &str,
    replace_range: Range<usize>,
    suggestion: &CommandSuggestion,
) -> AppliedCommandSuggestion {
    let start = clamp_char_boundary(text, replace_range.start);
    let end = clamp_char_boundary(text, replace_range.end).max(start);
    let left = &text[..start];
    let right = &text[end..];
    let followed_by_whitespace = right.chars().next().is_some_and(char::is_whitespace);
    let suffix = if followed_by_whitespace { "" } else { " " };
    let display = &suggestion.display;
    let value = format!("{left}{display}{suffix}{right}");
    let caret = (start + display.len() + 1).min(value.len());
    AppliedCommandSuggestion { value, caret }
}

pub fn get_command_suggestion_index(
    current: usize,
    length: usize,
    direction: SuggestionDirection,
) -> usize {
    if length == 0 {
        return 0;
    }
    match direction {
        SuggestionDirection::Next => (current + 1) % length,
        SuggestionDirection::Prev => (current + length - 1) % length,
    }
}

pub fn should_suppress_emote_completion(text: &str) -> bool {
    text.starts_with('/')
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn names(text: &str) -> Vec<&'static str> {
        find_command_suggestions(text, text.len())
            .suggestions
            .into_iter()
            .map(|s| s.name)
            .collect()
    }

    #[test]
    fn finds_suggestions_and_usage_hints() {
        let inactive = find_command_suggestions("hello /ban", 10);
        assert!(!inactive.active);
        assert_eq!(inactive.replace_range, None);
        assert!(inactive.suggestions.is_empty());
        assert_eq!(inactive.usage_hint, None);

        let all_names: Vec<&str> = CHAT_COMMAND_DEFINITIONS.iter().map(|c| c.name).collect();
        assert_eq!(names("/"), all_names);
        assert_eq!(names("/UNB"), vec!["unban", "unblock"]);
        assert_eq!(names("/emote"), vec!["emoteonly", "emoteonlyoff"]);
        assert_eq!(names("/so"), vec!["shoutout"]);

        let unmatched = find_command_suggestions("/zzz", 4);
        assert!(unmatched.active);
        assert!(unmatched.suggestions.is_empty());

        let mid_token = find_command_suggestions("/ban someone", 2);
        assert_eq!(mid_token.query, "/ban");
        assert_eq!(mid_token.replace_range, Some(0..4));
        assert_eq!(mid_token.suggestions.len(), 1);
        assert_eq!(mid_token.suggestions[0].name, "ban");

        assert_eq!(
            find_command_suggestions("/ba x", 3).replace_range,
            Some(0..3)
        );

        let timeout = find_command_suggestions("/timeout", 8);
        assert_eq!(
            timeout.suggestions[0],
            CommandSuggestion {
                name: "timeout",
                display: "/timeout".to_string(),
                usage: "<username> [duration] [reason]",
                description: "Timeout a user",
            }
        );

        let hint = find_command_suggestions("/ban someone", 12);
        assert_eq!(
            hint,
            CommandCompleterState {
                query: "/ban".to_string(),
                replace_range: None,
                active: true,
                current: 0,
                suggestions: Vec::new(),
                usage_hint: Some("Usage: /ban <username> [reason]".to_string()),
                usage_hint_detail: None,
            }
        );

        assert_eq!(
            find_command_suggestions("/CLEAR ", 7).usage_hint.as_deref(),
            Some("Usage: /clear")
        );

        let alias_hint = find_command_suggestions("/so x", 5);
        assert_eq!(alias_hint.query, "/shoutout");
        assert_eq!(
            alias_hint.usage_hint.as_deref(),
            Some("Usage: /shoutout <username>")
        );

        let announce_hint = find_command_suggestions("/announce hi", 12);
        assert!(
            announce_hint
                .usage_hint_detail
                .as_deref()
                .unwrap()
                .contains("Colors: primary, blue, green, orange, purple")
        );

        let unknown_hint = find_command_suggestions("/nope x", 7);
        assert!(!unknown_hint.active);
        assert_eq!(unknown_hint.usage_hint, None);
    }

    #[test]
    fn completes_and_navigates_suggestions() {
        assert!(should_complete_command_on_submit(
            "/ba",
            &find_command_suggestions("/ba", 3)
        ));
        for text in ["/ban", "/BAN", "/so"] {
            assert!(!should_complete_command_on_submit(
                text,
                &find_command_suggestions(text, text.len())
            ));
        }
        assert!(!should_complete_command_on_submit(
            "/zzz",
            &find_command_suggestions("/zzz", 4)
        ));
        assert!(!should_complete_command_on_submit(
            "/ban x",
            &find_command_suggestions("/ban x", 6)
        ));

        let so_suggestion = &find_command_suggestions("/so", 3).suggestions[0];
        assert_eq!(
            apply_command_suggestion("/so", 0..3, so_suggestion),
            AppliedCommandSuggestion {
                value: "/shoutout ".to_string(),
                caret: 10,
            }
        );

        let ban_suggestion = &find_command_suggestions("/ba someone", 3).suggestions[0];
        assert_eq!(
            apply_command_suggestion("/ba someone", 0..3, ban_suggestion),
            AppliedCommandSuggestion {
                value: "/ban someone".to_string(),
                caret: 5,
            }
        );

        assert_eq!(
            get_command_suggestion_index(2, 3, SuggestionDirection::Next),
            0
        );
        assert_eq!(
            get_command_suggestion_index(0, 3, SuggestionDirection::Prev),
            2
        );
        assert_eq!(
            get_command_suggestion_index(0, 0, SuggestionDirection::Next),
            0
        );

        assert!(should_suppress_emote_completion("/me :Kap"));
        assert!(!should_suppress_emote_completion(" /me :Kap"));
    }

    #[test]
    fn handles_multibyte_and_out_of_bounds_cursors_without_panicking() {
        let text = "/announce こんにちは";
        let mid_utf8 = find_command_suggestions(text, 12);
        assert!(mid_utf8.active);
        assert_eq!(
            mid_utf8.usage_hint.as_deref(),
            Some("Usage: /announce [color] <message>")
        );

        let past_end = find_command_suggestions("/ban", 999);
        assert!(past_end.active);
        assert_eq!(past_end.replace_range, Some(0..4));
    }
}
