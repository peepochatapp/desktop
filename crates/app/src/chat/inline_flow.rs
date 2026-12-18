use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Element, ElementId,
    FontFeatures, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, ShapedLine, SharedString, StrikethroughStyle, Style, Styled, TextAlign,
    TextRun, UnderlineStyle, Window, div, fill, font, point, px, size,
};

use crate::images::ImageStore;
use crate::ui::tooltip::{Tooltip, TooltipExt};

use super::selection::{
    ChatSelection, FlowGeometry, FragmentCarets, FragmentGeometry, LineGeometry,
};

pub type FlowClickHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
pub type FlowTooltip = Rc<dyn Fn(&App) -> Option<Tooltip>>;

#[derive(Clone)]
pub struct TextSpan {
    pub text: SharedString,
    pub color: Hsla,
    pub hover_color: Option<Hsla>,
    pub weight: FontWeight,
    pub italic: bool,
    pub underline: bool,
    pub hover_underline: bool,
    pub strikethrough: bool,
    pub background: Option<Hsla>,
    pub font_size: Option<Pixels>,
    pub line_height: Option<Pixels>,
    pub tabular_numbers: bool,
    pub nowrap: bool,
    pub on_click: Option<FlowClickHandler>,
    pub on_right_click: Option<FlowClickHandler>,
    pub tooltip: Option<FlowTooltip>,
}

impl TextSpan {
    pub fn new(text: impl Into<SharedString>, color: Hsla) -> Self {
        Self {
            text: text.into(),
            color,
            hover_color: None,
            weight: FontWeight::NORMAL,
            italic: false,
            underline: false,
            hover_underline: false,
            strikethrough: false,
            background: None,
            font_size: None,
            line_height: None,
            tabular_numbers: false,
            nowrap: false,
            on_click: None,
            on_right_click: None,
            tooltip: None,
        }
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    pub fn underline(mut self, underline: bool) -> Self {
        self.underline = underline;
        self
    }

    pub fn hover_underline(mut self) -> Self {
        self.hover_underline = true;
        self
    }

    pub fn hover_color(mut self, color: Hsla) -> Self {
        self.hover_color = Some(color);
        self
    }

    pub fn strikethrough(mut self, strikethrough: bool) -> Self {
        self.strikethrough = strikethrough;
        self
    }

    pub fn background(mut self, background: Option<Hsla>) -> Self {
        self.background = background;
        self
    }

    pub fn font_size(mut self, font_size: Pixels) -> Self {
        self.font_size = Some(font_size);
        self
    }

    pub fn line_height(mut self, line_height: Pixels) -> Self {
        self.line_height = Some(line_height);
        self
    }

    pub fn tabular_numbers(mut self) -> Self {
        self.tabular_numbers = true;
        self
    }

    pub fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
    }

    pub fn on_click(mut self, handler: FlowClickHandler) -> Self {
        self.on_click = Some(handler);
        self
    }

    pub fn on_right_click(mut self, handler: FlowClickHandler) -> Self {
        self.on_right_click = Some(handler);
        self
    }

    pub fn tooltip(mut self, tooltip: FlowTooltip) -> Self {
        self.tooltip = Some(tooltip);
        self
    }
}

pub struct Atom {
    pub copy_text: SharedString,
    pub width: Pixels,
    pub height: Pixels,
    pub margin_left: Pixels,
    pub margin_right: Pixels,
    pub margin_y: Pixels,
    pub element: AnyElement,
    images: Vec<SharedString>,
}

impl Atom {
    pub fn new(width: Pixels, height: Pixels, element: impl IntoElement) -> Self {
        Self {
            copy_text: SharedString::default(),
            width,
            height,
            margin_left: Pixels::ZERO,
            margin_right: Pixels::ZERO,
            margin_y: Pixels::ZERO,
            element: element.into_any_element(),
            images: Vec::new(),
        }
    }

