use std::borrow::Borrow;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use peepochat_model::{CatalogEmote, EmoteProvider};

use crate::providers::{GlobalEmotes, RoomEmotes, ThirdPartyEmoteFetchOptions};

static NEXT_CATALOG_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    NEXT_CATALOG_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThirdPartyProviderEmotes {
    pub channel: Vec<Arc<CatalogEmote>>,
    pub global: Vec<Arc<CatalogEmote>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThirdPartyEmoteSets {
    pub bttv: ThirdPartyProviderEmotes,
    pub ffz: ThirdPartyProviderEmotes,
    pub seventv: ThirdPartyProviderEmotes,
}

impl ThirdPartyEmoteSets {
    pub fn from_global_and_room(global: &GlobalEmotes, room: &RoomEmotes) -> Self {
        Self {
            bttv: ThirdPartyProviderEmotes {
                channel: room.bttv.emotes.clone(),
                global: global.bttv.emotes.clone(),
            },
            ffz: ThirdPartyProviderEmotes {
                channel: room.ffz.emotes.clone(),
                global: global.ffz.emotes.clone(),
            },
            seventv: ThirdPartyProviderEmotes {
                channel: room.seventv.emotes.clone(),
                global: global.seventv.emotes.clone(),
            },
        }
    }

    pub fn for_provider(&self, provider: EmoteProvider) -> Option<&ThirdPartyProviderEmotes> {
        match provider {
            EmoteProvider::Bttv => Some(&self.bttv),
            EmoteProvider::Ffz => Some(&self.ffz),
            EmoteProvider::SevenTv => Some(&self.seventv),
            EmoteProvider::Twitch => None,
        }
    }

    pub fn filtered(&self, options: &ThirdPartyEmoteFetchOptions) -> Self {
        let bttv = if options.bttv_enabled {
            self.bttv.clone()
        } else {
            ThirdPartyProviderEmotes::default()
        };
        let ffz = if options.ffz_enabled {
            self.ffz.clone()
        } else {
            ThirdPartyProviderEmotes::default()
        };
        let seventv = if !options.seventv_enabled {
            ThirdPartyProviderEmotes::default()
        } else if options.show_unlisted_emotes {
            self.seventv.clone()
        } else {
            ThirdPartyProviderEmotes {
                channel: self
                    .seventv
                    .channel
                    .iter()
                    .filter(|emote| emote.listed)
                    .cloned()
                    .collect(),
                global: self
                    .seventv
                    .global
                    .iter()
                    .filter(|emote| emote.listed)
                    .cloned()
                    .collect(),
            }
        };
        Self { bttv, ffz, seventv }
    }
}

#[derive(Debug, Clone)]
#[repr(transparent)]
struct EmoteByCode(Arc<CatalogEmote>);

impl Borrow<str> for EmoteByCode {
    fn borrow(&self) -> &str {
        &self.0.code
    }
}

impl PartialEq for EmoteByCode {
    fn eq(&self, other: &Self) -> bool {
        self.0.code == other.0.code
    }
}

impl Eq for EmoteByCode {}

impl Hash for EmoteByCode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.code.hash(state);
    }
}

#[derive(Debug, Clone)]
#[repr(transparent)]
struct EmoteById(Arc<CatalogEmote>);

impl Borrow<str> for EmoteById {
    fn borrow(&self) -> &str {
        &self.0.id
    }
}

