use std::time::Instant;

use gpui_kit::{
    App, Bounds, Corners, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Refineable, SharedString, Style, StyleRefinement, Styled, Window, point, size,
};

use super::store::{ImageStatus, ImageStore};

pub struct RemoteImage {
    url: SharedString,
    style: StyleRefinement,
    corner_radius: Pixels,
}

pub fn remote_image(url: impl Into<SharedString>) -> RemoteImage {
    RemoteImage {
        url: url.into(),
        style: StyleRefinement::default(),
        corner_radius: Pixels::ZERO,
    }
}

impl RemoteImage {
    pub fn corner_radius(mut self, radius: Pixels) -> Self {
        self.corner_radius = radius;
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
        let style = self.resolved_style();
        let url = self.url.clone();
        let corners = if self.corner_radius > Pixels::ZERO {
            Corners::all(self.corner_radius)
        } else {
            style.corner_radii.to_pixels(window.rem_size())
        };
        style.paint(bounds, window, cx, |window, cx| {
            let loaded = match ImageStore::get(&url, cx) {
                ImageStatus::Ready(loaded) => loaded,
                ImageStatus::Loading | ImageStatus::Failed => return,
            };
            let fitted = contain(bounds, loaded.width as f32, loaded.height as f32);
            let frame = match &loaded.timeline {
                Some(timeline) => {
                    let elapsed = Instant::now().duration_since(ImageStore::epoch(cx));
                    let (index, remaining) = timeline.frame_at(elapsed);
                    ImageStore::request_frame(window, remaining, cx);
                    index
                }
                None => 0,
            };
            if let Err(error) =
                window.paint_image(fitted, fitted, corners, loaded.image.clone(), frame, false)
            {
                tracing::debug!(%error, url = %url, "failed to paint image");
            }
        });
    }
}

impl RemoteImage {
    fn resolved_style(&self) -> Style {
        let mut style = Style::default();
        style.refine(&self.style);
        style
    }
}

fn contain(bounds: Bounds<Pixels>, width: f32, height: f32) -> Bounds<Pixels> {
    if width <= 0.0 || height <= 0.0 {
        return bounds;
    }
    let scale = (f32::from(bounds.size.width) / width).min(f32::from(bounds.size.height) / height);
    let fitted = size(Pixels::from(width * scale), Pixels::from(height * scale));
    let origin = point(
        bounds.origin.x + (bounds.size.width - fitted.width) / 2.0,
        bounds.origin.y + (bounds.size.height - fitted.height) / 2.0,
    );
    Bounds::new(origin, fitted)
}
