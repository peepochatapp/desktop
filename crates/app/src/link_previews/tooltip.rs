use std::rc::Rc;

use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ObjectFit, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};

use super::{LinkPreview, LinkPreviewSettings, PreviewRequest, PreviewStatus, hovered, status};
use crate::images::{ImageStatus, ImageStore, remote_image};
use crate::theme::{ActivePalette, Palette, radius};
use crate::ui::tooltip::Tooltip;
use crate::ui_state::UiPrefs;

const WIDTH: f32 = 288.;
const THUMBNAIL_HEIGHT: f32 = 162.;
const THUMBNAIL_RADIUS: f32 = 4.;
const COVER_MIN_RATIO: f32 = 1.2;

pub fn tooltip(link: &str, cx: &App) -> Option<Tooltip> {
    let request = Rc::new(UiPrefs::state(cx).link_previews.request_for(link)?);
    let shown = request.clone();
    Some(
        Tooltip::element(move |_, cx| render(&request, cx))
            .on_show(move |cx| hovered(&shown.url, cx))
            .chat_hover()
            .padding(px(8.), px(8.))
            .max_width(px(WIDTH + 16.)),
    )
}

#[derive(Debug, Default, PartialEq)]
struct Details {
    title: Option<String>,
    byline: Option<String>,
    description: Option<String>,
}

impl Details {
    fn new(preview: &LinkPreview, site: &str, settings: &LinkPreviewSettings) -> Self {
        let byline: Vec<&str> = [
            creator(preview, site).filter(|_| settings.creator),
            settings.site_name.then_some(site),
        ]
        .into_iter()
        .flatten()
        .collect();
        Self {
            title: preview
                .title
                .clone()
                .filter(|title| settings.title && !title.eq_ignore_ascii_case(site)),
            byline: (!byline.is_empty()).then(|| byline.join(" · ")),
            description: preview.description.clone().filter(|_| settings.description),
        }
    }
}

fn creator<'a>(preview: &'a LinkPreview, site: &str) -> Option<&'a str> {
    preview
        .creator
        .as_deref()
        .filter(|creator| !creator.trim_start_matches('@').eq_ignore_ascii_case(site))
}

fn render(request: &PreviewRequest, cx: &mut App) -> AnyElement {
    let settings = UiPrefs::state(cx).link_previews.clone();
    let palette = *cx.palette();
    match status(&request.url, cx) {
        PreviewStatus::Loading => loading(&settings, &palette),
        PreviewStatus::Failed => unavailable(request, &palette),
        PreviewStatus::Ready(preview) => {
            let image = preview.thumbnail.as_ref().filter(|_| settings.thumbnail);
            let blocked = image
                .filter(|url| !settings.allows_image(url))
                .and_then(|url| url.host_str());
            let thumbnail = image
                .filter(|url| settings.allows_image(url))
                .and_then(|url| thumbnail(url.as_str().to_owned().into(), &palette, cx));
            let details = Details::new(&preview, &request.site, &settings);
            let has_content = thumbnail.is_some()
                || details.title.is_some()
                || details.description.is_some()
                || blocked.is_some()
                || (settings.creator && creator(&preview, &request.site).is_some());
            if has_content {
                ready(thumbnail, details, blocked, &palette)
            } else {
                unavailable(request, &palette)
            }
        }
    }
}

fn bar(width: f32, height: f32, palette: &Palette) -> Skeleton {
    Skeleton::new()
        .w(px(width))
        .h(px(height))
        .rounded(radius(4.))
        .bg(palette.background.opacity(0.2))
}

fn loading(settings: &LinkPreviewSettings, palette: &Palette) -> AnyElement {
    div()
        .w(px(WIDTH))
        .flex()
        .flex_col()
        .gap(px(6.))
        .when(settings.thumbnail, |this| {
            this.child(bar(WIDTH, THUMBNAIL_HEIGHT, palette))
        })
        .when(settings.title, |this| {
            this.child(bar(WIDTH * 0.8, 14., palette))
        })
        .when(settings.creator || settings.site_name, |this| {
            this.child(bar(WIDTH * 0.45, 11., palette))
        })
        .when(settings.description, |this| {
            this.child(bar(WIDTH, 11., palette))
        })
        .into_any_element()
}

