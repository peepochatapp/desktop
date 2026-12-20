use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::SpellChecker;
use gpui_kit::{App, AppContext, Context, Entity, SharedString, Task};

use super::Composer;
use crate::session::{Room, Session};
use crate::spellcheck::{Spellcheck, Speller, misspelled_words, normalize, without_possessive};
use crate::ui_state::UiPrefs;

const TYPING_PAUSE: Duration = Duration::from_millis(350);

pub(super) struct AppliedSpelling {
    speller: Arc<Speller>,
    catalog_version: u64,
    words: BTreeSet<String>,
}

impl PartialEq for AppliedSpelling {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.speller, &other.speller)
            && self.catalog_version == other.catalog_version
            && self.words == other.words
    }
}

struct ChatSpelling {
    speller: Arc<Speller>,
    preparing: RefCell<Option<Task<()>>>,
    room: Entity<Room>,
    session: Entity<Session>,
}

impl ChatSpelling {
    fn is_known(&self, word: &str, cx: &App) -> bool {
        let name = without_possessive(word);
        self.speller.knows(word)
            || UiPrefs::state(cx).spellcheck.knows(name)
            || self.is_name(name, cx)
    }

    fn prepare_suggestions(&self, text: &str, misspelled: &[Range<usize>], cx: &App) {
        if misspelled.is_empty() {
            self.preparing.take();
            return;
        }
        let words: Vec<String> = misspelled
            .iter()
            .map(|range| normalize(&text[range.clone()]).into_owned())
            .collect();
        let speller = self.speller.clone();
        let executor = cx.background_executor().clone();
        self.preparing.replace(Some(cx.background_spawn(async move {
            executor.timer(TYPING_PAUSE).await;
            for word in words {
                let speller = speller.clone();
                executor.spawn(async move { speller.prepare(&word) }).await;
            }
        })));
    }

    fn is_name(&self, name: &str, cx: &App) -> bool {
        let room = self.room.read(cx);
        if room.catalog.get(name).is_some()
            || room.chatters.get(name).is_some()
            || room.login.eq_ignore_ascii_case(name)
        {
            return true;
        }
        let config = self.session.read(cx).config();
        config
            .twitch
            .channels
            .iter()
            .any(|channel| channel.login.eq_ignore_ascii_case(name))
            || config.nicknames.entries.iter().any(|entry| {
                entry.login.eq_ignore_ascii_case(name)
                    || entry
                        .nickname
                        .split_whitespace()
                        .any(|part| part.eq_ignore_ascii_case(name))
            })
    }
}

impl SpellChecker for ChatSpelling {
    fn misspelled_words(&self, text: &str, cx: &App) -> Vec<Range<usize>> {
        let misspelled = misspelled_words(
            text,
            |word| self.is_known(word, cx),
            |word| self.speller.covers(word),
        );
        self.prepare_suggestions(text, &misspelled, cx);
        misspelled
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        self.speller
            .suggestions(&normalize(word))
            .into_iter()
            .map(SharedString::from)
            .collect()
    }

    fn learn(&self, word: &str, cx: &mut App) {
        UiPrefs::update(cx, |state| state.spellcheck.learn(word));
    }
}

impl Composer {
    #[cfg(test)]
    pub(crate) fn input_position(&self, cx: &App) -> gpui_kit::Point<gpui_kit::Pixels> {
        let bounds = self.input.read(cx).input_bounds();
        gpui_kit::point(bounds.left() + gpui_kit::px(6.), bounds.center().y)
    }

