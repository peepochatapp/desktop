use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmoteProvider {
    Twitch,
    Bttv,
    Ffz,
    #[serde(rename = "7tv")]
    SevenTv,
}

impl EmoteProvider {
    pub const THIRD_PARTY: [EmoteProvider; 3] = [
        EmoteProvider::SevenTv,
        EmoteProvider::Bttv,
        EmoteProvider::Ffz,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EmoteProvider::Twitch => "Twitch",
            EmoteProvider::Bttv => "BetterTTV",
            EmoteProvider::Ffz => "FrankerFaceZ",
            EmoteProvider::SevenTv => "7TV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EmoteImage {
    pub url_1x: Arc<str>,
    pub url_2x: Option<Arc<str>>,
    pub url_4x: Option<Arc<str>>,
    pub size_1x: Option<ImageSize>,
}

impl EmoteImage {
    pub fn single(url: impl Into<Arc<str>>) -> Self {
        Self {
            url_1x: url.into(),
            url_2x: None,
            url_4x: None,
            size_1x: None,
        }
    }

    pub fn best_for_scale(&self, scale: f32) -> &str {
        if scale > 2.0 {
            if let Some(url) = self.url_4x.as_deref().or(self.url_2x.as_deref()) {
                return url;
            }
        } else if scale > 1.0
            && let Some(url) = self.url_2x.as_deref()
        {
            return url;
        }
        &self.url_1x
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheermoteMeta {
    pub prefix: String,
    pub amount: u64,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Emote {
    pub id: String,
    pub code: String,
    pub provider: EmoteProvider,
    pub image: EmoteImage,
    pub range: Range<usize>,
    pub cheermote: Option<Box<CheermoteMeta>>,
    pub overlays: Vec<Emote>,
}

impl Emote {
    pub fn consumed_end(&self) -> usize {
        self.overlays
            .iter()
            .map(|overlay| overlay.range.end)
            .fold(self.range.end, usize::max)
    }

    pub fn shrink_to_fit(&mut self) {
        self.id.shrink_to_fit();
        self.code.shrink_to_fit();
        for overlay in &mut self.overlays {
            overlay.shrink_to_fit();
        }
        self.overlays.shrink_to_fit();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatGif {
    pub id: String,
    pub url: String,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmoteOwner {
    pub id: Option<String>,
    pub login: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEmote {
    pub id: String,
    pub code: String,
    pub provider: EmoteProvider,
    pub image: EmoteImage,
    pub zero_width: bool,
    pub listed: bool,
    pub animated: Option<bool>,
    pub owner: Option<EmoteOwner>,
    pub aliases: Vec<String>,
}

impl CatalogEmote {
    pub fn to_emote(&self, range: Range<usize>) -> Emote {
        Emote {
            id: self.id.clone(),
            code: self.code.clone(),
            provider: self.provider,
            image: self.image.clone(),
            range,
            cheermote: None,
            overlays: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmoteCategory {
    pub id: String,
    pub label: String,
    pub provider: EmoteProvider,
    pub icon_url: Option<String>,
    pub emotes: Vec<Arc<CatalogEmote>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Badge {
    pub set: Arc<str>,
    pub version: Arc<str>,
}

impl Badge {
    pub fn new(set: impl Into<Arc<str>>, version: impl Into<Arc<str>>) -> Self {
        Self {
            set: set.into(),
            version: version.into(),
        }
    }

    pub fn interned(set: &str, version: &str) -> Self {
        Self {
            set: crate::intern_badge(set),
            version: crate::intern_badge(version),
        }
    }

    pub fn key(&self) -> String {
        badge_key(&self.set, &self.version)
    }
}

pub fn badge_key(set: &str, version: &str) -> String {
    format!("{set}/{version}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedBadge {
    pub set: String,
    pub version: String,
    pub title: String,
    pub description: Option<String>,
    pub image: EmoteImage,
    pub click_url: Option<String>,
}
