use std::time::Instant;

use gpui_kit::{
    App, Bounds, Corners, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    ObjectFit, Pixels, Refineable, SharedString, Style, StyleRefinement, Styled, Window,
};

use super::store::{ImageStatus, ImageStore};

pub type SizedVariant = fn(&str, u32) -> Option<String>;

pub struct RemoteImage {
    url: SharedString,
    style: StyleRefinement,
    corner_radius: Pixels,
    fit: ObjectFit,
    redirects: bool,
    variant: Option<SizedVariant>,
}

pub fn remote_image(url: impl Into<SharedString>) -> RemoteImage {
    RemoteImage {
        url: url.into(),
        style: StyleRefinement::default(),
        corner_radius: Pixels::ZERO,
        fit: ObjectFit::Contain,
        redirects: true,
        variant: None,
    }
}

impl RemoteImage {
    pub fn object_fit(mut self, fit: ObjectFit) -> Self {
        self.fit = fit;
        self
    }

    pub fn without_redirects(mut self) -> Self {
        self.redirects = false;
        self
    }

    pub fn corner_radius(mut self, radius: Pixels) -> Self {
        self.corner_radius = radius;
        self
    }

    pub fn sized_variant(mut self, variant: SizedVariant) -> Self {
        self.variant = Some(variant);
        self
    }
}

impl Styled for RemoteImage {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for RemoteImage {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(self.resolved_style(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let variant = self.variant_url(bounds, window.scale_factor());
        if bounds.intersect(&window.content_mask().bounds).is_empty() {
            let url = variant.as_ref().unwrap_or(&self.url);
            let _ = ImageStore::get_with(url, self.redirects, cx);
            return;
        }
        let style = self.resolved_style();
        let url = self.url.clone();
        let corners = if self.corner_radius > Pixels::ZERO {
            Corners::all(self.corner_radius)
        } else {
            style.corner_radii.to_pixels(window.rem_size())
        };
        style.paint(bounds, window, cx, |window, cx| {
            let loaded = match self.status(variant.as_ref(), cx) {
                ImageStatus::Ready(loaded) => loaded,
                ImageStatus::Loading | ImageStatus::Failed => return,
            };
            let fitted = self.fit.get_bounds(bounds, loaded.image.size(0));
            let frame = match &loaded.timeline {
                Some(timeline) => {
                    let elapsed = Instant::now().duration_since(ImageStore::epoch(cx));
                    let (index, remaining) = timeline.frame_at(elapsed);
                    ImageStore::request_frame(window, remaining, cx);
                    index
                }
                None => 0,
            };
            if let Err(error) = window.paint_image(
                bounds.intersect(&fitted),
                fitted,
                corners,
                loaded.image.clone(),
                frame,
                false,
            ) {
                tracing::debug!(%error, url = %url, "failed to paint image");
            }
        });
    }
}

impl RemoteImage {
    fn variant_url(&self, bounds: Bounds<Pixels>, scale_factor: f32) -> Option<SharedString> {
        let variant = self.variant?;
        let extent = f32::from(bounds.size.width.max(bounds.size.height)) * scale_factor;
        if !extent.is_finite() || extent <= 0. {
            return None;
        }
        variant(&self.url, extent.ceil() as u32).map(SharedString::from)
    }

    fn status(&self, variant: Option<&SharedString>, cx: &mut App) -> ImageStatus {
        if let Some(variant) = variant {
            match ImageStore::get_with(variant, self.redirects, cx) {
                ImageStatus::Ready(loaded) => return ImageStatus::Ready(loaded),
                ImageStatus::Loading => {
                    return ImageStore::peek_ready(&self.url, cx)
                        .map_or(ImageStatus::Loading, ImageStatus::Ready);
                }
                ImageStatus::Failed => {}
            }
        }
        ImageStore::get_with(&self.url, self.redirects, cx)
    }

    fn resolved_style(&self) -> Style {
        let mut style = Style::default();
        style.refine(&self.style);
        style
    }
}
