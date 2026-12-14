use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, DispatchPhase, Edges, Element, ElementId,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseUpEvent, ParentElement, Pixels, Position, Style, Styled, Window, div, px, size,
};

const HOVER_SLOP: Pixels = px(2.);

type Press = Rc<Cell<Option<MouseButton>>>;

pub struct HoverOverlay {
    id: ElementId,
    build: Option<Box<dyn FnOnce() -> AnyElement>>,
}

pub fn hover_overlay(
    id: impl Into<ElementId>,
    build: impl FnOnce() -> AnyElement + 'static,
) -> HoverOverlay {
    HoverOverlay {
        id: id.into(),
        build: Some(Box::new(build)),
    }
}

pub struct OverlayPrepaint {
    hover_bounds: Bounds<Pixels>,
    press: Press,
    child: Option<AnyElement>,
}

impl Element for HoverOverlay {
    type RequestLayoutState = ();
    type PrepaintState = OverlayPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let hover_bounds = bounds.dilate(HOVER_SLOP);
        let press = match id {
            Some(id) => window.with_element_state(id, |press: Option<Press>, _| {
                let press = press.unwrap_or_default();
                (press.clone(), press)
            }),
            None => Press::default(),
        };
        let active = press.get().is_some() || hover_bounds.contains(&window.mouse_position());
        let child = active.then(|| self.build.take()).flatten().map(|build| {
            let mut child = div()
                .w(bounds.size.width)
                .h(bounds.size.height)
                .child(build())
                .into_any_element();
            child.layout_as_root(
                size(
                    AvailableSpace::Definite(bounds.size.width),
                    AvailableSpace::Definite(bounds.size.height),
                ),
                window,
                cx,
            );
            child.prepaint_at(bounds.origin, window, cx);
            child
        });
        OverlayPrepaint {
            hover_bounds,
            press,
            child,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(child) = prepaint.child.as_mut() else {
            return;
        };
        child.paint(window, cx);
        let hover_bounds = prepaint.hover_bounds;
        let press = prepaint.press.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, _, _| {
            if phase == DispatchPhase::Capture
                && press.get().is_none()
                && hover_bounds.contains(&event.position)
            {
                press.set(Some(event.button));
            }
        });
        let press = prepaint.press.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Capture && press.get() == Some(event.button) {
                press.set(None);
            }
        });
    }
}
