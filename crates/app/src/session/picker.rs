use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use peepochat_config::TwitchChannel;
use peepochat_emotes::picker::{TwitchPickerEmote, TwitchPickerSources};
use peepochat_model::{CatalogEmote, EmoteOwner, TwitchUser, normalize_login};
use peepochat_twitch::helix::TwitchEmote;

pub(super) fn twitch_emote_to_picker_emote(
    emote: &TwitchEmote,
    fallback_owner_id: Option<&str>,
) -> TwitchPickerEmote {
    let mut catalog = emote.to_catalog_emote();
    if catalog.owner.is_none()
        && let Some(owner_id) = fallback_owner_id.map(str::trim).filter(|id| !id.is_empty())
    {
        catalog.owner = Some(EmoteOwner {
            id: Some(owner_id.to_string()),
            login: None,
            display_name: None,
        });
    }
    TwitchPickerEmote {
        emote: Arc::new(catalog),
        emote_type: emote.emote_type.clone(),
        tier: emote.tier.clone(),
    }
}

pub(super) fn build_twitch_picker_sources(
    room_id: Option<&str>,
    channel_emotes: &[TwitchEmote],
    room_user_emotes: &[TwitchEmote],
    user_all_emotes: &[TwitchEmote],
    global_emotes: &[TwitchEmote],
) -> TwitchPickerSources {
    let channel: Vec<TwitchPickerEmote> = channel_emotes
        .iter()
        .map(|emote| twitch_emote_to_picker_emote(emote, room_id))
        .collect();

    let mut seen_user_channel: HashSet<&str> = HashSet::new();
    let mut user_channel = Vec::with_capacity(room_user_emotes.len() + user_all_emotes.len());
    for emote in room_user_emotes.iter().chain(user_all_emotes.iter()) {
        if seen_user_channel.insert(emote.id.as_str()) {
            user_channel.push(twitch_emote_to_picker_emote(emote, None));
        }
    }

    let user_all_source = if user_all_emotes.is_empty() {
        room_user_emotes
    } else {
        user_all_emotes
    };
    let user_all: Vec<TwitchPickerEmote> = user_all_source
        .iter()
        .map(|emote| twitch_emote_to_picker_emote(emote, None))
        .collect();

    let global: Vec<TwitchPickerEmote> = global_emotes
        .iter()
        .map(|emote| twitch_emote_to_picker_emote(emote, None))
        .collect();

    TwitchPickerSources {
        channel_emotes: channel,
        user_channel_emotes: user_channel,
        user_all_emotes: user_all,
        global_emotes: global,
    }
}

pub(super) fn dedupe_room_user_emotes(
    room_user_emotes: Vec<TwitchEmote>,
    user_all_emotes: &[TwitchEmote],
) -> Vec<TwitchEmote> {
    if user_all_emotes.is_empty() {
        return room_user_emotes;
    }
    let user_by_id: HashMap<&str, &TwitchEmote> = user_all_emotes
        .iter()
        .map(|emote| (emote.id.as_str(), emote))
        .collect();
    room_user_emotes
        .into_iter()
        .filter(|emote| user_by_id.get(emote.id.as_str()).copied() != Some(emote))
        .collect()
}

pub(super) fn build_twitch_catalog_emotes(
    user_all_emotes: &[Arc<CatalogEmote>],
    room_user_emotes: &[TwitchEmote],
    global_emotes: &[Arc<CatalogEmote>],
) -> Vec<Arc<CatalogEmote>> {
    let mut known: HashSet<&str> = HashSet::with_capacity(
        user_all_emotes.len() + room_user_emotes.len() + global_emotes.len(),
    );
    let mut result =
        Vec::with_capacity(user_all_emotes.len() + room_user_emotes.len() + global_emotes.len());
    for emote in user_all_emotes {
        if known.insert(emote.id.as_str()) {
            result.push(emote.clone());
        }
    }
    for emote in room_user_emotes {
        if known.insert(emote.id.as_str()) {
            result.push(Arc::new(emote.to_catalog_emote()));
        }
    }
    for emote in global_emotes {
        if known.insert(emote.id.as_str()) {
            result.push(emote.clone());
        }
    }
    result
}

pub(super) fn is_valid_twitch_user_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty() && trimmed != "0" && trimmed.bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn collect_missing_owner_ids<'a>(
    emotes: impl IntoIterator<Item = &'a TwitchEmote>,
    extra_ids: impl IntoIterator<Item = &'a str>,
    cached: &HashMap<String, TwitchUser>,
    resolved: &HashSet<String>,
    inflight: &HashSet<String>,
) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut missing = Vec::new();
    let candidates = emotes
        .into_iter()
        .filter_map(|emote| emote.owner_id.as_deref())
        .chain(extra_ids);
    for raw in candidates {
        let id = raw.trim();
        if !is_valid_twitch_user_id(id)
            || cached.contains_key(id)
            || resolved.contains(id)
            || inflight.contains(id)
        {
            continue;
        }
        if seen.insert(id) {
            missing.push(id.to_string());
        }
    }
    missing
}

