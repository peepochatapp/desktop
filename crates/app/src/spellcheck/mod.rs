mod catalog;
mod dictionary;
mod speller;
mod storage;
mod words;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, AppContext, Global, Task};
use serde::{Deserialize, Serialize};

use crate::runtime;
use crate::ui_state::UiPrefs;

pub use catalog::Language;
use dictionary::Dictionary;
pub use speller::Speller;
use storage::{Cancelled, Storage};
pub use words::{misspelled_words, normalize, without_possessive};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpellcheckSettings {
    pub enabled: bool,
    pub words: BTreeSet<String>,
}

impl SpellcheckSettings {
    pub fn knows(&self, word: &str) -> bool {
        let word = word.to_lowercase();
        self.words.iter().any(|known| known.to_lowercase() == word)
    }

    pub fn learn(&mut self, word: &str) {
        let word = normalize(word);
        let word = without_possessive(&word);
        if !word.is_empty() && !self.knows(word) {
            self.words.insert(word.to_owned());
        }
    }
}

enum Setup {
    Downloading { _download: Download },
    Failed,
}

struct Download {
    cancelled: Cancelled,
    _task: Task<()>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageStatus {
    Available,
    Downloading,
    Failed,
    Installed,
}

pub struct Spellcheck {
    storage: Arc<Storage>,
    installed: BTreeMap<&'static str, &'static Language>,
    setups: HashMap<&'static str, Setup>,
    active: Vec<&'static str>,
    dictionaries: BTreeMap<&'static str, Arc<Dictionary>>,
    speller: Option<Arc<Speller>>,
    loading: Option<Task<()>>,
}

impl Global for Spellcheck {}

pub fn init(root: PathBuf, cx: &mut App) {
    let storage = Arc::new(Storage::new(root));
    let installed = storage
        .installed()
        .into_iter()
        .map(|language| (language.code.as_str(), language))
        .collect();
    cx.set_global(Spellcheck {
        storage,
        installed,
        setups: HashMap::new(),
        active: Vec::new(),
        dictionaries: BTreeMap::new(),
        speller: None,
        loading: None,
    });
    Spellcheck::sync(cx);
    cx.observe_global::<UiPrefs>(Spellcheck::sync).detach();
}

impl Spellcheck {
    pub fn speller(cx: &App) -> Option<Arc<Speller>> {
        cx.try_global::<Self>()?.speller.clone()
    }

    pub fn status(language: &Language, cx: &App) -> LanguageStatus {
        let Some(spellcheck) = cx.try_global::<Self>() else {
            return LanguageStatus::Available;
        };
        let code = language.code.as_str();
        match spellcheck.setups.get(code) {
            Some(Setup::Downloading { .. }) => LanguageStatus::Downloading,
            Some(Setup::Failed) => LanguageStatus::Failed,
            None if spellcheck.installed.contains_key(code) => LanguageStatus::Installed,
            None => LanguageStatus::Available,
        }
    }

    pub fn download(language: &'static Language, cx: &mut App) {
        if matches!(
            Self::status(language, cx),
            LanguageStatus::Downloading | LanguageStatus::Installed
        ) {
            return;
        }
        let storage = cx.global::<Self>().storage.clone();
        let cancelled = Cancelled::default();
        let download = language.download(storage, cancelled.clone());
        let task = cx.spawn(async move |cx| {
            let result = runtime::run(download)
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            cx.update(|cx| Self::finish_download(language, result, cx));
        });
        cx.global_mut::<Self>().setups.insert(
            language.code.as_str(),
            Setup::Downloading {
                _download: Download {
                    cancelled,
                    _task: task,
                },
            },
        );
    }

    fn finish_download(language: &'static Language, result: anyhow::Result<()>, cx: &mut App) {
        let code = language.code.as_str();
        let spellcheck = cx.global_mut::<Self>();
        match result {
            Ok(()) => {
                spellcheck.setups.remove(code);
                spellcheck.installed.insert(code, language);
            }
            Err(error) => {
                tracing::warn!(%error, code, "failed to download a dictionary");
                spellcheck.setups.insert(code, Setup::Failed);
            }
        }
        Self::sync(cx);
    }

    pub fn cancel_download(language: &Language, cx: &mut App) {
        cx.global_mut::<Self>()
            .setups
            .remove(language.code.as_str());
    }

    pub fn remove(language: &Language, cx: &mut App) -> std::io::Result<()> {
        let spellcheck = cx.global_mut::<Self>();
        spellcheck.storage.remove(language)?;
        spellcheck.installed.remove(language.code.as_str());
        Self::sync(cx);
        Ok(())
    }

    pub fn remove_all(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let spellcheck = cx.global_mut::<Self>();
        spellcheck.setups.clear();
        spellcheck.installed.clear();
        spellcheck.storage.remove_all();
        Self::sync(cx);
    }