    pub fn preload(mut self, images: Vec<SharedString>) -> Self {
        self.images = images;
        self
    }

    pub fn copy_text(mut self, text: impl Into<SharedString>) -> Self {
        self.copy_text = text.into();
        self
    }

    pub fn margin_x(mut self, left: Pixels, right: Pixels) -> Self {
        self.margin_left = left;
        self.margin_right = right;
        self
    }

    pub fn margin_y(mut self, margin: Pixels) -> Self {
        self.margin_y = margin;
        self
    }

    fn outer_width(&self) -> Pixels {
        self.margin_left + self.width + self.margin_right
    }

    fn outer_height(&self) -> Pixels {
        (self.height + self.margin_y * 2.0).max(Pixels::ZERO)
    }
}

pub enum FlowItem {
    Text(TextSpan),
    Atom(Atom),
}

impl From<TextSpan> for FlowItem {
    fn from(span: TextSpan) -> Self {
        FlowItem::Text(span)
    }
}

impl From<Atom> for FlowItem {
    fn from(atom: Atom) -> Self {
        FlowItem::Atom(atom)
    }
}

struct TextMeasure {
    text: SharedString,
    run: TextRun,
    font_size: Pixels,
    line_height: Pixels,
    nowrap: bool,
}

#[derive(Clone, Copy)]
struct AtomMeasure {
    outer_width: Pixels,
    outer_height: Pixels,
}

enum MeasureItem {
    Text(TextMeasure),
    Atom(AtomMeasure),
}

#[derive(Clone, Debug)]
enum FragmentKind {
    Text { item: usize, range: Range<usize> },
    Atom { item: usize },
}

#[derive(Clone, Debug)]
struct Fragment {
    kind: FragmentKind,
    x: Pixels,
    width: Pixels,
    extent: VerticalExtent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct VerticalExtent {
    above: Pixels,
    below: Pixels,
}

impl VerticalExtent {
    fn text(ascent: Pixels, descent: Pixels, line_height: Pixels) -> Self {
        let ascent = ascent.round();
        let descent = descent.abs().round();
        let half_leading = ((line_height - ascent - descent) / 2.0).floor();
        let above = ascent + half_leading;
        Self {
            above,
            below: line_height - above,
        }
    }

    fn middle(outer_height: Pixels, x_height: Pixels) -> Self {
        let half = outer_height / 2.0;
        let shift = x_height / 2.0;
        Self {
            above: half + shift,
            below: half - shift,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            above: self.above.max(other.above),
            below: self.below.max(other.below),
        }
    }

