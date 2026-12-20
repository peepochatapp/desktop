use std::borrow::Cow;
use std::ops::{Range, RangeInclusive};

use peepochat_twitch::commands::{is_announcement_color, resolve_command_definition};

const JOINERS: [char; 4] = ['\'', '\u{2019}', '\u{b7}', '\u{200c}'];
const COMBINING_ACCENTS: RangeInclusive<char> = '\u{300}'..='\u{36f}';
const OPENING_PUNCTUATION: [char; 8] = ['(', '[', '{', '<', '"', '\'', '\u{201c}', '\u{2018}'];
const FREE_TEXT_ARGUMENTS: [&str; 4] = ["<message>", "<action>", "[reason]", "[description]"];

pub fn misspelled_words(
    text: &str,
    is_known: impl Fn(&str) -> bool,
    is_covered: impl Fn(&str) -> bool,
) -> Vec<Range<usize>> {
    let start = prose_start(text);
    let mut misspelled = Vec::new();
    for (offset, chunk) in chunks(&text[start..]) {
        if is_identifier(chunk) || is_known(chunk) {
            continue;
        }
        for range in words(chunk) {
            let word = &chunk[range.clone()];
            if is_prose(word) && is_covered(word) && !is_known(&normalize(word)) {
                let offset = start + offset;
                misspelled.push(offset + range.start..offset + range.end);
            }
        }
    }
    misspelled
}

pub fn normalize(word: &str) -> Cow<'_, str> {
    if word.contains('\u{2019}') {
        Cow::Owned(word.replace('\u{2019}', "'"))
    } else {
        Cow::Borrowed(word)
    }
}

pub fn without_possessive(word: &str) -> &str {
    word.strip_suffix("'s").unwrap_or(word)
}

fn chunks(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive(char::is_whitespace)
        .scan(0, |end, piece| {
            let start = *end;
            *end += piece.len();
            Some((start, piece.trim_end()))
        })
        .filter(|(_, chunk)| !chunk.is_empty())
}

fn prose_start(text: &str) -> usize {
    let mut tokens = chunks(text);
    let Some(name) = tokens.next().and_then(|(_, first)| first.strip_prefix('/')) else {
        return 0;
    };
    let Some(command) = resolve_command_definition(name) else {
        return text.len();
    };
    if !FREE_TEXT_ARGUMENTS
        .iter()
        .any(|argument| command.usage.contains(argument))
    {
        return text.len();
    }
    if command.usage.contains("<username>") {
        tokens.next();
    }
    let takes_color = command.usage.contains("[color]");
    tokens
        .find(|(_, token)| !(takes_color && is_announcement_color(token)))
        .map_or(text.len(), |(start, _)| start)
}

fn is_identifier(chunk: &str) -> bool {
    chunk
        .trim_start_matches(OPENING_PUNCTUATION)
        .starts_with(['#', '!', '/', ':'])
        || chunk.contains(['@', '_', '\\', '='])
        || chunk.contains("://")
        || chunk.contains(|character: char| {
            character.is_numeric() || COMBINING_ACCENTS.contains(&character)
        })
        || chunk.as_bytes().windows(3).any(|window| {
            window[1] == b'.'
                && window[0].is_ascii_alphanumeric()
                && window[2].is_ascii_alphanumeric()
        })
}

fn words(chunk: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, character) in chunk.char_indices().chain([(chunk.len(), ' ')]) {
        if character.is_alphabetic() || JOINERS.contains(&character) {
            start.get_or_insert(index);
        } else if let Some(start) = start.take() {
            let word = chunk[start..index].trim_start_matches(JOINERS);
            let start = index - word.len();
            let word = word.trim_end_matches(JOINERS);
            if !word.is_empty() {
                words.push(start..start + word.len());
            }
        }
    }
    words
}

fn is_prose(word: &str) -> bool {
    let letters: Vec<char> = word
        .chars()
        .filter(|character| !JOINERS.contains(character))
        .collect();
    letters.len() > 1
        && !letters[1..]
            .iter()
            .any(|character| character.is_uppercase())
        && !is_drawn_out(&letters)
}

