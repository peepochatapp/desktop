use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use peepochat_model::{CatalogEmote, ChatMessage, Emote, EmoteProvider, SystemMessage};

use crate::catalog::EmoteCatalog;
use crate::cheermotes::{CheermoteCatalog, hydrate_cheermotes};

pub(crate) struct NonWhitespaceSpans<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> NonWhitespaceSpans<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
        }
    }
}

#[inline]
fn is_ascii_ws(byte: u8) -> bool {
    matches!(byte, 0x09..=0x0d | 0x20)
}

impl<'a> Iterator for NonWhitespaceSpans<'a> {
    type Item = (usize, usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let len = self.bytes.len();
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b < 0x80 {
                if !is_ascii_ws(b) {
                    break;
                }
                self.pos += 1;
            } else {
                let ch = self.text[self.pos..].chars().next()?;
                if !ch.is_whitespace() {
                    break;
                }
                self.pos += ch.len_utf8();
            }
        }

        if self.pos >= len {
            return None;
        }

        let start = self.pos;
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b < 0x80 {
                if is_ascii_ws(b) {
                    break;
                }
                self.pos += 1;
            } else {
                let ch = self.text[self.pos..].chars().next()?;
                if ch.is_whitespace() {
                    break;
                }
                self.pos += ch.len_utf8();
            }
        }

        let end = self.pos;
        Some((start, end, &self.text[start..end]))
    }
}

#[derive(Debug, Clone)]
pub struct HydrateOptions<'a> {
    pub zero_width_enabled: bool,
    pub bits: Option<u64>,
    pub reserved_ranges: &'a [Range<usize>],
    pub cheermotes: Option<&'a CheermoteCatalog>,
}

impl Default for HydrateOptions<'_> {
    fn default() -> Self {
        Self {
            zero_width_enabled: true,
            bits: None,
            reserved_ranges: &[],
            cheermotes: None,
        }
    }
}

pub fn hydrate_message_emotes(
    text: &str,
    twitch_emotes: &[Emote],
    catalog: &EmoteCatalog,
    options: &HydrateOptions<'_>,
) -> Vec<Emote> {
    let cheermote_catalog = options
        .cheermotes
        .unwrap_or_else(|| CheermoteCatalog::default_catalog());

    let mut emotes = hydrate_cheermotes(text, twitch_emotes, options.bits, cheermote_catalog);
    upgrade_twitch_emote_images(&mut emotes, catalog);

    if catalog.third_party_len() > 0 {
        emotes = merge_emotes_from_lookup(
            text,
            emotes,
            |code| catalog.get_third_party(code),
            options.reserved_ranges,
            options.zero_width_enabled,
        );
    }

    if catalog.twitch_len() > 0 {
        emotes = merge_emotes_from_lookup(
            text,
            emotes,
            |code| {
                catalog
                    .get_twitch_by_code(code)
                    .filter(|entry| entry.provider == EmoteProvider::Twitch)
            },
            options.reserved_ranges,
            options.zero_width_enabled,
        );
    }

    emotes.shrink_to_fit();
    emotes
}

pub fn hydrate_chat_message(
    message: &mut ChatMessage,
    catalog: &EmoteCatalog,
    options: &HydrateOptions<'_>,
) -> bool {
    let owned_reserved: Vec<Range<usize>>;
    let reserved_ranges: &[Range<usize>] = if message.gifs.is_empty() {
        options.reserved_ranges
    } else {
        let mut combined = Vec::with_capacity(message.gifs.len() + options.reserved_ranges.len());
        combined.extend(message.gifs.iter().map(|gif| gif.range.clone()));
        combined.extend(options.reserved_ranges.iter().cloned());
        owned_reserved = combined;
        &owned_reserved
    };

    let effective = HydrateOptions {
        zero_width_enabled: options.zero_width_enabled,
        bits: message.bits.or(options.bits),
        reserved_ranges,
        cheermotes: options.cheermotes,
    };

    let hydrated = hydrate_message_emotes(&message.text, &message.emotes, catalog, &effective);
    if hydrated == message.emotes {
        return false;
    }

    message.emotes = hydrated;
    true
}

pub fn hydrate_system_message_details(
    message: &mut SystemMessage,
    catalog: &EmoteCatalog,
    options: &HydrateOptions<'_>,
) -> bool {
    let Some(details) = message.details.as_deref() else {
        return false;
    };
    if details.is_empty() {
        return false;
    }

    let effective = HydrateOptions {
        zero_width_enabled: options.zero_width_enabled,
        bits: None,
        reserved_ranges: options.reserved_ranges,
        cheermotes: options.cheermotes,
    };

    let hydrated = hydrate_message_emotes(details, &message.details_emotes, catalog, &effective);
    if hydrated == message.details_emotes {
        return false;
    }

    message.details_emotes = hydrated;
    true
}

