use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use peepochat_model::{CatalogEmote, EmoteProvider};

use crate::catalog::EmoteCatalog;

pub const EMOTE_COMPLETION_MIN_COLON_QUERY_LENGTH: usize = 2;
pub const EMOTE_COMPLETION_MAX_SUGGESTIONS: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmoteCompletionSearchMode {
    StartsWith,
    Includes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColonCompletionOptions {
    pub search_mode: EmoteCompletionSearchMode,
    pub min_query_length: usize,
    pub max_suggestions: usize,
}

impl Default for ColonCompletionOptions {
    fn default() -> Self {
        Self {
            search_mode: EmoteCompletionSearchMode::Includes,
            min_query_length: EMOTE_COMPLETION_MIN_COLON_QUERY_LENGTH,
            max_suggestions: EMOTE_COMPLETION_MAX_SUGGESTIONS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordAtCursor {
    pub word: String,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonSuggestions {
    pub query: String,
    pub replace_range: Option<Range<usize>>,
    pub prefixed: bool,
    pub current: usize,
    pub suggestions: Vec<Arc<CatalogEmote>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteTabCompleterState {
    pub matches: Vec<Arc<CatalogEmote>>,
    pub index: usize,
    pub replace_range: Range<usize>,
    pub expected_word: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmoteCompleterState {
    pub query: String,
    pub replace_range: Option<Range<usize>>,
    pub prefixed: bool,
    pub current: usize,
    pub suggestions: Vec<Arc<CatalogEmote>>,
    pub tab: Option<EmoteTabCompleterState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSuggestion {
    pub value: String,
    pub caret: usize,
}

fn provider_sort_priority(provider: EmoteProvider) -> u8 {
    match provider {
        EmoteProvider::Twitch => 2,
        EmoteProvider::SevenTv => 3,
        EmoteProvider::Bttv => 4,
        EmoteProvider::Ffz => 5,
    }
}

pub(crate) fn compare_codes_case_insensitive(left: &str, right: &str) -> Ordering {
    if left.is_ascii() && right.is_ascii() {
        for (l, r) in left.bytes().zip(right.bytes()) {
            let ord = l.to_ascii_lowercase().cmp(&r.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return left.len().cmp(&right.len()).then_with(|| left.cmp(right));
    }

    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| left.cmp(right))
}

fn clamp_floor_char_boundary(text: &str, index: usize) -> usize {
    let mut pos = index.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn ascii_contains_ignore_case(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.len() < needle_lower.len() {
        return false;
    }
    haystack
        .windows(needle_lower.len())
        .any(|window| window.eq_ignore_ascii_case(needle_lower))
}

fn test_token(
    token: &str,
    normalized_query: &str,
    query_is_ascii: bool,
    mode: EmoteCompletionSearchMode,
) -> bool {
    if normalized_query.is_empty() {
        return true;
    }

    if query_is_ascii && token.is_ascii() {
        let tb = token.as_bytes();
        let qb = normalized_query.as_bytes();
        return match mode {
            EmoteCompletionSearchMode::StartsWith => {
                tb.len() >= qb.len() && tb[..qb.len()].eq_ignore_ascii_case(qb)
            }
            EmoteCompletionSearchMode::Includes => ascii_contains_ignore_case(tb, qb),
        };
    }

    let haystack = token.to_lowercase();
    match mode {
        EmoteCompletionSearchMode::StartsWith => haystack.starts_with(normalized_query),
        EmoteCompletionSearchMode::Includes => haystack.contains(normalized_query),
    }
}

pub fn complete_emotes(
    query: &str,
    candidates: &[Arc<CatalogEmote>],
    mode: EmoteCompletionSearchMode,
    limit: usize,
) -> Vec<Arc<CatalogEmote>> {
    if limit == 0 {
        return Vec::new();
    }

    let normalized_query = query.to_lowercase();
    let query_is_ascii = normalized_query.is_ascii();
    let mut used: HashSet<&str> = HashSet::new();
    let mut matches: Vec<Arc<CatalogEmote>> = Vec::new();

    for emote in candidates {
        let token = emote.code.as_str();
        if used.contains(token) || !test_token(token, &normalized_query, query_is_ascii, mode) {
            continue;
        }
        used.insert(token);
        matches.push(emote.clone());
    }

    matches.sort_by(|left, right| {
        provider_sort_priority(left.provider)
            .cmp(&provider_sort_priority(right.provider))
            .then_with(|| compare_codes_case_insensitive(&left.code, &right.code))
    });
    matches.truncate(limit);
    matches
}

pub fn complete_emotes_from_catalog(
    query: &str,
    catalog: &EmoteCatalog,
    mode: EmoteCompletionSearchMode,
    limit: usize,
) -> Vec<Arc<CatalogEmote>> {
    complete_emotes(query, catalog.completion_candidates(), mode, limit)
}

pub fn get_search_range(text: &str, position: usize) -> Range<usize> {
    let pos = clamp_floor_char_boundary(text, position);
    let bytes = text.as_bytes();

    let mut start = pos;
    while start > 0 {
        if bytes[start - 1] == b' ' && start != pos {
            break;
        }
        start -= 1;
    }
    while start < pos && !text.is_char_boundary(start) {
        start += 1;
    }

    let mut end = pos;
    while end < bytes.len() && bytes[end] != b' ' {
        end += 1;
    }
    while end > pos && !text.is_char_boundary(end) {
        end -= 1;
    }

    start..end
}

pub fn get_word_at_cursor(text: &str, cursor: usize) -> Option<WordAtCursor> {
    let range = get_search_range(text, cursor);
    let word = &text[range.clone()];
    if word.is_empty() || word == " " {
        return None;
    }
    Some(WordAtCursor {
        word: word.to_string(),
        range,
    })
}

pub fn find_colon_emote_suggestions(
    text: &str,
    cursor: usize,
    candidates: &[Arc<CatalogEmote>],
    options: ColonCompletionOptions,
) -> ColonSuggestions {
    let Some(word_at_cursor) = get_word_at_cursor(text, cursor) else {
        return ColonSuggestions {
            query: String::new(),
            replace_range: None,
            prefixed: false,
            current: 0,
            suggestions: Vec::new(),
        };
    };

    let Some(search_query) = word_at_cursor.word.strip_prefix(':') else {
        return ColonSuggestions {
            query: String::new(),
            replace_range: None,
            prefixed: false,
            current: 0,
            suggestions: Vec::new(),
        };
    };

    if search_query.chars().count() < options.min_query_length {
        return ColonSuggestions {
            query: word_at_cursor.word,
            replace_range: Some(word_at_cursor.range),
            prefixed: true,
            current: 0,
            suggestions: Vec::new(),
        };
    }

    let suggestions = complete_emotes(
        search_query,
        candidates,
        options.search_mode,
        options.max_suggestions,
    );

    ColonSuggestions {
        query: word_at_cursor.word,
        replace_range: Some(word_at_cursor.range),
        prefixed: true,
        current: 0,
        suggestions,
    }
}

pub fn find_tab_emote_matches(
    candidates: &[Arc<CatalogEmote>],
    word: &str,
    mode: EmoteCompletionSearchMode,
    limit: usize,
) -> Vec<Arc<CatalogEmote>> {
    let search_word = word.strip_suffix(' ').unwrap_or(word);
    if search_word.trim().is_empty() {
        return Vec::new();
    }
    complete_emotes(search_word, candidates, mode, limit)
}

pub fn should_reset_tab_state(
    tab: Option<&EmoteTabCompleterState>,
    replace_range: Option<&Range<usize>>,
) -> bool {
    match (tab, replace_range) {
        (Some(tab), Some(range)) => tab.replace_range.start != range.start,
        _ => true,
    }
}

pub fn is_tab_state_current(
    tab: Option<&EmoteTabCompleterState>,
    text: &str,
    cursor: usize,
) -> bool {
    let Some(tab) = tab else {
        return false;
    };
    let start = tab.replace_range.start;
    let end = tab.replace_range.end;
    if cursor < start || cursor > end {
        return false;
    }
    if end > text.len()
        || start > end
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return false;
    }
    text[start..end] == tab.expected_word
}

pub fn next_suggestion_index(current: usize, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (current + 1) % length
}

pub fn prev_suggestion_index(current: usize, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (current + length - 1) % length
}

pub fn apply_emote_suggestion(
    text: &str,
    replace_range: Option<Range<usize>>,
    display: &str,
    trailing_space: bool,
) -> AppliedSuggestion {
    let Some(range) = replace_range else {
        let spacer = if !text.is_empty() && !text.ends_with(' ') {
            " "
        } else {
            ""
        };
        let suffix = if trailing_space { " " } else { "" };
        let value = format!("{text}{spacer}{display}{suffix}");
        let caret = value.len();
        return AppliedSuggestion { value, caret };
    };

    let start = clamp_floor_char_boundary(text, range.start);
    let end = clamp_floor_char_boundary(text, range.end).max(start);

    let left = &text[..start];
    let right = &text[end..];
    let first_right_ws_len = right
        .chars()
        .next()
        .filter(|ch| ch.is_whitespace())
        .map(char::len_utf8);
    let suffix = if trailing_space && first_right_ws_len.is_none() {
        " "
    } else {
        ""
    };
    let value = format!("{left}{display}{suffix}{right}");
    let caret_advance = if trailing_space {
        first_right_ws_len.unwrap_or(1)
    } else {
        0
    };

    AppliedSuggestion {
        value,
        caret: start + display.len() + caret_advance,
    }
}

pub fn tab_complete<F>(
    text: &str,
    cursor: usize,
    state: Option<&EmoteTabCompleterState>,
    reverse: bool,
    find_matches: F,
) -> Option<(AppliedSuggestion, EmoteTabCompleterState)>
where
    F: FnOnce(&str) -> Vec<Arc<CatalogEmote>>,
{
    let (matches, index, replace_range) = match state {
        Some(tab) if is_tab_state_current(state, text, cursor) => {
            if tab.matches.is_empty() {
                return None;
            }
            let index = if reverse {
                prev_suggestion_index(tab.index, tab.matches.len())
            } else {
                next_suggestion_index(tab.index, tab.matches.len())
            };
            (tab.matches.clone(), index, tab.replace_range.clone())
        }
        _ => {
            let range = get_search_range(text, cursor);
            if clamp_floor_char_boundary(text, cursor) == range.start {
                return None;
            }
            let word = get_word_at_cursor(text, cursor)?;
            let query = word.word.strip_suffix(' ').unwrap_or(&word.word);
            if query.trim().is_empty() {
                return None;
            }
            let matches = find_matches(query);
            if matches.is_empty() {
                return None;
            }
            let index = if reverse { matches.len() - 1 } else { 0 };
            (matches, index, word.range)
        }
    };

    let replace_start = replace_range.start;
    let applied = apply_emote_suggestion(text, Some(replace_range), &matches[index].code, true);
    let next_range = replace_start..applied.caret;
    let expected_word = applied.value[next_range.clone()].to_owned();
    let next_state = EmoteTabCompleterState {
        matches,
        index,
        replace_range: next_range,
        expected_word,
    };

    Some((applied, next_state))
}

pub fn insert_emote_at_end(text: &str, code: &str) -> String {
    if text.is_empty() {
        return format!("{code} ");
    }
    if text.ends_with(' ') {
        return format!("{text}{code} ");
    }
    format!("{text} {code} ")
}

#[cfg(test)]
mod tests {
    use peepochat_model::EmoteImage;
    use pretty_assertions::assert_eq;

    use super::*;

    fn emote(code: &str, provider: EmoteProvider) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: format!("{provider:?}-{code}"),
            code: code.to_string(),
            provider,
            image: EmoteImage::single(format!("https://example.com/{code}.png")),
            zero_width: false,
            listed: true,
            animated: None,
            owner: None,
            aliases: Vec::new(),
        })
    }

    fn sample_emotes() -> Vec<Arc<CatalogEmote>> {
        vec![
            emote("KappaPride", EmoteProvider::Ffz),
            emote("OkayChamp", EmoteProvider::SevenTv),
            emote("KEKW", EmoteProvider::Bttv),
            emote("Kappa", EmoteProvider::Twitch),
            emote("catJAM", EmoteProvider::SevenTv),
        ]
    }

    fn codes(suggestions: &[Arc<CatalogEmote>]) -> Vec<&str> {
        suggestions.iter().map(|e| e.code.as_str()).collect()
    }

    #[test]
    fn get_search_range_finds_word_around_cursor() {
        assert_eq!(get_search_range("hello world", 8), 6..11);
        assert_eq!(get_search_range("hello world", 0), 0..5);
        assert_eq!(get_search_range("hello world", 11), 6..11);
        assert_eq!(get_search_range("", 0), 0..0);
    }

    #[test]
    fn get_search_range_handles_multibyte_and_out_of_bounds() {
        let text = "😀 :kap";
        assert_eq!(get_search_range(text, text.len()), 5..9);
        assert_eq!(get_search_range(text, 2), 0..4);
        assert_eq!(get_search_range(text, 999), 5..9);
    }

    #[test]
    fn get_word_at_cursor_matches_ts_cases() {
        assert_eq!(
            get_word_at_cursor("say :kap now", 8),
            Some(WordAtCursor {
                word: ":kap".to_string(),
                range: 4..8,
            })
        );
        assert_eq!(get_word_at_cursor("", 0), None);
        assert_eq!(get_word_at_cursor(" ", 1), None);
        assert_eq!(
            get_word_at_cursor("hello ", 6),
            Some(WordAtCursor {
                word: "hello ".to_string(),
                range: 0..6,
            })
        );
    }

    #[test]
    fn colon_suggestions_inactive_without_leading_colon() {
        let emotes = sample_emotes();
        for (text, cursor) in [("kap", 3), ("x:kap", 5), (":kap other", 10)] {
            assert_eq!(
                find_colon_emote_suggestions(
                    text,
                    cursor,
                    &emotes,
                    ColonCompletionOptions::default()
                ),
                ColonSuggestions {
                    query: String::new(),
                    replace_range: None,
                    prefixed: false,
                    current: 0,
                    suggestions: vec![],
                }
            );
        }
    }

    #[test]
    fn colon_suggestions_wait_for_min_length() {
        let emotes = sample_emotes();
        assert_eq!(
            find_colon_emote_suggestions("hi :k", 5, &emotes, ColonCompletionOptions::default()),
            ColonSuggestions {
                query: ":k".to_string(),
                replace_range: Some(3..5),
                prefixed: true,
                current: 0,
                suggestions: vec![],
            }
        );
    }

    #[test]
    fn colon_suggestions_match_case_insensitively_sorted_by_provider() {
        let emotes = sample_emotes();
        let result =
            find_colon_emote_suggestions("hi :KA", 6, &emotes, ColonCompletionOptions::default());
        assert_eq!(result.replace_range, Some(3..6));
        assert_eq!(
            codes(&result.suggestions),
            vec!["Kappa", "OkayChamp", "KappaPride"]
        );
    }

    #[test]
    fn colon_suggestions_support_prefix_mode_and_custom_min_length() {
        let emotes = sample_emotes();
        let prefix_res = find_colon_emote_suggestions(
            ":ka",
            3,
            &emotes,
            ColonCompletionOptions {
                search_mode: EmoteCompletionSearchMode::StartsWith,
                ..Default::default()
            },
        );
        assert_eq!(codes(&prefix_res.suggestions), vec!["Kappa", "KappaPride"]);

        let zero_min = find_colon_emote_suggestions(
            ":",
            1,
            &emotes,
            ColonCompletionOptions {
                min_query_length: 0,
                ..Default::default()
            },
        );
        assert_eq!(zero_min.suggestions.len(), emotes.len());
    }

    #[test]
    fn sorts_by_name_within_provider_and_deduplicates_codes() {
        let emotes = vec![
            emote("zeta", EmoteProvider::Twitch),
            emote("Alpha", EmoteProvider::Twitch),
            emote("beta", EmoteProvider::Twitch),
            emote("Alpha", EmoteProvider::Bttv),
        ];
        let result = find_colon_emote_suggestions(
            ":a",
            2,
            &emotes,
            ColonCompletionOptions {
                min_query_length: 1,
                ..Default::default()
            },
        );
        assert_eq!(codes(&result.suggestions), vec!["Alpha", "beta", "zeta"]);
    }

    #[test]
    fn caps_number_of_suggestions() {
        let emotes: Vec<Arc<CatalogEmote>> = (0..40)
            .map(|i| emote(&format!("pog{i:02}"), EmoteProvider::Twitch))
            .collect();
        let suggestions =
            find_colon_emote_suggestions(":pog", 4, &emotes, ColonCompletionOptions::default())
                .suggestions;
        assert_eq!(suggestions.len(), 25);
        assert_eq!(suggestions[0].code, "pog00");
        assert_eq!(suggestions[24].code, "pog24");
    }

    #[test]
    fn tab_matches_prefix_and_ignores_trailing_space() {
        let emotes = sample_emotes();
        assert_eq!(
            codes(&find_tab_emote_matches(
                &emotes,
                "kap ",
                EmoteCompletionSearchMode::StartsWith,
                EMOTE_COMPLETION_MAX_SUGGESTIONS
            )),
            vec!["Kappa", "KappaPride"]
        );
        assert_eq!(
            codes(&find_tab_emote_matches(
                &emotes,
                "jam",
                EmoteCompletionSearchMode::Includes,
                EMOTE_COMPLETION_MAX_SUGGESTIONS
            )),
            vec!["catJAM"]
        );
        assert!(
            find_tab_emote_matches(
                &emotes,
                "",
                EmoteCompletionSearchMode::StartsWith,
                EMOTE_COMPLETION_MAX_SUGGESTIONS
            )
            .is_empty()
        );
        assert!(
            find_tab_emote_matches(
                &emotes,
                " ",
                EmoteCompletionSearchMode::StartsWith,
                EMOTE_COMPLETION_MAX_SUGGESTIONS
            )
            .is_empty()
        );
    }

    #[test]
    fn tab_state_and_index_helpers() {
        let tab = EmoteTabCompleterState {
            matches: vec![],
            index: 0,
            replace_range: 3..8,
            expected_word: "Kappa".to_string(),
        };

        assert!(should_reset_tab_state(None, Some(&(3..5))));
        assert!(should_reset_tab_state(Some(&tab), None));
        assert!(should_reset_tab_state(Some(&tab), Some(&(4..8))));
        assert!(!should_reset_tab_state(Some(&tab), Some(&(3..10))));

        assert!(!is_tab_state_current(None, "hi Kappa", 8));
        assert!(is_tab_state_current(Some(&tab), "hi Kappa", 8));
        assert!(!is_tab_state_current(Some(&tab), "hi Kappa", 2));
        assert!(!is_tab_state_current(Some(&tab), "hi Kappa more", 9));
        assert!(!is_tab_state_current(Some(&tab), "hi KappX", 8));

        assert_eq!(next_suggestion_index(0, 3), 1);
        assert_eq!(next_suggestion_index(2, 3), 0);
        assert_eq!(prev_suggestion_index(0, 3), 2);
        assert_eq!(prev_suggestion_index(2, 3), 1);
        assert_eq!(next_suggestion_index(4, 0), 0);
        assert_eq!(prev_suggestion_index(4, 0), 0);
    }

    #[test]
    fn apply_emote_suggestion_handles_ranges_and_whitespace() {
        assert_eq!(
            apply_emote_suggestion("hi :ka", Some(3..6), "Kappa", true),
            AppliedSuggestion {
                value: "hi Kappa ".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion("hi :ka", Some(3..6), "Kappa", false),
            AppliedSuggestion {
                value: "hi Kappa".to_string(),
                caret: 8,
            }
        );
        assert_eq!(
            apply_emote_suggestion(":ka!", Some(0..3), "Kappa", false),
            AppliedSuggestion {
                value: "Kappa!".to_string(),
                caret: 5,
            }
        );
        assert_eq!(
            apply_emote_suggestion("hi :ka there", Some(3..6), "Kappa", true),
            AppliedSuggestion {
                value: "hi Kappa there".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion("hi :ka\tthere", Some(3..6), "Kappa", true),
            AppliedSuggestion {
                value: "hi Kappa\tthere".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion(":ka!", Some(0..3), "Kappa", true),
            AppliedSuggestion {
                value: "Kappa !".to_string(),
                caret: 6,
            }
        );

        let first = apply_emote_suggestion("hi Ka there", Some(3..5), "Kappa", true);
        assert_eq!(
            first,
            AppliedSuggestion {
                value: "hi Kappa there".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion(&first.value, Some(3..9), "KappaPride", true),
            AppliedSuggestion {
                value: "hi KappaPride there".to_string(),
                caret: 14,
            }
        );

        assert_eq!(
            apply_emote_suggestion("hi", None, "Kappa", true),
            AppliedSuggestion {
                value: "hi Kappa ".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion("hi ", None, "Kappa", true),
            AppliedSuggestion {
                value: "hi Kappa ".to_string(),
                caret: 9,
            }
        );
        assert_eq!(
            apply_emote_suggestion("", None, "Kappa", false),
            AppliedSuggestion {
                value: "Kappa".to_string(),
                caret: 5,
            }
        );
    }

    #[test]
    fn insert_emote_at_end_separates_with_space() {
        assert_eq!(insert_emote_at_end("", "Kappa"), "Kappa ");
        assert_eq!(insert_emote_at_end("hi", "Kappa"), "hi Kappa ");
        assert_eq!(insert_emote_at_end("hi ", "Kappa"), "hi Kappa ");
    }

    fn tab_matcher(emotes: &[Arc<CatalogEmote>]) -> impl Fn(&str) -> Vec<Arc<CatalogEmote>> + '_ {
        move |word| {
            find_tab_emote_matches(
                emotes,
                word,
                EmoteCompletionSearchMode::StartsWith,
                EMOTE_COMPLETION_MAX_SUGGESTIONS,
            )
        }
    }

    #[test]
    fn tab_complete_first_press_and_forward_cycling_wraps() {
        let mut emotes = sample_emotes();
        emotes.push(emote("KappaClaus", EmoteProvider::Bttv));
        let matcher = tab_matcher(&emotes);

        let (applied, state) = tab_complete("Ka", 2, None, false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "Kappa ".to_string(),
                caret: 6,
            }
        );
        assert_eq!(state.index, 0);
        assert_eq!(state.replace_range, 0..6);
        assert_eq!(state.expected_word, "Kappa ");
        assert_eq!(
            codes(&state.matches),
            vec!["Kappa", "KappaClaus", "KappaPride"]
        );

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, |_| {
                panic!("should reuse active tab matches")
            })
            .unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KappaClaus ".to_string(),
                caret: 11,
            }
        );
        assert_eq!(state.index, 1);
        assert_eq!(state.replace_range, 0..11);
        assert_eq!(state.expected_word, "KappaClaus ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, |_| {
                panic!("should reuse active tab matches")
            })
            .unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KappaPride ".to_string(),
                caret: 11,
            }
        );
        assert_eq!(state.index, 2);
        assert_eq!(state.replace_range, 0..11);
        assert_eq!(state.expected_word, "KappaPride ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, |_| {
                panic!("should reuse active tab matches")
            })
            .unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "Kappa ".to_string(),
                caret: 6,
            }
        );
        assert_eq!(state.index, 0);
        assert_eq!(state.replace_range, 0..6);
        assert_eq!(state.expected_word, "Kappa ");
    }

    #[test]
    fn tab_complete_reverse_starts_at_last_and_cycles_backwards() {
        let mut emotes = sample_emotes();
        emotes.push(emote("KappaClaus", EmoteProvider::Bttv));
        let matcher = tab_matcher(&emotes);

        let (applied, state) = tab_complete("Ka", 2, None, true, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KappaPride ".to_string(),
                caret: 11,
            }
        );
        assert_eq!(state.index, 2);
        assert_eq!(state.replace_range, 0..11);
        assert_eq!(state.expected_word, "KappaPride ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), true, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KappaClaus ".to_string(),
                caret: 11,
            }
        );
        assert_eq!(state.index, 1);

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), true, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "Kappa ".to_string(),
                caret: 6,
            }
        );
        assert_eq!(state.index, 0);

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), true, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KappaPride ".to_string(),
                caret: 11,
            }
        );
        assert_eq!(state.index, 2);
    }

    #[test]
    fn tab_complete_in_middle_of_sentence_preserves_single_space_and_cycles() {
        let emotes = sample_emotes();
        let matcher = tab_matcher(&emotes);

        let (applied, state) = tab_complete("hello Ka world", 8, None, false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "hello Kappa world".to_string(),
                caret: 12,
            }
        );
        assert_eq!(state.replace_range, 6..12);
        assert_eq!(state.expected_word, "Kappa ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "hello KappaPride world".to_string(),
                caret: 17,
            }
        );
        assert_eq!(state.replace_range, 6..17);
        assert_eq!(state.expected_word, "KappaPride ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "hello Kappa world".to_string(),
                caret: 12,
            }
        );
        assert_eq!(state.replace_range, 6..12);
        assert_eq!(state.expected_word, "Kappa ");
    }

    #[test]
    fn tab_complete_starts_new_sequence_after_edit() {
        let emotes = sample_emotes();
        let matcher = tab_matcher(&emotes);

        let (_, prev_state) = tab_complete("Ka", 2, None, false, &matcher).unwrap();

        let edited = "Kappa cat";
        let (applied, next_state) =
            tab_complete(edited, edited.len(), Some(&prev_state), false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "Kappa catJAM ".to_string(),
                caret: 13,
            }
        );
        assert_eq!(next_state.index, 0);
        assert_eq!(next_state.replace_range, 6..13);
        assert_eq!(next_state.expected_word, "catJAM ");
        assert_eq!(codes(&next_state.matches), vec!["catJAM"]);

        let replaced = "KEK";
        let (applied, next_state) =
            tab_complete(replaced, replaced.len(), Some(&prev_state), false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "KEKW ".to_string(),
                caret: 5,
            }
        );
        assert_eq!(next_state.replace_range, 0..5);
        assert_eq!(next_state.expected_word, "KEKW ");
    }

    #[test]
    fn tab_complete_strips_single_trailing_space_on_fresh_sequence() {
        let emotes = sample_emotes();
        let matcher = tab_matcher(&emotes);

        let (applied, state) = tab_complete("Ka ", 3, None, false, |query| {
            assert_eq!(query, "Ka");
            matcher(query)
        })
        .unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "Kappa ".to_string(),
                caret: 6,
            }
        );
        assert_eq!(state.replace_range, 0..6);
        assert_eq!(state.expected_word, "Kappa ");
    }

    #[test]
    fn tab_complete_returns_none_at_word_start_empty_blank_or_no_matches() {
        let emotes = sample_emotes();
        let matcher = tab_matcher(&emotes);

        assert_eq!(tab_complete("", 0, None, false, &matcher), None);
        assert_eq!(tab_complete("Ka", 0, None, false, &matcher), None);
        assert_eq!(tab_complete("hello world", 0, None, false, &matcher), None);
        assert_eq!(tab_complete("   ", 2, None, false, &matcher), None);
        assert_eq!(tab_complete("xyz", 3, None, false, &matcher), None);

        let empty_state = EmoteTabCompleterState {
            matches: Vec::new(),
            index: 0,
            replace_range: 0..6,
            expected_word: "Kappa ".to_string(),
        };
        assert_eq!(
            tab_complete("Kappa ", 6, Some(&empty_state), false, &matcher),
            None
        );
    }

    #[test]
    fn tab_complete_handles_multibyte_prefix_byte_offsets() {
        let emotes = sample_emotes();
        let matcher = tab_matcher(&emotes);
        let text = "héllo Ka";
        let prefix_len = "héllo ".len();

        let (applied, state) = tab_complete(text, text.len(), None, false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "héllo Kappa ".to_string(),
                caret: prefix_len + "Kappa ".len(),
            }
        );
        assert_eq!(
            state.replace_range,
            prefix_len..(prefix_len + "Kappa ".len())
        );
        assert_eq!(state.expected_word, "Kappa ");

        let (applied, state) =
            tab_complete(&applied.value, applied.caret, Some(&state), false, &matcher).unwrap();
        assert_eq!(
            applied,
            AppliedSuggestion {
                value: "héllo KappaPride ".to_string(),
                caret: prefix_len + "KappaPride ".len(),
            }
        );
        assert_eq!(
            state.replace_range,
            prefix_len..(prefix_len + "KappaPride ".len())
        );
        assert_eq!(state.expected_word, "KappaPride ");
    }
}
