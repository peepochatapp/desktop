use gpui_kit::{Pixels, Styled, px, relative, rems};

use crate::theme::radius;

pub trait TailwindText: Styled + Sized {
    fn tw_text_xs(self) -> Self {
        self.text_size(rems(0.75)).line_height(relative(1. / 0.75))
    }

    fn tw_text_sm(self) -> Self {
        self.text_size(rems(0.875))
            .line_height(relative(1.25 / 0.875))
    }

    fn tw_text_base(self) -> Self {
        self.text_size(rems(1.)).line_height(relative(1.5))
    }

    fn tw_text_lg(self) -> Self {
        self.text_size(rems(1.125))
            .line_height(relative(1.75 / 1.125))
    }
}

impl<T: Styled> TailwindText for T {}

pub fn radius_inner(outer: f32) -> Pixels {
    (radius(outer) - px(1.)).max(px(0.))
}

pub fn radius_lg_inner() -> Pixels {
    radius_inner(10.)
}

pub trait ShadcnRadius: Styled + Sized {
    fn tw_rounded_sm(self) -> Self {
        self.rounded(radius(6.))
    }
    fn tw_rounded_md(self) -> Self {
        self.rounded(radius(8.))
    }
    fn tw_rounded_lg(self) -> Self {
        self.rounded(radius(10.))
    }
    fn tw_rounded_xl(self) -> Self {
        self.rounded(radius(14.))
    }
}

impl<T: Styled> ShadcnRadius for T {}
