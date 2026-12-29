use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder,
    px, svg,
};
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_model::{CatalogEmote, Emote, EmoteImage, EmoteOwner, EmoteProvider};

use crate::images::remote_image;
use crate::theme::ActivePalette;
use crate::ui::tooltip::Tooltip;
use crate::ui_state::UiPrefs;

const PREVIEW_HEIGHT: f32 = 96.;
const PREVIEW_MAX_WIDTH: f32 = 224.;
const PREVIEW_SCALE: f32 = 4.;
const CONTENT_MAX_WIDTH: f32 = 240.;
const PADDING_X: f32 = 8.;

pub fn provider_icon(provider: EmoteProvider) -> &'static str {
    match provider {
        EmoteProvider::Twitch => "brand/twitch.svg",
        EmoteProvider::SevenTv => "brand/7tv.svg",
        EmoteProvider::Bttv => "brand/bttv.svg",
        EmoteProvider::Ffz => "brand/ffz.svg",
    }
}

struct Layer {
    code: SharedString,
    image: EmoteImage,
}

pub struct EmoteTooltip {
    provider: EmoteProvider,
    base: Layer,
    overlays: Vec<Layer>,
    owner: Option<String>,
    zero_width: bool,
    cheer_bits: Option<u64>,
}

pub(super) fn owner_name(owner: Option<&EmoteOwner>) -> Option<String> {
    let owner = owner?;
    [owner.display_name.as_deref(), owner.login.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|name| !name.is_empty())
        .map(str::to_owned)
}

pub(super) fn catalog_entry<'a>(
    catalog: &'a EmoteCatalog,
    emote: &Emote,
) -> Option<&'a CatalogEmote> {
    match emote.provider {
        EmoteProvider::Twitch => catalog.get_twitch_by_id(&emote.id),
        provider => catalog.get_third_party_by_id(provider, &emote.id),
    }
    .map(AsRef::as_ref)
}

fn preview_width(image: &EmoteImage) -> f32 {
    let ratio = image
        .size_1x
        .filter(|size| size.width > 0 && size.height > 0)
        .map_or(1., |size| size.width as f32 / size.height as f32);
    (PREVIEW_HEIGHT * ratio).min(PREVIEW_MAX_WIDTH)
}

impl EmoteTooltip {
    pub fn from_emote(emote: &Emote, catalog: &EmoteCatalog) -> Self {
        let entry = catalog_entry(catalog, emote);
        Self {
            provider: emote.provider,
            base: Layer {
                code: emote.code.clone().into(),
                image: emote.image.clone(),
            },
            overlays: emote
                .overlays
                .iter()
                .map(|overlay| Layer {
                    code: overlay.code.clone().into(),
                    image: overlay.image.clone(),
                })
                .collect(),
            owner: owner_name(entry.and_then(|entry| entry.owner.as_ref())),
            zero_width: entry.is_some_and(|entry| entry.zero_width),
            cheer_bits: emote.cheermote.as_ref().map(|cheer| cheer.amount),
        }
    }

    pub fn from_catalog(emote: &CatalogEmote) -> Self {
        Self {
            provider: emote.provider,
            base: Layer {
                code: emote.code.clone().into(),
                image: emote.image.clone(),
            },
            overlays: Vec::new(),
            owner: owner_name(emote.owner.as_ref()),
            zero_width: emote.zero_width,
            cheer_bits: None,
        }
    }

    pub fn into_tooltip(self) -> Tooltip {
        let tooltip = Rc::new(self);
        Tooltip::element(move |_, cx| tooltip.render(cx))
            .chat_hover()
            .padding(px(PADDING_X), px(6.))
            .max_width(px(CONTENT_MAX_WIDTH + PADDING_X * 2.))
    }

    fn details(&self) -> Vec<String> {
        let mut lines = vec![format!("{} emote", self.provider.label())];
        if let Some(owner) = &self.owner {
            lines.push(format!("By {owner}"));
        }
        if self.zero_width {
            lines.push("Zero-width".to_owned());
        }
        if let Some(bits) = self.cheer_bits {
            lines.push(format!("Cheer · {bits} bits"));
        }
        lines
    }

    fn preview(&self) -> AnyElement {
        let base_width = preview_width(&self.base.image);
        let width = self
            .overlays
            .iter()
            .map(|overlay| preview_width(&overlay.image))
            .fold(base_width, f32::max);
        let layer = |image: &EmoteImage| {
            let layer_width = preview_width(image);
            remote_image(image.best_for_scale(PREVIEW_SCALE).to_owned())
                .absolute()
                .top_0()
                .left(px((width - layer_width) / 2.))
                .w(px(layer_width))
                .h(px(PREVIEW_HEIGHT))
        };
        div()
            .relative()
            .w(px(width))
            .h(px(PREVIEW_HEIGHT))
            .child(layer(&self.base.image))
            .children(self.overlays.iter().map(|overlay| layer(&overlay.image)))
            .into_any_element()
    }

    fn render(&self, cx: &App) -> AnyElement {
        let prefs = UiPrefs::state(cx);
        let (show_preview, show_details) =
            (prefs.emote_tooltip_preview, prefs.emote_tooltip_details);
        let palette = *cx.palette();
        let secondary = palette.background.opacity(0.8);
        let stacked = show_preview || show_details || !self.overlays.is_empty();
        let name = div()
            .max_w(px(CONTENT_MAX_WIDTH))
            .flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .child(
                svg()
                    .path(provider_icon(self.provider))
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(palette.background),
            )
            .child(div().min_w_0().text_center().child(self.base.code.clone()));
        let small = |text: String| {
            div()
                .max_w(px(CONTENT_MAX_WIDTH))
                .text_center()
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(secondary)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .when(stacked, |this| this.gap_1())
            .when(show_preview, |this| this.child(self.preview()))
            .child(name)
            .when(!self.overlays.is_empty(), |this| {
                let names = self
                    .overlays
                    .iter()
                    .map(|overlay| overlay.code.as_ref())
                    .collect::<Vec<_>>()
                    .join(", ");
                this.child(small(names))
            })
            .when(show_details, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .children(self.details().into_iter().map(small)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_model::ImageSize;

    fn image(width: u32, height: u32) -> EmoteImage {
        EmoteImage {
            url_1x: "1x".into(),
            url_2x: Some("2x".into()),
            url_4x: Some("4x".into()),
            size_1x: Some(ImageSize { width, height }),
        }
    }

    #[test]
    fn preview_width_follows_aspect_ratio_and_caps() {
        assert_eq!(preview_width(&image(28, 28)), PREVIEW_HEIGHT);
        assert_eq!(preview_width(&image(56, 28)), PREVIEW_HEIGHT * 2.);
        assert_eq!(preview_width(&image(500, 28)), PREVIEW_MAX_WIDTH);
        let mut unsized_image = image(1, 1);
        unsized_image.size_1x = None;
        assert_eq!(preview_width(&unsized_image), PREVIEW_HEIGHT);
    }

    #[test]
    fn details_list_known_metadata() {
        let emote = CatalogEmote {
            id: "1".into(),
            code: "RainTime".into(),
            provider: EmoteProvider::SevenTv,
            image: image(28, 28),
            zero_width: true,
            listed: true,
            animated: Some(true),
            owner: Some(EmoteOwner {
                id: None,
                login: Some("ayy".into()),
                display_name: Some(" ".into()),
            }),
            aliases: Vec::new(),
        };
        assert_eq!(
            EmoteTooltip::from_catalog(&emote).details(),
            vec!["7TV emote", "By ayy", "Zero-width"]
        );
    }
}