fn unavailable(request: &PreviewRequest, palette: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child("No preview available")
        .child(secondary(request.site.clone(), palette))
        .into_any_element()
}

fn ready(
    thumbnail: Option<AnyElement>,
    details: Details,
    blocked: Option<&str>,
    palette: &Palette,
) -> AnyElement {
    let has_text =
        details.title.is_some() || details.byline.is_some() || details.description.is_some();
    div()
        .w(px(WIDTH))
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(thumbnail)
        .when(has_text, |this| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when_some(details.title, |this, title| {
                        this.child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(17.))
                                .font_weight(FontWeight::MEDIUM)
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(title),
                        )
                    })
                    .when_some(details.byline, |this, byline| {
                        this.child(secondary(byline, palette).truncate())
                    })
                    .when_some(details.description, |this, description| {
                        this.child(
                            secondary(description, palette)
                                .line_clamp(4)
                                .text_ellipsis(),
                        )
                    }),
            )
        })
        .when_some(blocked, |this, host| {
            this.child(secondary(
                format!("Thumbnail not loaded because {host} isn't an allowed site."),
                palette,
            ))
        })
        .into_any_element()
}

fn secondary(text: String, palette: &Palette) -> gpui_kit::Div {
    div()
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(palette.background.opacity(0.8))
        .child(text)
}

fn thumbnail(url: SharedString, palette: &Palette, cx: &mut App) -> Option<AnyElement> {
    match ImageStore::get_with(&url, false, cx) {
        ImageStatus::Failed => None,
        ImageStatus::Loading => Some(bar(WIDTH, THUMBNAIL_HEIGHT, palette).into_any_element()),
        ImageStatus::Ready(_) => {
            let covers = ImageStore::peek_size(&url)
                .is_some_and(|(width, height)| width as f32 >= height as f32 * COVER_MIN_RATIO);
            Some(
                div()
                    .w(px(WIDTH))
                    .h(px(THUMBNAIL_HEIGHT))
                    .rounded(radius(THUMBNAIL_RADIUS))
                    .bg(palette.background.opacity(0.1))
                    .child(
                        remote_image(url)
                            .without_redirects()
                            .size_full()
                            .corner_radius(radius(THUMBNAIL_RADIUS))
                            .object_fit(if covers {
                                ObjectFit::Cover
                            } else {
                                ObjectFit::Contain
                            }),
                    )
                    .into_any_element(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_follow_the_settings() {
        let preview = LinkPreview {
            title: Some("Title".into()),
            creator: Some("Creator".into()),
            description: Some("Text".into()),
            thumbnail: None,
        };
        let mut settings = LinkPreviewSettings::default();
        assert_eq!(
            Details::new(&preview, "YouTube", &settings),
            Details {
                title: Some("Title".into()),
                byline: Some("Creator · YouTube".into()),
                description: Some("Text".into()),
            }
        );
        let named_after_site = LinkPreview {
            title: Some("YouTube".into()),
            creator: Some("@youtube".into()),
            ..Default::default()
        };
        assert_eq!(
            Details::new(&named_after_site, "YouTube", &settings),
            Details {
                byline: Some("YouTube".into()),
                ..Default::default()
            }
        );
        settings.site_name = false;
        settings.title = false;
        settings.description = false;
        let details = Details::new(&preview, "YouTube", &settings);
        assert_eq!(details.byline.as_deref(), Some("Creator"));
        assert_eq!((details.title, details.description), (None, None));
        settings.creator = false;
        assert_eq!(
            Details::new(&preview, "YouTube", &settings),
            Details::default()
        );
    }
}
