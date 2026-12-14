use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, Context, DispatchPhase, FocusHandle, HitboxBehavior, IntoElement,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ShapedLine, SharedString, Styled, Window, canvas, point, px,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionPoint {
    pub row: SharedString,
    pub flow: u32,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Granularity {
    #[default]
    Character,
    Word,
    Flow,
}

#[derive(Clone)]
pub(crate) enum FragmentCarets {
    Text(Box<ShapedLine>),
    Atom,
}

#[derive(Clone)]
pub(crate) struct FragmentGeometry {
    pub left: Pixels,
    pub right: Pixels,
    pub range: Range<usize>,
    pub carets: FragmentCarets,
}

impl FragmentGeometry {
    fn offset_at(&self, x: Pixels) -> usize {
        match &self.carets {
            FragmentCarets::Text(shaped) => {
                let local = shaped.closest_index_for_x(x - self.left);
                (self.range.start + local).min(self.range.end)
            }
            FragmentCarets::Atom => {
                if x < self.left + (self.right - self.left) / 2. {
                    self.range.start
                } else {
                    self.range.end
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct LineGeometry {
    pub bottom: Pixels,
    pub fragments: Vec<FragmentGeometry>,
}

#[derive(Clone)]
pub(crate) struct FlowGeometry {
    pub row: SharedString,
    pub flow: u32,
    pub bounds: Bounds<Pixels>,
    pub text: String,
    pub lines: Vec<LineGeometry>,
}

impl FlowGeometry {
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let Some(line) = self
            .lines
            .iter()
            .find(|line| position.y < line.bottom)
            .or(self.lines.last())
        else {
            return 0;
        };
        let Some(first) = line.fragments.first() else {
            return 0;
        };
        if position.x <= first.left {
            return first.range.start;
        }
        line.fragments
            .iter()
            .find(|fragment| position.x < fragment.right)
            .or(line.fragments.last())
            .map_or(0, |fragment| fragment.offset_at(position.x))
    }
}

#[derive(Default)]
struct SelectionState {
    anchor: Option<SelectionPoint>,
    head: Option<SelectionPoint>,
    granularity: Granularity,
    selecting: bool,
    order: HashMap<SharedString, usize>,
    frame: u64,
    geometry: Vec<FlowGeometry>,
    texts: HashMap<SharedString, (u64, BTreeMap<u32, String>)>,
}

#[derive(Clone, Default)]
pub struct ChatSelection(Rc<RefCell<SelectionState>>);

type OrderKey = (usize, u32, usize);

fn word_range(text: &str, offset: usize) -> Range<usize> {
    let offset = floor_boundary(text, offset);
    let is_word = |ch: char| !ch.is_whitespace();
    let mut start = offset;
    for (index, ch) in text[..offset].char_indices().rev() {
        if !is_word(ch) {
            break;
        }
        start = index;
    }
    let mut end = offset;
    for (index, ch) in text[offset..].char_indices() {
        if !is_word(ch) {
            break;
        }
        end = offset + index + ch.len_utf8();
    }
    start..end
}

impl ChatSelection {
    pub fn begin_frame(&self) {
        let mut state = self.0.borrow_mut();
        state.frame += 1;
        state.geometry.clear();
    }

    pub fn set_order(&self, rows: impl IntoIterator<Item = SharedString>) {
        let mut state = self.0.borrow_mut();
        state.order = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| (row, index))
            .collect();
        let order = &state.order;
        let missing = |point: &Option<SelectionPoint>| {
            point
                .as_ref()
                .is_some_and(|point| !order.contains_key(&point.row))
        };
        if missing(&state.anchor) || missing(&state.head) {
            state.anchor = None;
            state.head = None;
            state.selecting = false;
        }
        let order = std::mem::take(&mut state.order);
        state.texts.retain(|row, _| order.contains_key(row));
        state.order = order;
    }

    pub(crate) fn register(&self, geometry: FlowGeometry) {
        let mut state = self.0.borrow_mut();
        let frame = state.frame;
        let entry = state
            .texts
            .entry(geometry.row.clone())
            .or_insert_with(|| (frame, BTreeMap::new()));
        if entry.0 != frame {
            *entry = (frame, BTreeMap::new());
        }
        entry.1.insert(geometry.flow, geometry.text.clone());
        state.geometry.push(geometry);
    }

    fn key(state: &SelectionState, point: &SelectionPoint) -> Option<OrderKey> {
        Some((*state.order.get(&point.row)?, point.flow, point.offset))
    }

    fn bounds(state: &SelectionState) -> Option<(SelectionPoint, SelectionPoint)> {
        let anchor = state.anchor.clone()?;
        let head = state.head.clone()?;
        let (anchor_key, head_key) = (Self::key(state, &anchor)?, Self::key(state, &head)?);
        let (mut start, mut end) = if anchor_key <= head_key {
            (anchor, head)
        } else {
            (head, anchor)
        };
        match state.granularity {
            Granularity::Character => {}
            Granularity::Word => {
                if let Some(text) = Self::flow_text(state, &start) {
                    start.offset = word_range(&text, start.offset).start;
                }
                if let Some(text) = Self::flow_text(state, &end) {
                    end.offset = word_range(&text, end.offset).end;
                }
            }
            Granularity::Flow => {
                start.offset = 0;
                end.offset = Self::flow_text(state, &end).map_or(usize::MAX, |text| text.len());
            }
        }
        Some((start, end))
    }

    fn flow_text(state: &SelectionState, point: &SelectionPoint) -> Option<String> {
        state
            .texts
            .get(&point.row)
            .and_then(|(_, flows)| flows.get(&point.flow))
            .cloned()
    }

    pub fn range_for(&self, row: &SharedString, flow: u32, len: usize) -> Option<Range<usize>> {
        let state = self.0.borrow();
        let (start, end) = Self::bounds(&state)?;
        let index = *state.order.get(row)?;
        let key = (index, flow);
        let start_key = (*state.order.get(&start.row)?, start.flow);
        let end_key = (*state.order.get(&end.row)?, end.flow);
        if key < start_key || key > end_key {
            return None;
        }
        let from = if key == start_key {
            start.offset.min(len)
        } else {
            0
        };
        let to = if key == end_key {
            end.offset.min(len)
        } else {
            len
        };
        (from < to).then_some(from..to)
    }

    pub fn hit(&self, position: Point<Pixels>) -> Option<SelectionPoint> {
        let state = self.0.borrow();
        let flow = state
            .geometry
            .iter()
            .find(|flow| flow.bounds.contains(&position))
            .or_else(|| {
                state.geometry.iter().min_by(|a, b| {
                    let distance = |flow: &FlowGeometry| {
                        let top = flow.bounds.top();
                        let bottom = flow.bounds.bottom();
                        if position.y < top {
                            top - position.y
                        } else if position.y > bottom {
                            position.y - bottom
                        } else {
                            px(0.)
                        }
                    };
                    f32::from(distance(a)).total_cmp(&f32::from(distance(b)))
                })
            })?;
        Some(SelectionPoint {
            row: flow.row.clone(),
            flow: flow.flow,
            offset: flow.offset_at(position),
        })
    }

    pub fn start(&self, point: SelectionPoint, granularity: Granularity) {
        let mut state = self.0.borrow_mut();
        state.anchor = Some(point.clone());
        state.head = Some(point);
        state.granularity = granularity;
        state.selecting = true;
    }

    pub fn resume(&self, point: SelectionPoint) {
        let mut state = self.0.borrow_mut();
        state.head = Some(point);
        state.selecting = true;
    }

    pub fn extend(&self, point: SelectionPoint) -> bool {
        let mut state = self.0.borrow_mut();
        if !state.selecting || state.head.as_ref() == Some(&point) {
            return false;
        }
        state.head = Some(point);
        true
    }

    pub fn finish(&self) -> bool {
        let mut state = self.0.borrow_mut();
        let was_selecting = std::mem::replace(&mut state.selecting, false);
        drop(state);
        was_selecting
    }

    pub fn is_selecting(&self) -> bool {
        self.0.borrow().selecting
    }

    pub fn clear(&self) -> bool {
        let mut state = self.0.borrow_mut();
        let had = state.anchor.is_some();
        state.anchor = None;
        state.head = None;
        state.selecting = false;
        had
    }

    pub fn has_selection(&self) -> bool {
        let state = self.0.borrow();
        Self::bounds(&state).is_some_and(|(start, end)| start != end)
    }

    pub fn copy_text(&self, rows: &[SharedString], fallback: impl Fn(usize) -> String) -> String {
        let state = self.0.borrow();
        let Some((start, end)) = Self::bounds(&state) else {
            return String::new();
        };
        let (Some(&first), Some(&last)) = (state.order.get(&start.row), state.order.get(&end.row))
        else {
            return String::new();
        };
        let mut lines = Vec::new();
        for (index, row) in rows.iter().enumerate().take(last + 1).skip(first) {
            match state.texts.get(row) {
                Some((_, flows)) => {
                    for (&flow, text) in flows {
                        let key = (index, flow);
                        let start_key = (first, start.flow);
                        let end_key = (last, end.flow);
                        if key < start_key || key > end_key {
                            continue;
                        }
                        let from = if key == start_key { start.offset } else { 0 };
                        let to = if key == end_key {
                            end.offset
                        } else {
                            text.len()
                        };
                        let from = floor_boundary(text, from);
                        let to = floor_boundary(text, to);
                        if from < to {
                            lines.push(text[from..to].trim_end().to_owned());
                        }
                    }
                }
                None => lines.push(fallback(index)),
            }
        }
        lines.join("\n").trim_start().to_owned()
    }
}

const SELECTION_SCROLL_MAX: f32 = 24.;

pub struct SelectionController {
    pub state: ChatSelection,
    pub focus_handle: FocusHandle,
    selection_pointer: Option<Point<Pixels>>,
    messages_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl SelectionController {
    pub fn new(state: ChatSelection, cx: &mut App) -> Self {
        Self {
            state,
            focus_handle: cx.focus_handle(),
            selection_pointer: None,
            messages_bounds: Rc::default(),
        }
    }

    pub fn begin_frame<V: 'static>(
        &mut self,
        list: &ListState,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.step_selection_scroll(list, window, cx);
        self.state.begin_frame();
    }

    fn begin_selection<V: 'static>(&mut self, event: &MouseDownEvent, cx: &mut Context<V>) {
        let Some(point) = self.state.hit(event.position) else {
            if self.state.clear() {
                cx.notify();
            }
            return;
        };
        if event.modifiers.shift && self.state.has_selection() {
            self.state.resume(point);
        } else {
            let granularity = match event.click_count {
                0 | 1 => Granularity::Character,
                2 => Granularity::Word,
                _ => Granularity::Flow,
            };
            self.state.start(point, granularity);
        }
        self.selection_pointer = Some(event.position);
        cx.notify();
    }

    fn drag_selection<V: 'static>(&mut self, position: Point<Pixels>, cx: &mut Context<V>) {
        self.selection_pointer = Some(position);
        let target = match self.messages_bounds.get() {
            Some(bounds) => point(
                position.x,
                position.y.clamp(bounds.top(), bounds.bottom() - px(1.)),
            ),
            None => position,
        };
        if let Some(point) = self.state.hit(target)
            && self.state.extend(point)
        {
            cx.notify();
        }
    }

    fn end_selection<V: 'static>(&mut self, window: &mut Window, cx: &mut Context<V>) {
        self.selection_pointer = None;
        if self.state.finish() {
            if self.state.has_selection() {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    fn step_selection_scroll<V: 'static>(
        &mut self,
        list: &ListState,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if !self.state.is_selecting() {
            return;
        }
        let (Some(pointer), Some(bounds)) = (self.selection_pointer, self.messages_bounds.get())
        else {
            return;
        };
        let overshoot = if pointer.y < bounds.top() {
            pointer.y - bounds.top()
        } else if pointer.y > bounds.bottom() {
            pointer.y - bounds.bottom()
        } else {
            return;
        };
        let step = overshoot.clamp(px(-SELECTION_SCROLL_MAX), px(SELECTION_SCROLL_MAX));
        list.scroll_by(step);
        self.drag_selection(pointer, cx);
        window.request_animation_frame();
    }

    pub fn listener<V: 'static>(
        &self,
        get: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let bounds_cell = self.messages_bounds.clone();
        let pane = cx.weak_entity();
        canvas(
            move |bounds, window, _| {
                bounds_cell.set(Some(bounds));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |_, hitbox, window, _| {
                let down = pane.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        let _ = down.update(cx, |view, cx| {
                            let pane = get(view);
                            pane.begin_selection(event, cx);
                            if pane.state.has_selection() {
                                window.focus(&pane.focus_handle, cx);
                            }
                        });
                    }
                });
                let moved = pane.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = moved.update(cx, |view, cx| {
                        let pane = get(view);
                        if !pane.state.is_selecting() {
                            return;
                        }
                        if event.pressed_button == Some(MouseButton::Left) {
                            pane.drag_selection(event.position, cx);
                        } else {
                            pane.end_selection(window, cx);
                        }
                    });
                });
                let up = pane.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = up.update(cx, |view, cx| get(view).end_selection(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

fn floor_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    fn atom(left: f32, right: f32, range: Range<usize>) -> FragmentGeometry {
        FragmentGeometry {
            left: px(left),
            right: px(right),
            range,
            carets: FragmentCarets::Atom,
        }
    }

    fn flow(
        row: &str,
        flow: u32,
        top: f32,
        text: &str,
        fragments: Vec<FragmentGeometry>,
    ) -> FlowGeometry {
        FlowGeometry {
            row: row.to_owned().into(),
            flow,
            bounds: Bounds::new(point(px(0.), px(top)), size(px(200.), px(20.))),
            text: text.to_owned(),
            lines: vec![LineGeometry {
                bottom: px(top + 20.),
                fragments,
            }],
        }
    }

    fn rows(ids: &[&str]) -> Vec<SharedString> {
        ids.iter()
            .map(|id| SharedString::from(id.to_string()))
            .collect()
    }

    fn point_at(row: &str, flow: u32, offset: usize) -> SelectionPoint {
        SelectionPoint {
            row: row.to_owned().into(),
            flow,
            offset,
        }
    }

    #[test]
    fn word_ranges_stop_at_whitespace() {
        assert_eq!(word_range("hi Kappa there", 5), 3..8);
        assert_eq!(word_range("hi Kappa there", 3), 3..8);
        assert_eq!(word_range("hi  there", 3), 3..3);
        assert_eq!(word_range("héllo", 3), 0..6);
    }

    #[test]
    fn hit_maps_atoms_to_their_nearest_edge() {
        let selection = ChatSelection::default();
        selection.set_order(rows(&["a"]));
        selection.begin_frame();
        selection.register(flow("a", 0, 0., "Kappa", vec![atom(10., 38., 0..5)]));
        assert_eq!(
            selection.hit(point(px(12.), px(5.))),
            Some(point_at("a", 0, 0))
        );
        assert_eq!(
            selection.hit(point(px(30.), px(5.))),
            Some(point_at("a", 0, 5))
        );
        assert_eq!(
            selection.hit(point(px(0.), px(5.))),
            Some(point_at("a", 0, 0))
        );
        assert_eq!(
            selection.hit(point(px(150.), px(5.))),
            Some(point_at("a", 0, 5))
        );
        assert_eq!(
            selection.hit(point(px(12.), px(300.))),
            Some(point_at("a", 0, 0))
        );
    }

    #[test]
    fn selection_spans_rows_in_either_direction() {
        let selection = ChatSelection::default();
        let order = rows(&["a", "b", "c"]);
        selection.set_order(order.clone());
        selection.begin_frame();
        selection.register(flow("a", 0, 0., "alice: hi Kappa", Vec::new()));
        selection.register(flow("b", 0, 20., "bob: LUL", Vec::new()));
        selection.register(flow("c", 0, 40., "carol: yo", Vec::new()));
        selection.start(point_at("c", 0, 4), Granularity::Character);
        selection.extend(point_at("a", 0, 7));
        assert_eq!(selection.range_for(&order[0], 0, 15), Some(7..15));
        assert_eq!(selection.range_for(&order[1], 0, 8), Some(0..8));
        assert_eq!(selection.range_for(&order[2], 0, 9), Some(0..4));
        assert_eq!(
            selection.copy_text(&order, |_| unreachable!()),
            "hi Kappa\nbob: LUL\ncaro"
        );
    }

    #[test]
    fn unpainted_rows_use_the_fallback_text() {
        let selection = ChatSelection::default();
        let order = rows(&["a", "b", "c"]);
        selection.set_order(order.clone());
        selection.begin_frame();
        selection.register(flow("a", 0, 0., "alice: hi", Vec::new()));
        selection.register(flow("c", 0, 40., "carol: yo", Vec::new()));
        selection.start(point_at("a", 0, 0), Granularity::Character);
        selection.extend(point_at("c", 0, 9));
        assert_eq!(
            selection.copy_text(&order, |index| format!("row {index}")),
            "alice: hi\nrow 1\ncarol: yo"
        );
    }

    #[test]
    fn word_and_flow_granularity_expand_the_range() {
        let selection = ChatSelection::default();
        let order = rows(&["a"]);
        selection.set_order(order.clone());
        selection.begin_frame();
        selection.register(flow("a", 0, 0., "alice: hi Kappa", Vec::new()));
        selection.start(point_at("a", 0, 12), Granularity::Word);
        assert_eq!(selection.range_for(&order[0], 0, 15), Some(10..15));
        assert_eq!(selection.copy_text(&order, |_| String::new()), "Kappa");
        selection.start(point_at("a", 0, 12), Granularity::Flow);
        assert_eq!(selection.range_for(&order[0], 0, 15), Some(0..15));
    }

    #[test]
    fn removed_rows_clear_the_selection() {
        let selection = ChatSelection::default();
        selection.set_order(rows(&["a", "b"]));
        selection.start(point_at("a", 0, 0), Granularity::Character);
        selection.extend(point_at("b", 0, 1));
        selection.set_order(rows(&["b"]));
        assert!(!selection.has_selection());
    }

    #[test]
    fn word_range_snaps_offsets_inside_multibyte_chars() {
        assert_eq!(super::word_range("héllo world", 2), 0..6);
    }
}
