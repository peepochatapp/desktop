use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use parking_lot::{Condvar, Mutex};

use super::{Dictionary, without_possessive};

const MAX_SUGGESTIONS: usize = 5;
const MAX_CACHED_WORDS: usize = 256;
const SUGGESTION_WAIT: Duration = if cfg!(test) {
    Duration::from_secs(30)
} else {
    Duration::from_millis(400)
};

static CHAT_WORDS: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    include_str!("../../assets/chat-words.txt")
        .lines()
        .collect()
});

#[derive(Default)]
struct Suggestions {
    ready: HashMap<String, Vec<String>>,
    running: HashSet<String>,
}

pub struct Speller {
    dictionaries: Vec<Arc<Dictionary>>,
    suggestions: Mutex<Suggestions>,
    changed: Condvar,
}

impl Speller {
    pub fn new(dictionaries: Vec<Arc<Dictionary>>) -> Self {
        Self {
            dictionaries,
            suggestions: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    pub fn covers(&self, word: &str) -> bool {
        self.dictionaries
            .iter()
            .any(|dictionary| dictionary.covers(word))
    }

    pub fn knows(&self, word: &str) -> bool {
        self.dictionaries
            .iter()
            .any(|dictionary| dictionary.check(word))
            || CHAT_WORDS.contains(without_possessive(word).to_lowercase().as_str())
    }

    pub fn suggestions(self: &Arc<Self>, word: &str) -> Vec<String> {
        let mut suggestions = self.suggestions.lock();
        if !suggestions.ready.contains_key(word) {
            if !suggestions.running.contains(word) {
                let speller = self.clone();
                let word = word.to_owned();
                let spawned = std::thread::Builder::new()
                    .name("peepochat-spelling".into())
                    .spawn(move || speller.prepare(&word));
                if let Err(error) = spawned {
                    tracing::error!(%error, "failed to start looking for spelling suggestions");
                    return Vec::new();
                }
            }
            self.changed.wait_while_for(
                &mut suggestions,
                |suggestions| !suggestions.ready.contains_key(word),
                SUGGESTION_WAIT,
            );
        }
        suggestions.ready.get(word).cloned().unwrap_or_default()
    }

    pub fn prepare(&self, word: &str) {
        {
            let mut suggestions = self.suggestions.lock();
            if suggestions.ready.contains_key(word) || !suggestions.running.insert(word.to_owned())
            {
                return;
            }
        }
        let found = self.suggest(word);
        let mut suggestions = self.suggestions.lock();
        if suggestions.ready.len() >= MAX_CACHED_WORDS {
            suggestions.ready.clear();
        }
        suggestions.running.remove(word);
        suggestions.ready.insert(word.to_owned(), found);
        self.changed.notify_all();
    }

    fn suggest(&self, word: &str) -> Vec<String> {
        let mut suggestions = Vec::new();
        let mut found = Vec::new();
        for dictionary in &self.dictionaries {
            if dictionary.covers(word) {
                suggestions.extend(dictionary.contraction(word));
                found.extend(dictionary.suggest(word));
            }
        }
        let lowercase = word.to_lowercase();
        let letters = sorted_letters(&lowercase);
        found.sort_by_cached_key(|suggestion| {
            let suggestion = suggestion.to_lowercase();
            (
                strsim::osa_distance(&lowercase, &suggestion),
                sorted_letters(&suggestion) != letters,
                suggestion.contains(' '),
            )
        });
        suggestions.extend(found);
        let mut seen = HashSet::new();
        suggestions.retain(|suggestion| seen.insert(suggestion.clone()));
        suggestions.truncate(MAX_SUGGESTIONS);
        suggestions
    }
}

fn sorted_letters(word: &str) -> Vec<char> {
    let mut letters: Vec<char> = word.chars().collect();
    letters.sort_unstable();
    letters
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spellcheck::{fixtures, misspelled_words};

    fn speller(dictionaries: &[(&str, &str)]) -> Arc<Speller> {
        Arc::new(Speller::new(
            dictionaries
                .iter()
                .map(|(affixes, words)| Arc::new(Dictionary::parse(affixes, words).unwrap()))
                .collect(),
        ))
    }

    #[test]
    fn a_word_is_accepted_when_any_language_or_chat_knows_it() {
        let english = speller(&[fixtures::ENGLISH]);
        let both = speller(&[fixtures::ENGLISH, fixtures::GERMAN]);
        for word in ["the", "The", "monday", "don't", "lol", "Lol", "streamer's"] {
            assert!(english.knows(word), "{word}");
            assert!(both.knows(word), "{word}");
        }
        assert!(!english.knows("und"));
        assert!(both.knows("und"));
        for word in ["teh", "Teh", "dont", "shcön", "привет"] {
            assert!(!both.knows(word), "{word}");
        }
        assert!(both.covers("shcön"));
        assert!(!english.covers("shcön"));
        assert!(!both.covers("привет"));
    }

    #[test]
    fn typing_punctuation_is_not_misspelled() {
        let speller = speller(&[fixtures::ENGLISH]);
        for (text, expected) in [
            ("-", vec![]),
            ("the - the", vec![]),
            ("...", vec![]),
            ("-teh", vec!["teh"]),
            ("the--teh", vec!["teh"]),
        ] {
            let found: Vec<_> = misspelled_words(
                text,
                |word| speller.knows(word),
                |word| speller.covers(word),
            )
            .into_iter()
            .map(|range| &text[range])
            .collect();
            assert_eq!(found, expected, "{text}");
        }
    }

    #[test]
    fn closest_suggestions_come_first() {
        let speller = speller(&[fixtures::ENGLISH, fixtures::GERMAN]);
        for (word, expected) in [
            ("teh", "the"),
            ("recieve", "receive"),
            ("definately", "definitely"),
            ("dont", "don't"),
            ("im", "I'm"),
            ("Thier", "Their"),
            ("shcön", "schön"),
        ] {
            let suggestions = speller.suggestions(word);
            assert_eq!(
                suggestions.first().map(String::as_str),
                Some(expected),
                "{word}"
            );
            assert!(suggestions.len() <= MAX_SUGGESTIONS);
            assert_eq!(speller.suggestions(word), suggestions);
        }
    }

    #[test]
    fn suggestions_are_shared_between_threads() {
        let speller = speller(&[fixtures::ENGLISH]);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert_eq!(speller.suggestions("teh")[0], "the"));
            }
        });
    }
}