    fn height(self) -> Pixels {
        self.above + self.below
    }
}

#[derive(Clone, Copy, Debug)]
struct FlowMetrics {
    strut: VerticalExtent,
    x_height: Pixels,
}

#[derive(Clone, Debug, Default)]
struct Line {
    fragments: Vec<Fragment>,
    top: Pixels,
    height: Pixels,
    baseline: Pixels,
    extent: VerticalExtent,
}

#[derive(Default)]
struct FlowLayout {
    width: Pixels,
    lines: Vec<Line>,
    height: Pixels,
    shaped_items: Vec<Option<ShapedLine>>,
}

pub struct FlowShared {
    items: Vec<MeasureItem>,
    strut_font: gpui_kit::Font,
    font_size: Pixels,
    line_height: Pixels,
    layout: Option<FlowLayout>,
}

pub struct FlowSelectable {
    pub selection: ChatSelection,
    pub row: SharedString,
    pub flow: u32,
    pub color: Hsla,
}

pub struct InlineFlow {
    id: ElementId,
    items: Vec<FlowItem>,
    selectable: Option<FlowSelectable>,
    font_family: SharedString,
    font_size: Pixels,
    line_height: Pixels,
}

pub fn inline_flow(
    id: impl Into<ElementId>,
    font_family: impl Into<SharedString>,
    font_size: Pixels,
    line_height: Pixels,
) -> InlineFlow {
    InlineFlow {
        id: id.into(),
        items: Vec::new(),
        selectable: None,
        font_family: font_family.into(),
        font_size,
        line_height,
    }
}

fn tabular_numbers_features() -> FontFeatures {
    static TABULAR_NUMBERS: OnceLock<FontFeatures> = OnceLock::new();
    TABULAR_NUMBERS
        .get_or_init(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
        .clone()
}

impl InlineFlow {
    pub fn items(mut self, items: impl IntoIterator<Item = FlowItem>) -> Self {
        self.items.extend(items);
        self
    }

    pub fn selectable(mut self, selectable: FlowSelectable) -> Self {
        self.selectable = Some(selectable);
        self
    }

    fn copy_offsets(&self) -> (SharedString, Vec<usize>) {
        let mut text = String::new();
        let mut starts = Vec::with_capacity(self.items.len());
        for item in &self.items {
            starts.push(text.len());
            match item {
                FlowItem::Text(span) => text.push_str(&span.text),
                FlowItem::Atom(atom) => text.push_str(&atom.copy_text),
            }
        }
        (text.into(), starts)
    }

    fn text_run(&self, span: &TextSpan, hovered: bool, len: usize) -> TextRun {
        let mut run_font = font(self.font_family.clone());
        run_font.weight = span.weight;
        if span.italic {
            run_font.style = FontStyle::Italic;
        }
        if span.tabular_numbers {
            run_font.features = tabular_numbers_features();
        }
        let color = match (hovered, span.hover_color) {
            (true, Some(color)) => color,
            _ => span.color,
        };
        let underline = span.underline || (hovered && span.hover_underline);
        TextRun {
            len,
            font: run_font,
            color,
            background_color: span.background,
            underline: underline.then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: span.strikethrough.then(|| StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            }),
        }
    }
}

pub struct FlowPrepaint {
    clipped: bool,
    layout: FlowLayout,
    hitboxes: Vec<(usize, Hitbox)>,
    text_hitbox: Option<Hitbox>,
    tooltips: Vec<AnyElement>,
}

impl Element for InlineFlow {
    type RequestLayoutState = Rc<RefCell<FlowShared>>;
    type PrepaintState = FlowPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let items = self
            .items
            .iter()
            .map(|item| match item {
                FlowItem::Text(span) => MeasureItem::Text(TextMeasure {
                    text: span.text.clone(),
                    run: self.text_run(span, false, span.text.len()),
                    font_size: span.font_size.unwrap_or(self.font_size),
                    line_height: span.line_height.unwrap_or(self.line_height),
                    nowrap: span.nowrap,
                }),
                FlowItem::Atom(atom) => MeasureItem::Atom(AtomMeasure {
                    outer_width: atom.outer_width(),
                    outer_height: atom.outer_height(),
                }),
            })
            .collect();
        let shared = Rc::new(RefCell::new(FlowShared {
            items,
            strut_font: font(self.font_family.clone()),
            font_size: self.font_size,
            line_height: self.line_height,
            layout: None,
        }));
        let measure_state = shared.clone();
        let mut style = Style::default();
        style.size.width = gpui_kit::relative(1.).into();
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, cx| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    AvailableSpace::MinContent | AvailableSpace::MaxContent => px(f32::MAX / 4.),
                });
                let mut state = measure_state.borrow_mut();
                let layout = ensure_layout(&mut state, width, window, cx);
                size(width, layout.height)
            });
        let _ = cx;
        (layout_id, shared)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shared: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if bounds.intersect(&window.content_mask().bounds).is_empty() {
            return FlowPrepaint {
                clipped: true,
                layout: FlowLayout::default(),
                hitboxes: Vec::new(),
                text_hitbox: None,
                tooltips: Vec::new(),
            };
        }
        let layout = {
            let mut state = shared.borrow_mut();
            let _ = ensure_layout(&mut state, bounds.size.width, window, cx);
            state.layout.take().unwrap_or_default()
        };
        let text_hitbox = self
            .selectable
            .is_some()
            .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
        let mut hitboxes = Vec::new();
        let mut tooltips = Vec::new();
        for line in &layout.lines {
            for fragment in &line.fragments {
                match &fragment.kind {
                    FragmentKind::Atom { item } => {
                        if let FlowItem::Atom(atom) = &mut self.items[*item] {
                            let margin_top = line.baseline - fragment.extent.above + atom.margin_y;
                            let origin = point(
                                bounds.origin.x + fragment.x + atom.margin_left,
                                bounds.origin.y + line.top + margin_top,
                            );
                            atom.element.layout_as_root(
                                size(
                                    AvailableSpace::Definite(atom.width),
                                    AvailableSpace::Definite(atom.height),
                                ),
                                window,
                                cx,
                            );
                            atom.element.prepaint_at(origin, window, cx);
                        }
                    }
                    FragmentKind::Text { item, .. } => {
                        let FlowItem::Text(span) = &self.items[*item] else {
                            continue;
                        };
                        let fragment_bounds = Bounds::new(
                            point(bounds.origin.x + fragment.x, bounds.origin.y + line.top),
                            size(fragment.width, line.height),
                        );
                        if span.on_click.is_some() || span.on_right_click.is_some() {
                            hitboxes.push((
                                *item,
                                window.insert_hitbox(fragment_bounds, HitboxBehavior::Normal),
                            ));
                        }
                        if let Some(tooltip) = span.tooltip.as_ref().and_then(|build| build(cx)) {
                            let mut trigger = div()
                                .id(("flow-tooltip", tooltips.len()))
                                .size_full()
                                .app_tooltip(tooltip)
                                .into_any_element();
                            trigger.layout_as_root(
                                fragment_bounds.size.map(AvailableSpace::Definite),
                                window,
                                cx,
                            );
                            trigger.prepaint_at(fragment_bounds.origin, window, cx);
                            tooltips.push(trigger);
                        }
                    }
                }
            }
        }
        FlowPrepaint {
            clipped: false,
            layout,
            hitboxes,
            text_hitbox,
            tooltips,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _shared: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if prepaint.clipped {
            for item in &self.items {
                if let FlowItem::Atom(atom) = item {
                    for url in &atom.images {
                        let _ = ImageStore::get(url, cx);
                    }
                }
            }
            return;
        }

        if let Some(hitbox) = &prepaint.text_hitbox {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }
        let selectable = self.selectable.as_ref();
        let copy_info = selectable.map(|_| self.copy_offsets());
        let selected = selectable.and_then(|selectable| {
            let len = copy_info.as_ref().map_or(0, |(text, _)| text.len());
            selectable
                .selection
                .range_for(&selectable.row, selectable.flow, len)
        });
        let highlight = selectable.map(|selectable| selectable.color);
        let mut geometry_lines = selectable
            .map(|_| Vec::with_capacity(prepaint.layout.lines.len()))
            .unwrap_or_default();

        for line in &prepaint.layout.lines {
            let line_top = bounds.origin.y + line.top;
            let line_bottom = line_top + line.height;
            let mut geometry_fragments = selectable
                .map(|_| Vec::with_capacity(line.fragments.len()))
                .unwrap_or_default();
            for fragment in &line.fragments {
                let left = bounds.origin.x + fragment.x;
                let right = left + fragment.width;
                match &fragment.kind {
                    FragmentKind::Text { item, range } => {
                        let FlowItem::Text(span) = &self.items[*item] else {
                            continue;
                        };
                        let hovered = !prepaint.hitboxes.is_empty()
                            && prepaint.hitboxes.iter().any(|(hit_item, hitbox)| {
                                hit_item == item && hitbox.is_hovered(window)
                            });
                        let restyle_hover = hovered
                            && (span.hover_color.is_some()
                                || (span.hover_underline && !span.underline));
                        let shaped = if !restyle_hover
                            && range.start == 0
                            && range.end == span.text.len()
                            && let Some(cached) = prepaint
                                .layout
                                .shaped_items
                                .get_mut(*item)
                                .and_then(Option::take)
                        {
                            cached
                        } else {
                            let font_size = span.font_size.unwrap_or(self.font_size);
                            let text: SharedString =
                                if range.start == 0 && range.end == span.text.len() {
                                    span.text.clone()
                                } else {
                                    span.text[range.clone()].to_string().into()
                                };
                            let runs = [self.text_run(span, hovered, text.len())];
                            window
                                .text_system()
                                .shape_line(text, font_size, &runs, None)
                        };
                        let copy_range = copy_info.as_ref().map(|(_, starts)| {
                            starts[*item] + range.start..starts[*item] + range.end
                        });
                        if let (Some(selected), Some(color), Some(copy_range)) =
                            (&selected, highlight, &copy_range)
                        {
                            let from = selected.start.max(copy_range.start);
                            let to = selected.end.min(copy_range.end);
                            if from < to {
                                let x0 = left + shaped.x_for_index(from - copy_range.start);
                                let x1 = left + shaped.x_for_index(to - copy_range.start);
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(x0, line_top),
                                        point(x1, line_bottom),
                                    ),
                                    color,
                                ));
                            }
                        }
                        let ascent = shaped.ascent;
                        let content_height = ascent + shaped.descent.abs();
                        let origin = point(
                            bounds.origin.x + fragment.x,
                            bounds.origin.y + line.top + line.baseline - ascent,
                        );
                        let _ =
                            shaped.paint(origin, content_height, TextAlign::Left, None, window, cx);
                        if let Some(copy_range) = copy_range {
                            geometry_fragments.push(FragmentGeometry {
                                left,
                                right,
                                range: copy_range,
                                carets: FragmentCarets::Text(Box::new(shaped)),
                            });
                        }
                    }
                    FragmentKind::Atom { item } => {
                        if let FlowItem::Atom(atom) = &mut self.items[*item] {
                            let copy_range = copy_info.as_ref().map(|(_, starts)| {
                                let start = starts[*item];
                                start..start + atom.copy_text.len()
                            });
                            if let (Some(selected), Some(color), Some(copy_range)) =
                                (&selected, highlight, &copy_range)
                                && selected.start <= copy_range.start
                                && copy_range.end <= selected.end
                                && selected.start < selected.end
                                && (copy_range.start < copy_range.end
                                    || (selected.start < copy_range.start
                                        && copy_range.end < selected.end))
                            {
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(left, line_top),
                                        point(right, line_bottom),
                                    ),
                                    color,
                                ));
                            }
                            atom.element.paint(window, cx);
                            if let Some(copy_range) = copy_range {
                                geometry_fragments.push(FragmentGeometry {
                                    left,
                                    right,
                                    range: copy_range,
                                    carets: FragmentCarets::Atom,
                                });
                            }
                        }
                    }
                }
            }
            if selectable.is_some() {
                geometry_lines.push(LineGeometry {
                    bottom: line_bottom,
                    fragments: geometry_fragments,
                });
            }
        }

        if let (Some(selectable), Some((copy_text, _))) = (selectable, copy_info) {
            selectable.selection.register(FlowGeometry {
                row: selectable.row.clone(),
                flow: selectable.flow,
                bounds,
                text: copy_text,
                lines: geometry_lines,
            });
        }

        for tooltip in &mut prepaint.tooltips {
            tooltip.paint(window, cx);
        }

        for (item, hitbox) in &prepaint.hitboxes {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
            let FlowItem::Text(span) = &self.items[*item] else {
                continue;
            };
            if span.hover_color.is_some() || (span.hover_underline && !span.underline) {
                let was_hovered = hitbox.is_hovered(window);
                let hover_hitbox = hitbox.clone();
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                    if phase == DispatchPhase::Bubble
                        && hover_hitbox.is_hovered(window) != was_hovered
                    {
                        window.refresh();
                    }
                });
            }
            for (button, handler) in [
                (MouseButton::Left, &span.on_click),
                (MouseButton::Right, &span.on_right_click),
            ] {
                let Some(handler) = handler.clone() else {
                    continue;
                };
                let click_hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == button
                        && click_hitbox.is_hovered(window)
                    {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    }
                });
            }
        }
    }
}

