use std::time::{Duration, Instant};

use gpui_kit::base::{Scrollbar, ScrollbarHandle};
use gpui_kit::{
    App, Bounds, DispatchPhase, Div, ElementId, Entity, Hsla, IntoElement, Modifiers,
    ParentElement, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, ScrollHandle,
    ScrollSource, Styled, TouchPhase, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, point, px, size,
};

const WHEEL_SMOOTHING: Duration = Duration::from_millis(45);
const WHEEL_SETTLE_LINES: f32 = 0.04;
const WHEEL_MAX_STEP: Duration = Duration::from_millis(50);
const EDGE_FADE: f32 = 32.;

pub fn vertical_scrollbar<H: ScrollbarHandle + Clone>(id: impl Into<ElementId>, handle: &H) -> Div {
    div()
        .absolute()
        .size_0()
        .child(Scrollbar::vertical(handle).id(id))
}

pub fn edge_fade(handle: &ScrollHandle, color: Hsla) -> impl IntoElement {
    let handle = handle.clone();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (top, bottom) = edge_strength(handle.offset().y, handle.max_offset().y);
            let height = px(EDGE_FADE).min(bounds.size.height / 2.);
            let edge = |origin: Point<Pixels>, angle: f32, strength: f32| {
                fill(
                    Bounds::new(origin, size(bounds.size.width, height)),
                    linear_gradient(
                        angle,
                        linear_color_stop(color.opacity(strength), 0.),
                        linear_color_stop(color.opacity(0.), 1.),
                    ),
                )
            };
            if top > 0. {
                window.paint_quad(edge(bounds.origin, 180., top));
            }
            if bottom > 0. {
                window.paint_quad(edge(
                    bounds.bottom_left() - point(px(0.), height),
                    0.,
                    bottom,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
}

fn edge_strength(offset: Pixels, max: Pixels) -> (f32, f32) {
    let above = f32::from(-offset).max(0.);
    let below = (f32::from(max) - above).max(0.);
    ((above / EDGE_FADE).min(1.), (below / EDGE_FADE).min(1.))
}

pub fn scroll_handle(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> ScrollHandle {
    window
        .use_keyed_state(id, cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone()
}

#[derive(Default)]
struct Wheel {
    pending: Point<f32>,
    modifiers: Modifiers,
    last_step: Option<Instant>,
    running: bool,
    replaying: bool,
}

impl Wheel {
    fn push(&mut self, lines: Point<f32>, modifiers: Modifiers, now: Instant) {
        if self.modifiers != modifiers {
            self.pending = Point::default();
            self.modifiers = modifiers;
        }
        self.pending.x = accumulate(self.pending.x, lines.x);
        self.pending.y = accumulate(self.pending.y, lines.y);
        if !self.running {
            self.last_step = Some(now);
        }
    }

    fn step(&mut self, now: Instant) -> Point<f32> {
        let elapsed = self
            .last_step
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last))
            .min(WHEEL_MAX_STEP);
        self.last_step = Some(now);
        let fraction = 1. - (-elapsed.as_secs_f32() / WHEEL_SMOOTHING.as_secs_f32()).exp();
        let emit = point(
            settle(self.pending.x, fraction),
            settle(self.pending.y, fraction),
        );
        self.pending.x -= emit.x;
        self.pending.y -= emit.y;
        emit
    }

    fn settled(&self) -> bool {
        self.pending.x == 0. && self.pending.y == 0.
    }
}

fn accumulate(pending: f32, delta: f32) -> f32 {
    if delta == 0. {
        pending
    } else if pending == 0. || pending.signum() == delta.signum() {
        pending + delta
    } else {
        delta
    }
}

fn settle(pending: f32, fraction: f32) -> f32 {
    let emit = pending * fraction;
    if (pending - emit).abs() < WHEEL_SETTLE_LINES {
        pending
    } else {
        emit
    }
}

fn smoothable(event: &ScrollEvent, cx: &App) -> bool {
    matches!(event.delta, ScrollDelta::Lines(_))
        && event.source == ScrollSource::Pointer
        && !event.modifiers.control
        && !event.modifiers.alt
        && !event.modifiers.platform
        && !event.modifiers.function
        && !cx.reduce_motion()
}

pub fn smooth_wheel() -> impl IntoElement {
    canvas(
        |_, window, cx| window.use_keyed_state("smooth-wheel", cx, |_, _| Wheel::default()),
        |_, wheel, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || wheel.read(cx).replaying
                    || !smoothable(event, cx)
                {
                    return;
                }
                let ScrollDelta::Lines(lines) = event.delta else {
                    return;
                };
                cx.stop_propagation();
                let now = cx.background_executor().now();
                let start = wheel.update(cx, |wheel, _| {
                    wheel.push(lines, event.modifiers, now);
                    !std::mem::replace(&mut wheel.running, true)
                });
                if start {
                    schedule(wheel.clone(), window);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

fn schedule(wheel: Entity<Wheel>, window: &Window) {
    window.on_next_frame(move |window, cx| replay(wheel, window, cx));
}

fn replay(wheel: Entity<Wheel>, window: &mut Window, cx: &mut App) {
    let now = cx.background_executor().now();
    let (lines, modifiers) = wheel.update(cx, |wheel, _| (wheel.step(now), wheel.modifiers));
    if lines.x != 0. || lines.y != 0. {
        wheel.update(cx, |wheel, _| wheel.replaying = true);
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: window.mouse_position(),
                delta: ScrollDelta::Lines(lines),
                modifiers,
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }),
            cx,
        );
        wheel.update(cx, |wheel, _| wheel.replaying = false);
    }
    let settled = wheel.update(cx, |wheel, _| {
        let settled = wheel.settled();
        if settled {
            wheel.running = false;
            wheel.last_step = None;
        }
        settled
    });
    if !settled {
        schedule(wheel, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::prelude::FluentBuilder;
    use gpui_kit::{
        InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
        TestAppContext, px, size,
    };

    struct Padded {
        scroll: ScrollHandle,
        rows: usize,
        bar: bool,
    }

    impl Render for Padded {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            div().size_full().flex().flex_col().child(
                div()
                    .id("padded")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .children((0..self.rows).map(|_| div().h(px(40.)).flex_shrink_0()))
                    .when(self.bar, |el| {
                        el.child(vertical_scrollbar("padded-scrollbar", &self.scroll))
                    }),
            )
        }
    }

    fn max_offset(rows: usize, bar: bool, cx: &mut TestAppContext) -> gpui_kit::Pixels {
        let scroll = ScrollHandle::new();
        let (_, cx) = cx.add_window_view(|_, _| Padded {
            scroll: scroll.clone(),
            rows,
            bar,
        });
        cx.simulate_resize(size(px(200.), px(400.)));
        cx.run_until_parked();
        scroll.max_offset().y
    }

    #[test]
    fn edges_fade_in_with_the_distance_left_to_scroll() {
        assert_eq!(edge_strength(px(0.), px(0.)), (0., 0.));
        assert_eq!(edge_strength(px(0.), px(200.)), (0., 1.));
        assert_eq!(edge_strength(px(-16.), px(200.)), (0.5, 1.));
        assert_eq!(edge_strength(px(-100.), px(200.)), (1., 1.));
        assert_eq!(edge_strength(px(-184.), px(200.)), (1., 0.5));
        assert_eq!(edge_strength(px(-200.), px(200.)), (1., 0.));
    }

    #[gpui_kit::test]
    fn scrollbars_do_not_extend_the_scroll_range(cx: &mut TestAppContext) {
        assert_eq!(max_offset(3, true, cx), px(0.));
        let long = max_offset(20, false, cx);
        assert!(long > px(0.));
        assert_eq!(max_offset(20, true, cx), long);
    }

    fn total(wheel: &mut Wheel, start: Instant) -> (Point<f32>, usize) {
        let mut sum = Point::default();
        let mut frames = 0;
        let mut now = start;
        while !wheel.settled() {
            now += Duration::from_millis(8);
            let emit = wheel.step(now);
            sum.x += emit.x;
            sum.y += emit.y;
            frames += 1;
            assert!(frames < 500, "wheel never settled");
        }
        (sum, frames)
    }

    #[test]
    fn a_wheel_tick_is_spread_over_frames_without_losing_distance() {
        let start = Instant::now();
        let mut wheel = Wheel::default();
        wheel.push(point(0., -3.), Modifiers::default(), start);
        let (sum, frames) = total(&mut wheel, start);
        assert!((sum.y + 3.).abs() < 1e-4);
        assert_eq!(sum.x, 0.);
        assert!(frames > 4);
    }

    #[test]
    fn ticks_in_the_same_direction_accumulate() {
        let start = Instant::now();
        let mut wheel = Wheel::default();
        wheel.push(point(0., 2.), Modifiers::default(), start);
        wheel.push(point(0., 2.), Modifiers::default(), start);
        let (sum, _) = total(&mut wheel, start);
        assert!((sum.y - 4.).abs() < 1e-4);
    }

    #[test]
    fn reversing_direction_drops_the_remaining_distance() {
        let start = Instant::now();
        let mut wheel = Wheel::default();
        wheel.push(point(0., 3.), Modifiers::default(), start);
        let first = wheel.step(start + Duration::from_millis(8));
        wheel.push(point(0., -1.), Modifiers::default(), start);
        let (rest, _) = total(&mut wheel, start + Duration::from_millis(8));
        assert!(first.y > 0.);
        assert!((rest.y + 1.).abs() < 1e-4);
    }

    #[test]
    fn changing_modifiers_restarts_the_motion() {
        let start = Instant::now();
        let mut wheel = Wheel::default();
        wheel.push(point(0., 3.), Modifiers::default(), start);
        wheel.push(point(0., 1.), Modifiers::shift(), start);
        let (sum, _) = total(&mut wheel, start);
        assert!((sum.y - 1.).abs() < 1e-4);
        assert_eq!(wheel.modifiers, Modifiers::shift());
    }
}
