use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::base::{Placement, Positioner};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, DispatchPhase, Entity, Global, GlobalElementId,
    HitboxBehavior, IntoElement, MouseDownEvent, MouseExitEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Render, SharedString, Styled, Task, WeakEntity, Window, WindowId, canvas,
    deferred, div, point, prelude::FluentBuilder, px,
};

use crate::theme::{ActivePalette, UI_FONT_FAMILY};
use crate::ui::layers;
use crate::ui::text::{ShadcnRadius, TailwindText};

const ARROW_DEPTH: f32 = 5.;
const ARROW_HALF_WIDTH: f32 = 5.;
const VIEWPORT_MARGIN: f32 = 8.;

type Builder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type ShowHandler = Rc<dyn Fn(&mut App) -> Option<Task<()>>>;

#[derive(Clone)]
pub struct Tooltip {
    build: Builder,
    placement: Placement,
    arrow: bool,
    offset: Pixels,
    padding_x: Pixels,
    padding_y: Pixels,
    max_width: Pixels,
    on_show: Option<ShowHandler>,
}

impl Tooltip {
    pub fn text(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self::element(move |_, _| text.clone())
    }

    pub fn element<E: IntoElement>(build: impl Fn(&mut Window, &mut App) -> E + 'static) -> Self {
        Self {
            build: Rc::new(move |window, cx| build(window, cx).into_any_element()),
            placement: Placement::Top,
            arrow: true,
            offset: px(ARROW_DEPTH),
            padding_x: px(12.),
            padding_y: px(6.),
            max_width: px(320.),
            on_show: None,
        }
    }

    pub fn on_show(mut self, handler: impl Fn(&mut App) -> Option<Task<()>> + 'static) -> Self {
        self.on_show = Some(Rc::new(handler));
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset + if self.arrow { px(ARROW_DEPTH) } else { px(0.) };
        self
    }

    pub fn padding(mut self, x: Pixels, y: Pixels) -> Self {
        self.padding_x = x;
        self.padding_y = y;
        self
    }

    pub fn max_width(mut self, width: Pixels) -> Self {
        self.max_width = width;
        self
    }

    pub fn chat_hover(mut self) -> Self {
        self.arrow = false;
        self.offset = px(4.);
        self.padding_x = px(8.);
        self.padding_y = px(4.);
        self
    }
}

pub trait TooltipExt: ParentElement + Sized {
    fn app_tooltip(self, tooltip: Tooltip) -> Self {
        self.child(trigger(tooltip))
    }
}

impl<T: ParentElement + Sized> TooltipExt for T {}

#[derive(Default)]
struct TriggerState {
    bounds: Cell<Bounds<Pixels>>,
    hovered: Cell<bool>,
    suppressed: Cell<bool>,
    shown: Cell<bool>,
    lifetime: RefCell<Weak<()>>,
}

#[derive(Clone, Default)]
struct TriggerSlot {
    state: Rc<TriggerState>,
    lifetime: Rc<()>,
}

fn trigger(tooltip: Tooltip) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let id = window.with_global_id("app-tooltip".into(), |id, _| id.clone());
            let slot = window.with_element_state(&id, |slot: Option<TriggerSlot>, _| {
                let slot = slot.unwrap_or_default();
                (slot.clone(), slot)
            });
            let state = slot.state.clone();
            *state.lifetime.borrow_mut() = Rc::downgrade(&slot.lifetime);
            let moved = state.bounds.replace(bounds) != bounds;
            if moved && state.shown.get() {
                window.on_next_frame(|window, _| window.refresh());
            }
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            (id, state, hitbox)
        },
        move |_, (id, state, hitbox), window, cx| {
            let tooltip = tooltip.clone();
            let update = Rc::new({
                let state = state.clone();
                move |hovered: bool, window: &mut Window, cx: &mut App| {
                    if state.hovered.replace(hovered) == hovered {
                        return;
                    }
                    let Some(layer) = TooltipLayer::for_window(window, cx) else {
                        return;
                    };
                    if !hovered {
                        state.suppressed.set(false);
                        layer.update(cx, |layer, cx| layer.hide(&id, cx));
                    } else if !state.suppressed.get() {
                        let request = ActiveTooltip {
                            owner: id.clone(),
                            state: state.clone(),
                            tooltip: tooltip.clone(),
                            _task: None,
                        };
                        layer.update(cx, |layer, cx| layer.show(request, cx));
                    }
                }
            });

            let hovered = !cx.has_active_drag() && hitbox.is_hovered(window);
            if hovered != state.hovered.get() {
                let update = update.clone();
                window.defer(cx, move |window, cx| update(hovered, window, cx));
            }

            window.on_mouse_event({
                let update = update.clone();
                let hitbox = hitbox.clone();
                move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let hovered = !cx.has_active_drag() && hitbox.is_hovered(window);
                        update(hovered, window, cx);
                    }
                }
            });
            window.on_mouse_event({
                let update = update.clone();
                move |_: &MouseExitEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        update(false, window, cx);
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.is_hovered(window) {
                    return;
                }
                state.suppressed.set(true);
                if state.shown.get()
                    && let Some(layer) = TooltipLayer::for_window(window, cx)
                {
                    layer.update(cx, |layer, cx| layer.dismiss(&state, cx));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

struct ActiveTooltip {
    owner: GlobalElementId,
    state: Rc<TriggerState>,
    tooltip: Tooltip,
    _task: Option<Task<()>>,
}

#[derive(Default)]
struct TooltipLayers(HashMap<WindowId, WeakEntity<TooltipLayer>>);

impl Global for TooltipLayers {}

pub struct TooltipLayer {
    active: Option<ActiveTooltip>,
}

impl TooltipLayer {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let layer = cx.new(|_| Self { active: None });
        let layers = &mut cx.default_global::<TooltipLayers>().0;
        layers.retain(|_, layer| layer.upgrade().is_some());
        layers.insert(window.window_handle().window_id(), layer.downgrade());
        layer
    }

    fn for_window(window: &Window, cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<TooltipLayers>()?
            .0
            .get(&window.window_handle().window_id())?
            .upgrade()
    }

    fn show(&mut self, mut request: ActiveTooltip, cx: &mut Context<Self>) {
        request._task = request
            .tooltip
            .on_show
            .clone()
            .and_then(|handler| handler(cx));
        if let Some(previous) = self.active.take() {
            previous.state.shown.set(false);
        }
        request.state.shown.set(true);
        self.active = Some(request);
        cx.notify();
    }

    fn hide(&mut self, owner: &GlobalElementId, cx: &mut Context<Self>) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| &active.owner == owner)
        {
            self.clear(cx);
        }
    }

    fn dismiss(&mut self, state: &Rc<TriggerState>, cx: &mut Context<Self>) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(&active.state, state))
        {
            self.clear(cx);
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.active.take() {
            active.state.shown.set(false);
            cx.notify();
        }
    }
}