fn ensure_layout<'a>(
    state: &'a mut FlowShared,
    width: Pixels,
    window: &mut Window,
    _cx: &mut App,
) -> &'a FlowLayout {
    let stale = state
        .layout
        .as_ref()
        .is_none_or(|layout| (layout.width - width).abs() > px(0.01));
    if stale {
        let metrics = flow_metrics(
            &state.strut_font,
            state.font_size,
            state.line_height,
            window,
        );
        let layout = compute_layout(&state.items, metrics, width, window);
        state.layout = Some(layout);
    }
    state.layout.as_ref().expect("layout computed above")
}

struct LineBuilder {
    lines: Vec<Line>,
    current: Line,
    x: Pixels,
    max_width: Pixels,
    strut: VerticalExtent,
}

impl LineBuilder {
    fn remaining(&self) -> Pixels {
        self.max_width - self.x
    }

    fn is_line_empty(&self) -> bool {
        self.current.fragments.is_empty()
    }

    fn push(&mut self, kind: FragmentKind, width: Pixels, extent: VerticalExtent) {
        if let (Some(prev), FragmentKind::Text { item, range }) =
            (self.current.fragments.last_mut(), &kind)
            && let FragmentKind::Text {
                item: prev_item,
                range: prev_range,
            } = &mut prev.kind
            && *prev_item == *item
            && prev_range.end == range.start
        {
            prev_range.end = range.end;
            prev.width += width;
            self.current.extent = self.current.extent.union(extent);
            self.x += width;
            return;
        }
        self.current.fragments.push(Fragment {
            kind,
            x: self.x,
            width,
            extent,
        });
        self.current.extent = self.current.extent.union(extent);
        self.x += width;
    }