fn upgrade_twitch_emote_images(emotes: &mut [Emote], catalog: &EmoteCatalog) {
    if emotes.is_empty() || catalog.twitch_len() == 0 {
        return;
    }

    for emote in emotes.iter_mut() {
        if emote.provider != EmoteProvider::Twitch || emote.cheermote.is_some() {
            continue;
        }

        let from_catalog = catalog
            .get_twitch_by_id(&emote.id)
            .or_else(|| catalog.get_twitch_by_code(&emote.code));

        if let Some(entry) = from_catalog
            && entry.provider == EmoteProvider::Twitch
            && entry.image != emote.image
        {
            emote.image = entry.image.clone();
        }
    }
}

fn merge_emotes_from_lookup<'a, F>(
    text: &str,
    existing: Vec<Emote>,
    lookup: F,
    reserved_ranges: &[Range<usize>],
    zero_width_enabled: bool,
) -> Vec<Emote>
where
    F: Fn(&str) -> Option<&'a Arc<CatalogEmote>>,
{
    if existing.is_empty() && reserved_ranges.is_empty() {
        let mut result: Vec<Emote> = Vec::new();
        let mut last_emote_index: Option<usize> = None;

        for (start, end, code) in NonWhitespaceSpans::new(text) {
            let Some(entry) = lookup(code) else {
                last_emote_index = None;
                continue;
            };

            let is_zero_width = entry.provider == EmoteProvider::SevenTv && entry.zero_width;
            if is_zero_width
                && zero_width_enabled
                && let Some(target_idx) = last_emote_index
            {
                result[target_idx].overlays.push(entry.to_emote(start..end));
                continue;
            }

            let new_index = result.len();
            result.push(entry.to_emote(start..end));
            last_emote_index = Some(new_index);
        }

        return result;
    }

    let mut existing_by_range: HashMap<(usize, usize), usize> =
        HashMap::with_capacity(existing.len());
    let mut all_ranges: Vec<Range<usize>> =
        Vec::with_capacity(existing.len() + reserved_ranges.len());

    for (index, emote) in existing.iter().enumerate() {
        existing_by_range.insert((emote.range.start, emote.range.end), index);
        all_ranges.push(emote.range.clone());
        for overlay in &emote.overlays {
            existing_by_range.insert((overlay.range.start, overlay.range.end), index);
            all_ranges.push(overlay.range.clone());
        }
    }
    all_ranges.extend(reserved_ranges.iter().cloned());

    let occupied = normalize_ranges(all_ranges);
    let mut result = existing;
    let mut occupied_index = 0;
    let mut last_emote_index: Option<usize> = None;
    let mut changed = false;

    for (start, end, code) in NonWhitespaceSpans::new(text) {
        if let Some(&existing_idx) = existing_by_range.get(&(start, end)) {
            last_emote_index = Some(existing_idx);
            continue;
        }

        while occupied_index < occupied.len() && occupied[occupied_index].end <= start {
            occupied_index += 1;
        }
        if occupied_index < occupied.len() && occupied[occupied_index].start < end {
            last_emote_index = None;
            continue;
        }

        let Some(entry) = lookup(code) else {
            last_emote_index = None;
            continue;
        };

        let is_zero_width = entry.provider == EmoteProvider::SevenTv && entry.zero_width;
        if is_zero_width
            && zero_width_enabled
            && let Some(target_idx) = last_emote_index
        {
            result[target_idx].overlays.push(entry.to_emote(start..end));
            existing_by_range.insert((start, end), target_idx);
            changed = true;
            continue;
        }

        let new_index = result.len();
        result.push(entry.to_emote(start..end));
        existing_by_range.insert((start, end), new_index);
        last_emote_index = Some(new_index);
        changed = true;
    }

    if changed {
        result.sort_by_key(|emote| emote.range.start);
    }

    result
}