pub(super) fn resolve_current_channel_profile(
    room_id: Option<&str>,
    login: &str,
    broadcaster_profiles: &HashMap<String, TwitchUser>,
    user_cache: &IndexMap<String, Arc<TwitchUser>>,
    channels: &[TwitchChannel],
) -> Option<TwitchUser> {
    let normalized_login = normalize_login(login);
    let has_avatar = |user: &TwitchUser| !user.profile_image_url.trim().is_empty();

    if let Some(id) = room_id
        && let Some(user) = broadcaster_profiles.get(id)
        && has_avatar(user)
    {
        return Some(user.clone());
    }
    if let Some(user) = user_cache.get(&normalized_login)
        && has_avatar(user)
    {
        return Some((**user).clone());
    }
    if let Some(user) = broadcaster_profiles
        .values()
        .find(|user| user.login.eq_ignore_ascii_case(&normalized_login) && has_avatar(user))
    {
        return Some(user.clone());
    }
    if let Some(channel) = channels
        .iter()
        .find(|channel| channel.login.eq_ignore_ascii_case(&normalized_login))
        && let Some(url) = channel
            .profile_image_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    {
        let display_name = channel
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&channel.login)
            .to_string();
        return Some(TwitchUser {
            id: room_id.unwrap_or_default().to_string(),
            login: channel.login.clone(),
            display_name,
            profile_image_url: url.to_string(),
            description: String::new(),
            created_at: None,
            broadcaster_type: String::new(),
        });
    }

    if let Some(id) = room_id
        && let Some(user) = broadcaster_profiles.get(id)
    {
        return Some(user.clone());
    }
    user_cache
        .get(&normalized_login)
        .map(|user| (**user).clone())
}

pub(super) fn room_affected_by_profiles(
    room_id: Option<&str>,
    login: &str,
    channel_emotes: &[TwitchEmote],
    room_user_emotes: &[TwitchEmote],
    user_emotes: &[TwitchEmote],
    updated_ids: &HashSet<String>,
    updated_logins: &HashSet<String>,
) -> bool {
    if room_id.is_some_and(|id| updated_ids.contains(id))
        || updated_logins.contains(&normalize_login(login))
    {
        return true;
    }
    let matches_owner = |emote: &TwitchEmote| {
        emote
            .owner_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|id| updated_ids.contains(id))
    };
    user_emotes.iter().any(matches_owner)
        || channel_emotes.iter().any(matches_owner)
        || room_user_emotes.iter().any(matches_owner)
}

#[cfg(test)]
mod tests {
    use peepochat_emotes::catalog::{ThirdPartyEmoteSets, ThirdPartyProviderEmotes};
    use peepochat_emotes::picker::{PickerBuildInput, build_picker_platforms};
    use peepochat_emotes::providers::ThirdPartyEmoteFetchOptions;
    use peepochat_model::{EmoteImage, EmoteProvider};
    use peepochat_twitch::helix::TwitchEmoteFormat;
    use pretty_assertions::assert_eq;

    use super::*;

    fn raw_twitch_emote(
        id: &str,
        name: &str,
        emote_type: Option<&str>,
        tier: Option<&str>,
        owner_id: Option<&str>,
    ) -> TwitchEmote {
        TwitchEmote {
            id: id.to_string(),
            name: name.to_string(),
            image_url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/static/dark/1.0"),
            formats: vec![TwitchEmoteFormat::Static],
            tier: tier.map(str::to_string),
            emote_type: emote_type.map(str::to_string),
            owner_id: owner_id.map(str::to_string),
        }
    }

    fn twitch_user(id: &str, login: &str, display_name: &str, avatar: &str) -> TwitchUser {
        TwitchUser {
            id: id.to_string(),
            login: login.to_string(),
            display_name: display_name.to_string(),
            profile_image_url: avatar.to_string(),
            description: String::new(),
            created_at: None,
            broadcaster_type: String::new(),
        }
    }

