use gpui_kit::{
    AnyElement, App, Bounds, Div, ElementId, FontWeight, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill, point,
    prelude::FluentBuilder, px, size,
};

use crate::chat::row::lucide;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{Button, ButtonSize, ButtonVariant, disabled_when, icon_button, surface};
use crate::ui::switch::Switch;
use crate::ui::text::{ShadcnRadius, TailwindText, radius_inner};
use crate::ui::tooltip::{Tooltip, TooltipExt};

pub const SWITCH_LINE_BOX: f32 = 22.4;
const LINK_DASH: f32 = 3.;
const PREVIEW_RADIUS: f32 = 6.;

pub fn tab(children: Vec<AnyElement>) -> AnyElement {
    div()
        .pb_2()
        .flex()
        .flex_col()
        .gap(px(28.))
        .children(children)
        .into_any_element()
}

pub fn section(
    title: &str,
    description: Option<&str>,
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    section_with_actions(title, description, None, content, cx)
}

pub fn section_with_actions(
    title: &str,
    description: Option<&str>,
    actions: Option<AnyElement>,
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let heading = div()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .tw_text_sm()
                .line_height(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.foreground)
                .child(title.to_owned()),
        )
        .when_some(description, |this, description| {
            this.child(
                div()
                    .mt_1()
                    .tw_text_xs()
                    .line_height(px(19.5))
                    .text_color(palette.muted_foreground)
                    .child(description.to_owned()),
            )
        });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(heading)
                .children(actions),
        )
        .child(content)
        .into_any_element()
}

pub fn group(rows: Vec<AnyElement>, cx: &App) -> Div {
    let palette = *cx.palette();
    let count = rows.len();
    let mut container = div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .tw_rounded_lg()
        .border_1()
        .border_color(palette.border)
        .bg(palette.background);
    for (index, row) in rows.into_iter().enumerate() {
        container = container.child(
            div()
                .when(index + 1 < count, |this| {
                    this.border_b_1().border_color(palette.border)
                })
                .child(row),
        );
    }
    container
}

pub fn preview_corner() -> Pixels {
    radius_inner(PREVIEW_RADIUS)
}

pub fn preview_tile(
    id: impl Into<ElementId>,
    selected: bool,
    height: f32,
    preview: Div,
    cx: &App,
) -> Button {
    let palette = *cx.palette();
    surface(id)
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1p5()
        .p_1p5()
        .tw_rounded_lg()
        .border_1()
        .tw_text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .map(|this| {
            if selected {
                let fill = palette.primary.opacity(0.1);
                this.colors(fill, fill)
                    .border_colors(palette.primary, palette.primary)
                    .foreground(palette.foreground, palette.foreground)
            } else {
                this.colors(gpui_kit::transparent_black(), palette.muted)
                    .border_colors(palette.border, palette.border)
                    .foreground(palette.muted_foreground, palette.foreground)
            }
        })
        .child(
            div()
                .h(px(height))
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .tw_rounded_sm()
                .border_1()
                .border_color(palette.border)
                .child(preview),
        )
}

pub fn row_text(title: &str, description: Option<&str>, cx: &App) -> Div {
    let palette = *cx.palette();
    div()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .tw_text_sm()
                .line_height(px(17.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.foreground)
                .child(title.to_owned()),
        )
        .when_some(description, |this, description| {
            this.child(
                div()
                    .mt(px(2.))
                    .tw_text_xs()
                    .line_height(px(16.5))
                    .text_color(palette.muted_foreground)
                    .child(description.to_owned()),
            )
        })
}

pub struct SwitchRow<'a> {
    id: ElementId,
    title: &'a str,
    description: Option<&'a str>,
    icon: Option<&'a str>,
    checked: bool,
    disabled: bool,
}

impl<'a> SwitchRow<'a> {
    pub fn new(id: impl Into<ElementId>, title: &'a str, checked: bool) -> Self {
        Self {
            id: id.into(),
            title,
            description: None,
            icon: None,
            checked,
            disabled: false,
        }
    }

