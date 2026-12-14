use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use peepochat_model::{CheermoteMeta, Emote, EmoteImage, EmoteProvider};
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermotesResponse {
    #[serde(default)]
    pub data: Vec<HelixCheermote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermote {
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub tiers: Vec<HelixCheermoteTier>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteTier {
    #[serde(default)]
    pub min_bits: u64,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub images: HelixCheermoteImages,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteImages {
    #[serde(default)]
    pub dark: Option<HelixCheermoteThemeImages>,
    #[serde(default)]
    pub light: Option<HelixCheermoteThemeImages>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelixCheermoteThemeImages {
    #[serde(default)]
    pub animated: BTreeMap<String, String>,
    #[serde(default, rename = "static")]
    pub static_images: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheermoteTier {
    pub min_bits: u64,
    pub id: String,
    pub color: String,
    pub animated_url: String,
    pub static_url: String,
    pub animated_image: Option<EmoteImage>,
    pub static_image: EmoteImage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheermoteSet {
    pub prefix: String,
    pub tiers: Vec<CheermoteTier>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheermoteMatch {
    pub prefix: String,
    pub amount: u64,
    pub tier: CheermoteTier,
    pub animated_url: String,
    pub static_url: String,
    pub color: String,
}

impl CheermoteMatch {
    pub fn preferred_image(&self) -> EmoteImage {
        self.tier
            .animated_image
            .clone()
            .unwrap_or_else(|| self.tier.static_image.clone())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheermoteCatalog {
    sets: Vec<CheermoteSet>,
}

static DEFAULT_CATALOG: LazyLock<CheermoteCatalog> = LazyLock::new(build_fallback_cheer_catalog);
static NON_WHITESPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\S+").expect("valid non-whitespace regex"));

impl CheermoteCatalog {
    pub fn default_catalog() -> &'static Self {
        &DEFAULT_CATALOG
    }

    pub fn from_helix(data: &[HelixCheermote]) -> Self {
        let mut sets = Vec::new();

        for entry in data {
            let prefix = entry.prefix.trim();
            if prefix.is_empty() {
                continue;
            }

            let mut tiers: Vec<CheermoteTier> = entry.tiers.iter().filter_map(build_tier).collect();
            tiers.sort_by_key(|tier| std::cmp::Reverse(tier.min_bits));

            if tiers.is_empty() {
                continue;
            }

            sets.push(CheermoteSet {
                prefix: prefix.to_string(),
                tiers,
            });
        }

        sets.sort_by_key(|set| std::cmp::Reverse(set.prefix.chars().count()));

        Self { sets }
    }

    pub fn from_helix_or_default(data: &[HelixCheermote]) -> Self {
        let catalog = Self::from_helix(data);
        if catalog.sets.is_empty() {
            Self::default_catalog().clone()
        } else {
            catalog
        }
    }

    pub fn sets(&self) -> &[CheermoteSet] {
        &self.sets
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    pub fn match_code(&self, code: &str) -> Option<CheermoteMatch> {
        if code.is_empty() {
            return None;
        }

        for set in &self.sets {
            let Some(amount_part) = strip_prefix_case_insensitive(code, &set.prefix) else {
                continue;
            };

            if amount_part.is_empty() || !is_positive_amount_digits(amount_part) {
                continue;
            }

            let Ok(amount) = amount_part.parse::<u64>() else {
                continue;
            };
            if amount == 0 {
                continue;
            }

            let tier = resolve_cheermote_tier(&set.tiers, amount)?;
            return Some(CheermoteMatch {
                prefix: set.prefix.clone(),
                amount,
                tier: tier.clone(),
                animated_url: tier.animated_url.clone(),
                static_url: tier.static_url.clone(),
                color: tier.color.clone(),
            });
        }

        None
    }
}

fn pick_cheermote_image(map: &BTreeMap<String, String>) -> Option<(String, EmoteImage)> {
    let url_1x = map
        .get("1")
        .filter(|value| !value.is_empty())
        .or_else(|| map.values().find(|value| !value.is_empty()))?
        .clone();

    let url_2x = map.get("2").filter(|value| !value.is_empty()).cloned();
    let url_4x = map.get("4").filter(|value| !value.is_empty()).cloned();

    let image = EmoteImage {
        url_1x: url_1x.clone().into(),
        url_2x: url_2x.map(Into::into),
        url_4x: url_4x.map(Into::into),
        size_1x: None,
    };

    Some((url_1x, image))
}

fn build_tier(tier: &HelixCheermoteTier) -> Option<CheermoteTier> {
    let dark = tier.images.dark.as_ref()?;
    let animated = pick_cheermote_image(&dark.animated);
    let static_picked = pick_cheermote_image(&dark.static_images);

    if animated.is_none() && static_picked.is_none() {
        return None;
    }

    let (animated_url, animated_image) = match animated {
        Some((url, image)) => (url, Some(image)),
        None => (String::new(), None),
    };

    let (static_url, static_image) = match static_picked {
        Some((url, image)) => (url, image),
        None => (
            animated_url.clone(),
            animated_image
                .clone()
                .unwrap_or_else(|| EmoteImage::single(animated_url.clone())),
        ),
    };

    Some(CheermoteTier {
        min_bits: tier.min_bits,
        id: tier.id.clone(),
        color: tier.color.clone(),
        animated_url,
        static_url,
        animated_image,
        static_image,
    })
}

fn strip_prefix_case_insensitive<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_ascii() {
        if text.len() <= prefix.len() || !text.is_char_boundary(prefix.len()) {
            return None;
        }
        if text[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return Some(&text[prefix.len()..]);
        }
        return None;
    }

    let mut text_chars = text.char_indices();
    for prefix_ch in prefix.chars() {
        let (_, text_ch) = text_chars.next()?;
        if !text_ch.to_lowercase().eq(prefix_ch.to_lowercase()) {
            return None;
        }
    }

    let (next_idx, _) = text_chars.next()?;
    Some(&text[next_idx..])
}

fn is_positive_amount_digits(input: &str) -> bool {
    let mut bytes = input.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !matches!(first, b'1'..=b'9') {
        return false;
    }
    bytes.all(|byte| byte.is_ascii_digit())
}

fn resolve_cheermote_tier(tiers: &[CheermoteTier], amount: u64) -> Option<&CheermoteTier> {
    for tier in tiers {
        if amount >= tier.min_bits {
            return Some(tier);
        }
    }
    tiers.last()
}

fn fallback_tier(min_bits: u64, id: &str, color: &str) -> CheermoteTier {
    let animated_url =
        format!("https://d3aqoihi2n8ty8.cloudfront.net/actions/cheer/dark/animated/{id}/1.gif");
    let static_url =
        format!("https://d3aqoihi2n8ty8.cloudfront.net/actions/cheer/dark/static/{id}/1.png");

    CheermoteTier {
        min_bits,
        id: id.to_string(),
        color: color.to_string(),
        animated_image: Some(EmoteImage::single(animated_url.clone())),
        static_image: EmoteImage::single(static_url.clone()),
        animated_url,
        static_url,
    }
}

fn build_fallback_cheer_catalog() -> CheermoteCatalog {
    let tiers = vec![
        fallback_tier(100_000, "100000", "#f43021"),
        fallback_tier(10_000, "10000", "#f43021"),
        fallback_tier(5_000, "5000", "#2ecc71"),
        fallback_tier(1_000, "1000", "#0099fe"),
        fallback_tier(500, "500", "#1db2a5"),
        fallback_tier(100, "100", "#9c3ee8"),
        fallback_tier(1, "1", "#979797"),
    ];

    CheermoteCatalog {
        sets: vec![CheermoteSet {
            prefix: "Cheer".to_string(),
            tiers,
        }],
    }
}

struct CheermoteSpan {
    range: Range<usize>,
    code: String,
    matched: CheermoteMatch,
}

fn find_cheermote_spans(text: &str, catalog: &CheermoteCatalog) -> Vec<CheermoteSpan> {
    let mut spans = Vec::new();
    for token_match in NON_WHITESPACE_RE.find_iter(text) {
        let code = token_match.as_str();
        let Some(matched) = catalog.match_code(code) else {
            continue;
        };
        spans.push(CheermoteSpan {
            range: token_match.start()..token_match.end(),
            code: code.to_string(),
            matched,
        });
    }
    spans
}

fn has_range_overlap(occupied: &[Range<usize>], candidate: &Range<usize>) -> bool {
    occupied
        .iter()
        .any(|range| candidate.start < range.end && range.start < candidate.end)
}

fn cheermote_to_emote(emote: &Emote, matched: &CheermoteMatch) -> Emote {
    Emote {
        id: matched.tier.id.clone(),
        code: emote.code.clone(),
        provider: EmoteProvider::Twitch,
        image: matched.preferred_image(),
        range: emote.range.clone(),
        cheermote: Some(Box::new(CheermoteMeta {
            prefix: matched.prefix.clone(),
            amount: matched.amount,
            color: matched.color.clone(),
        })),
        overlays: emote.overlays.clone(),
    }
}

fn create_cheermote_emote(matched: &CheermoteMatch, range: Range<usize>, code: String) -> Emote {
    Emote {
        id: matched.tier.id.clone(),
        code,
        provider: EmoteProvider::Twitch,
        image: matched.preferred_image(),
        range,
        cheermote: Some(Box::new(CheermoteMeta {
            prefix: matched.prefix.clone(),
            amount: matched.amount,
            color: matched.color.clone(),
        })),
        overlays: Vec::new(),
    }
}

pub fn hydrate_cheermotes(
    text: &str,
    existing_emotes: &[Emote],
    bits: Option<u64>,
    catalog: &CheermoteCatalog,
) -> Vec<Emote> {
    if bits.unwrap_or(0) == 0 {
        return existing_emotes.to_vec();
    }

    let active_catalog = if catalog.is_empty() {
        CheermoteCatalog::default_catalog()
    } else {
        catalog
    };

    let cheer_spans = find_cheermote_spans(text, active_catalog);
    if cheer_spans.is_empty() {
        return existing_emotes.to_vec();
    }

    let cheer_ranges: Vec<Range<usize>> = cheer_spans.iter().map(|s| s.range.clone()).collect();
    let mut result = Vec::with_capacity(existing_emotes.len() + cheer_spans.len());
    let mut covered_cheer_keys: HashSet<(usize, usize)> = HashSet::new();

    for emote in existing_emotes {
        if let Some(exact_span) = cheer_spans.iter().find(|span| span.range == emote.range) {
            result.push(cheermote_to_emote(emote, &exact_span.matched));
            covered_cheer_keys.insert((exact_span.range.start, exact_span.range.end));
            continue;
        }

        if has_range_overlap(&cheer_ranges, &emote.range) {
            continue;
        }

        result.push(emote.clone());
    }

    for span in cheer_spans {
        let key = (span.range.start, span.range.end);
        if covered_cheer_keys.contains(&key) {
            continue;
        }
        result.push(create_cheermote_emote(&span.matched, span.range, span.code));
        covered_cheer_keys.insert(key);
    }

    result.sort_by_key(|emote| emote.range.start);
    result
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn twitch_emote(text: &str, code: &str, id: &str) -> Emote {
        let start = text.find(code).expect("code present");
        Emote {
            id: id.to_string(),
            code: code.to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single(format!("https://emote/{id}")),
            range: start..(start + code.len()),
            cheermote: None,
            overlays: Vec::new(),
        }
    }

    fn helix_tier(
        min_bits: u64,
        animated: Option<&[(&str, &str)]>,
        static_images: Option<&[(&str, &str)]>,
    ) -> HelixCheermoteTier {
        let dark = if animated.is_some() || static_images.is_some() {
            Some(HelixCheermoteThemeImages {
                animated: animated
                    .unwrap_or(&[])
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
                static_images: static_images
                    .unwrap_or(&[])
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
            })
        } else {
            None
        };

        HelixCheermoteTier {
            min_bits,
            id: min_bits.to_string(),
            color: format!("#{min_bits:06}"),
            images: HelixCheermoteImages { dark, light: None },
        }
    }

    #[test]
    fn default_catalog_matches_case_insensitively_and_picks_highest_tier() {
        let catalog = CheermoteCatalog::default_catalog();
        assert_eq!(catalog.match_code("Cheer1").unwrap().tier.id, "1");
        assert_eq!(catalog.match_code("cheer99").unwrap().tier.id, "1");
        assert_eq!(catalog.match_code("CHEER100").unwrap().tier.id, "100");
        assert_eq!(catalog.match_code("Cheer4999").unwrap().tier.id, "1000");
        assert_eq!(catalog.match_code("Cheer250000").unwrap().tier.id, "100000");
    }

    #[test]
    fn default_catalog_exposes_amount_canonical_prefix_and_assets() {
        let matched = CheermoteCatalog::default_catalog()
            .match_code("cheer500")
            .unwrap();
        assert_eq!(matched.prefix, "Cheer");
        assert_eq!(matched.amount, 500);
        assert_eq!(matched.color, "#1db2a5");
        assert!(matched.animated_url.contains("/animated/500/"));
        assert!(matched.static_url.contains("/static/500/"));
    }

    #[test]
    fn default_catalog_rejects_invalid_amounts() {
        let catalog = CheermoteCatalog::default_catalog();
        for code in [
            "",
            "Cheer",
            "Cheer0",
            "Cheer01",
            "Cheer-5",
            "Cheer1.5",
            "Cheer100!",
            "Cheer 100",
            "Cheerful100",
            "Bleep100",
            "😀Cheer100",
        ] {
            assert!(
                catalog.match_code(code).is_none(),
                "expected None for {code}"
            );
        }
    }

    #[test]
    fn hydrate_cheermotes_unchanged_without_bits_or_cheers() {
        let catalog = CheermoteCatalog::default_catalog();
        assert_eq!(hydrate_cheermotes("Cheer100", &[], None, catalog), vec![]);
        assert_eq!(
            hydrate_cheermotes("Cheer100", &[], Some(0), catalog),
            vec![]
        );
        assert_eq!(
            hydrate_cheermotes("nice stream", &[], Some(100), catalog),
            vec![]
        );
    }

    #[test]
    fn hydrate_cheermotes_inserts_in_position_order_with_multibyte_utf8() {
        let text = "😀 Cheer100 gg Kappa cheer1";
        let kappa = twitch_emote(text, "Kappa", "25");
        let kappa_range = kappa.range.clone();
        let cheer100_start = text.find("Cheer100").unwrap();
        let cheer1_start = text.find("cheer1").unwrap();

        let result = hydrate_cheermotes(
            text,
            &[kappa],
            Some(101),
            CheermoteCatalog::default_catalog(),
        );

        assert_eq!(result.len(), 3);
        assert_eq!(result[0].id, "100");
        assert_eq!(result[0].code, "Cheer100");
        assert_eq!(result[0].range, cheer100_start..(cheer100_start + 8));
        assert_eq!(
            result[0].cheermote.as_deref(),
            Some(&CheermoteMeta {
                prefix: "Cheer".to_string(),
                amount: 100,
                color: "#9c3ee8".to_string(),
            })
        );
        assert_eq!(&text[result[0].range.clone()], "Cheer100");

        assert_eq!(result[1].id, "25");
        assert_eq!(result[1].code, "Kappa");
        assert_eq!(result[1].range, kappa_range);
        assert_eq!(result[1].cheermote, None);

        assert_eq!(result[2].id, "1");
        assert_eq!(result[2].code, "cheer1");
        assert_eq!(result[2].range, cheer1_start..(cheer1_start + 6));
        assert_eq!(
            result[2].cheermote.as_deref(),
            Some(&CheermoteMeta {
                prefix: "Cheer".to_string(),
                amount: 1,
                color: "#979797".to_string(),
            })
        );
    }

    #[test]
    fn hydrate_cheermotes_converts_exact_overlap_and_drops_partial_overlap() {
        let text = "Cheer100 Cheer5000";
        let mut exact = twitch_emote(text, "Cheer100", "7tv-1");
        exact.provider = EmoteProvider::SevenTv;
        let partial = Emote {
            id: "partial".to_string(),
            code: "Cheer".to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single("https://emote/partial"),
            range: 9..14,
            cheermote: None,
            overlays: Vec::new(),
        };

        let result = hydrate_cheermotes(
            text,
            &[exact, partial],
            Some(5100),
            CheermoteCatalog::default_catalog(),
        );

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].id, "100");
        assert_eq!(result[0].code, "Cheer100");
        assert_eq!(result[0].provider, EmoteProvider::Twitch);
        assert!(result[0].image.url_1x.contains("/animated/100/"));
        assert_eq!(result[0].cheermote.as_ref().unwrap().amount, 100);

        assert_eq!(result[1].id, "5000");
        assert_eq!(result[1].code, "Cheer5000");
        assert_eq!(result[1].range, 9..18);
    }

    #[test]
    fn hydrate_cheermotes_falls_back_to_default_when_catalog_empty() {
        let empty = CheermoteCatalog::default();
        let result = hydrate_cheermotes("Cheer100", &[], Some(100), &empty);
        assert_eq!(
            result.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["100"]
        );
    }

    #[test]
    fn builds_catalog_from_helix_json_with_unsorted_tiers() {
        let json = r##"{
            "data": [
                {
                    "prefix": "Corgo",
                    "tiers": [
                        {
                            "min_bits": 1,
                            "id": "1",
                            "color": "#000001",
                            "images": { "dark": { "animated": { "1": "corgo-a-1" }, "static": { "1": "corgo-s-1" } } }
                        },
                        {
                            "min_bits": 1000,
                            "id": "1000",
                            "color": "#001000",
                            "images": { "dark": { "animated": { "1": "corgo-a-1000" } } }
                        },
                        {
                            "min_bits": 100,
                            "id": "100",
                            "color": "#000100",
                            "images": { "dark": { "static": { "2": "corgo-s-100" } } }
                        },
                        {
                            "min_bits": 10000,
                            "id": "10000",
                            "color": "#010000",
                            "images": {}
                        }
                    ]
                },
                {
                    "prefix": "  ",
                    "tiers": [
                        { "min_bits": 1, "id": "1", "color": "#000", "images": { "dark": { "animated": { "1": "x" } } } }
                    ]
                },
                {
                    "prefix": "Empty",
                    "tiers": [
                        { "min_bits": 1, "id": "1", "color": "#000", "images": {} }
                    ]
                }
            ]
        }"##;

        let parsed: HelixCheermotesResponse = serde_json::from_str(json).unwrap();
        let catalog = CheermoteCatalog::from_helix(&parsed.data);

        assert_eq!(
            catalog
                .sets()
                .iter()
                .map(|s| s.prefix.as_str())
                .collect::<Vec<_>>(),
            vec!["Corgo"]
        );
        assert_eq!(
            catalog.sets()[0]
                .tiers
                .iter()
                .map(|t| t.min_bits)
                .collect::<Vec<_>>(),
            vec![1000, 100, 1]
        );
        assert_eq!(catalog.match_code("corgo50").unwrap().tier.id, "1");
        assert_eq!(catalog.match_code("Corgo999").unwrap().tier.id, "100");
        assert_eq!(catalog.match_code("Corgo20000").unwrap().tier.id, "1000");
        assert!(catalog.match_code("Cheer100").is_none());

        let thousand = &catalog.sets()[0].tiers[0];
        assert_eq!(thousand.static_url, "corgo-a-1000");
        let hundred = &catalog.sets()[0].tiers[1];
        assert_eq!(hundred.animated_url, "");
        assert_eq!(hundred.static_url, "corgo-s-100");
    }

    #[test]
    fn prefers_longer_prefix_when_both_could_match() {
        let data = vec![
            HelixCheermote {
                prefix: "Party".to_string(),
                tiers: vec![helix_tier(1, Some(&[("1", "short")]), None)],
            },
            HelixCheermote {
                prefix: "Party1".to_string(),
                tiers: vec![helix_tier(1, Some(&[("1", "long")]), None)],
            },
        ];

        let catalog = CheermoteCatalog::from_helix(&data);
        let matched = catalog.match_code("Party1100").unwrap();
        assert_eq!(matched.prefix, "Party1");
        assert_eq!(matched.amount, 100);
    }

    #[test]
    fn from_helix_or_default_falls_back_when_no_usable_sets() {
        let catalog = CheermoteCatalog::from_helix_or_default(&[]);
        assert_eq!(&catalog, CheermoteCatalog::default_catalog());
    }
}