    fn third_party_emote(
        id: &str,
        code: &str,
        provider: EmoteProvider,
        listed: bool,
    ) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: id.to_string(),
            code: code.to_string(),
            provider,
            image: EmoteImage::single(format!("https://cdn.example/{id}.webp")),
            zero_width: false,
            listed,
            animated: Some(false),
            owner: None,
            aliases: Vec::new(),
        })
    }

    #[test]
    fn builds_twitch_picker_sources_preserving_metadata_and_categories() {
        let channel_emotes = vec![
            raw_twitch_emote("sub1", "forsenE", Some("subscriptions"), Some("1000"), None),
            raw_twitch_emote("fol1", "forsenFollow", Some("follower"), None, None),
        ];
        let room_user_emotes = vec![
            raw_twitch_emote(
                "sub1",
                "forsenE",
                Some("subscriptions"),
                Some("1000"),
                Some("100"),
            ),
            raw_twitch_emote("fol1", "forsenFollow", Some("follower"), None, Some("100")),
            raw_twitch_emote("bits1", "forsenBits", Some("bitstier"), None, Some("100")),
        ];
        let user_all_emotes = vec![
            raw_twitch_emote(
                "sub1",
                "forsenE",
                Some("subscriptions"),
                Some("1000"),
                Some("100"),
            ),
            raw_twitch_emote(
                "other1",
                "xqcL",
                Some("subscriptions"),
                Some("1000"),
                Some("200"),
            ),
            raw_twitch_emote("prime1", "PrimeMe", Some("prime"), None, Some("0")),
        ];
        let global_emotes = vec![raw_twitch_emote("g1", "Kappa", None, None, None)];

        let sources = build_twitch_picker_sources(
            Some("100"),
            &channel_emotes,
            &room_user_emotes,
            &user_all_emotes,
            &global_emotes,
        );

        assert_eq!(sources.channel_emotes[0].tier.as_deref(), Some("1000"));
        assert_eq!(sources.channel_emotes[0].owner_id(), Some("100"));
        assert_eq!(sources.user_channel_emotes.len(), 5);

        let mut profiles = HashMap::new();
        profiles.insert(
            "100".to_string(),
            twitch_user("100", "forsen", "forsen", "https://cdn/forsen.png"),
        );
        profiles.insert(
            "200".to_string(),
            twitch_user("200", "xqc", "xQc", "https://cdn/xqc.png"),
        );

        let platforms = build_picker_platforms(&PickerBuildInput {
            room_id: "100",
            channel_login: "forsen",
            twitch: &sources,
            third_party: &ThirdPartyEmoteSets::default(),
            profiles: &profiles,
            current_channel_profile: profiles.get("100"),
        });

        assert_eq!(platforms.len(), 1);
        assert_eq!(platforms[0].id, EmoteProvider::Twitch);
        let category_ids: Vec<&str> = platforms[0]
            .categories
            .iter()
            .map(|cat| cat.id.as_str())
            .collect();
        assert_eq!(
            category_ids,
            vec![
                "twitch-channel-sub-forsen",
                "twitch-channel-follower-forsen",
                "twitch-channel-unlocks-forsen",
                "twitch-sub-200",
                "twitch-prime",
                "twitch-global",
            ]
        );
        assert_eq!(platforms[0].categories[3].label, "xQc's Emotes");
        assert_eq!(
            platforms[0].categories[3].icon_url.as_deref(),
            Some("https://cdn/xqc.png")
        );
    }

    #[test]
    fn builds_picker_platforms_respecting_third_party_options_when_logged_out() {
        let raw_sets = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![
                    third_party_emote("7u", "Secret", EmoteProvider::SevenTv, false),
                    third_party_emote("7l", "KEKW", EmoteProvider::SevenTv, true),
                ],
                global: vec![],
            },
            bttv: ThirdPartyProviderEmotes {
                channel: vec![third_party_emote(
                    "b1",
                    "OMEGALUL",
                    EmoteProvider::Bttv,
                    true,
                )],
                global: vec![],
            },
            ffz: ThirdPartyProviderEmotes {
                channel: vec![],
                global: vec![third_party_emote("f1", "CatBag", EmoteProvider::Ffz, true)],
            },
        };
        let filtered = raw_sets.filtered(&ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: true,
            seventv_enabled: true,
            show_unlisted_emotes: false,
        });
        let channel_profile = twitch_user("100", "forsen", "forsen", "https://cdn/forsen.png");

        let platforms = build_picker_platforms(&PickerBuildInput {
            room_id: "100",
            channel_login: "forsen",
            twitch: &TwitchPickerSources::default(),
            third_party: &filtered,
            profiles: &HashMap::new(),
            current_channel_profile: Some(&channel_profile),
        });

        let provider_ids: Vec<EmoteProvider> = platforms.iter().map(|p| p.id).collect();
        assert_eq!(
            provider_ids,
            vec![EmoteProvider::SevenTv, EmoteProvider::Ffz]
        );
        assert_eq!(platforms[0].categories[0].emotes.len(), 1);
        assert_eq!(platforms[0].categories[0].emotes[0].code, "KEKW");
        assert_eq!(
            platforms[0].categories[0].icon_url.as_deref(),
            Some("https://cdn/forsen.png")
        );
    }

    #[test]
    fn collects_missing_owner_ids_excluding_invalid_cached_resolved_and_inflight() {
        let emotes = vec![
            raw_twitch_emote("1", "a", Some("subscriptions"), None, Some("100")),
            raw_twitch_emote("2", "b", Some("subscriptions"), None, Some(" 200 ")),
            raw_twitch_emote("3", "c", Some("subscriptions"), None, Some("200")),
            raw_twitch_emote("4", "d", Some("globals"), None, Some("0")),
            raw_twitch_emote("5", "e", Some("prime"), None, Some("twitch")),
            raw_twitch_emote("6", "f", Some("subscriptions"), None, Some("300")),
            raw_twitch_emote("7", "g", Some("subscriptions"), None, Some("400")),
            raw_twitch_emote("8", "h", Some("subscriptions"), None, Some("500")),
            raw_twitch_emote("9", "i", Some("globals"), None, None),
        ];

        let mut cached = HashMap::new();
        cached.insert(
            "300".to_string(),
            twitch_user("300", "cached", "Cached", "https://cdn/cached.png"),
        );
        let resolved = HashSet::from(["400".to_string()]);
        let inflight = HashSet::from(["500".to_string()]);

        let missing = collect_missing_owner_ids(
            &emotes,
            ["600", "100", "", "0", "abc"],
            &cached,
            &resolved,
            &inflight,
        );

        assert_eq!(
            missing,
            vec!["100".to_string(), "200".to_string(), "600".to_string()]
        );
    }

    #[test]
    fn resolves_current_channel_profile_with_config_fallback() {
        let channels = vec![peepochat_config::create_twitch_channel(
            "forsen",
            Some("Forsen".to_string()),
            Some("https://cdn/config-forsen.png".to_string()),
        )];

        let from_config = resolve_current_channel_profile(
            Some("100"),
            "forsen",
            &HashMap::new(),
            &IndexMap::new(),
            &channels,
        )
        .unwrap();
        assert_eq!(from_config.id, "100");
        assert_eq!(from_config.display_name, "Forsen");
        assert_eq!(
            from_config.profile_image_url,
            "https://cdn/config-forsen.png"
        );

        let mut profiles = HashMap::new();
        profiles.insert(
            "100".to_string(),
            twitch_user("100", "forsen", "forsen", "https://cdn/helix-forsen.png"),
        );
        let from_helix = resolve_current_channel_profile(
            Some("100"),
            "forsen",
            &profiles,
            &IndexMap::new(),
            &channels,
        )
        .unwrap();
        assert_eq!(from_helix.profile_image_url, "https://cdn/helix-forsen.png");
    }

    #[test]
    fn deduplicates_twitch_catalog_emotes_and_shares_arcs_across_sources() {
        let user_all = vec![Arc::new(
            raw_twitch_emote("1", "A", None, None, None).to_catalog_emote(),
        )];
        let room_user = vec![
            raw_twitch_emote("1", "A", None, None, None),
            raw_twitch_emote("2", "B", None, None, None),
        ];
        let global = vec![
            Arc::new(raw_twitch_emote("2", "B", None, None, None).to_catalog_emote()),
            Arc::new(raw_twitch_emote("3", "C", None, None, None).to_catalog_emote()),
        ];
        let catalog = build_twitch_catalog_emotes(&user_all, &room_user, &global);
        let ids: Vec<&str> = catalog.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3"]);
        assert!(Arc::ptr_eq(&catalog[0], &user_all[0]));
        assert!(Arc::ptr_eq(&catalog[2], &global[1]));
    }

    #[test]
    fn dedupe_room_user_emotes_drops_exact_duplicates_of_user_emotes() {
        let user_all = vec![
            raw_twitch_emote("1", "A", Some("subscriptions"), Some("1000"), Some("100")),
            raw_twitch_emote("2", "B", Some("globals"), None, Some("0")),
        ];
        let room_user = vec![
            raw_twitch_emote("1", "A", Some("subscriptions"), Some("1000"), Some("100")),
            raw_twitch_emote("2", "B", Some("follower"), None, Some("100")),
            raw_twitch_emote("3", "C", Some("follower"), None, Some("100")),
        ];
        let deduped = dedupe_room_user_emotes(room_user.clone(), &user_all);
        let ids: Vec<&str> = deduped.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["2", "3"]);

        let untouched = dedupe_room_user_emotes(room_user, &[]);
        assert_eq!(untouched.len(), 3);
    }
}