    pub fn description(mut self, description: &'a str) -> Self {
        self.description = Some(description);
        self
    }

    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn render(
        self,
        on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let Self {
            id,
            title,
            description,
            icon,
            checked,
            disabled,
        } = self;
        let palette = *cx.palette();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2p5()
            .when(disabled, |this| this.opacity(0.6))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_3()
                    .when_some(icon, |this, icon| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .text_color(palette.muted_foreground)
                                .when(description.is_some(), |this| this.mt(px(2.)).self_start())
                                .child(lucide(icon).size(px(16.))),
                        )
                    })
                    .child(row_text(title, description, cx)),
            )
            .child(
                div().flex_shrink_0().h(px(SWITCH_LINE_BOX)).child(
                    Switch::new(id, checked)
                        .disabled(disabled)
                        .on_change(on_change),
                ),
            )
            .into_any_element()
    }
}

pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &str,
    value: T,
    options: Vec<(T, Option<&'static str>, String)>,
    large: bool,
    mono: bool,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let mut container = div().flex().flex_wrap().gap_1();
    for (index, (option, icon, label)) in options.into_iter().enumerate() {
        let selected = option == value;
        let on_change = on_change.clone();
        container = container.child(
            surface(SharedString::from(format!("{id}-{index}")))
                .map(|this| {
                    if selected {
                        let fill = palette.primary.opacity(0.1);
                        this.colors(fill, fill)
                            .border_colors(palette.primary, palette.primary)
                            .foreground(palette.foreground, palette.foreground)
                    } else {
                        this.colors(gpui_kit::transparent_black(), palette.muted)
                            .border_colors(palette.border, palette.border)
                            .foreground(palette.muted_foreground, palette.foreground)
                    }
                })
                .flex()
                .items_center()
                .border_1()
                .tw_rounded_md()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .map(|this| {
                    if large {
                        this.gap_2().px_3().py_1p5().tw_text_sm()
                    } else {
                        this.gap_1p5().px_2p5().py_1().tw_text_xs()
                    }
                })
                .on_click(move |_, window, cx| on_change(option, window, cx))
                .when_some(icon, |this, icon| {
                    this.child(
                        lucide(icon)
                            .size(if large { px(16.) } else { px(14.) })
                            .flex_shrink_0(),
                    )
                })
                .child(
                    div()
                        .when(mono, |this| this.font_family(mono_font(cx)))
                        .child(label),
                ),
        );
    }
    container.into_any_element()
}

pub fn slider_row(
    title: &str,
    description: Option<&str>,
    value_label: String,
    slider: AnyElement,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    div()
        .px_3()
        .py_2p5()
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .tw_text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.foreground)
                                .child(title.to_owned()),
                        )
                        .when_some(description, |this, description| {
                            this.child(
                                div()
                                    .mt(px(2.))
                                    .tw_text_xs()
                                    .line_height(px(16.5))
                                    .text_color(palette.muted_foreground)
                                    .child(description.to_owned()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(value_label),
                ),
        )
        .child(div().pt_3().pb_2().child(slider))
        .into_any_element()
}

pub fn link_divider(
    id: &'static str,
    linked: bool,
    label: &'static str,
    on_toggle: Option<impl Fn(&mut Window, &mut App) + 'static>,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let line = if linked {
        div()
            .size_full()
            .bg(palette.primary.opacity(0.6))
            .into_any_element()
    } else {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut x = bounds.left();
                while x < bounds.right() {
                    let width = px(LINK_DASH).min(bounds.right() - x);
                    window.paint_quad(fill(
                        Bounds::new(point(x, bounds.top()), size(width, bounds.size.height)),
                        palette.border,
                    ));
                    x += px(LINK_DASH * 2.);
                }
            },
        )
        .size_full()
        .into_any_element()
    };
    let (border, foreground) = if linked {
        (palette.primary.opacity(0.45), palette.primary)
    } else {
        (palette.border, palette.muted_foreground)
    };
    let fill = palette.background.alpha(1.);
    let toggle = disabled_when(
        surface(id)
            .colors(fill, fill)
            .border_colors(border, border)
            .foreground(foreground, foreground)
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .shadow_xs()
            .app_tooltip(Tooltip::text(label)),
        on_toggle.is_none(),
    )
    .when_some(on_toggle, |this, on_toggle| {
        this.cursor_pointer()
            .on_click(move |_, window, cx| on_toggle(window, cx))
    })
    .child(lucide(if linked { "link-2" } else { "unlink-2" }).size(px(12.)));
    div()
        .relative()
        .h_px()
        .child(line)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(-9.5))
                .flex()
                .justify_center()
                .child(toggle),
        )
        .into_any_element()
}