impl PartialEq for EmoteById {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for EmoteById {}

impl Hash for EmoteById {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

fn third_party_slot(provider: EmoteProvider) -> Option<usize> {
    match provider {
        EmoteProvider::Bttv => Some(0),
        EmoteProvider::Ffz => Some(1),
        EmoteProvider::SevenTv => Some(2),
        EmoteProvider::Twitch => None,
    }
}

fn emote_by_code_sets_eq(left: &HashSet<EmoteByCode>, right: &HashSet<EmoteByCode>) -> bool {
    left.len() == right.len()
        && left.iter().all(|entry| {
            right
                .get(entry.0.code.as_str())
                .is_some_and(|other| Arc::ptr_eq(&entry.0, &other.0) || entry.0 == other.0)
        })
}

fn emote_by_id_sets_eq(left: &HashSet<EmoteById>, right: &HashSet<EmoteById>) -> bool {
    left.len() == right.len()
        && left.iter().all(|entry| {
            right
                .get(entry.0.id.as_str())
                .is_some_and(|other| Arc::ptr_eq(&entry.0, &other.0) || entry.0 == other.0)
        })
}

#[derive(Debug)]
struct EmoteCatalogInner {
    version: u64,
    third_party_by_code: HashSet<EmoteByCode>,
    twitch_by_code: HashSet<EmoteByCode>,
    twitch_by_id: HashSet<EmoteById>,
    third_party_by_id: [HashSet<EmoteById>; 3],
    completion_candidates: Vec<Arc<CatalogEmote>>,
}

#[derive(Debug, Clone)]
pub struct EmoteCatalog {
    inner: Arc<EmoteCatalogInner>,
}

impl PartialEq for EmoteCatalog {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.inner, &other.inner) {
            return true;
        }
        emote_by_code_sets_eq(
            &self.inner.third_party_by_code,
            &other.inner.third_party_by_code,
        ) && emote_by_code_sets_eq(&self.inner.twitch_by_code, &other.inner.twitch_by_code)
            && emote_by_id_sets_eq(&self.inner.twitch_by_id, &other.inner.twitch_by_id)
            && self
                .inner
                .third_party_by_id
                .iter()
                .zip(other.inner.third_party_by_id.iter())
                .all(|(l, r)| emote_by_id_sets_eq(l, r))
    }
}

impl Eq for EmoteCatalog {}

impl Default for EmoteCatalog {
    fn default() -> Self {
        Self::empty()
    }
}