    fn break_line(&mut self) {
        let mut line = std::mem::take(&mut self.current);
        line.extent = line.extent.union(self.strut);
        line.baseline = line.extent.above;
        line.height = line.extent.height();
        self.lines.push(line);
        self.x = Pixels::ZERO;
    }

    fn finish(mut self, width: Pixels, shaped_items: Vec<Option<ShapedLine>>) -> FlowLayout {
        if !self.current.fragments.is_empty() || self.lines.is_empty() {
            self.break_line();
        }
        let mut top = Pixels::ZERO;
        for line in &mut self.lines {
            line.top = top;
            top += line.height;
        }
        FlowLayout {
            width,
            lines: self.lines,
            height: top,
            shaped_items,
        }
    }
}

fn flow_metrics(
    strut_font: &gpui_kit::Font,
    font_size: Pixels,
    line_height: Pixels,
    window: &Window,
) -> FlowMetrics {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(strut_font);
    FlowMetrics {
        strut: VerticalExtent::text(
            text_system.ascent(font_id, font_size),
            text_system.descent(font_id, font_size),
            line_height,
        ),
        x_height: text_system.x_height(font_id, font_size),
    }
}

fn compute_layout(
    items: &[MeasureItem],
    metrics: FlowMetrics,
    max_width: Pixels,
    window: &mut Window,
) -> FlowLayout {
    let mut builder = LineBuilder {
        lines: Vec::new(),
        current: Line::default(),
        x: Pixels::ZERO,
        max_width: max_width.max(px(1.)),
        strut: metrics.strut,
    };

    let mut shaped_items = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        match item {
            MeasureItem::Atom(atom) => {
                if atom.outer_width > builder.remaining() && !builder.is_line_empty() {
                    builder.break_line();
                }
                builder.push(
                    FragmentKind::Atom { item: index },
                    atom.outer_width,
                    VerticalExtent::middle(atom.outer_height, metrics.x_height),
                );
                shaped_items.push(None);
            }
            MeasureItem::Text(text) => {
                if text.text.is_empty() {
                    shaped_items.push(None);
                    continue;
                }
                let shaped = window.text_system().shape_line(
                    text.text.clone(),
                    text.font_size,
                    std::slice::from_ref(&text.run),
                    None,
                );
                let extent = VerticalExtent::text(shaped.ascent, shaped.descent, text.line_height);
                place_text(&mut builder, index, text, &shaped, extent);
                shaped_items.push(Some(shaped));
            }
        }
    }

    builder.finish(max_width, shaped_items)
}

