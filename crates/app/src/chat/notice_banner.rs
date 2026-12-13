use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};
use peepochat_irc::send::COMPOSER_NOTICE_AUTO_DISMISS_MS;

use super::row::lucide;
use crate::session::ComposerNotice;
use crate::theme::Palette;
use crate::ui::motion;

pub const BANNER_OFFSET: f32 = 28.;
const BANNER_OVERLAP: f32 = 12.;
const BANNER_LIFT: f32 = 6.;
const MAX_FRAME_STEP: Duration = Duration::from_millis(50);
const RING_SEGMENTS: usize = 64;

pub struct BannerTimer {
    key: (String, String),
    elapsed: Duration,
    last_frame: Option<Instant>,
}

pub enum BannerTick {
    Idle,
    Running,
    Expired(String),
}

impl BannerTimer {
    fn new(notice: &ComposerNotice) -> Self {
        Self {
            key: (notice.id.clone(), notice.message.clone()),
            elapsed: Duration::ZERO,
            last_frame: None,
        }
    }

    pub fn sync(timer: &mut Option<BannerTimer>, notice: Option<&ComposerNotice>) {
        match notice {
            None => *timer = None,
            Some(notice) => {
                let current = timer
                    .as_ref()
                    .is_some_and(|timer| timer.key.0 == notice.id && timer.key.1 == notice.message);
                if !current {
                    *timer = Some(BannerTimer::new(notice));
                }
            }
        }
    }

    pub fn tick(&mut self, active: bool, now: Instant) -> BannerTick {
        if !active {
            self.last_frame = None;
            return BannerTick::Idle;
        }
        if let Some(last) = self.last_frame {
            self.elapsed += now.saturating_duration_since(last).min(MAX_FRAME_STEP);
        }
        self.last_frame = Some(now);
        if self.elapsed >= Self::duration() {
            return BannerTick::Expired(self.key.0.clone());
        }
        BannerTick::Running
    }

    pub fn progress(&self) -> f32 {
        (self.elapsed.as_secs_f32() / Self::duration().as_secs_f32()).clamp(0., 1.)
    }

    fn duration() -> Duration {
        Duration::from_millis(COMPOSER_NOTICE_AUTO_DISMISS_MS)
    }
}

pub struct BannerProps {
    pub message: String,
    pub queue_count: usize,
    pub progress: f32,
    pub hovered: bool,
    pub lift: f32,
}

pub fn render_banner(
    props: BannerProps,
    palette: &Palette,
    on_hover: impl Fn(&bool, &mut Window, &mut gpui_kit::App) + 'static,
    on_dismiss: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let hovered = props.hovered;
    let lift = props.lift.clamp(0., 1.);
    let ring_size = if hovered { 18. } else { 14. };
    let stroke = if hovered { 1.5 } else { 1.25 };
    let remaining = 1. - props.progress;
    let track = palette.border;
    let fill = palette.muted_foreground;
    let resting = palette
        .background
        .opacity(if palette.is_dark { 0.5 } else { 0.8 });
    let card = div()
        .w_full()
        .pb(px(BANNER_OVERLAP * (1. - lift)))
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(motion::mix(
            palette.border.opacity(0.5),
            palette.border,
            lift,
        ))
        .bg(motion::mix(resting, palette.popover, lift))
        .when(lift > 0.01, |this| this.shadow_md())
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2p5()
                .min_h(px(BANNER_OFFSET - 2.))
                .py(px(4.))
                .flex_shrink_0()
                .child(
                    lucide("info")
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(palette.muted_foreground.opacity(0.7)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .when(!hovered, |this| this.truncate())
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(palette.muted_foreground)
                        .child(SharedString::from(props.message)),
                )
                .when(props.queue_count > 1, |this| {
                    this.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(palette.muted_foreground.opacity(0.7))
                            .child(format!("1/{}", props.queue_count)),
                    )
                })
                .child(
                    div()
                        .id("composer-notice-dismiss")
                        .relative()
                        .flex_shrink_0()
                        .size(px(ring_size))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .text_color(palette.muted_foreground)
                        .hover(|style| style.text_color(palette.foreground))
                        .on_click(on_dismiss)
                        .child(
                            progress_ring(remaining, px(ring_size), stroke, track, fill)
                                .absolute()
                                .top_0()
                                .left_0(),
                        )
                        .when(hovered, |this| this.child(lucide("x").size(px(10.)))),
                ),
        );
    div()
        .id("composer-notice-banner")
        .test_support()
        .absolute()
        .left_0()
        .right_0()
        .bottom_full()
        .mb(px(-BANNER_OVERLAP))
        .pt(px(BANNER_LIFT * (1. - lift)))
        .pb(px((BANNER_LIFT + BANNER_OVERLAP) * lift))
        .on_hover(on_hover)
        .child(card)
        .into_any_element()
}