fn is_drawn_out(letters: &[char]) -> bool {
    let repeats = letters.windows(3).any(|window| {
        window
            .iter()
            .all(|letter| letter.to_lowercase().eq(window[0].to_lowercase()))
    });
    let mut distinct: Vec<char> = letters.iter().flat_map(|c| c.to_lowercase()).collect();
    distinct.sort_unstable();
    distinct.dedup();
    repeats || (letters.len() > 4 && distinct.len() <= 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(text: &str) -> Vec<&str> {
        misspelled_words(text, |_| false, |_| true)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn words_exclude_surrounding_punctuation() {
        assert_eq!(
            checked("'quoted' (word), well-known... don’t “it's”\nnext\u{10F000}here"),
            [
                "quoted", "word", "well", "known", "don’t", "it's", "next", "here"
            ]
        );
    }

    #[test]
    fn links_names_numbers_and_commands_are_skipped() {
        for text in [
            "https://exampel.com/wrod",
            "twitch.tv/somone",
            "www.exampel.com",
            "@somone",
            "(@somone)",
            "#channle",
            "!unkown",
            ":partal",
            "some_usre",
            "gamer123",
            "10th",
            "me@exampel.com",
        ] {
            assert_eq!(checked(text), [""; 0], "{text}");
        }
        assert_eq!(checked("!so somone nice"), ["somone", "nice"]);
        assert_eq!(checked("wait...waht"), ["wait", "waht"]);
    }

    #[test]
    fn shouting_emote_casing_and_drawn_out_words_are_skipped() {
        for text in [
            "LETS",
            "catJAM",
            "PogChamp",
            "ПРИВЕТ",
            "nooooo",
            "даааа",
            "caf\u{65}\u{301}",
            "YESss",
            "hahahah",
            "lololol",
            "jajaja",
            "x",
        ] {
            assert_eq!(checked(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn words_in_any_script_are_checked_whole() {
        assert_eq!(
            checked("schöne Grüße, привет! m'ha col·legi نمی\u{200c}کنم · 'ok'"),
            [
                "schöne",
                "Grüße",
                "привет",
                "m'ha",
                "col·legi",
                "نمی\u{200c}کنم",
                "ok"
            ]
        );
    }

    #[test]
    fn only_the_prose_of_a_command_is_checked() {
        assert_eq!(checked("/me waves"), ["waves"]);
        assert_eq!(checked("/announce hello chat"), ["hello", "chat"]);
        assert_eq!(checked("/announce Purple hello"), ["hello"]);
        assert_eq!(checked("/announce purple"), [""; 0]);
        assert_eq!(checked("/ban somone bad words"), ["bad", "words"]);
        assert_eq!(checked("/timeout somone 10m bad words"), ["bad", "words"]);
        for text in [
            "/",
            "/me",
            "/ban",
            "/ban somone",
            "/mod somone",
            "/unkown arg",
        ] {
            assert_eq!(checked(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn words_next_to_an_uncovered_one_are_still_checked() {
        let covered = |word: &str| word.is_ascii();
        for (text, expected) in [
            ("teh—café", vec!["teh"]),
            ("wrod/über", vec!["wrod"]),
            ("teh（笑）", vec!["teh"]),
            ("привет", vec![]),
        ] {
            let found: Vec<_> = misspelled_words(text, |_| false, covered)
                .into_iter()
                .map(|range| &text[range])
                .collect();
            assert_eq!(found, expected, "{text}");
        }
    }

    #[test]
    fn known_tokens_and_words_are_accepted() {
        let known = |word: &str| ["pepe-dance", "fine", "don't"].contains(&word);
        let text = "pepe-dance fine, don’t wrod";
        let misspelled: Vec<_> = misspelled_words(text, known, |_| true)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(misspelled, ["wrod"]);
    }
}