fn normalize_ranges(ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut sorted: Vec<Range<usize>> = ranges
        .into_iter()
        .filter(|range| range.start < range.end)
        .collect();
    sorted.sort_by_key(|range| range.start);

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(sorted.len());
    for range in sorted {
        if let Some(current) = merged.last_mut()
            && range.start <= current.end
        {
            current.end = current.end.max(range.end);
            continue;
        }
        merged.push(range);
    }

    merged
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use peepochat_model::{
        ChatGif, EmoteImage, MessageFlags, SystemEventKind, SystemLevel, SystemMessage,
    };
    use pretty_assertions::assert_eq;

    use crate::catalog::{ThirdPartyEmoteSets, ThirdPartyProviderEmotes};
    use crate::providers::ThirdPartyEmoteFetchOptions;

    use super::*;

    fn make_catalog_emote(
        id: &str,
        code: &str,
        provider: EmoteProvider,
        zero_width: bool,
    ) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: id.to_string(),
            code: code.to_string(),
            provider,
            image: EmoteImage::single(format!("https://cdn.example/{id}/1x.webp")),
            zero_width,
            listed: true,
            animated: None,
            owner: None,
            aliases: Vec::new(),
        })
    }

    #[test]
    fn zero_width_overlays_attach_and_are_idempotent_on_repeated_hydration() {
        let base = make_catalog_emote("base-1", "PeepoHappy", EmoteProvider::SevenTv, false);
        let overlay1 = make_catalog_emote("zw-1", "cvHazmat", EmoteProvider::SevenTv, true);
        let overlay2 = make_catalog_emote("zw-2", "RainTime", EmoteProvider::SevenTv, true);

        let sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![base, overlay1, overlay2],
                global: vec![],
            },
            bttv: ThirdPartyProviderEmotes::default(),
            ffz: ThirdPartyProviderEmotes::default(),
        };
        let catalog =
            EmoteCatalog::from_third_party_sets(&sets, &ThirdPartyEmoteFetchOptions::default());

        let text = "PeepoHappy cvHazmat RainTime";
        let options = HydrateOptions {
            zero_width_enabled: true,
            ..Default::default()
        };

        let first = hydrate_message_emotes(text, &[], &catalog, &options);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].code, "PeepoHappy");
        assert_eq!(
            first[0]
                .overlays
                .iter()
                .map(|o| o.code.as_str())
                .collect::<Vec<_>>(),
            vec!["cvHazmat", "RainTime"]
        );

        let second = hydrate_message_emotes(text, &first, &catalog, &options);
        assert_eq!(second, first);
    }

    #[test]
    fn zero_width_disabled_renders_zero_width_emotes_standalone() {
        let base = make_catalog_emote("base-1", "PeepoHappy", EmoteProvider::SevenTv, false);
        let overlay = make_catalog_emote("zw-1", "cvHazmat", EmoteProvider::SevenTv, true);
        let sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![base, overlay],
                global: vec![],
            },
            ..Default::default()
        };
        let catalog =
            EmoteCatalog::from_third_party_sets(&sets, &ThirdPartyEmoteFetchOptions::default());

        let options = HydrateOptions {
            zero_width_enabled: false,
            ..Default::default()
        };
        let result = hydrate_message_emotes("PeepoHappy cvHazmat", &[], &catalog, &options);
        assert_eq!(result.len(), 2);
        assert!(result[0].overlays.is_empty());
        assert_eq!(result[1].code, "cvHazmat");
    }

    #[test]
    fn upgrades_twitch_emote_images_and_respects_reserved_gif_ranges() {
        let mut upgraded =
            (*make_catalog_emote("25", "Kappa", EmoteProvider::Twitch, false)).clone();
        upgraded.image = EmoteImage {
            url_1x: "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/1.0".into(),
            url_2x: Some("https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/2.0".into()),
            url_4x: Some("https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/3.0".into()),
            size_1x: None,
        };

        let catalog = EmoteCatalog::from_sets_and_twitch(
            &ThirdPartyEmoteSets {
                seventv: ThirdPartyProviderEmotes {
                    channel: vec![make_catalog_emote(
                        "s1",
                        "gifcode",
                        EmoteProvider::SevenTv,
                        false,
                    )],
                    global: vec![],
                },
                ..Default::default()
            },
            &[Arc::new(upgraded.clone())],
            &ThirdPartyEmoteFetchOptions::default(),
        );

        let text = "Kappa gifcode";
        let irc_kappa = Emote {
            id: "25".to_string(),
            code: "Kappa".to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single("https://old.example/25"),
            range: 0..5,
            cheermote: None,
            overlays: Vec::new(),
        };

        let mut msg = ChatMessage {
            id: "m1".to_string(),
            channel: "forsen".into(),
            room_id: Some("1".into()),
            source_room_id: None,
            user_id: None,
            user_name: "u".to_string(),
            display_name: "U".to_string(),
            text: text.to_string(),
            color: None,
            received_at: Utc::now(),
            badges: vec![],
            badge_info: vec![],
            emotes: vec![irc_kappa],
            gifs: vec![ChatGif {
                id: "g1".to_string(),
                url: "https://gif.example/g1.gif".to_string(),
                range: 6..13,
            }],
            reply: None,
            bits: None,
            deleted_at: None,
            flags: MessageFlags::default(),
        };

        assert!(hydrate_chat_message(
            &mut msg,
            &catalog,
            &HydrateOptions::default()
        ));
        assert_eq!(msg.emotes.len(), 1);
        assert_eq!(msg.emotes[0].image, upgraded.image);
        assert!(!hydrate_chat_message(
            &mut msg,
            &catalog,
            &HydrateOptions::default()
        ));
    }

    #[test]
    fn hydrates_system_message_details_emotes() {
        let catalog = EmoteCatalog::from_third_party_sets(
            &ThirdPartyEmoteSets {
                seventv: ThirdPartyProviderEmotes {
                    channel: vec![make_catalog_emote(
                        "e1",
                        "PogU",
                        EmoteProvider::SevenTv,
                        false,
                    )],
                    global: vec![],
                },
                ..Default::default()
            },
            &ThirdPartyEmoteFetchOptions::default(),
        );

        let mut sys = SystemMessage {
            id: "s1".to_string(),
            channel: Some("forsen".to_string()),
            room_id: Some("1".to_string()),
            text: "subbed".to_string(),
            headline: "subbed".to_string(),
            details: Some("thanks PogU".to_string()),
            details_emotes: vec![],
            received_at: Utc::now(),
            event: SystemEventKind::Subscription,
            level: SystemLevel::Info,
            accent_color: None,
            msg_id: None,
            ban_duration_seconds: None,
            actor: None,
            target: None,
            badges: vec![],
            mod_action_kind: None,
            viewer_count: None,
            cumulative_months: None,
            streak_months: None,
            gift_count: None,
            sub_plan: None,
            announcement_theme: None,
        };

        assert!(hydrate_system_message_details(
            &mut sys,
            &catalog,
            &HydrateOptions::default()
        ));
        assert_eq!(sys.details_emotes.len(), 1);
        assert_eq!(sys.details_emotes[0].code, "PogU");
        assert_eq!(sys.details_emotes[0].range, 7..11);
        assert!(!hydrate_system_message_details(
            &mut sys,
            &catalog,
            &HydrateOptions::default()
        ));
    }

    #[test]
    fn combines_cheermotes_third_party_and_twitch_catalog_hydration() {
        let twitch_emote = make_catalog_emote("25", "Kappa", EmoteProvider::Twitch, false);
        let seven_emote = make_catalog_emote("s1", "PogU", EmoteProvider::SevenTv, false);
        let catalog = EmoteCatalog::from_sets_and_twitch(
            &ThirdPartyEmoteSets {
                seventv: ThirdPartyProviderEmotes {
                    channel: vec![seven_emote],
                    global: vec![],
                },
                ..Default::default()
            },
            &[twitch_emote],
            &ThirdPartyEmoteFetchOptions::default(),
        );

        let options = HydrateOptions {
            bits: Some(100),
            ..Default::default()
        };
        let result = hydrate_message_emotes("Cheer100 PogU Kappa", &[], &catalog, &options);
        assert_eq!(
            result.iter().map(|e| e.code.as_str()).collect::<Vec<_>>(),
            vec!["Cheer100", "PogU", "Kappa"]
        );
        assert!(result[0].cheermote.is_some());
        assert_eq!(result[1].provider, EmoteProvider::SevenTv);
        assert_eq!(result[2].provider, EmoteProvider::Twitch);
    }

    #[test]
    fn non_whitespace_spans_match_regex_on_ascii_and_unicode() {
        let re = regex::Regex::new(r"\S+").unwrap();
        let mut all_ascii = String::new();
        for b in 0u8..128 {
            all_ascii.push(b as char);
            all_ascii.push('x');
        }
        let samples = [
            "",
            "   \t\r\n\x0b\x0c  ",
            "hello world",
            "  PeepoHappy\tKappa\r\nPogU  ",
            "😀\u{00A0}alpha\u{2003}beta\u{3000}gamma\u{0085}delta\u{200B}epsilon",
            &all_ascii,
        ];

        for sample in samples {
            let expected: Vec<(usize, usize, &str)> = re
                .find_iter(sample)
                .map(|m| (m.start(), m.end(), m.as_str()))
                .collect();
            let actual: Vec<(usize, usize, &str)> = NonWhitespaceSpans::new(sample).collect();
            assert_eq!(actual, expected, "mismatch for {sample:?}");
        }
    }
}