impl EmoteCatalog {
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(EmoteCatalogInner {
                version: next_version(),
                third_party_by_code: HashSet::new(),
                twitch_by_code: HashSet::new(),
                twitch_by_id: HashSet::new(),
                third_party_by_id: std::array::from_fn(|_| HashSet::new()),
                completion_candidates: Vec::new(),
            }),
        }
    }

    pub fn build(
        global: &GlobalEmotes,
        room: &RoomEmotes,
        twitch_emotes: &[CatalogEmote],
        options: &ThirdPartyEmoteFetchOptions,
    ) -> Self {
        let sets = ThirdPartyEmoteSets::from_global_and_room(global, room);
        let twitch_arcs: Vec<Arc<CatalogEmote>> =
            twitch_emotes.iter().cloned().map(Arc::new).collect();
        Self::from_sets_and_twitch(&sets, &twitch_arcs, options)
    }

    pub fn from_third_party_sets(
        sets: &ThirdPartyEmoteSets,
        options: &ThirdPartyEmoteFetchOptions,
    ) -> Self {
        Self::from_sets_and_twitch(sets, &[], options)
    }

    pub fn from_sets_and_twitch(
        sets: &ThirdPartyEmoteSets,
        twitch_emotes: &[Arc<CatalogEmote>],
        options: &ThirdPartyEmoteFetchOptions,
    ) -> Self {
        let third_party_est: usize = EmoteProvider::THIRD_PARTY
            .iter()
            .filter(|&&p| options.is_provider_enabled(p))
            .filter_map(|&p| sets.for_provider(p))
            .map(|s| s.channel.len() + s.global.len())
            .sum();

        let mut third_party_by_code = HashSet::with_capacity(third_party_est);
        let mut third_party_by_id: [HashSet<EmoteById>; 3] =
            std::array::from_fn(|_| HashSet::new());
        let mut twitch_by_code = HashSet::with_capacity(twitch_emotes.len());
        let mut twitch_by_id = HashSet::with_capacity(twitch_emotes.len());
        let mut completion_candidates = Vec::with_capacity(twitch_emotes.len() + third_party_est);

        for emote in twitch_emotes {
            if emote.provider != EmoteProvider::Twitch {
                continue;
            }
            twitch_by_id.insert(EmoteById(emote.clone()));
            twitch_by_code.insert(EmoteByCode(emote.clone()));
            completion_candidates.push(emote.clone());
        }

        for provider in EmoteProvider::THIRD_PARTY {
            if !options.is_provider_enabled(provider) {
                continue;
            }
            let Some(provider_sets) = sets.for_provider(provider) else {
                continue;
            };
            let Some(slot) = third_party_slot(provider) else {
                continue;
            };
            third_party_by_id[slot]
                .reserve(provider_sets.channel.len() + provider_sets.global.len());

            for emote in provider_sets
                .channel
                .iter()
                .chain(provider_sets.global.iter())
            {
                if provider == EmoteProvider::SevenTv
                    && !options.show_unlisted_emotes
                    && !emote.listed
                {
                    continue;
                }
                third_party_by_code.insert(EmoteByCode(emote.clone()));
                if let Some(emote_slot) = third_party_slot(emote.provider) {
                    third_party_by_id[emote_slot].insert(EmoteById(emote.clone()));
                }
                completion_candidates.push(emote.clone());
            }
        }

        third_party_by_code.shrink_to_fit();
        twitch_by_code.shrink_to_fit();
        twitch_by_id.shrink_to_fit();
        for set in &mut third_party_by_id {
            set.shrink_to_fit();
        }
        completion_candidates.shrink_to_fit();

        Self {
            inner: Arc::new(EmoteCatalogInner {
                version: next_version(),
                third_party_by_code,
                twitch_by_code,
                twitch_by_id,
                third_party_by_id,
                completion_candidates,
            }),
        }
    }

    pub fn merge(catalogs: &[Self]) -> Self {
        if catalogs.is_empty() {
            return Self::empty();
        }
        if catalogs.len() == 1 {
            return catalogs[0].clone();
        }

        let mut third_party_by_code = HashSet::new();
        let mut twitch_by_code = HashSet::new();
        let mut twitch_by_id = HashSet::new();
        let mut third_party_by_id: [HashSet<EmoteById>; 3] =
            std::array::from_fn(|_| HashSet::new());
        let total_candidates: usize = catalogs
            .iter()
            .map(|c| c.inner.completion_candidates.len())
            .sum();
        let mut completion_candidates = Vec::with_capacity(total_candidates);

        for catalog in catalogs {
            for entry in &catalog.inner.third_party_by_code {
                third_party_by_code.replace(entry.clone());
            }
            for entry in &catalog.inner.twitch_by_code {
                twitch_by_code.replace(entry.clone());
            }
            for entry in &catalog.inner.twitch_by_id {
                twitch_by_id.replace(entry.clone());
            }
            for (slot, set) in catalog.inner.third_party_by_id.iter().enumerate() {
                for entry in set {
                    third_party_by_id[slot].replace(entry.clone());
                }
            }
            completion_candidates.extend(catalog.inner.completion_candidates.iter().cloned());
        }

        third_party_by_code.shrink_to_fit();
        twitch_by_code.shrink_to_fit();
        twitch_by_id.shrink_to_fit();
        for set in &mut third_party_by_id {
            set.shrink_to_fit();
        }
        completion_candidates.shrink_to_fit();

        Self {
            inner: Arc::new(EmoteCatalogInner {
                version: next_version(),
                third_party_by_code,
                twitch_by_code,
                twitch_by_id,
                third_party_by_id,
                completion_candidates,
            }),
        }
    }

    pub fn version(&self) -> u64 {
        self.inner.version
    }

    pub fn is_empty(&self) -> bool {
        self.inner.third_party_by_code.is_empty() && self.inner.twitch_by_code.is_empty()
    }

    pub fn third_party_len(&self) -> usize {
        self.inner.third_party_by_code.len()
    }

    pub fn twitch_len(&self) -> usize {
        self.inner.twitch_by_code.len()
    }

    pub fn get(&self, code: &str) -> Option<&Arc<CatalogEmote>> {
        self.inner
            .third_party_by_code
            .get(code)
            .or_else(|| self.inner.twitch_by_code.get(code))
            .map(|entry| &entry.0)
    }

    pub fn get_third_party(&self, code: &str) -> Option<&Arc<CatalogEmote>> {
        self.inner
            .third_party_by_code
            .get(code)
            .map(|entry| &entry.0)
    }

    pub fn get_twitch_by_code(&self, code: &str) -> Option<&Arc<CatalogEmote>> {
        self.inner.twitch_by_code.get(code).map(|entry| &entry.0)
    }

    pub fn get_twitch_by_id(&self, id: &str) -> Option<&Arc<CatalogEmote>> {
        self.inner.twitch_by_id.get(id).map(|entry| &entry.0)
    }

    pub fn get_third_party_by_id(
        &self,
        provider: EmoteProvider,
        id: &str,
    ) -> Option<&Arc<CatalogEmote>> {
        let slot = third_party_slot(provider)?;
        self.inner.third_party_by_id[slot]
            .get(id)
            .map(|entry| &entry.0)
    }

    pub fn completion_candidates(&self) -> &[Arc<CatalogEmote>] {
        &self.inner.completion_candidates
    }
}

