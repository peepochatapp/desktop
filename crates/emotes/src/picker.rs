use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use peepochat_model::{
    CatalogEmote, EmoteCategory, EmoteOwner, EmoteProvider, TwitchUser, normalize_login,
};

use crate::catalog::{ThirdPartyEmoteSets, ThirdPartyProviderEmotes};
use crate::completion::compare_codes_case_insensitive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EmoteRatioBucket {
    One = 1,
    Two = 2,
    Three = 3,
    Four = 4,
}

pub fn determine_emote_ratio_bucket(width: u32, height: u32) -> EmoteRatioBucket {
    if width == 0 || height == 0 {
        return EmoteRatioBucket::One;
    }

    let ratio = f64::from(width) / f64::from(height);
    if ratio <= 1.0 {
        EmoteRatioBucket::One
    } else if ratio <= 1.5625 {
        EmoteRatioBucket::Two
    } else if ratio <= 2.125 {
        EmoteRatioBucket::Three
    } else {
        EmoteRatioBucket::Four
    }
}

pub fn ratio_bucket_for_emote(emote: &CatalogEmote) -> EmoteRatioBucket {
    match emote.image.size_1x {
        Some(size) => determine_emote_ratio_bucket(size.width, size.height),
        None => EmoteRatioBucket::One,
    }
}

pub fn emote_picker_cell_width_px(bucket: EmoteRatioBucket) -> u32 {
    match bucket {
        EmoteRatioBucket::One => 36,
        EmoteRatioBucket::Two => 58,
        EmoteRatioBucket::Three => 80,
        EmoteRatioBucket::Four => 124,
    }
}

pub fn compare_picker_emotes<T, F>(
    left: &T,
    right: &T,
    code_of: impl Fn(&T) -> &str,
    bucket_for: &F,
) -> Ordering
where
    F: Fn(&T) -> EmoteRatioBucket,
{
    bucket_for(left)
        .cmp(&bucket_for(right))
        .then_with(|| compare_codes_case_insensitive(code_of(left), code_of(right)))
}

pub fn sort_picker_emotes<F>(emotes: &[Arc<CatalogEmote>], bucket_for: F) -> Vec<Arc<CatalogEmote>>
where
    F: Fn(&CatalogEmote) -> EmoteRatioBucket,
{
    let mut sorted = emotes.to_vec();
    sorted.sort_by(|left, right| {
        bucket_for(left)
            .cmp(&bucket_for(right))
            .then_with(|| compare_codes_case_insensitive(&left.code, &right.code))
    });
    sorted
}

