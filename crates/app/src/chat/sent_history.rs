use std::collections::VecDeque;

pub const SENT_HISTORY_LIMIT: usize = 50;

#[derive(Debug, Default)]
pub struct SentHistory {
    entries: VecDeque<String>,
    index: Option<usize>,
    draft: Option<String>,
}

impl SentHistory {
    pub fn push(&mut self, message: String) {
        self.reset();
        if message.trim().is_empty() {
            return;
        }
        self.entries.push_back(message);
        while self.entries.len() > SENT_HISTORY_LIMIT {
            self.entries.pop_front();
        }
    }

    pub fn reset(&mut self) {
        self.index = None;
        self.draft = None;
    }

    pub fn is_browsing(&self) -> bool {
        self.index.is_some()
    }

    pub fn previous(&mut self, current: &str) -> Option<&str> {
        let next = match self.index {
            None => {
                let last = self.entries.len().checked_sub(1)?;
                self.draft = Some(current.to_owned());
                last
            }
            Some(index) => index.saturating_sub(1),
        };
        self.index = Some(next);
        self.entries.get(next).map(String::as_str)
    }

    pub fn next(&mut self) -> Option<String> {
        let index = self.index?;
        if index + 1 < self.entries.len() {
            self.index = Some(index + 1);
            return self.entries.get(index + 1).cloned();
        }
        self.index = None;
        Some(self.draft.take().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn history(messages: &[&str]) -> SentHistory {
        let mut history = SentHistory::default();
        for message in messages {
            history.push((*message).to_owned());
        }
        history
    }

    #[test]
    fn empty_history_does_nothing() {
        let mut history = SentHistory::default();
        assert_eq!(history.previous("draft"), None);
        assert!(!history.is_browsing());
        assert_eq!(history.next(), None);
    }

    #[test]
    fn walks_back_and_forward_restoring_the_draft() {
        let mut history = history(&["one", "two", "three"]);
        assert_eq!(history.previous("draft"), Some("three"));
        assert_eq!(history.previous("three"), Some("two"));
        assert_eq!(history.previous("two"), Some("one"));
        assert_eq!(history.previous("one"), Some("one"));
        assert_eq!(history.next().as_deref(), Some("two"));
        assert_eq!(history.next().as_deref(), Some("three"));
        assert_eq!(history.next().as_deref(), Some("draft"));
        assert!(!history.is_browsing());
        assert_eq!(history.next(), None);
    }

    #[test]
    fn keeps_only_the_most_recent_messages() {
        let mut history = SentHistory::default();
        for index in 0..SENT_HISTORY_LIMIT + 5 {
            history.push(format!("message {index}"));
        }
        let mut oldest = String::new();
        for _ in 0..SENT_HISTORY_LIMIT + 10 {
            oldest = history.previous("").unwrap().to_owned();
        }
        assert_eq!(oldest, "message 5");
    }

    #[test]
    fn pushing_resets_browsing_and_ignores_blank_messages() {
        let mut history = history(&["one"]);
        history.previous("");
        history.push("  ".to_owned());
        assert!(!history.is_browsing());
        assert_eq!(history.previous(""), Some("one"));
        assert_eq!(history.previous(""), Some("one"));
    }
}