#[cfg(test)]
pub(crate) fn is_tooltip_shown(window: &Window, cx: &App) -> bool {
    TooltipLayer::for_window(window, cx).is_some_and(|layer| layer.read(cx).active.is_some())
}

fn arrow_path(
    surface: Bounds<Pixels>,
    trigger: Bounds<Pixels>,
    placement: Placement,
) -> Option<gpui_kit::Path> {
    let depth = px(ARROW_DEPTH);
    let half = px(ARROW_HALF_WIDTH);
    let inset = px(6.) + half;
    let clamp = |value: Pixels, start: Pixels, end: Pixels| {
        if end < start {
            (start + end) / 2.
        } else {
            value.clamp(start, end)
        }
    };
    let center = trigger.center();
    let overlap = px(1.);
    let (base_a, base_b, tip) = match placement {
        Placement::Top | Placement::Bottom => {
            let x = clamp(center.x, surface.left() + inset, surface.right() - inset);
            let (edge, tip_y) = if placement == Placement::Top {
                (surface.bottom() - overlap, surface.bottom() + depth)
            } else {
                (surface.top() + overlap, surface.top() - depth)
            };
            (
                point(x - half, edge),
                point(x + half, edge),
                point(x, tip_y),
            )
        }
        Placement::Left | Placement::Right => {
            let y = clamp(center.y, surface.top() + inset, surface.bottom() - inset);
            let (edge, tip_x) = if placement == Placement::Right {
                (surface.left() + overlap, surface.left() - depth)
            } else {
                (surface.right() - overlap, surface.right() + depth)
            };
            (
                point(edge, y - half),
                point(edge, y + half),
                point(tip_x, y),
            )
        }
    };
    let mut builder = PathBuilder::fill();
    builder.move_to(base_a);
    builder.line_to(tip);
    builder.line_to(base_b);
    builder.close();
    builder.build().ok()
}

impl Render for TooltipLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active) = self.active.as_ref() else {
            return div().into_any_element();
        };
        let lifetime = active.state.lifetime.borrow().clone();
        let owner = active.owner.clone();
        let layer = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            if lifetime.upgrade().is_none() {
                let _ = layer.update(cx, |layer, cx| layer.hide(&owner, cx));
            }
        });

        let palette = *cx.palette();
        let trigger = active.state.bounds.get();
        let tooltip = active.tooltip.clone();
        let content = (tooltip.build)(window, cx);
        let resolved: Rc<Cell<Option<Placement>>> = Rc::default();
        let arrow_side = resolved.clone();
        let arrow_color = palette.foreground;

        let surface = div()
            .relative()
            .max_w(tooltip.max_width)
            .px(tooltip.padding_x)
            .py(tooltip.padding_y)
            .tw_rounded_md()
            .bg(palette.foreground)
            .text_color(palette.background)
            .font_family(UI_FONT_FAMILY)
            .tw_text_xs()
            .child(content)
            .when(tooltip.arrow, |this| {
                this.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let Some(placement) = arrow_side.get() else {
                                return;
                            };
                            if let Some(path) = arrow_path(bounds, trigger, placement) {
                                window.paint_path(path, arrow_color);
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            });

        deferred(
            Positioner::side(trigger)
                .placement(tooltip.placement)
                .offset(tooltip.offset)
                .margin(px(VIEWPORT_MARGIN))
                .on_position(move |position| resolved.set(position.placement))
                .child(surface),
        )
        .with_priority(layers::TOOLTIP)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::size;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn arrow_points_back_at_the_trigger() {
        let trigger = bounds(0., 100., 44., 44.);
        let surface = bounds(49., 110., 120., 24.);
        assert!(arrow_path(surface, trigger, Placement::Right).is_some());
        let surface = bounds(-20., 60., 120., 24.);
        assert!(arrow_path(surface, trigger, Placement::Top).is_some());
        let tiny = bounds(0., 0., 4., 4.);
        assert!(arrow_path(tiny, trigger, Placement::Bottom).is_some());
    }
}