pub fn emote_picker_emote_key(provider: EmoteProvider, id: &str) -> String {
    let prefix = match provider {
        EmoteProvider::Twitch => "twitch",
        EmoteProvider::Bttv => "bttv",
        EmoteProvider::Ffz => "ffz",
        EmoteProvider::SevenTv => "7tv",
    };
    format!("{prefix}-{id}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedEmoteItem<T> {
    pub emote: T,
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedEmoteRow<T> {
    pub items: Vec<PackedEmoteItem<T>>,
}

pub fn pack_emote_picker_rows<T: Clone, F>(
    emotes: &[T],
    bucket_for: F,
    available_width_px: u32,
    gap_px: u32,
) -> Vec<PackedEmoteRow<T>>
where
    F: Fn(&T) -> EmoteRatioBucket,
{
    if emotes.is_empty() {
        return Vec::new();
    }

    let max_width = available_width_px.max(emote_picker_cell_width_px(EmoteRatioBucket::One));
    let mut rows = Vec::new();
    let mut current_items: Vec<PackedEmoteItem<T>> = Vec::new();
    let mut current_width = 0u32;

    for (index, emote) in emotes.iter().enumerate() {
        let cell_width = emote_picker_cell_width_px(bucket_for(emote));
        let next_width = if current_items.is_empty() {
            cell_width
        } else {
            current_width
                .saturating_add(gap_px)
                .saturating_add(cell_width)
        };

        if !current_items.is_empty() && next_width > max_width {
            rows.push(PackedEmoteRow {
                items: current_items,
            });
            current_items = vec![PackedEmoteItem {
                emote: emote.clone(),
                index,
            }];
            current_width = cell_width;
        } else {
            current_items.push(PackedEmoteItem {
                emote: emote.clone(),
                index,
            });
            current_width = next_width;
        }
    }

    if !current_items.is_empty() {
        rows.push(PackedEmoteRow {
            items: current_items,
        });
    }

    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmotePlatformMeta {
    pub provider: EmoteProvider,
    pub label: &'static str,
}

pub fn platform_meta(provider: EmoteProvider) -> EmotePlatformMeta {
    match provider {
        EmoteProvider::Twitch => EmotePlatformMeta {
            provider,
            label: "Twitch",
        },
        EmoteProvider::SevenTv => EmotePlatformMeta {
            provider,
            label: "7TV",
        },
        EmoteProvider::Bttv => EmotePlatformMeta {
            provider,
            label: "BTTV",
        },
        EmoteProvider::Ffz => EmotePlatformMeta {
            provider,
            label: "FFZ",
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwitchUserEmoteCategoryDefinition {
    pub id: &'static str,
    pub label: &'static str,
    pub emote_types: &'static [&'static str],
}

pub const TWITCH_USER_EMOTE_CATEGORIES: &[TwitchUserEmoteCategoryDefinition] = &[
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-bits",
        label: "Bits",
        emote_types: &["bitstier"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-hype-train",
        label: "Hype Train",
        emote_types: &["hypetrain"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-limited-time",
        label: "Limited time",
        emote_types: &["limitedtime"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-rewards",
        label: "Rewards",
        emote_types: &["rewards"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-prime",
        label: "Prime Gaming",
        emote_types: &["prime"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-turbo",
        label: "Turbo",
        emote_types: &["turbo"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-two-factor",
        label: "Two-factor auth",
        emote_types: &["twofactor"],
    },
    TwitchUserEmoteCategoryDefinition {
        id: "twitch-channel-points",
        label: "Channel points",
        emote_types: &["channelpoints"],
    },
];

const TWITCH_SUBSCRIPTION_EMOTE_TYPE: &str = "subscriptions";
const TWITCH_FOLLOWER_EMOTE_TYPE: &str = "follower";

pub fn normalize_twitch_emote_type(emote_type: Option<&str>) -> String {
    emote_type.map(str::trim).unwrap_or("").to_ascii_lowercase()
}

pub fn get_twitch_user_emote_category_id(emote_type: Option<&str>) -> Option<String> {
    let normalized = normalize_twitch_emote_type(emote_type);
    if normalized.is_empty() {
        return None;
    }

    for def in TWITCH_USER_EMOTE_CATEGORIES {
        if def.emote_types.contains(&normalized.as_str()) {
            return Some(def.id.to_string());
        }
    }

    Some(format!("twitch-type-{normalized}"))
}

pub fn is_known_twitch_user_emote_category_id(category_id: &str) -> bool {
    TWITCH_USER_EMOTE_CATEGORIES
        .iter()
        .any(|def| def.id == category_id)
}

pub fn format_twitch_emote_type_label(emote_type: &str) -> String {
    match emote_type {
        "owl2019" => "Overwatch League 2019".to_string(),
        "bitstier" => "Bits".to_string(),
        "hypetrain" => "Hype Train".to_string(),
        "limitedtime" => "Limited time".to_string(),
        "channelpoints" => "Channel points".to_string(),
        "twofactor" => "Two-factor auth".to_string(),
        _ => {
            let mut spaced = String::with_capacity(emote_type.len() + 4);
            let mut prev_was_alpha = false;
            let mut prev_was_sep = false;

            for ch in emote_type.chars() {
                if ch == '_' || ch == '-' {
                    if !prev_was_sep {
                        spaced.push(' ');
                        prev_was_sep = true;
                    }
                    prev_was_alpha = false;
                    continue;
                }

                if prev_was_alpha && ch.is_ascii_digit() {
                    spaced.push(' ');
                }
                spaced.push(ch);
                prev_was_alpha = ch.is_ascii_alphabetic();
                prev_was_sep = false;
            }

            let mut out = String::with_capacity(spaced.len());
            let mut start_of_word = true;
            for ch in spaced.chars() {
                let is_word = ch.is_ascii_alphanumeric() || ch == '_';
                if is_word && start_of_word {
                    for upper in ch.to_uppercase() {
                        out.push(upper);
                    }
                    start_of_word = false;
                } else {
                    out.push(ch);
                    start_of_word = !is_word;
                }
            }
            out
        }
    }
}

pub fn get_twitch_user_emote_category_label(category_id: &str) -> String {
    if let Some(def) = TWITCH_USER_EMOTE_CATEGORIES
        .iter()
        .find(|def| def.id == category_id)
    {
        return def.label.to_string();
    }

    if let Some(suffix) = category_id.strip_prefix("twitch-type-") {
        return format_twitch_emote_type_label(suffix);
    }

    category_id.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwitchPickerEmote {
    pub emote: Arc<CatalogEmote>,
    pub emote_type: Option<String>,
    pub tier: Option<String>,
}

impl TwitchPickerEmote {
    pub fn from_catalog(emote: CatalogEmote) -> Self {
        Self {
            emote: Arc::new(emote),
            emote_type: None,
            tier: None,
        }
    }

    pub fn with_type(emote: Arc<CatalogEmote>, emote_type: Option<String>) -> Self {
        Self {
            emote,
            emote_type,
            tier: None,
        }
    }

    pub fn owner_id(&self) -> Option<&str> {
        self.emote
            .owner
            .as_ref()
            .and_then(|owner| owner.id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }

    pub fn is_subscription_channel_emote(&self) -> bool {
        self.emote_type.as_deref() == Some(TWITCH_SUBSCRIPTION_EMOTE_TYPE)
    }

    pub fn is_follower_channel_emote(&self) -> bool {
        self.emote_type.as_deref() == Some(TWITCH_FOLLOWER_EMOTE_TYPE)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnclaimedTwitchUserEmoteBuckets {
    pub entitlement: BTreeMap<String, Vec<TwitchPickerEmote>>,
    pub channel_points_by_owner: BTreeMap<String, Vec<TwitchPickerEmote>>,
    pub other_channel_subs_by_owner: BTreeMap<String, Vec<TwitchPickerEmote>>,
    pub extra_globals: Vec<TwitchPickerEmote>,
}

pub fn bucket_unclaimed_twitch_user_emotes(
    emotes: &[TwitchPickerEmote],
    room_id: &str,
) -> UnclaimedTwitchUserEmoteBuckets {
    let mut buckets = UnclaimedTwitchUserEmoteBuckets::default();

    for emote in emotes {
        let emote_type = normalize_twitch_emote_type(emote.emote_type.as_deref());

        if emote_type == "smilies" {
            continue;
        }

        if emote_type == "globals" {
            buckets.extra_globals.push(emote.clone());
            continue;
        }

        if emote_type == TWITCH_SUBSCRIPTION_EMOTE_TYPE || emote_type == TWITCH_FOLLOWER_EMOTE_TYPE
        {
            if let Some(owner_id) = emote.owner_id()
                && owner_id != room_id
            {
                buckets
                    .other_channel_subs_by_owner
                    .entry(owner_id.to_string())
                    .or_default()
                    .push(emote.clone());
            }
            continue;
        }

        if emote_type == "channelpoints"
            && let Some(owner_id) = emote.owner_id()
            && owner_id != room_id
        {
            buckets
                .channel_points_by_owner
                .entry(owner_id.to_string())
                .or_default()
                .push(emote.clone());
            continue;
        }

        let Some(category_id) = get_twitch_user_emote_category_id(Some(&emote_type)) else {
            continue;
        };

        buckets
            .entitlement
            .entry(category_id)
            .or_default()
            .push(emote.clone());
    }

    buckets
}

#[derive(Debug, Clone, Default)]
pub struct TwitchPickerSources {
    pub channel_emotes: Vec<TwitchPickerEmote>,
    pub user_channel_emotes: Vec<TwitchPickerEmote>,
    pub user_all_emotes: Vec<TwitchPickerEmote>,
    pub global_emotes: Vec<TwitchPickerEmote>,
}

impl TwitchPickerSources {
    pub fn from_simple_lists(
        room_id: &str,
        channel_emotes: Vec<CatalogEmote>,
        global_emotes: Vec<CatalogEmote>,
    ) -> Self {
        let tagged_channel: Vec<TwitchPickerEmote> = channel_emotes
            .into_iter()
            .map(|mut emote| {
                if emote.owner.as_ref().and_then(|o| o.id.as_ref()).is_none() {
                    let owner = emote.owner.get_or_insert(EmoteOwner {
                        id: None,
                        login: None,
                        display_name: None,
                    });
                    owner.id = Some(room_id.to_string());
                }
                TwitchPickerEmote {
                    emote: Arc::new(emote),
                    emote_type: Some(TWITCH_SUBSCRIPTION_EMOTE_TYPE.to_string()),
                    tier: None,
                }
            })
            .collect();

        Self {
            channel_emotes: tagged_channel.clone(),
            user_channel_emotes: tagged_channel,
            user_all_emotes: Vec::new(),
            global_emotes: global_emotes
                .into_iter()
                .map(TwitchPickerEmote::from_catalog)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmotePickerPlatform {
    pub id: EmoteProvider,
    pub label: &'static str,
    pub categories: Vec<EmoteCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerSelection {
    pub platform_id: EmoteProvider,
    pub category_id: String,
}

pub struct PickerBuildInput<'a> {
    pub room_id: &'a str,
    pub channel_login: &'a str,
    pub twitch: &'a TwitchPickerSources,
    pub third_party: &'a ThirdPartyEmoteSets,
    pub profiles: &'a HashMap<String, TwitchUser>,
    pub current_channel_profile: Option<&'a TwitchUser>,
}

enum CategoryIconRef {
    Platform,
    Broadcaster(String),
    CurrentChannel,
    EmotePreview,
}

struct CategoryDraft {
    id: String,
    label: String,
    emotes: Vec<TwitchPickerEmote>,
    icon: CategoryIconRef,
}

fn push_category_draft(
    claimed: &mut HashSet<String>,
    drafts: &mut Vec<CategoryDraft>,
    id: String,
    label: String,
    icon: CategoryIconRef,
    emotes: Vec<TwitchPickerEmote>,
) {
    let mut result = Vec::new();
    for emote in emotes {
        let key = emote.emote.code.to_lowercase();
        if claimed.insert(key) {
            result.push(emote);
        }
    }
    if !result.is_empty() {
        drafts.push(CategoryDraft {
            id,
            label,
            emotes: result,
            icon,
        });
    }
}

fn partition_twitch_emotes(
    room_id: &str,
    channel_login: &str,
    sources: &TwitchPickerSources,
) -> Vec<CategoryDraft> {
    let mut claimed: HashSet<String> = HashSet::new();
    let mut drafts: Vec<CategoryDraft> = Vec::new();

    let subscription_codes_on_channel: HashSet<String> = sources
        .channel_emotes
        .iter()
        .filter(|e| e.is_subscription_channel_emote())
        .map(|e| e.emote.code.to_lowercase())
        .collect();

    push_category_draft(
        &mut claimed,
        &mut drafts,
        format!("twitch-channel-sub-{channel_login}"),
        format!("{channel_login} subscriber"),
        CategoryIconRef::CurrentChannel,
        sources
            .user_channel_emotes
            .iter()
            .filter(|e| subscription_codes_on_channel.contains(&e.emote.code.to_lowercase()))
            .cloned()
            .collect(),
    );

    let follower_codes_on_channel: HashSet<String> = sources
        .channel_emotes
        .iter()
        .filter(|e| e.is_follower_channel_emote())
        .map(|e| e.emote.code.to_lowercase())
        .collect();

    let mut follower_seen: HashSet<String> = HashSet::new();
    let mut follower_emotes = Vec::new();
    for emote in sources
        .channel_emotes
        .iter()
        .filter(|e| e.is_follower_channel_emote())
        .chain(sources.user_channel_emotes.iter().filter(|e| {
            e.owner_id() == Some(room_id)
                && (e.is_follower_channel_emote()
                    || follower_codes_on_channel.contains(&e.emote.code.to_lowercase()))
        }))
    {
        if follower_seen.insert(emote.emote.id.clone()) {
            follower_emotes.push(emote.clone());
        }
    }

    push_category_draft(
        &mut claimed,
        &mut drafts,
        format!("twitch-channel-follower-{channel_login}"),
        format!("{channel_login} follower"),
        CategoryIconRef::CurrentChannel,
        follower_emotes,
    );

    push_category_draft(
        &mut claimed,
        &mut drafts,
        format!("twitch-channel-unlocks-{channel_login}"),
        format!("{channel_login} unlocks"),
        CategoryIconRef::CurrentChannel,
        sources
            .user_channel_emotes
            .iter()
            .filter(|e| {
                !e.is_subscription_channel_emote()
                    && !e.is_follower_channel_emote()
                    && e.owner_id() == Some(room_id)
            })
            .cloned()
            .collect(),
    );

    let globally_usable_other_channel_keys: HashSet<(String, String)> = sources
        .user_channel_emotes
        .iter()
        .filter_map(|e| {
            let owner_id = e.owner_id()?;
            if owner_id == room_id {
                return None;
            }
            Some((owner_id.to_string(), e.emote.code.to_lowercase()))
        })
        .collect();

    let mut subs_by_owner: BTreeMap<String, Vec<TwitchPickerEmote>> = BTreeMap::new();
    for emote in &sources.user_all_emotes {
        let Some(owner_id) = emote.owner_id() else {
            continue;
        };
        if owner_id == room_id {
            continue;
        }

        let is_sub = emote.is_subscription_channel_emote();
        let is_follower_unlocked_as_sub = emote.is_follower_channel_emote()
            && globally_usable_other_channel_keys
                .contains(&(owner_id.to_string(), emote.emote.code.to_lowercase()));

        if !is_sub && !is_follower_unlocked_as_sub {
            continue;
        }

        subs_by_owner
            .entry(owner_id.to_string())
            .or_default()
            .push(emote.clone());
    }

    for (owner_id, emotes) in subs_by_owner {
        push_category_draft(
            &mut claimed,
            &mut drafts,
            format!("twitch-sub-{owner_id}"),
            "Sub emotes".to_string(),
            CategoryIconRef::Broadcaster(owner_id),
            emotes,
        );
    }

    let unclaimed_user_emotes: Vec<TwitchPickerEmote> = sources
        .user_all_emotes
        .iter()
        .filter(|e| !claimed.contains(&e.emote.code.to_lowercase()))
        .cloned()
        .collect();

    let buckets = bucket_unclaimed_twitch_user_emotes(&unclaimed_user_emotes, room_id);

    for (owner_id, emotes) in buckets.other_channel_subs_by_owner {
        push_category_draft(
            &mut claimed,
            &mut drafts,
            format!("twitch-sub-{owner_id}"),
            "Sub emotes".to_string(),
            CategoryIconRef::Broadcaster(owner_id),
            emotes,
        );
    }

    for def in TWITCH_USER_EMOTE_CATEGORIES {
        if let Some(emotes) = buckets.entitlement.get(def.id)
            && !emotes.is_empty()
        {
            push_category_draft(
                &mut claimed,
                &mut drafts,
                def.id.to_string(),
                def.label.to_string(),
                CategoryIconRef::EmotePreview,
                emotes.clone(),
            );
        }
    }

    for (category_id, emotes) in &buckets.entitlement {
        if is_known_twitch_user_emote_category_id(category_id)
            || !category_id.starts_with("twitch-type-")
        {
            continue;
        }
        push_category_draft(
            &mut claimed,
            &mut drafts,
            category_id.clone(),
            get_twitch_user_emote_category_label(category_id),
            CategoryIconRef::EmotePreview,
            emotes.clone(),
        );
    }

    for (owner_id, emotes) in buckets.channel_points_by_owner {
        push_category_draft(
            &mut claimed,
            &mut drafts,
            format!("twitch-channel-points-{owner_id}"),
            "Channel points".to_string(),
            CategoryIconRef::Broadcaster(owner_id),
            emotes,
        );
    }

    let mut globals = sources.global_emotes.clone();
    globals.extend(buckets.extra_globals);
    push_category_draft(
        &mut claimed,
        &mut drafts,
        "twitch-global".to_string(),
        "Twitch global".to_string(),
        CategoryIconRef::Platform,
        globals,
    );

    drafts
}

fn format_broadcaster_emotes_label(
    profile: Option<&TwitchUser>,
    fallback_login: Option<&str>,
) -> String {
    let name = profile
        .and_then(|p| non_empty(&p.display_name).or_else(|| non_empty(&p.login)))
        .or_else(|| fallback_login.and_then(non_empty))
        .unwrap_or("Channel");
    format!("{name}'s Emotes")
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn resolve_category_label(draft: &CategoryDraft, profiles: &HashMap<String, TwitchUser>) -> String {
    if let Some(owner_id) = draft.id.strip_prefix("twitch-sub-") {
        return format_broadcaster_emotes_label(profiles.get(owner_id), None);
    }
    draft.label.clone()
}

fn enrich_owner_from_profile(
    emote: &Arc<CatalogEmote>,
    profiles: &HashMap<String, TwitchUser>,
) -> Arc<CatalogEmote> {
    let Some(owner_id) = emote
        .owner
        .as_ref()
        .and_then(|o| o.id.as_deref())
        .filter(|id| !id.is_empty())
    else {
        return emote.clone();
    };
    let Some(profile) = profiles.get(owner_id) else {
        return emote.clone();
    };

    let mut cloned = (**emote).clone();
    cloned.owner = Some(EmoteOwner {
        id: Some(owner_id.to_string()),
        login: non_empty(&profile.login).map(str::to_string),
        display_name: non_empty(&profile.display_name)
            .or_else(|| non_empty(&profile.login))
            .map(str::to_string),
    });
    Arc::new(cloned)
}

fn dedupe_catalog_emotes(emotes: Vec<Arc<CatalogEmote>>) -> Vec<Arc<CatalogEmote>> {
    struct SeenEmote(Arc<CatalogEmote>);

    impl PartialEq for SeenEmote {
        fn eq(&self, other: &Self) -> bool {
            self.0.provider == other.0.provider && self.0.id == other.0.id
        }
    }

    impl Eq for SeenEmote {}

    impl Hash for SeenEmote {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.provider.hash(state);
            self.0.id.hash(state);
        }
    }

    let mut seen: HashSet<SeenEmote> = HashSet::with_capacity(emotes.len());
    let mut result = Vec::with_capacity(emotes.len());
    for emote in emotes {
        if seen.insert(SeenEmote(emote.clone())) {
            result.push(emote);
        }
    }
    result.shrink_to_fit();
    result
}

fn resolve_category_icon(
    icon: &CategoryIconRef,
    profiles: &HashMap<String, TwitchUser>,
    current_profile: Option<&TwitchUser>,
    emotes: &[Arc<CatalogEmote>],
) -> Option<String> {
    match icon {
        CategoryIconRef::EmotePreview => emotes
            .first()
            .and_then(|e| non_empty(&e.image.url_1x).map(str::to_string)),
        CategoryIconRef::Platform => None,
        CategoryIconRef::CurrentChannel => {
            current_profile.and_then(|p| non_empty(&p.profile_image_url).map(str::to_string))
        }
        CategoryIconRef::Broadcaster(owner_id) => profiles
            .get(owner_id)
            .and_then(|p| non_empty(&p.profile_image_url).map(str::to_string)),
    }
}

fn resolve_category_drafts(
    drafts: Vec<CategoryDraft>,
    profiles: &HashMap<String, TwitchUser>,
    room_id: &str,
    channel_login: &str,
    current_channel_profile: Option<&TwitchUser>,
) -> Vec<EmoteCategory> {
    let lower_login = normalize_login(channel_login);
    let current_profile = current_channel_profile
        .or_else(|| profiles.get(room_id))
        .or_else(|| {
            profiles
                .values()
                .find(|user| normalize_login(&user.login) == lower_login)
        });

    drafts
        .into_iter()
        .map(|draft| {
            let label = resolve_category_label(&draft, profiles);
            let enriched: Vec<Arc<CatalogEmote>> = draft
                .emotes
                .iter()
                .map(|e| enrich_owner_from_profile(&e.emote, profiles))
                .collect();
            let sorted =
                dedupe_catalog_emotes(sort_picker_emotes(&enriched, ratio_bucket_for_emote));
            let icon_url = resolve_category_icon(&draft.icon, profiles, current_profile, &sorted);

            EmoteCategory {
                id: draft.id,
                label,
                provider: EmoteProvider::Twitch,
                icon_url,
                emotes: sorted,
            }
        })
        .collect()
}

fn reorder_twitch_categories(
    categories: Vec<EmoteCategory>,
    channel_login: &str,
) -> Vec<EmoteCategory> {
    let channel_order = [
        format!("twitch-channel-sub-{channel_login}"),
        format!("twitch-channel-follower-{channel_login}"),
        format!("twitch-channel-unlocks-{channel_login}"),
    ];

    let mut ordered = Vec::with_capacity(categories.len());

    for id in &channel_order {
        if let Some(cat) = categories.iter().find(|c| &c.id == id) {
            ordered.push(cat.clone());
        }
    }

    let mut subs: Vec<EmoteCategory> = categories
        .iter()
        .filter(|c| c.id.starts_with("twitch-sub-"))
        .cloned()
        .collect();
    subs.sort_by(|l, r| compare_codes_case_insensitive(&l.label, &r.label));
    ordered.extend(subs);

    for def in TWITCH_USER_EMOTE_CATEGORIES {
        if let Some(cat) = categories.iter().find(|c| c.id == def.id) {
            ordered.push(cat.clone());
        }
    }

    let mut channel_points: Vec<EmoteCategory> = categories
        .iter()
        .filter(|c| c.id.starts_with("twitch-channel-points-"))
        .cloned()
        .collect();
    channel_points.sort_by(|l, r| compare_codes_case_insensitive(&l.label, &r.label));
    ordered.extend(channel_points);

    let mut other_types: Vec<EmoteCategory> = categories
        .iter()
        .filter(|c| {
            c.id.starts_with("twitch-type-") && !is_known_twitch_user_emote_category_id(&c.id)
        })
        .cloned()
        .collect();
    other_types.sort_by(|l, r| compare_codes_case_insensitive(&l.label, &r.label));
    ordered.extend(other_types);

    if let Some(global) = categories.iter().find(|c| c.id == "twitch-global") {
        ordered.push(global.clone());
    }

    ordered
}

fn dedupe_third_party_provider(
    provider_emotes: &ThirdPartyProviderEmotes,
) -> ThirdPartyProviderEmotes {
    let channel_codes: HashSet<String> = provider_emotes
        .channel
        .iter()
        .map(|e| e.code.to_lowercase())
        .collect();
    let global = provider_emotes
        .global
        .iter()
        .filter(|e| !channel_codes.contains(&e.code.to_lowercase()))
        .cloned()
        .collect();
    ThirdPartyProviderEmotes {
        channel: provider_emotes.channel.clone(),
        global,
    }
}

fn provider_slug(provider: EmoteProvider) -> &'static str {
    match provider {
        EmoteProvider::Twitch => "twitch",
        EmoteProvider::SevenTv => "7tv",
        EmoteProvider::Bttv => "bttv",
        EmoteProvider::Ffz => "ffz",
    }
}

pub fn build_picker_platforms(input: &PickerBuildInput<'_>) -> Vec<EmotePickerPlatform> {
    let mut platforms = Vec::new();
    let login = input.channel_login;

    let drafts = partition_twitch_emotes(input.room_id, login, input.twitch);
    let twitch_categories = reorder_twitch_categories(
        resolve_category_drafts(
            drafts,
            input.profiles,
            input.room_id,
            login,
            input.current_channel_profile,
        ),
        login,
    );

    if !twitch_categories.is_empty() {
        platforms.push(EmotePickerPlatform {
            id: EmoteProvider::Twitch,
            label: platform_meta(EmoteProvider::Twitch).label,
            categories: twitch_categories,
        });
    }

    let channel_icon_url = input
        .current_channel_profile
        .or_else(|| input.profiles.get(input.room_id))
        .and_then(|p| non_empty(&p.profile_image_url).map(str::to_string));

    for provider in EmoteProvider::THIRD_PARTY {
        let Some(raw_sets) = input.third_party.for_provider(provider) else {
            continue;
        };
        let sets = dedupe_third_party_provider(raw_sets);
        let meta = platform_meta(provider);
        let slug = provider_slug(provider);
        let mut categories = Vec::new();

        if !sets.channel.is_empty() {
            let sorted =
                dedupe_catalog_emotes(sort_picker_emotes(&sets.channel, ratio_bucket_for_emote));
            categories.push(EmoteCategory {
                id: format!("{slug}-channel-{login}"),
                label: format!("#{login}"),
                provider,
                icon_url: channel_icon_url.clone(),
                emotes: sorted,
            });
        }

        if !sets.global.is_empty() {
            let sorted =
                dedupe_catalog_emotes(sort_picker_emotes(&sets.global, ratio_bucket_for_emote));
            categories.push(EmoteCategory {
                id: format!("{slug}-global"),
                label: format!("{} global", meta.label),
                provider,
                icon_url: None,
                emotes: sorted,
            });
        }

        if !categories.is_empty() {
            platforms.push(EmotePickerPlatform {
                id: provider,
                label: meta.label,
                categories,
            });
        }
    }

    platforms
}

pub fn build_picker_categories(input: &PickerBuildInput<'_>) -> Vec<EmoteCategory> {
    build_picker_platforms(input)
        .into_iter()
        .flat_map(|platform| platform.categories)
        .collect()
}

pub fn default_picker_selection(platforms: &[EmotePickerPlatform]) -> Option<PickerSelection> {
    let platform = platforms
        .iter()
        .find(|p| p.id == EmoteProvider::Twitch)
        .or_else(|| platforms.first())?;
    let first_category = platform.categories.first()?;
    Some(PickerSelection {
        platform_id: platform.id,
        category_id: first_category.id.clone(),
    })
}

pub fn find_picker_category<'a>(
    platforms: &'a [EmotePickerPlatform],
    platform_id: EmoteProvider,
    category_id: &str,
) -> Option<&'a EmoteCategory> {
    platforms
        .iter()
        .find(|p| p.id == platform_id)?
        .categories
        .iter()
        .find(|c| c.id == category_id)
}

#[cfg(test)]
mod tests {
    use peepochat_model::{EmoteImage, ImageSize};
    use pretty_assertions::assert_eq;

    use super::*;

    fn user_emote(id: &str, emote_type: Option<&str>, owner_id: Option<&str>) -> TwitchPickerEmote {
        TwitchPickerEmote {
            emote: Arc::new(CatalogEmote {
                id: id.to_string(),
                code: format!("emote{id}"),
                provider: EmoteProvider::Twitch,
                image: EmoteImage::single(format!("https://emote/{id}")),
                zero_width: false,
                listed: true,
                animated: Some(false),
                owner: owner_id.map(|oid| EmoteOwner {
                    id: Some(oid.to_string()),
                    login: None,
                    display_name: None,
                }),
                aliases: Vec::new(),
            }),
            emote_type: emote_type.map(str::to_string),
            tier: None,
        }
    }

    #[test]
    fn pack_emote_picker_rows_matches_ts_test() {
        #[derive(Clone)]
        struct Item {
            id: &'static str,
            bucket: EmoteRatioBucket,
        }
        let emotes = vec![
            Item {
                id: "a",
                bucket: EmoteRatioBucket::One,
            },
            Item {
                id: "b",
                bucket: EmoteRatioBucket::One,
            },
            Item {
                id: "c",
                bucket: EmoteRatioBucket::Two,
            },
            Item {
                id: "d",
                bucket: EmoteRatioBucket::Three,
            },
            Item {
                id: "e",
                bucket: EmoteRatioBucket::Four,
            },
        ];

        let rows = pack_emote_picker_rows(&emotes, |e| e.bucket, 140, 4);
        let mapped: Vec<Vec<(&str, usize)>> = rows
            .iter()
            .map(|row| row.items.iter().map(|i| (i.emote.id, i.index)).collect())
            .collect();

        assert_eq!(
            mapped,
            vec![
                vec![("a", 0), ("b", 1), ("c", 2)],
                vec![("d", 3)],
                vec![("e", 4)],
            ]
        );
    }

    #[test]
    fn pack_emote_picker_rows_empty_and_ratio_buckets() {
        assert!(
            pack_emote_picker_rows::<u32, _>(&[], |_| EmoteRatioBucket::One, 300, 4).is_empty()
        );
        assert_eq!(determine_emote_ratio_bucket(28, 28), EmoteRatioBucket::One);
        assert_eq!(determine_emote_ratio_bucket(0, 0), EmoteRatioBucket::One);
        assert_eq!(
            determine_emote_ratio_bucket(56, 28),
            EmoteRatioBucket::Three
        );
        assert_eq!(
            determine_emote_ratio_bucket(112, 28),
            EmoteRatioBucket::Four
        );
    }

    #[test]
    fn twitch_user_emote_category_id_mapping() {
        assert_eq!(
            get_twitch_user_emote_category_id(Some("bitstier")).as_deref(),
            Some("twitch-bits")
        );
        assert_eq!(
            get_twitch_user_emote_category_id(Some(" HypeTrain ")).as_deref(),
            Some("twitch-hype-train")
        );
        assert_eq!(
            get_twitch_user_emote_category_id(Some("CHANNELPOINTS")).as_deref(),
            Some("twitch-channel-points")
        );

        let id = get_twitch_user_emote_category_id(Some("Owl2019")).unwrap();
        assert_eq!(id, "twitch-type-owl2019");
        assert!(!is_known_twitch_user_emote_category_id(&id));
        assert!(is_known_twitch_user_emote_category_id("twitch-prime"));

        assert_eq!(get_twitch_user_emote_category_id(None), None);
        assert_eq!(get_twitch_user_emote_category_id(Some("   ")), None);
    }

    #[test]
    fn format_twitch_emote_type_label_matches_ts_cases() {
        assert_eq!(
            format_twitch_emote_type_label("owl2019"),
            "Overwatch League 2019"
        );
        assert_eq!(
            format_twitch_emote_type_label("twofactor"),
            "Two-factor auth"
        );
        assert_eq!(format_twitch_emote_type_label("smilies"), "Smilies");
        assert_eq!(
            format_twitch_emote_type_label("esports_event-name"),
            "Esports Event Name"
        );
        assert_eq!(format_twitch_emote_type_label("season2024"), "Season 2024");
    }

    #[test]
    fn get_twitch_user_emote_category_label_resolves_all_forms() {
        assert_eq!(
            get_twitch_user_emote_category_label("twitch-rewards"),
            "Rewards"
        );
        assert_eq!(
            get_twitch_user_emote_category_label("twitch-type-owl2019"),
            "Overwatch League 2019"
        );
        assert_eq!(
            get_twitch_user_emote_category_label("twitch-type-special_drop"),
            "Special Drop"
        );
        assert_eq!(
            get_twitch_user_emote_category_label("something-else"),
            "something-else"
        );
        let id = get_twitch_user_emote_category_id(Some("HypeTrain")).unwrap();
        assert_eq!(get_twitch_user_emote_category_label(&id), "Hype Train");
    }

    #[test]
    fn bucket_unclaimed_twitch_user_emotes_routes_correctly() {
        let room_id = "1001";
        let buckets = bucket_unclaimed_twitch_user_emotes(
            &[
                user_emote("smile", Some("smilies"), None),
                user_emote("global", Some("globals"), None),
                user_emote("own-sub", Some("subscriptions"), Some(room_id)),
                user_emote("other-sub", Some("subscriptions"), Some("2002")),
                user_emote("other-follower", Some("follower"), Some("2002")),
                user_emote("third-sub", Some("Subscriptions"), Some("3003")),
                user_emote("orphan-sub", Some("subscriptions"), None),
                user_emote("own-points", Some("channelpoints"), Some(room_id)),
                user_emote("other-points", Some("channelpoints"), Some("2002")),
                user_emote("bits", Some("bitstier"), Some("4004")),
                user_emote("prime", Some(" PRIME "), None),
                user_emote("owl", Some("owl2019"), None),
                user_emote("untyped", None, None),
            ],
            room_id,
        );

        assert_eq!(
            buckets
                .extra_globals
                .iter()
                .map(|e| e.emote.id.as_str())
                .collect::<Vec<_>>(),
            vec!["global"]
        );

        let subs: BTreeMap<&str, Vec<&str>> = buckets
            .other_channel_subs_by_owner
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(|e| e.emote.id.as_str()).collect()))
            .collect();
        assert_eq!(
            subs,
            BTreeMap::from([
                ("2002", vec!["other-sub", "other-follower"]),
                ("3003", vec!["third-sub"]),
            ])
        );

        let points: BTreeMap<&str, Vec<&str>> = buckets
            .channel_points_by_owner
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(|e| e.emote.id.as_str()).collect()))
            .collect();
        assert_eq!(points, BTreeMap::from([("2002", vec!["other-points"])]));

        let entitlement: BTreeMap<&str, Vec<&str>> = buckets
            .entitlement
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(|e| e.emote.id.as_str()).collect()))
            .collect();
        assert_eq!(
            entitlement,
            BTreeMap::from([
                ("twitch-bits", vec!["bits"]),
                ("twitch-channel-points", vec!["own-points"]),
                ("twitch-prime", vec!["prime"]),
                ("twitch-type-owl2019", vec!["owl"]),
            ])
        );

        let empty = bucket_unclaimed_twitch_user_emotes(&[], "1");
        assert!(empty.entitlement.is_empty());
        assert!(empty.channel_points_by_owner.is_empty());
        assert!(empty.other_channel_subs_by_owner.is_empty());
        assert!(empty.extra_globals.is_empty());
    }

    #[test]
    fn builds_ordered_picker_categories_from_twitch_and_third_party_sets() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "100".to_string(),
            TwitchUser {
                id: "100".to_string(),
                login: "forsen".to_string(),
                display_name: "forsen".to_string(),
                profile_image_url: "https://cdn.example/forsen.png".to_string(),
                offline_image_url: String::new(),
                description: String::new(),
                created_at: None,
                broadcaster_type: "partner".to_string(),
            },
        );
        profiles.insert(
            "200".to_string(),
            TwitchUser {
                id: "200".to_string(),
                login: "other".to_string(),
                display_name: "OtherStreamer".to_string(),
                profile_image_url: "https://cdn.example/other.png".to_string(),
                offline_image_url: String::new(),
                description: String::new(),
                created_at: None,
                broadcaster_type: "partner".to_string(),
            },
        );

        let sub_emote = user_emote("s1", Some("subscriptions"), Some("100"));
        let follower_emote = user_emote("f1", Some("follower"), Some("100"));
        let other_sub = user_emote("os1", Some("subscriptions"), Some("200"));
        let bits_emote = user_emote("b1", Some("bitstier"), Some("200"));
        let global_emote = user_emote("g1", Some("globals"), None);

        let twitch = TwitchPickerSources {
            channel_emotes: vec![sub_emote.clone(), follower_emote.clone()],
            user_channel_emotes: vec![
                sub_emote,
                follower_emote,
                other_sub.clone(),
                bits_emote.clone(),
            ],
            user_all_emotes: vec![other_sub, bits_emote],
            global_emotes: vec![global_emote],
        };

        let seven_chan = Arc::new(CatalogEmote {
            id: "7c".to_string(),
            code: "WidePeepo".to_string(),
            provider: EmoteProvider::SevenTv,
            image: EmoteImage {
                url_1x: "https://cdn.7tv.app/emote/7c/1x.webp".into(),
                url_2x: None,
                url_4x: None,
                size_1x: Some(ImageSize {
                    width: 96,
                    height: 32,
                }),
            },
            zero_width: false,
            listed: true,
            animated: Some(false),
            owner: None,
            aliases: Vec::new(),
        });
        let seven_dup_global = Arc::new(CatalogEmote {
            id: "7g-dup".to_string(),
            code: "widepeepo".to_string(),
            provider: EmoteProvider::SevenTv,
            image: EmoteImage::single("https://cdn.7tv.app/emote/7g-dup/1x.webp"),
            zero_width: false,
            listed: true,
            animated: Some(false),
            owner: None,
            aliases: Vec::new(),
        });
        let seven_global = Arc::new(CatalogEmote {
            id: "7g".to_string(),
            code: "Clap".to_string(),
            provider: EmoteProvider::SevenTv,
            image: EmoteImage::single("https://cdn.7tv.app/emote/7g/1x.webp"),
            zero_width: false,
            listed: true,
            animated: Some(true),
            owner: None,
            aliases: Vec::new(),
        });

        let third_party = ThirdPartyEmoteSets {
            seventv: ThirdPartyProviderEmotes {
                channel: vec![seven_chan],
                global: vec![seven_dup_global, seven_global],
            },
            bttv: ThirdPartyProviderEmotes::default(),
            ffz: ThirdPartyProviderEmotes::default(),
        };

        let input = PickerBuildInput {
            room_id: "100",
            channel_login: "forsen",
            twitch: &twitch,
            third_party: &third_party,
            profiles: &profiles,
            current_channel_profile: profiles.get("100"),
        };

        let categories = build_picker_categories(&input);
        let ids: Vec<&str> = categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "twitch-channel-sub-forsen",
                "twitch-channel-follower-forsen",
                "twitch-sub-200",
                "twitch-bits",
                "twitch-global",
                "7tv-channel-forsen",
                "7tv-global",
            ]
        );

        assert_eq!(categories[2].label, "OtherStreamer's Emotes");
        assert_eq!(
            categories[2].icon_url.as_deref(),
            Some("https://cdn.example/other.png")
        );
        assert_eq!(categories[3].icon_url.as_deref(), Some("https://emote/b1"));
        assert_eq!(categories[6].emotes.len(), 1);
        assert_eq!(categories[6].emotes[0].code, "Clap");

        let platforms = build_picker_platforms(&input);
        assert_eq!(
            default_picker_selection(&platforms),
            Some(PickerSelection {
                platform_id: EmoteProvider::Twitch,
                category_id: "twitch-channel-sub-forsen".to_string(),
            })
        );
        assert!(find_picker_category(&platforms, EmoteProvider::SevenTv, "7tv-global").is_some());
    }
}
