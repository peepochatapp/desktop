use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, anchored, canvas,
    deferred, div, prelude::FluentBuilder, px,
};

use crate::chat::row::lucide;
use crate::theme::{ActivePalette, radius};
use crate::ui::motion::{self, SlideFrom};
use crate::ui::text::{ShadcnRadius, TailwindText};

pub type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub type TriggerBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Open,
    Closing(f32),
}

impl Phase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }

    pub fn opacity(self) -> f32 {
        match self {
            Self::Open => 1.,
            Self::Closing(opacity) => opacity.clamp(0., 1.),
        }
    }
}

pub struct Dismissible<T> {
    open: Option<T>,
    closing: Option<(T, Instant)>,
}

impl<T> Default for Dismissible<T> {
    fn default() -> Self {
        Self {
            open: None,
            closing: None,
        }
    }
}

impl<T> Dismissible<T> {
    pub fn get(&self) -> Option<&T> {
        self.open.as_ref()
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn open(&mut self, value: T) {
        self.closing = None;
        self.open = Some(value);
    }

    pub fn clear(&mut self) {
        self.open = None;
        self.closing = None;
    }

    pub fn close(&mut self, cx: &App) -> bool {
        let Some(value) = self.open.take() else {
            return false;
        };
        self.closing = (!cx.reduce_motion()).then(|| (value, cx.background_executor().now()));
        true
    }

    pub fn set(&mut self, value: Option<T>, cx: &App) {
        match value {
            Some(value) => self.open(value),
            None => {
                self.close(cx);
            }
        }
    }

    pub fn visible(&self, window: &Window, cx: &App) -> Option<(&T, Phase)> {
        let visible = self.phase(cx);
        if visible.is_some_and(|(_, phase)| !phase.is_open()) {
            window.request_animation_frame();
        }
        visible
    }

    fn phase(&self, cx: &App) -> Option<(&T, Phase)> {
        if let Some(value) = &self.open {
            return Some((value, Phase::Open));
        }
        let (value, closed_at) = self.closing.as_ref()?;
        let progress = closing_progress(*closed_at, cx)?;
        Some((value, Phase::Closing(1. - ease_out_cubic(progress))))
    }
}

fn closing_progress(closed_at: Instant, cx: &App) -> Option<f32> {
    if cx.reduce_motion() {
        return None;
    }
    let elapsed = cx
        .background_executor()
        .now()
        .saturating_duration_since(closed_at);
    let progress = elapsed.as_secs_f32() / motion::MENU_EXIT_DURATION.as_secs_f32();
    (progress < 1.).then_some(progress)
}

pub fn capture_bounds(target: TriggerBounds) -> impl IntoElement {
    canvas(
        move |bounds, _, _| target.set(Some(bounds)),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

pub fn capture_select_bounds(target: TriggerBounds) -> impl IntoElement {
    div().absolute().inset_0().child(capture_bounds(target))
}

pub fn contains(trigger: &TriggerBounds, position: Point<Pixels>) -> bool {
    trigger
        .get()
        .is_some_and(|bounds| bounds.contains(&position))
}

pub struct MenuItem {
    icon: Option<&'static str>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    label: SharedString,
    destructive: bool,
    disabled: bool,
    on_select: MenuAction,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        on_select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            icon: None,
            leading: None,
            trailing: None,
            label: label.into(),
            destructive: false,
            disabled: false,
            on_select: Rc::new(on_select),
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

pub enum MenuEntry {
    Item(MenuItem),
    Actions(Vec<MenuItem>),
    Label(SharedString),
    Checkbox(MenuItem, bool),
    Radio(MenuItem, bool),
    Choice(MenuItem, bool),
    Separator,
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> Self {
        Self::Item(item)
    }
}

pub struct Menu {
    id: SharedString,
    entries: Vec<MenuEntry>,
    width: Pixels,
    on_dismiss: MenuAction,
    trigger: Option<Bounds<Pixels>>,
    phase: Phase,
}

impl Menu {
    pub fn new(
        id: impl Into<SharedString>,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            entries: Vec::new(),
            width: px(192.),
            on_dismiss: Rc::new(on_dismiss),
            trigger: None,
            phase: Phase::Open,
        }
    }

    pub fn phase(mut self, phase: Phase) -> Self {
        self.phase = phase;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn trigger(mut self, bounds: impl Into<Option<Bounds<Pixels>>>) -> Self {
        self.trigger = bounds.into();
        self
    }

    pub fn entry(mut self, entry: impl Into<MenuEntry>) -> Self {
        self.entries.push(entry.into());
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        let dismiss = self.on_dismiss.clone();
        let trigger = self.trigger;
        let open = self.phase.is_open();
        let mut panel = div()
            .id(self.id.clone())
            .when(open, |this| this.occlude())
            .opacity(self.phase.opacity())
            .w(self.width)
            .max_h(px(480.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_1()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.foreground.opacity(0.1))
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .shadow_md()
            .when(open, |this| {
                this.on_mouse_down_out(move |event, window, cx| {
                    if !trigger.is_some_and(|bounds| bounds.contains(&event.position)) {
                        dismiss(window, cx);
                    }
                })
            });
        for (index, entry) in self.entries.into_iter().enumerate() {
            let id = SharedString::from(format!("{}-{index}", self.id));
            panel = match entry {
                MenuEntry::Item(item) => {
                    panel.child(render_item(id, item, open, &self.on_dismiss, cx))
                }
                MenuEntry::Actions(actions) => {
                    if let Some(element) = render_actions(id, actions, open, &self.on_dismiss, cx) {
                        panel.child(element)
                    } else {
                        panel
                    }
                }
                MenuEntry::Label(label) => panel.child(
                    div()
                        .px_1p5()
                        .py_1()
                        .tw_text_xs()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(palette.muted_foreground)
                        .child(label),
                ),
                MenuEntry::Checkbox(item, checked) => panel.child(render_checkbox(
                    id,
                    item,
                    checked,
                    open,
                    &self.on_dismiss,
                    cx,
                )),
                MenuEntry::Radio(item, selected) => {
                    panel.child(render_radio(id, item, selected, open, &self.on_dismiss, cx))
                }
                MenuEntry::Choice(item, selected) => panel.child(render_choice(
                    id,
                    item,
                    selected,
                    open,
                    &self.on_dismiss,
                    cx,
                )),
                MenuEntry::Separator => {
                    panel.child(div().mx_neg_1().my_1().h_px().bg(palette.border))
                }
            };
        }
        panel.into_any_element()
    }
}

fn render_item(
    id: SharedString,
    item: MenuItem,
    open: bool,
    dismiss: &MenuAction,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let color = if item.destructive {
        palette.destructive
    } else {
        palette.popover_foreground
    };
    let hover = if item.destructive {
        palette
            .destructive
            .opacity(if palette.is_dark { 0.2 } else { 0.1 })
    } else {
        palette.foreground.opacity(0.1)
    };
    let on_select = item.on_select.clone();
    let dismiss = dismiss.clone();
    let row = div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .px_1p5()
        .py_1()
        .tw_rounded_md()
        .tw_text_sm()
        .text_color(color)
        .when(item.disabled, |this| this.opacity(0.5))
        .when(!item.disabled, |this| {
            this.hover(move |style| style.bg(hover))
        })
        .when(open && !item.disabled, |this| {
            this.on_click(move |_, window, cx| {
                dismiss(window, cx);
                on_select(window, cx);
            })
        })
        .when_some(item.icon, |this, icon| {
            this.child(lucide(icon).size(px(16.)).flex_shrink_0().text_color(color))
        })
        .children(item.leading)
        .child(div().flex_1().min_w_0().truncate().child(item.label))
        .children(item.trailing);
    if open {
        row.test_support().into_any_element()
    } else {
        row.into_any_element()
    }
}

fn render_checkbox(
    id: SharedString,
    item: MenuItem,
    checked: bool,
    open: bool,
    dismiss: &MenuAction,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let hover = palette.foreground.opacity(0.1);
    let on_select = item.on_select.clone();
    let dismiss = dismiss.clone();
    let check = div()
        .size(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius(4.))
        .border_1()
        .map(|this| {
            if checked {
                this.border_color(palette.primary)
                    .bg(palette.primary)
                    .child(
                        lucide("check")
                            .size(px(14.))
                            .text_color(palette.primary_foreground),
                    )
            } else {
                this.border_color(palette.input).bg(if palette.is_dark {
                    palette.input.opacity(0.3)
                } else {
                    gpui_kit::transparent_black()
                })
            }
        });
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .px_1p5()
        .py_1()
        .tw_rounded_md()
        .tw_text_sm()
        .text_color(palette.popover_foreground)
        .hover(move |style| style.bg(hover))
        .when(open, |this| {
            this.on_click(move |_, window, cx| {
                dismiss(window, cx);
                on_select(window, cx);
            })
        })
        .child(check)
        .child(div().min_w_0().truncate().child(item.label))
        .into_any_element()
}

fn render_actions(
    id: SharedString,
    mut actions: Vec<MenuItem>,
    open: bool,
    dismiss: &MenuAction,
    cx: &App,
) -> Option<AnyElement> {
    if actions.is_empty() {
        return None;
    }
    if actions.len() == 1 {
        return Some(render_item(id, actions.remove(0), open, dismiss, cx));
    }
    let palette = *cx.palette();
    let mut row = div().flex().items_stretch().gap_1();
    for (index, item) in actions.into_iter().enumerate() {
        if index > 0 {
            row = row.child(div().my_neg_1().w_px().flex_shrink_0().bg(palette.border));
        }
        let tile_id = SharedString::from(format!("{id}-{index}"));
        let color = if item.destructive {
            palette.destructive
        } else if item.disabled {
            palette.muted_foreground
        } else {
            palette.popover_foreground
        };
        let hover = if item.destructive {
            palette
                .destructive
                .opacity(if palette.is_dark { 0.2 } else { 0.1 })
        } else {
            palette.foreground.opacity(0.1)
        };
        let on_select = item.on_select.clone();
        let dismiss = dismiss.clone();
        let tile = div()
            .id(tile_id)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1p5()
            .py_2p5()
            .px_1p5()
            .tw_rounded_md()
            .tw_text_xs()
            .text_color(color)
            .when(item.disabled, |this| this.opacity(0.5))
            .when(!item.disabled, |this| {
                this.hover(move |style| style.bg(hover))
            })
            .when(open && !item.disabled, |this| {
                this.on_click(move |_, window, cx| {
                    dismiss(window, cx);
                    on_select(window, cx);
                })
            })
            .when_some(item.icon, |this, icon| {
                this.child(lucide(icon).size(px(20.)).flex_shrink_0().text_color(color))
            })
            .child(div().max_w_full().truncate().child(item.label));
        row = row.child(if open {
            tile.test_support().into_any_element()
        } else {
            tile.into_any_element()
        });
    }
    Some(row.into_any_element())
}

fn render_radio(
    id: SharedString,
    item: MenuItem,
    selected: bool,
    open: bool,
    dismiss: &MenuAction,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let hover = palette.foreground.opacity(0.1);
    let on_select = item.on_select.clone();
    let dismiss = dismiss.clone();
    let indicator = div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |this| {
            this.child(
                div()
                    .size(px(6.))
                    .rounded_full()
                    .bg(palette.popover_foreground),
            )
        });
    let row = div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .px_1p5()
        .py_1()
        .tw_rounded_md()
        .tw_text_sm()
        .text_color(palette.popover_foreground)
        .when(!item.disabled, |this| {
            this.hover(move |style| style.bg(hover))
        })
        .when(open && !item.disabled, |this| {
            this.on_click(move |_, window, cx| {
                dismiss(window, cx);
                on_select(window, cx);
            })
        })
        .child(indicator)
        .children(item.leading)
        .child(div().flex_1().min_w_0().truncate().child(item.label))
        .children(item.trailing);
    if open {
        row.test_support().into_any_element()
    } else {
        row.into_any_element()
    }
}

fn render_choice(
    id: SharedString,
    item: MenuItem,
    selected: bool,
    open: bool,
    dismiss: &MenuAction,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let hover = palette.foreground.opacity(0.1);
    let on_select = item.on_select;
    let dismiss = dismiss.clone();
    let row = div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1p5()
        .px_1p5()
        .py_1()
        .tw_rounded_md()
        .tw_text_sm()
        .text_color(palette.popover_foreground)
        .hover(move |style| style.bg(hover))
        .when(open, |this| {
            this.on_click(move |_, window, cx| {
                dismiss(window, cx);
                on_select(window, cx);
            })
        })
        .child(div().flex_1().min_w_0().child(item.label))
        .child(div().size(px(16.)).flex_shrink_0().when(selected, |this| {
            this.child(lucide("check").size(px(16.)).text_color(palette.primary))
        }));
    if open {
        row.test_support().into_any_element()
    } else {
        row.into_any_element()
    }
}

pub fn select_at(trigger: Bounds<Pixels>, menu: Menu, cx: &App) -> AnyElement {
    let bounds = trigger.dilate(px(1.));
    let menu = menu.trigger(bounds).width(bounds.size.width);
    popup_at(bounds.bottom_left(), Anchor::TopLeft, menu.render(cx))
}

pub fn popup_at(position: Point<Pixels>, anchor: Anchor, content: AnyElement) -> AnyElement {
    deferred(
        anchored()
            .position(position)
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.))
            .child(div().py_1().child(content)),
    )
    .with_priority(crate::ui::layers::POPUP)
    .into_any_element()
}

pub fn popover_at(position: Point<Pixels>, anchor: Anchor, content: AnyElement) -> AnyElement {
    popup(position, anchor, motion::POPOVER_DURATION, content, None)
}

pub fn named_popup_at(
    id: &'static str,
    position: Point<Pixels>,
    anchor: Anchor,
    content: AnyElement,
) -> AnyElement {
    popup(
        position,
        anchor,
        motion::MENU_DURATION,
        content,
        Some(id.into()),
    )
}

fn popup(
    position: Point<Pixels>,
    anchor: Anchor,
    duration: Duration,
    content: AnyElement,
    id: Option<SharedString>,
) -> AnyElement {
    let slide = match anchor {
        Anchor::BottomLeft | Anchor::BottomRight | Anchor::BottomCenter => SlideFrom::Bottom,
        _ => SlideFrom::Top,
    };
    deferred(
        anchored()
            .position(position)
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.))
            .child(Entrance {
                id: id.unwrap_or_else(|| {
                    SharedString::from(format!(
                        "popup-{}-{}",
                        f32::from(position.x),
                        f32::from(position.y)
                    ))
                }),
                slide,
                duration,
                content,
            }),
    )
    .with_priority(crate::ui::layers::POPUP)
    .into_any_element()
}