#[cfg(test)]
mod tests {
    use peepochat_model::EmoteImage;
    use pretty_assertions::assert_eq;

    use super::*;

    fn catalog_emote(id: &str, code: &str, provider: EmoteProvider) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: id.to_string(),
            code: code.to_string(),
            provider,
            image: EmoteImage::single(format!("https://example.test/{id}.webp")),
            zero_width: false,
            listed: true,
            animated: None,
            owner: None,
            aliases: Vec::new(),
        })
    }

    #[test]
    fn honors_provider_priority_and_channel_before_global() {
        let sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![catalog_emote("7c", "Dup", EmoteProvider::SevenTv)],
                global: vec![
                    catalog_emote("7g-dup", "Dup", EmoteProvider::SevenTv),
                    catalog_emote("7g", "Shared", EmoteProvider::SevenTv),
                ],
            },
            bttv: ThirdPartyProviderEmotes {
                channel: vec![
                    catalog_emote("bc-shared", "Shared", EmoteProvider::Bttv),
                    catalog_emote("bc-bttv", "BttvWins", EmoteProvider::Bttv),
                ],
                global: vec![catalog_emote("bg", "BttvWins", EmoteProvider::Bttv)],
            },
            ffz: ThirdPartyProviderEmotes {
                channel: vec![catalog_emote("fc", "BttvWins", EmoteProvider::Ffz)],
                global: vec![catalog_emote("fg", "OnlyFfz", EmoteProvider::Ffz)],
            },
        };

        let catalog =
            EmoteCatalog::from_third_party_sets(&sets, &ThirdPartyEmoteFetchOptions::default());

        assert_eq!(catalog.get("Dup").unwrap().id, "7c");
        assert_eq!(catalog.get("Shared").unwrap().id, "7g");
        assert_eq!(catalog.get("BttvWins").unwrap().id, "bc-bttv");
        assert_eq!(catalog.get("OnlyFfz").unwrap().id, "fg");
    }

    #[test]
    fn honors_disabled_providers_and_unlisted_flag() {
        let mut unlisted = (*catalog_emote("7u", "Unlisted", EmoteProvider::SevenTv)).clone();
        unlisted.listed = false;

        let sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![Arc::new(unlisted)],
                global: vec![catalog_emote("7l", "Listed", EmoteProvider::SevenTv)],
            },
            bttv: ThirdPartyProviderEmotes {
                channel: vec![catalog_emote("bc", "BttvEmote", EmoteProvider::Bttv)],
                global: vec![],
            },
            ffz: ThirdPartyProviderEmotes::default(),
        };

        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: true,
            seventv_enabled: true,
            show_unlisted_emotes: false,
        };

        let catalog = EmoteCatalog::from_third_party_sets(&sets, &options);
        assert!(catalog.get("BttvEmote").is_none());
        assert!(catalog.get("Unlisted").is_none());
        assert_eq!(catalog.get("Listed").unwrap().id, "7l");
    }

    #[test]
    fn assigns_monotonic_versions_for_rebuilds() {
        let first = EmoteCatalog::empty();
        let second = EmoteCatalog::empty();
        assert!(second.version() > first.version());
        assert_eq!(first.clone().version(), first.version());
    }

    #[test]
    fn filters_third_party_sets_by_options() {
        let mut unlisted_channel =
            (*catalog_emote("7uc", "UnlistedChan", EmoteProvider::SevenTv)).clone();
        unlisted_channel.listed = false;
        let mut unlisted_global =
            (*catalog_emote("7ug", "UnlistedGlob", EmoteProvider::SevenTv)).clone();
        unlisted_global.listed = false;

        let sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![
                    Arc::new(unlisted_channel),
                    catalog_emote("7lc", "ListedChan", EmoteProvider::SevenTv),
                ],
                global: vec![
                    Arc::new(unlisted_global),
                    catalog_emote("7lg", "ListedGlob", EmoteProvider::SevenTv),
                ],
            },
            bttv: ThirdPartyProviderEmotes {
                channel: vec![catalog_emote("bc", "BttvChan", EmoteProvider::Bttv)],
                global: vec![catalog_emote("bg", "BttvGlob", EmoteProvider::Bttv)],
            },
            ffz: ThirdPartyProviderEmotes {
                channel: vec![catalog_emote("fc", "FfzChan", EmoteProvider::Ffz)],
                global: vec![catalog_emote("fg", "FfzGlob", EmoteProvider::Ffz)],
            },
        };

        let hide_unlisted_and_bttv = sets.filtered(&ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: true,
            seventv_enabled: true,
            show_unlisted_emotes: false,
        });
        assert!(hide_unlisted_and_bttv.bttv.channel.is_empty());
        assert!(hide_unlisted_and_bttv.bttv.global.is_empty());
        assert_eq!(hide_unlisted_and_bttv.ffz.channel.len(), 1);
        assert_eq!(hide_unlisted_and_bttv.ffz.global.len(), 1);
        assert_eq!(hide_unlisted_and_bttv.seventv.channel.len(), 1);
        assert_eq!(hide_unlisted_and_bttv.seventv.channel[0].id, "7lc");
        assert_eq!(hide_unlisted_and_bttv.seventv.global.len(), 1);
        assert_eq!(hide_unlisted_and_bttv.seventv.global[0].id, "7lg");

        let disable_seventv = sets.filtered(&ThirdPartyEmoteFetchOptions {
            bttv_enabled: true,
            ffz_enabled: false,
            seventv_enabled: false,
            show_unlisted_emotes: true,
        });
        assert!(disable_seventv.seventv.channel.is_empty());
        assert!(disable_seventv.seventv.global.is_empty());
        assert!(disable_seventv.ffz.channel.is_empty());
        assert!(disable_seventv.ffz.global.is_empty());
        assert_eq!(disable_seventv.bttv.channel.len(), 1);
        assert_eq!(disable_seventv.bttv.global.len(), 1);

        let all_enabled = sets.filtered(&ThirdPartyEmoteFetchOptions::default());
        assert_eq!(all_enabled, sets);
    }

    #[test]
    fn equality_checks_emote_metadata_and_merge_replaces_later_entries() {
        let e1 = catalog_emote("id-1", "PogU", EmoteProvider::SevenTv);
        let mut e1_updated = (*e1).clone();
        e1_updated.image = EmoteImage::single("https://example.test/id-1-v2.webp");
        let e1_updated = Arc::new(e1_updated);

        let opts = ThirdPartyEmoteFetchOptions::default();
        let c1 = EmoteCatalog::from_third_party_sets(
            &ThirdPartyEmoteSets {
                seventv: ThirdPartyProviderEmotes {
                    channel: vec![e1.clone()],
                    global: vec![],
                },
                ..Default::default()
            },
            &opts,
        );
        let c2 = EmoteCatalog::from_third_party_sets(
            &ThirdPartyEmoteSets {
                seventv: ThirdPartyProviderEmotes {
                    channel: vec![e1_updated.clone()],
                    global: vec![],
                },
                ..Default::default()
            },
            &opts,
        );

        assert_ne!(c1, c2);
        assert_eq!(
            c1.get_third_party_by_id(EmoteProvider::SevenTv, "id-1")
                .map(|e| &*e.image.url_1x),
            Some("https://example.test/id-1.webp")
        );
        assert!(
            c1.get_third_party_by_id(EmoteProvider::Twitch, "id-1")
                .is_none()
        );

        let merged = EmoteCatalog::merge(&[c1, c2.clone()]);
        assert_eq!(merged, c2);
        assert_eq!(
            &*merged.get("PogU").unwrap().image.url_1x,
            "https://example.test/id-1-v2.webp"
        );
    }
}
