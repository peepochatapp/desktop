use gpui_kit::base::{Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::slider::SliderState;
use gpui_kit::{
    App, ElementId, Entity, IntoElement, ParentElement, RenderOnce, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px, relative, white,
};

use crate::theme::ActivePalette;
use crate::ui::motion;

const TRACK_HEIGHT: f32 = 4.;
const HIT_HEIGHT: f32 = 16.;
const THUMB_SIZE: f32 = 12.;
const RING_WIDTH: f32 = 3.;

#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
}

impl Slider {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            state: state.clone(),
        }
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { state } = self;
        let palette = *cx.palette();
        let entity_id = state.entity_id();
        let progress = state.read(cx).percentage().end.clamp(0., 1.);
        let focus = window
            .use_keyed_state(("peepochat-slider-focus", entity_id), cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let hover = motion::hover(
            ElementId::from(("peepochat-slider-thumb", entity_id)),
            motion::colors(),
            window,
            cx,
        );
        let ring = RING_WIDTH * if focused { 1. } else { hover.progress };

        BaseSlider::new(&state)
            .track_focus(&focus.tab_stop(true))
            .relative()
            .w_full()
            .h(px(TRACK_HEIGHT))
            .child(
                SliderTrack::new(&state)
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px((TRACK_HEIGHT - HIT_HEIGHT) / 2.))
                    .h(px(HIT_HEIGHT))
                    .flex()
                    .items_center()
                    .child(
                        SliderIndicator::new(&state)
                            .relative()
                            .w_full()
                            .h(px(TRACK_HEIGHT))
                            .overflow_hidden()
                            .rounded_full()
                            .bg(palette.muted)
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(relative(progress))
                                    .bg(palette.primary),
                            ),
                    )
                    .child(
                        SliderThumb::new(&state)
                            .absolute()
                            .top(px((HIT_HEIGHT - THUMB_SIZE) / 2.))
                            .left(relative(progress))
                            .ml(px(-THUMB_SIZE * progress))
                            .size(px(THUMB_SIZE))
                            .rounded_full()
                            .border_1()
                            .border_color(palette.ring)
                            .bg(white())
                            .on_hover(hover.listener())
                            .when(ring > 0.01, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(-1. - ring))
                                        .left(px(-1. - ring))
                                        .right(px(-1. - ring))
                                        .bottom(px(-1. - ring))
                                        .rounded_full()
                                        .border(px(ring))
                                        .border_color(palette.ring.opacity(0.5)),
                                )
                            }),
                    ),
            )
    }
}