    fn sync(cx: &mut App) {
        let spellcheck = cx.global::<Self>();
        let wanted: Vec<_> = if UiPrefs::state(cx).spellcheck.enabled {
            spellcheck.installed.keys().copied().collect()
        } else {
            Vec::new()
        };
        if spellcheck.active == wanted {
            return;
        }
        let storage = spellcheck.storage.clone();
        let spellcheck = cx.global_mut::<Self>();
        spellcheck
            .dictionaries
            .retain(|code, _| wanted.contains(code));
        let missing: Vec<_> = wanted
            .iter()
            .filter(|code| !spellcheck.dictionaries.contains_key(*code))
            .map(|code| spellcheck.installed[code])
            .collect();
        spellcheck.active = wanted;
        spellcheck.loading = None;
        if missing.is_empty() {
            spellcheck.rebuild();
            return;
        }
        let load = cx.background_spawn(async move {
            missing
                .into_iter()
                .map(|language| {
                    let dictionary = storage
                        .read(language)
                        .map_err(anyhow::Error::from)
                        .and_then(|(affixes, words)| {
                            Dictionary::parse(&affixes, &words)
                                .map_err(|error| anyhow::anyhow!("{error}"))
                        });
                    (language.code.as_str(), dictionary)
                })
                .collect::<Vec<_>>()
        });
        let loading = cx.spawn(async move |cx| {
            let loaded = load.await;
            cx.update(|cx| cx.global_mut::<Self>().finish_loading(loaded));
        });
        cx.global_mut::<Self>().loading = Some(loading);
    }