fn place_text(
    builder: &mut LineBuilder,
    index: usize,
    text: &TextMeasure,
    shaped: &ShapedLine,
    extent: VerticalExtent,
) {
    let source = text.text.as_ref();
    let chunks: Vec<Range<usize>> = if text.nowrap {
        std::iter::once(0..source.len()).collect()
    } else {
        word_chunks(source)
    };
    for chunk in chunks {
        let mut start = chunk.start;
        let end = chunk.end;
        let visible_end = start + source[start..end].trim_end().len();
        loop {
            let start_x = shaped.x_for_index(start);
            let full_width = shaped.x_for_index(end) - start_x;
            let visible_width = shaped.x_for_index(visible_end.max(start)) - start_x;
            if visible_width <= builder.remaining() || text.nowrap {
                if text.nowrap && visible_width > builder.remaining() && !builder.is_line_empty() {
                    builder.break_line();
                }
                builder.push(
                    FragmentKind::Text {
                        item: index,
                        range: start..end,
                    },
                    full_width,
                    extent,
                );
                break;
            }
            if !builder.is_line_empty() {
                builder.break_line();
                continue;
            }
            let split = split_index(source, shaped, start, visible_end, builder.remaining());
            let width = shaped.x_for_index(split) - start_x;
            builder.push(
                FragmentKind::Text {
                    item: index,
                    range: start..split,
                },
                width,
                extent,
            );
            builder.break_line();
            start = split;
            if start >= visible_end {
                break;
            }
        }
    }
}

