use std::time::Duration;

use gpui_kit::base::animation::Lerp;
use gpui_kit::base::{
    Easing, Presence, PresencePhase, PresenceSample, Transition, TransitionId, transition,
};
use gpui_kit::{App, ElementId, Entity, Hsla, Pixels, Rgba, Window, px};

pub const COLORS_DURATION: Duration = Duration::from_millis(150);
pub const MENU_DURATION: Duration = Duration::from_millis(100);
pub const POPOVER_DURATION: Duration = Duration::from_millis(150);
pub const DIALOG_DURATION: Duration = Duration::from_millis(100);
pub const MENU_EXIT_DURATION: Duration = Duration::from_millis(150);
pub const SLIDE_DISTANCE: Pixels = px(8.);

pub fn tailwind(duration: Duration) -> Transition {
    Transition::new(duration).easing(Easing::CubicBezier {
        x1: 0.4,
        y1: 0.,
        x2: 0.2,
        y2: 1.,
    })
}

pub fn colors() -> Transition {
    tailwind(COLORS_DURATION)
}

pub fn cubic_bezier(duration: Duration, x1: f32, y1: f32, x2: f32, y2: f32) -> Transition {
    Transition::new(duration).easing(Easing::CubicBezier { x1, y1, x2, y2 })
}

pub fn animate(duration: Duration) -> Transition {
    Transition::new(duration).easing(Easing::Ease)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Premultiplied {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl From<Hsla> for Premultiplied {
    fn from(color: Hsla) -> Self {
        let rgba = Rgba::from(color);
        Self {
            r: rgba.r * rgba.a,
            g: rgba.g * rgba.a,
            b: rgba.b * rgba.a,
            a: rgba.a,
        }
    }
}

impl From<Premultiplied> for Hsla {
    fn from(color: Premultiplied) -> Self {
        if color.a <= f32::EPSILON {
            return gpui_kit::transparent_black();
        }
        Hsla::from(Rgba {
            r: (color.r / color.a).clamp(0., 1.),
            g: (color.g / color.a).clamp(0., 1.),
            b: (color.b / color.a).clamp(0., 1.),
            a: color.a.clamp(0., 1.),
        })
    }
}

impl Lerp for Premultiplied {
    fn lerp(&self, target: &Self, t: f32) -> Self {
        Self {
            r: self.r.lerp(&target.r, t),
            g: self.g.lerp(&target.g, t),
            b: self.b.lerp(&target.b, t),
            a: self.a.lerp(&target.a, t),
        }
    }
}

pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    Premultiplied::from(from)
        .lerp(&Premultiplied::from(to), t)
        .into()
}

pub fn color(
    id: impl Into<TransitionId>,
    target: Hsla,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> Hsla {
    transition(id, Premultiplied::from(target), policy, window, cx).into()
}

pub fn value(
    id: impl Into<TransitionId>,
    target: f32,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    transition(id, target, policy, window, cx)
}

pub fn presence(
    id: impl Into<TransitionId>,
    present: bool,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> PresenceSample {
    Presence::new(id, present)
        .transition(policy)
        .sample(window, cx)
}

pub fn presence_progress(sample: PresenceSample) -> f32 {
    match sample.phase {
        PresencePhase::Present => 1.,
        PresencePhase::Absent => 0.,
        PresencePhase::Entering | PresencePhase::Exiting => sample.progress.clamp(0., 1.),
    }
}

#[derive(Clone)]
pub struct Hover {
    state: Entity<bool>,
    pub progress: f32,
}

impl Hover {
    pub fn hovered(&self, cx: &App) -> bool {
        *self.state.read(cx)
    }

    pub fn listener(&self) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let state = self.state.clone();
        move |hovered: &bool, window: &mut Window, cx: &mut App| {
            let hovered = *hovered;
            if *state.read(cx) != hovered {
                state.update(cx, |state, _| *state = hovered);
                window.refresh();
            }
        }
    }
}

pub fn hover(
    id: impl Into<ElementId>,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> Hover {
    let id = id.into();
    let state = window.use_keyed_state(
        ElementId::NamedChild(std::sync::Arc::new(id.clone()), "hover".into()),
        cx,
        |_, _| false,
    );
    let hovered = *state.read(cx);
    let progress = value(
        ElementId::NamedChild(std::sync::Arc::new(id), "hover-progress".into()),
        if hovered { 1. } else { 0. },
        policy,
        window,
        cx,
    );
    Hover { state, progress }
}

pub fn brighten(color: Hsla, factor: f32) -> Hsla {
    let rgba = Rgba::from(color);
    Hsla::from(Rgba {
        r: (rgba.r * factor).clamp(0., 1.),
        g: (rgba.g * factor).clamp(0., 1.),
        b: (rgba.b * factor).clamp(0., 1.),
        a: rgba.a,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideFrom {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entrance {
    pub opacity: f32,
    pub offset_x: Pixels,
    pub offset_y: Pixels,
}

impl Entrance {
    pub fn new(progress: f32, slide: Option<SlideFrom>, distance: Pixels) -> Self {
        let remaining = distance * (1. - progress.clamp(0., 1.));
        let (offset_x, offset_y) = match slide {
            Some(SlideFrom::Top) => (Pixels::ZERO, -remaining),
            Some(SlideFrom::Bottom) => (Pixels::ZERO, remaining),
            None => (Pixels::ZERO, Pixels::ZERO),
        };
        Self {
            opacity: progress.clamp(0., 1.),
            offset_x,
            offset_y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_from_transparent_keeps_the_target_hue() {
        let target = gpui_kit::hsla(0.75, 0.6, 0.5, 1.);
        let halfway = mix(gpui_kit::transparent_black(), target, 0.5);
        let expected = Rgba::from(target);
        let actual = Rgba::from(halfway);
        assert!((actual.a - 0.5).abs() < 0.001);
        assert!((actual.r - expected.r).abs() < 0.01);
        assert!((actual.g - expected.g).abs() < 0.01);
        assert!((actual.b - expected.b).abs() < 0.01);
    }

    #[test]
    fn entrance_slides_toward_rest() {
        let start = Entrance::new(0., Some(SlideFrom::Top), px(8.));
        assert_eq!(start.offset_y, px(-8.));
        assert_eq!(start.opacity, 0.);
        let end = Entrance::new(1., Some(SlideFrom::Top), px(8.));
        assert_eq!(end.offset_y, Pixels::ZERO);
        assert_eq!(end.opacity, 1.);
    }
}