#[derive(IntoElement)]
struct Entrance {
    id: SharedString,
    slide: SlideFrom,
    duration: Duration,
    content: AnyElement,
}

impl RenderOnce for Entrance {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let sample = motion::presence(self.id, true, motion::animate(self.duration), window, cx);
        let entrance = motion::Entrance::new(
            motion::presence_progress(sample),
            Some(self.slide),
            motion::SLIDE_DISTANCE,
        );
        div()
            .py_1()
            .relative()
            .top(entrance.offset_y)
            .opacity(entrance.opacity)
            .child(self.content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn phase(menu: &Dismissible<u32>, cx: &mut TestAppContext) -> Option<(u32, Phase)> {
        cx.update(|cx| menu.phase(cx).map(|(value, phase)| (*value, phase)))
    }

    #[gpui_kit::test]
    fn closed_menus_fade_out_before_disappearing(cx: &mut TestAppContext) {
        let executor = cx.executor();
        let mut menu = Dismissible::default();
        assert!(!cx.update(|cx| menu.close(cx)));
        assert_eq!(phase(&menu, cx), None);

        menu.open(1);
        assert_eq!(phase(&menu, cx), Some((1, Phase::Open)));
        assert!(cx.update(|cx| menu.close(cx)));
        assert!(menu.get().is_none());
        assert_eq!(phase(&menu, cx), Some((1, Phase::Closing(1.))));

        executor.advance_clock(motion::MENU_EXIT_DURATION / 2);
        let Some((1, Phase::Closing(opacity))) = phase(&menu, cx) else {
            panic!("expected the menu to be fading out");
        };
        assert!(opacity > 0. && opacity < 1.);

        executor.advance_clock(motion::MENU_EXIT_DURATION);
        assert_eq!(phase(&menu, cx), None);
    }

    #[gpui_kit::test]
    fn opening_replaces_a_fading_menu_immediately(cx: &mut TestAppContext) {
        let mut menu = Dismissible::default();
        menu.open(1);
        cx.update(|cx| menu.close(cx));
        menu.open(2);
        assert_eq!(phase(&menu, cx), Some((2, Phase::Open)));
        menu.clear();
        assert_eq!(phase(&menu, cx), None);
    }

    #[gpui_kit::test]
    fn reduced_motion_skips_the_fade(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let mut menu = Dismissible::default();
        menu.open(1);
        assert!(cx.update(|cx| menu.close(cx)));
        assert_eq!(phase(&menu, cx), None);
    }
}