    fn finish_loading(&mut self, loaded: Vec<(&'static str, anyhow::Result<Dictionary>)>) {
        for (code, dictionary) in loaded {
            match dictionary {
                Ok(dictionary) => {
                    self.dictionaries.insert(code, Arc::new(dictionary));
                }
                Err(error) => {
                    tracing::error!(%error, code, "failed to load a dictionary");
                    self.installed.remove(code);
                    self.active.retain(|active| *active != code);
                    self.setups.insert(code, Setup::Failed);
                }
            }
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let dictionaries: Vec<_> = self.dictionaries.values().cloned().collect();
        self.speller = (!dictionaries.is_empty()).then(|| Arc::new(Speller::new(dictionaries)));
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use std::path::Path;

    pub const ENGLISH: (&str, &str) = (
        "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzqjx'\n",
        "23\nthe\ntheir\nthere\nthen\ntea\ten\nreceive\ndefinitely\ntomorrow\ndon't\ndo\nI'm\n\
         him\nMonday\nstreamer\nhello\nwaves\ncolor\nquick\nbrown\nfox\njumps\nlazy\nzygote\n",
    );
    pub const GERMAN: (&str, &str) = (
        "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzqjxäöüß\n",
        "5\nschön\nund\nWort\nstraße\nfür\n",
    );

    pub fn install(root: &Path, code: &str, (affixes, words): (&str, &str)) {
        let directory = root.join(code);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("index.aff"), affixes).unwrap();
        std::fs::write(directory.join("index.dic"), words).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::ui_state::UiStateStore;

    fn language(code: &str) -> &'static Language {
        Language::all()
            .iter()
            .find(|language| language.code == code)
            .unwrap()
    }

    fn accepts(word: &str, cx: &mut TestAppContext) -> Option<bool> {
        cx.run_until_parked();
        cx.update(|cx| Spellcheck::speller(cx).map(|speller| speller.knows(word)))
    }

    fn enable(enabled: bool, cx: &mut TestAppContext) {
        cx.update(|cx| UiPrefs::update(cx, |state| state.spellcheck.enabled = enabled));
    }

    #[test]
    fn learned_words_ignore_case_and_possessives() {
        let mut settings = SpellcheckSettings::default();
        assert!(!settings.enabled);
        settings.learn("Zorp’s");
        settings.learn("zorp");
        settings.learn("Über");
        settings.learn("über");
        assert_eq!(
            settings.words,
            ["Zorp".to_owned(), "Über".to_owned()].into()
        );
        assert!(settings.knows("ZORP"));
        assert!(!settings.knows("zor"));
    }

    #[gpui_kit::test]
    fn dictionaries_load_only_while_enabled_and_installed(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dictionaries");
        fixtures::install(&root, "en", fixtures::ENGLISH);
        fixtures::install(&root, "de", fixtures::GERMAN);
        fixtures::install(&root, "fr", ("SET UTF-8\nFLAG nonsense\n", ""));
        cx.update(|cx| {
            UiPrefs::init(UiStateStore::new(dir.path().to_path_buf()), cx);
            init(root.clone(), cx);
        });
        assert_eq!(accepts("the", cx), None);

        enable(true, cx);
        assert_eq!(accepts("the", cx), Some(true));
        assert_eq!(accepts("und", cx), Some(true));
        assert_eq!(accepts("teh", cx), Some(false));
        let statuses =
            cx.update(|cx| ["en", "fr", "pl"].map(|code| Spellcheck::status(language(code), cx)));
        assert_eq!(
            statuses,
            [
                LanguageStatus::Installed,
                LanguageStatus::Failed,
                LanguageStatus::Available
            ]
        );

        cx.update(|cx| Spellcheck::remove(language("de"), cx))
            .unwrap();
        assert_eq!(accepts("und", cx), Some(false));
        assert!(!root.join("de").exists());

        enable(false, cx);
        assert_eq!(accepts("the", cx), None);
        enable(true, cx);
        assert_eq!(accepts("the", cx), Some(true));

        fixtures::install(&root, "de", fixtures::GERMAN);
        cx.update(|cx| Spellcheck::finish_download(language("de"), Ok(()), cx));
        assert_eq!(accepts("und", cx), Some(true));
        cx.update(|cx| {
            Spellcheck::finish_download(language("pl"), Err(anyhow::anyhow!("offline")), cx);
            assert_eq!(
                Spellcheck::status(language("pl"), cx),
                LanguageStatus::Failed
            );
        });

        cx.update(Spellcheck::remove_all);
        assert_eq!(accepts("the", cx), None);
        assert!(!root.exists());
    }

    #[test]
    #[ignore = "reads every dictionary; run with PEEPOCHAT_DICTIONARY_DIR set"]
    fn every_listed_dictionary_works() {
        let storage = Storage::new(PathBuf::from(
            std::env::var("PEEPOCHAT_DICTIONARY_DIR").expect("PEEPOCHAT_DICTIONARY_DIR"),
        ));
        std::thread::scope(|scope| {
            for languages in Language::all().chunks(Language::all().len().div_ceil(8)) {
                let storage = &storage;
                scope.spawn(move || {
                    for language in languages {
                        let code = &language.code;
                        let (affixes, words) = storage.read(language).expect(code);
                        let dictionary = Dictionary::parse(&affixes, &words)
                            .unwrap_or_else(|error| panic!("{code}: {error}"));
                        let entries: Vec<_> = words
                            .lines()
                            .skip(1)
                            .filter_map(|line| line.split(['/', '\t', ' ']).next())
                            .filter(|word| word.chars().count() > 3 && dictionary.covers(word))
                            .collect();
                        let sample: Vec<_> = entries
                            .iter()
                            .step_by((entries.len() / 500).max(1))
                            .collect();
                        let known = sample.iter().filter(|word| dictionary.check(word)).count();
                        println!("{code}: {known} of {} sampled entries", sample.len());
                        let lists_bare_roots = code == "eo";
                        assert!(lists_bare_roots || known * 2 > sample.len(), "{code}");
                    }
                });
            }
        });
        for (code, text) in [
            (
                "en",
                "hello everyone, how's the stream going? I don't think we'll win",
            ),
            (
                "es",
                "hola a todos, ¿cómo está el directo hoy? no creo que ganemos",
            ),
            (
                "fr",
                "bonjour à tous, ça va aujourd'hui ? je n'ai pas vu l'homme qu'il cherchait",
            ),
            (
                "de",
                "hallo zusammen, wie läuft der Stream heute? weiß nicht, schöne Grüße",
            ),
            (
                "it",
                "ciao a tutti, come va oggi? l'amico dell'uomo è perché c'è un'altra città",
            ),
            (
                "pt",
                "olá pessoal, como está a transmissão hoje? não acho que vamos ganhar",
            ),
            (
                "ru",
                "всем привет, как идёт стрим сегодня? я не думаю что мы выиграем",
            ),
            ("uk", "всім привіт, як справи сьогодні? м'яч і сім'я"),
            (
                "pl",
                "cześć wszystkim, jak leci dzisiaj? nie sądzę, że wygramy tę grę",
            ),
            (
                "da",
                "hej alle sammen, hvordan går det i dag? rødgrød med fløde",
            ),
            (
                "tr",
                "herkese merhaba, bugün nasılsınız? teşekkürler çok güzel istanbul izmir",
            ),
            ("ca", "hola a tothom, com va avui? el col·legi de l'amic"),
            (
                "eo",
                "saluton al ĉiuj, kiel vi fartas hodiaŭ? mi ne pensas ke ni gajnos",
            ),
            ("fa", "سلام به همه، فکر نمی‌کنم این بازی را ببریم"),
            ("he", "שלום לכולם, מה שלומכם היום?"),
        ] {
            let (affixes, words) = storage.read(language(code)).unwrap();
            let speller =
                Speller::new(vec![Arc::new(Dictionary::parse(&affixes, &words).unwrap())]);
            let unknown: Vec<_> = misspelled_words(
                text,
                |word| speller.knows(word),
                |word| speller.covers(word),
            )
            .into_iter()
            .map(|range| &text[range])
            .collect();
            let allowed: &[&str] = if code == "ru" { &["стрим"] } else { &[] };
            assert_eq!(unknown, allowed, "{code}");
        }
    }
}