    pub(super) fn sync_spelling(&mut self, cx: &mut Context<Self>) {
        let speller = Spellcheck::speller(cx);
        let spelling = speller.clone().map(|speller| AppliedSpelling {
            speller,
            catalog_version: self.room.read(cx).catalog.version(),
            words: UiPrefs::state(cx).spellcheck.words.clone(),
        });
        if self.applied_spelling == spelling {
            return;
        }
        self.applied_spelling = spelling;
        let checker = speller.map(|speller| {
            Rc::new(ChatSpelling {
                speller,
                preparing: RefCell::default(),
                room: self.room.clone(),
                session: self.session.clone(),
            }) as Rc<dyn SpellChecker>
        });
        self.input
            .update(cx, |input, cx| input.set_spell_checker(checker, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::{CorrectSpelling, LearnSpelling, Misspelling};
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;
    use crate::spellcheck;
    use crate::windows::tests::workspace;

    fn right_click_first_word(
        composer: &Entity<Composer>,
        text: &str,
        view: &mut VisualTestContext,
    ) -> Option<Misspelling> {
        view.update(|window, cx| {
            composer.update(cx, |composer, cx| composer.set_draft(text, window, cx))
        });
        view.run_until_parked();
        let position = composer.read_with(view, |composer, cx| composer.input_position(cx));
        view.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        view.run_until_parked();
        let misspelling = composer.read_with(view, |composer, cx| {
            composer.input.read(cx).context_menu_misspelling(cx)
        });
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        misspelling
    }

    #[gpui_kit::test]
    fn misspellings_can_be_corrected_and_learned(cx: &mut TestAppContext) {
        let (dir, main, workspace, session) = workspace(cx);
        let root = dir.path().join("dictionaries");
        spellcheck::fixtures::install(&root, "en", spellcheck::fixtures::ENGLISH);
        cx.update(|cx| {
            UiPrefs::update(cx, |state| state.spellcheck.enabled = true);
            spellcheck::init(root, cx);
            session.update(cx, |session, cx| session.mock_connection(cx));
        });
        let room = session.read_with(cx, |session, _| session.room("channel").unwrap());
        room.update(cx, |room, _| {
            room.chatters
                .note(peepochat_irc::chatters::ChatterSighting {
                    login: "zorpy",
                    display_name: "Zorpy",
                    user_id: Some("100"),
                    color: None,
                    flags: Default::default(),
                })
        });
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        let mut view = VisualTestContext::from_window(main, cx);
        view.run_until_parked();

        let found = right_click_first_word(&composer, "teh zorpy waves", &mut view)
            .expect("misspelling under the pointer");
        assert_eq!((found.range, found.word.as_ref()), (0..3, "teh"));
        assert_eq!(found.guesses.first().map(SharedString::as_ref), Some("the"));
        view.dispatch_action(CorrectSpelling {
            replacement: "the".into(),
        });
        assert_eq!(
            composer.read_with(&view, |composer, cx| composer.draft(cx)),
            "the zorpy waves"
        );

        assert_eq!(
            right_click_first_word(&composer, "zorpy waves", &mut view),
            None
        );

        assert!(right_click_first_word(&composer, "blarfo waves", &mut view).is_some());
        view.dispatch_action(LearnSpelling);
        view.run_until_parked();
        view.update(|_, cx| {
            assert_eq!(
                UiPrefs::state(cx).spellcheck.words,
                ["blarfo".to_owned()].into()
            );
        });
        assert_eq!(
            right_click_first_word(&composer, "Blarfo's waves", &mut view),
            None
        );

        view.update(|_, cx| UiPrefs::update(cx, |state| state.spellcheck.words.clear()));
        view.run_until_parked();
        assert!(right_click_first_word(&composer, "blarfo waves", &mut view).is_some());

        view.update(|_, cx| UiPrefs::update(cx, |state| state.spellcheck.enabled = false));
        view.run_until_parked();
        assert_eq!(
            right_click_first_word(&composer, "blarfo waves", &mut view),
            None
        );
    }

    #[gpui_kit::test]
    fn an_emote_stops_being_misspelled_once_its_catalog_loads(cx: &mut TestAppContext) {
        let (dir, main, workspace, session) = workspace(cx);
        let root = dir.path().join("dictionaries");
        spellcheck::fixtures::install(&root, "en", spellcheck::fixtures::ENGLISH);
        cx.update(|cx| {
            UiPrefs::update(cx, |state| state.spellcheck.enabled = true);
            spellcheck::init(root, cx);
        });
        let room = session.read_with(cx, |session, _| session.room("channel").unwrap());
        let pane = workspace.read_with(cx, |view, _| view.pane_for("channel").unwrap());
        let composer = pane.read_with(cx, |pane, _| pane.composer().clone());
        let mut view = VisualTestContext::from_window(main, cx);
        view.run_until_parked();
        assert!(composer.read_with(&view, |composer, _| composer.applied_spelling.is_some()));

        room.update(&mut view, |room, cx| {
            room.catalog = Arc::new(peepochat_emotes::catalog::EmoteCatalog::default());
            cx.notify();
        });
        view.run_until_parked();
        let applied = composer.read_with(&view, |composer, _| {
            composer.applied_spelling.as_ref().unwrap().catalog_version
        });
        assert_eq!(
            applied,
            room.read_with(&view, |room, _| room.catalog.version())
        );
    }
}