fn progress_ring(
    remaining: f32,
    size: Pixels,
    stroke: f32,
    track: Hsla,
    fill: Hsla,
) -> gpui_kit::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = (f32::from(size) - stroke) / 2.;
            if let Some(path) = arc_path(center, radius, stroke, 1.) {
                window.paint_path(path, track);
            }
            if remaining > 0.
                && let Some(path) = arc_path(center, radius, stroke, remaining)
            {
                window.paint_path(path, fill);
            }
        },
    )
    .size(size)
}

fn arc_path(
    center: gpui_kit::Point<Pixels>,
    radius: f32,
    stroke: f32,
    fraction: f32,
) -> Option<gpui_kit::Path> {
    let fraction = fraction.clamp(0., 1.);
    let segments = ((RING_SEGMENTS as f32 * fraction).ceil() as usize).max(1);
    let mut builder = PathBuilder::stroke(px(stroke));
    for index in 0..=segments {
        let angle = -TAU / 4. + TAU * fraction * index as f32 / segments as f32;
        let at = point(
            center.x + px(radius * angle.cos()),
            center.y + px(radius * angle.sin()),
        );
        if index == 0 {
            builder.move_to(at);
        } else {
            builder.line_to(at);
        }
    }
    builder.build().ok()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{BannerTick, BannerTimer};
    use crate::session::ComposerNotice;

    #[gpui_kit::test]
    fn long_notice_expands_upward_only_on_hover(cx: &mut gpui_kit::TestAppContext) {
        use crate::theme::{ColorScheme, Palette};
        use gpui_kit::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

        struct NoticeView {
            hovered: bool,
        }

        impl Render for NoticeView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let hovered = self.hovered;
                let banner = super::render_banner(
                    super::BannerProps {
                        message:
                            "This notice should wrap across several lines in a narrow chat pane."
                                .into(),
                        queue_count: 2,
                        progress: 0.,
                        hovered,
                        lift: if hovered { 1. } else { 0. },
                    },
                    &Palette::build(ColorScheme::ALL[0], true),
                    |_, _, _| {},
                    |_, _, _| {},
                );
                div()
                    .w(px(200.))
                    .pt(px(300.))
                    .child(div().relative().w_full().child(banner))
            }
        }
        let mut bounds = |hovered| {
            let (_, cx) = cx.add_window_view(|_, _| NoticeView { hovered });
            cx.run_until_parked();
            cx.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &"composer-notice-banner".into())
                    .unwrap()
                    .bounds()
            })
        };
        let compact = bounds(false);
        let expanded = bounds(true);
        assert_eq!(
            compact.size.height,
            px(super::BANNER_LIFT + super::BANNER_OFFSET + super::BANNER_OVERLAP)
        );
        assert!(expanded.size.height > compact.size.height);
        assert_eq!(expanded.bottom(), compact.bottom());
    }

    #[test]
    fn timer_accumulates_only_while_active_and_clamps_frame_gaps() {
        let notice = ComposerNotice::new("a", "hello");
        let mut timer = None;
        BannerTimer::sync(&mut timer, Some(&notice));
        let timer_ref = timer.as_mut().unwrap();
        let start = Instant::now();
        assert!(matches!(timer_ref.tick(true, start), BannerTick::Running));
        timer_ref.tick(true, start + Duration::from_secs(30));
        assert_eq!(timer_ref.elapsed, Duration::from_millis(50));
        assert!(matches!(
            timer_ref.tick(false, start + Duration::from_secs(31)),
            BannerTick::Idle
        ));
        timer_ref.tick(true, start + Duration::from_secs(60));
        assert_eq!(timer_ref.elapsed, Duration::from_millis(50));

        let mut now = start + Duration::from_secs(60);
        let expired = loop {
            now += Duration::from_millis(40);
            match timer_ref.tick(true, now) {
                BannerTick::Expired(id) => break id,
                BannerTick::Running => {}
                BannerTick::Idle => unreachable!(),
            }
        };
        assert_eq!(expired, "a");
        assert!((timer_ref.progress() - 1.).abs() < f32::EPSILON);
    }

    #[test]
    fn timer_resets_when_the_front_notice_changes() {
        let mut timer = None;
        BannerTimer::sync(&mut timer, Some(&ComposerNotice::new("a", "one")));
        timer
            .as_mut()
            .unwrap()
            .tick(true, Instant::now() + Duration::from_millis(10));
        timer.as_mut().unwrap().elapsed = Duration::from_secs(2);
        BannerTimer::sync(&mut timer, Some(&ComposerNotice::new("a", "one")));
        assert_eq!(timer.as_ref().unwrap().elapsed, Duration::from_secs(2));
        BannerTimer::sync(&mut timer, Some(&ComposerNotice::new("a", "two")));
        assert_eq!(timer.as_ref().unwrap().elapsed, Duration::ZERO);
        BannerTimer::sync(&mut timer, None);
        assert!(timer.is_none());
    }
}