pub fn select_trigger(id: impl Into<ElementId>, label: String, cx: &App) -> Button {
    let palette = *cx.palette();
    surface(id)
        .map(|this| {
            if palette.is_dark {
                this.colors(palette.input.opacity(0.3), palette.input.opacity(0.5))
            } else {
                let fill = palette.muted.opacity(0.3);
                this.colors(fill, fill)
            }
        })
        .mt_2()
        .w_full()
        .h(px(28.))
        .pl_2p5()
        .pr_2()
        .flex()
        .items_center()
        .justify_between()
        .gap_1p5()
        .tw_rounded_md()
        .border_1()
        .border_color(palette.input)
        .tw_text_sm()
        .text_color(palette.foreground)
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(label))
        .child(
            lucide("chevron-down")
                .size(px(16.))
                .flex_shrink_0()
                .text_color(palette.muted_foreground),
        )
}

pub fn select_row(title: &str, description: Option<&str>, trigger: Button, cx: &App) -> AnyElement {
    div()
        .px_3()
        .py_2p5()
        .child(row_text(title, description, cx))
        .child(trigger)
        .into_any_element()
}

pub fn field_row(
    label: &str,
    description: Option<&str>,
    input: AnyElement,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    div()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .child(
                    div()
                        .tw_text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.foreground)
                        .child(label.to_owned()),
                )
                .when_some(description, |this, description| {
                    this.child(
                        div()
                            .mt(px(2.))
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child(description.to_owned()),
                    )
                }),
        )
        .child(input)
        .into_any_element()
}

pub fn icon_tile(icon: &str, destructive: bool, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    let color = if destructive {
        palette.destructive
    } else {
        palette.primary
    };
    div()
        .size(px(36.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_lg()
        .bg(color.opacity(0.1))
        .text_color(color)
        .child(lucide(icon).size(px(16.)))
        .into_any_element()
}

pub fn pagination(
    id: &str,
    summary: String,
    page: usize,
    pages: usize,
    on_change: impl Fn(&usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let on_change = std::rc::Rc::new(on_change);
    let step = |suffix: &str, icon: &str, target: Option<usize>| {
        let on_change = on_change.clone();
        disabled_when(
            icon_button(
                SharedString::from(format!("{id}-{suffix}")),
                icon,
                ButtonVariant::Outline,
                ButtonSize::IconSm,
                cx,
            ),
            target.is_none(),
        )
        .when_some(target, |this, target| {
            this.on_click(move |_, window, cx| on_change(&target, window, cx))
        })
    };
    let next = (page + 1 < pages).then_some(page + 1);
    div()
        .flex()
        .items_center()
        .justify_between()
        .tw_text_xs()
        .text_color(palette.muted_foreground)
        .child(format!("{summary} · page {} of {pages}", page + 1))
        .child(
            div()
                .flex()
                .gap_1()
                .child(step("prev", "chevron-left", page.checked_sub(1)))
                .child(step("next", "chevron-right", next)),
        )
        .into_any_element()
}
