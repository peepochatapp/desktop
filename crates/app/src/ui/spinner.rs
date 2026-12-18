use std::time::Duration;

use gpui_kit::{Hsla, Pixels, Styled, Svg, TimedTransformation, Transformation, svg};

const SPIN_PERIOD: Duration = Duration::from_secs(1);

pub fn spinner(size: Pixels, color: Hsla) -> Svg {
    svg()
        .path("icons/loader-circle.svg")
        .flex_shrink_0()
        .size(size)
        .text_color(color)
        .with_timed_transformation(TimedTransformation::rotation(
            SPIN_PERIOD,
            Transformation::default(),
        ))
}