fn split_index(
    source: &str,
    shaped: &ShapedLine,
    start: usize,
    end: usize,
    available: Pixels,
) -> usize {
    let start_x = shaped.x_for_index(start);
    let mut best = None;
    for (offset, ch) in source[start..end].char_indices() {
        let next = start + offset + ch.len_utf8();
        if shaped.x_for_index(next) - start_x > available {
            break;
        }
        best = Some(next);
    }
    best.unwrap_or_else(|| {
        source[start..end]
            .chars()
            .next()
            .map_or(end, |ch| start + ch.len_utf8())
    })
}

fn word_chunks(text: &str) -> Vec<Range<usize>> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (index, ch) in text.char_indices() {
        let is_space = ch.is_whitespace();
        if in_space && !is_space {
            chunks.push(start..index);
            start = index;
        }
        in_space = is_space;
    }
    if start < text.len() {
        chunks.push(start..text.len());
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::{Atom, FragmentKind, Line, LineBuilder, TextSpan, VerticalExtent, word_chunks};
    use crate::images::{ImageStore, remote_image};
    use gpui_kit::{
        Context, IntoElement, ParentElement, Pixels, Render, SharedString, Styled, TestAppContext,
        Window, div, px,
    };
    use std::time::{Duration, Instant};

    struct Flows;

    impl Render for Flows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let flow = |id: &'static str, url: &'static str| {
                super::inline_flow(id, "Outfit", px(13.), px(18.))
                    .items(vec![
                        TextSpan::new("hello ", gpui_kit::black()).into(),
                        Atom::new(px(28.), px(28.), remote_image(url).size(px(28.)))
                            .preload(vec![SharedString::from(url)])
                            .into(),
                    ])
                    .into_any_element()
            };
            div().size_full().child(
                div()
                    .h(px(100.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(flow("visible", "https://example.com/visible"))
                    .child(div().flex_shrink_0().h(px(400.)))
                    .child(flow("clipped", "https://example.com/clipped")),
            )
        }
    }

    #[gpui_kit::test]
    fn clipped_flows_still_request_their_images(cx: &mut TestAppContext) {
        let stale = Instant::now() - Duration::from_secs(3600);
        cx.update(|cx| {
            ImageStore::install_failed_for_tests(
                &["https://example.com/visible", "https://example.com/clipped"],
                stale,
                cx,
            )
        });
        let window = cx.add_window(|_, _| Flows);
        cx.run_until_parked();
        window.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();
        for url in ["https://example.com/visible", "https://example.com/clipped"] {
            let used = cx.update(|cx| ImageStore::last_used_for_tests(url, cx));
            assert!(
                used.is_some_and(|used| used > stale),
                "{url} was not requested"
            );
        }
    }

    fn outfit(font_size: f32, line_height: f32) -> VerticalExtent {
        VerticalExtent::text(px(font_size), px(-0.26 * font_size), px(line_height))
    }

    #[test]
    fn line_boxes_match_chromium() {
        let strut = outfit(13., 16.25);
        assert_eq!(strut.height(), px(16.25));
        let timestamp = outfit(12., 16.);
        assert_eq!(strut.union(timestamp).height(), px(17.));
        let emote = VerticalExtent::middle(px(28. - 11.2), px(0.475 * 13.));
        let line = strut.union(timestamp).union(emote).height();
        assert!((f32::from(line) - 18.3125).abs() < 0.01);
        assert_eq!(outfit(10., 12.5).union(timestamp).height(), px(16.));
    }

    #[test]
    fn splits_words_with_trailing_whitespace() {
        assert_eq!(word_chunks("ab  cd e"), vec![0..4, 4..7, 7..8]);
        assert_eq!(word_chunks(" ab"), vec![0..1, 1..3]);
        assert_eq!(word_chunks(""), Vec::<std::ops::Range<usize>>::new());
    }

    #[test]
    fn coalesces_contiguous_text_fragments_on_same_line() {
        let extent = outfit(13., 16.25);
        let mut builder = LineBuilder {
            lines: Vec::new(),
            current: Line::default(),
            x: Pixels::ZERO,
            max_width: px(200.),
            strut: extent,
        };
        builder.push(
            FragmentKind::Text {
                item: 0,
                range: 0..4,
            },
            px(20.),
            extent,
        );
        builder.push(
            FragmentKind::Text {
                item: 0,
                range: 4..9,
            },
            px(25.),
            extent,
        );
        builder.push(
            FragmentKind::Text {
                item: 1,
                range: 0..3,
            },
            px(15.),
            extent,
        );
        builder.break_line();
        builder.push(
            FragmentKind::Text {
                item: 0,
                range: 9..12,
            },
            px(12.),
            extent,
        );
        let layout = builder.finish(px(200.), Vec::new());

        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.lines[0].fragments.len(), 2);
        assert!(matches!(
            layout.lines[0].fragments[0].kind,
            FragmentKind::Text { item: 0, range: ref r } if *r == (0..9)
        ));
        assert_eq!(layout.lines[0].fragments[0].width, px(45.));
        assert_eq!(layout.lines[0].fragments[1].x, px(45.));
        assert_eq!(layout.lines[1].fragments.len(), 1);
    }
}
