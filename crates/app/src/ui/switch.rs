use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, transparent_black,
};

use crate::theme::ActivePalette;
use crate::ui::motion;

const TRACK_WIDTH: f32 = 32.;
const TRACK_HEIGHT: f32 = 18.4;
const THUMB_SIZE: f32 = 16.;
const THUMB_TRAVEL: f32 = THUMB_SIZE - 2.;

type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            disabled: false,
            on_change: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            checked,
            disabled,
            on_change,
        } = self;
        let palette = *cx.palette();
        let progress = motion::value(
            ElementId::NamedChild(Arc::new(id.clone()), "switch-progress".into()),
            if checked { 1. } else { 0. },
            motion::colors(),
            window,
            cx,
        );
        let unchecked_track = if palette.is_dark {
            palette.input.opacity(0.8)
        } else {
            palette.input
        };
        let thumb = match (palette.is_dark, checked) {
            (true, true) => palette.primary_foreground,
            (true, false) => palette.foreground,
            (false, _) => palette.background,
        };
        let interactive = !disabled && on_change.is_some();
        div()
            .id(id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .w(px(TRACK_WIDTH))
            .h(px(TRACK_HEIGHT))
            .rounded_full()
            .border_1()
            .border_color(transparent_black())
            .bg(motion::mix(unchecked_track, palette.primary, progress))
            .when(disabled, |this| this.opacity(0.5))
            .when_some(on_change.filter(|_| interactive), |this, on_change| {
                this.cursor_pointer()
                    .on_click(move |_, window, cx| on_change(!checked, window, cx))
            })
            .child(
                div()
                    .ml(px(THUMB_TRAVEL * progress))
                    .size(px(THUMB_SIZE))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(thumb),
            )
    }
}
