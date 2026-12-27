use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use spellbook::ParseDictionaryError;

const RARE_LETTER_RATIO: usize = 2000;
const ZERO_FLAG_REPLACEMENT: u16 = 65_000;

pub struct Dictionary {
    words: spellbook::Dictionary,
    letters: HashSet<char>,
}

impl Dictionary {
    pub fn parse(affixes: &str, words: &str) -> Result<Self, ParseDictionaryError> {
        let letters = common_letters(words);
        let numeric_flags = affixes
            .lines()
            .any(|line| line.split_whitespace().eq(["FLAG", "num"]));
        let (affixes, words) = if numeric_flags {
            (
                Cow::Owned(repair_lines(affixes, repair_affix)),
                Cow::Owned(repair_lines(words, repair_entry)),
            )
        } else {
            (Cow::Borrowed(affixes), Cow::Borrowed(words))
        };
        Ok(Self {
            words: spellbook::Dictionary::new(&affixes, &words)?,
            letters,
        })
    }

    pub fn covers(&self, word: &str) -> bool {
        word.chars()
            .filter(|character| character.is_alphabetic())
            .flat_map(char::to_lowercase)
            .filter(|character| character.is_alphabetic())
            .all(|letter| self.letters.contains(&letter))
    }

    pub fn check(&self, word: &str) -> bool {
        // spellbook panics when a title-cased check breaks a word into an empty part.
        self.words
            .checker()
            .check_lower_as_title(has_only_inner_separators(word))
            .check(word)
    }

    pub fn suggest(&self, word: &str) -> Vec<String> {
        let mut suggestions = Vec::new();
        self.words.suggest(word, &mut suggestions);
        suggestions
    }

    pub fn contraction(&self, word: &str) -> Option<String> {
        if word.contains('\'') {
            return None;
        }
        word.char_indices().skip(1).find_map(|(index, _)| {
            let candidate = format!("{}'{}", &word[..index], &word[index..]);
            if self.words.check(&candidate) {
                return Some(candidate);
            }
            let candidate = capitalized(&candidate);
            self.words.check(&candidate).then_some(candidate)
        })
    }
}

fn has_only_inner_separators(word: &str) -> bool {
    word.split(|character: char| !character.is_alphabetic())
        .all(|part| !part.is_empty())
}

fn common_letters(words: &str) -> HashSet<char> {
    let mut counts: HashMap<char, usize> = HashMap::new();
    let mut entries = 0;
    let mut letters = Vec::new();
    for entry in words.lines().skip(1) {
        let word = entry.split(['/', '\t', ' ']).next().unwrap_or_default();
        letters.clear();
        letters.extend(
            word.chars()
                .flat_map(char::to_lowercase)
                .filter(|character| character.is_alphabetic()),
        );
        letters.sort_unstable();
        letters.dedup();
        for letter in &letters {
            *counts.entry(*letter).or_default() += 1;
        }
        entries += 1;
    }
    counts
        .into_iter()
        .filter(|(_, count)| count * RARE_LETTER_RATIO >= entries)
        .map(|(letter, _)| letter)
        .collect()
}

fn repair_lines(text: &str, repair: impl Fn(&str) -> Cow<'_, str>) -> String {
    let mut output = String::with_capacity(text.len());
    for line in text.lines() {
        output.push_str(&repair(line));
        output.push('\n');
    }
    output
}

fn repair_flags(flags: &str) -> String {
    flags
        .split(',')
        .filter_map(|flag| flag.parse::<u16>().ok())
        .map(|flag| {
            if flag == 0 {
                ZERO_FLAG_REPLACEMENT
            } else {
                flag
            }
        })
        .map(|flag| flag.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn has_valid_flags(flags: &str) -> bool {
    flags
        .split(',')
        .all(|flag| flag.parse::<u16>().is_ok_and(|flag| flag != 0))
}

fn repair_entry(line: &str) -> Cow<'_, str> {
    let end = line.find(['\t', ' ']).unwrap_or(line.len());
    let (entry, rest) = line.split_at(end);
    match entry.split_once('/') {
        Some((word, flags))
            if !word.is_empty() && !word.ends_with('\\') && !has_valid_flags(flags) =>
        {
            let flags = repair_flags(flags);
            let separator = if flags.is_empty() { "" } else { "/" };
            Cow::Owned(format!("{word}{separator}{flags}{rest}"))
        }
        _ => Cow::Borrowed(line),
    }
}

fn repair_affix(line: &str) -> Cow<'_, str> {
    let mut fields: Vec<Cow<'_, str>> = line.split_whitespace().map(Cow::Borrowed).collect();
    if fields.len() < 4 || !matches!(fields[0].as_ref(), "SFX" | "PFX") {
        return Cow::Borrowed(line);
    }
    let affix = repair_entry(&fields[3]).into_owned();
    if has_valid_flags(&fields[1]) && affix == fields[3] {
        return Cow::Borrowed(line);
    }
    fields[1] = Cow::Owned(repair_flags(&fields[1]));
    fields[3] = Cow::Owned(affix);
    Cow::Owned(fields.join(" "))
}

fn capitalized(word: &str) -> String {
    let mut characters = word.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_numeric_flags_are_dropped_and_zero_is_renumbered() {
        let affixes = "SET UTF-8\nFLAG num\n\nSFX 0 N 1\nSFX 0 0 de .\n\nSFX 7 Y 1\nSFX 7 0 s .\n";
        let words = "4\nev/0\n\"A/S\"\ntumba/7,2iñer30 po:noun\nkm\n";
        assert!(spellbook::Dictionary::new(affixes, words).is_err());
        let dictionary = Dictionary::parse(affixes, words).unwrap();
        for word in ["ev", "evde", "tumba", "tumbas", "km"] {
            assert!(dictionary.check(word), "{word}");
        }
        assert!(!dictionary.check("evs"));
        assert!(!dictionary.check("tumbade"));
    }

    #[test]
    fn separators_without_a_word_beside_them_do_not_panic() {
        for breaks in ["", "BREAK 3\nBREAK -\nBREAK .\nBREAK '\n"] {
            let affixes = format!("SET UTF-8\n{breaks}");
            let dictionary = Dictionary::parse(&affixes, "2\nhello\nAlice\n").unwrap();
            for word in [
                "",
                "-",
                "--",
                "---",
                ".",
                "...",
                "-.",
                "'",
                "-'",
                "-wrod",
                "wrod-",
                "hello--wrod",
                "hello-'wrod",
                "-é",
            ] {
                dictionary.check(word);
            }
            for word in ["hello", "alice", "hello-alice"] {
                assert!(dictionary.check(word), "{word}");
            }
            assert!(!dictionary.check("hello-wrod"));
        }
    }

    #[test]
    fn words_in_other_alphabets_are_not_covered() {
        let words = format!("4001\nstraße\n{}", "wort\n".repeat(4000));
        let dictionary = Dictionary::parse("SET UTF-8\n", &words).unwrap();
        for word in ["wort", "WORT", "tor't"] {
            assert!(dictionary.covers(word), "{word}");
        }
        for word in ["straße", "привет", "señor"] {
            assert!(!dictionary.covers(word), "{word}");
        }
    }
}
