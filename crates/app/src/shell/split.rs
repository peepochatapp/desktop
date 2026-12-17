use gpui_kit::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, SharedString, Styled, Window, canvas, deferred, div,
    prelude::FluentBuilder, px, relative,
};
use peepochat_config::split_layout::{
    ChatSplitLayoutNode, MIN_CHILD_SIZE, SplitLayoutDirection, SplitLayoutEdge,
    clamp_adjacent_split_sizes, normalize_split_layout,
};
use peepochat_config::{ChatSplit, normalize_split_channels, ops};

use super::{ResizeDrag, Workspace};
use crate::theme::ActivePalette;
use crate::ui::text::ShadcnRadius;

const DRAG_ACTIVATION_DISTANCE: f32 = 8.;
const DIVIDER_HIT_AREA: Pixels = px(11.);

fn path_key(path: &[usize]) -> String {
    path.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

fn drop_edge(point: Point<Pixels>, bounds: Bounds<Pixels>) -> SplitLayoutEdge {
    let distances = [
        (SplitLayoutEdge::Top, (point.y - bounds.top()).abs()),
        (SplitLayoutEdge::Right, (bounds.right() - point.x).abs()),
        (SplitLayoutEdge::Bottom, (bounds.bottom() - point.y).abs()),
        (SplitLayoutEdge::Left, (point.x - bounds.left()).abs()),
    ];
    distances
        .into_iter()
        .fold(
            None::<(SplitLayoutEdge, Pixels)>,
            |best, (edge, distance)| match best {
                Some((_, best_distance)) if best_distance <= distance => best,
                _ => Some((edge, distance)),
            },
        )
        .map_or(SplitLayoutEdge::Right, |(edge, _)| edge)
}

fn distance_to_bounds(point: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    let dx = if point.x < bounds.left() {
        bounds.left() - point.x
    } else if point.x > bounds.right() {
        point.x - bounds.right()
    } else {
        px(0.)
    };
    let dy = if point.y < bounds.top() {
        bounds.top() - point.y
    } else if point.y > bounds.bottom() {
        point.y - bounds.bottom()
    } else {
        px(0.)
    };
    f32::from(dx).hypot(f32::from(dy))
}

impl super::Geometry {
    pub(super) fn neighbor(&self, login: &str, edge: SplitLayoutEdge) -> Option<&str> {
        let origin = self.panes.get(login)?;
        let horizontal = matches!(edge, SplitLayoutEdge::Left | SplitLayoutEdge::Right);
        let span = |bounds: &Bounds<Pixels>| {
            if horizontal {
                (bounds.top(), bounds.bottom())
            } else {
                (bounds.left(), bounds.right())
            }
        };
        let (start, end) = span(origin);
        self.panes
            .iter()
            .filter_map(|(name, bounds)| {
                let gap = match edge {
                    SplitLayoutEdge::Left => origin.left() - bounds.right(),
                    SplitLayoutEdge::Right => bounds.left() - origin.right(),
                    SplitLayoutEdge::Top => origin.top() - bounds.bottom(),
                    SplitLayoutEdge::Bottom => bounds.top() - origin.bottom(),
                };
                let (a, b) = span(bounds);
                if gap < px(0.) || a >= end || b <= start || name == login {
                    return None;
                }
                let offset = ((a + b) - (start + end)).abs();
                Some((gap, offset, a, name.as_str()))
            })
            .min()
            .map(|(_, _, _, name)| name)
    }
}

impl Workspace {
    pub(super) fn render_split(
        &mut self,
        split: &ChatSplit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let channels = normalize_split_channels(&split.channels);
        let Some(layout) = normalize_split_layout(split.layout.as_ref(), &channels) else {
            return div().size_full().into_any_element();
        };
        self.render_node(&split.id, &layout, Vec::new(), window, cx)
    }

    fn render_node(
        &mut self,
        split_id: &str,
        node: &ChatSplitLayoutNode,
        path: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (direction, children) = match node {
            ChatSplitLayoutNode::Pane { channel } => {
                return self.render_pane_frame(channel, window, cx);
            }
            ChatSplitLayoutNode::Split {
                direction,
                children,
            } => (*direction, children),
        };
        let row = direction == SplitLayoutDirection::Row;
        let sizes: Vec<f64> = match self
            .resize
            .as_ref()
            .filter(|resize| resize.split_id == split_id && resize.path == path)
        {
            Some(resize) => resize.preview.clone(),
            None => children.iter().map(|child| child.size).collect(),
        };
        let geometry = self.geometry.clone();
        let key = path_key(&path);
        let mut container = div()
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(!row, |this| this.flex_col())
            .child(
                canvas(
                    move |bounds, _, _| {
                        geometry.borrow_mut().containers.insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        for (index, child) in children.iter().enumerate() {
            let size = sizes.get(index).copied().unwrap_or(child.size);
            let mut child_path = path.clone();
            child_path.push(index);
            let content = self.render_node(split_id, &child.node, child_path, window, cx);
            container = container.child(
                div()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex_basis(relative((size / 100.) as f32))
                    .flex_grow(size as f32)
                    .flex_shrink(1.)
                    .child(content),
            );
            if index + 1 < children.len() {
                container =
                    container.child(self.render_separator(split_id, &path, index, row, &sizes, cx));
            }
        }
        container.into_any_element()
    }

    fn render_separator(
        &self,
        split_id: &str,
        path: &[usize],
        index: usize,
        row: bool,
        sizes: &[f64],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let id = SharedString::from(format!("separator-{split_id}-{}-{index}", path_key(path)));
        let group = SharedString::from(format!("{id}-group"));
        let active = self.resize.as_ref().is_some_and(|resize| {
            resize.split_id == split_id && resize.path == path && resize.index == index
        });
        let line_color = if active {
            palette.primary.opacity(0.6)
        } else {
            palette.border
        };
        let split_id = split_id.to_owned();
        let path = path.to_vec();
        let start_sizes = sizes.to_vec();
        let count = sizes.len();
        let half = (DIVIDER_HIT_AREA - px(1.)) / 2.;
        let hit_area = div()
            .id(id)
            .group(group.clone())
            .absolute()
            .when(row, |this| {
                this.top_0()
                    .bottom_0()
                    .left(-half)
                    .w(DIVIDER_HIT_AREA)
                    .cursor_col_resize()
            })
            .when(!row, |this| {
                this.left_0()
                    .right_0()
                    .top(-half)
                    .h(DIVIDER_HIT_AREA)
                    .cursor_row_resize()
            })
            .flex()
            .items_center()
            .justify_center()
            .when(!row, |this| this.flex_col())
            .block_mouse_except_scroll()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        let even = vec![100.0 / count as f64; count];
                        let (split_id, path) = (split_id.clone(), path.clone());
                        workspace.update_config(cx, |config| {
                            ops::resize_split_pane_path(config, &split_id, &path, &even)
                        });
                        return;
                    }
                    workspace.resize = Some(ResizeDrag {
                        split_id: split_id.clone(),
                        path: path.clone(),
                        index,
                        row,
                        start: if row {
                            event.position.x
                        } else {
                            event.position.y
                        },
                        start_sizes: start_sizes.clone(),
                        preview: start_sizes.clone(),
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .when(row, |this| this.w_px().h_full())
                    .when(!row, |this| this.h_px().w_full())
                    .bg(line_color)
                    .group_hover(group, move |style| style.bg(palette.primary.opacity(0.6))),
            );
        div()
            .relative()
            .flex_shrink_0()
            .bg(palette.border)
            .when(row, |this| this.w_px().h_full())
            .when(!row, |this| this.h_px().w_full())
            .child(deferred(hit_area))
            .into_any_element()
    }

    fn render_pane_frame(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let pane = self.pane(login, true, window, cx);
        let geometry = self.geometry.clone();
        let key = login.to_owned();
        let drag = self.pane_drag.as_ref().filter(|drag| drag.active);
        let is_source = drag.is_some_and(|drag| drag.source == login);
        let edge = drag
            .and_then(|drag| drag.target.as_ref())
            .filter(|(target, _)| target == login)
            .map(|(_, edge)| *edge);
        let indicator = edge.map(|edge| {
            let bar = div()
                .absolute()
                .tw_rounded_sm()
                .bg(palette.primary.opacity(0.6));
            match edge {
                SplitLayoutEdge::Top => bar.top_0().left_0().right_0().h_1(),
                SplitLayoutEdge::Right => bar.top_0().right_0().bottom_0().w_1(),
                SplitLayoutEdge::Bottom => bar.left_0().right_0().bottom_0().h_1(),
                SplitLayoutEdge::Left => bar.top_0().left_0().bottom_0().w_1(),
            }
        });
        div()
            .relative()
            .flex()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(is_source, |this| this.opacity(0.5))
            .child(
                canvas(
                    move |bounds, _, _| {
                        geometry.borrow_mut().panes.insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(pane)
            .children(indicator)
            .into_any_element()
    }

    pub(super) fn update_resize(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(resize) = self.resize.as_mut() else {
            return;
        };
        let Some(bounds) = self
            .geometry
            .borrow()
            .containers
            .get(&path_key(&resize.path))
            .copied()
        else {
            return;
        };
        let axis = if resize.row {
            bounds.size.width
        } else {
            bounds.size.height
        };
        if axis <= px(0.) {
            return;
        }
        let coordinate = if resize.row { position.x } else { position.y };
        let delta = f64::from((coordinate - resize.start) / axis) * 100.;
        let mut next = resize.start_sizes.clone();
        if resize.index + 1 >= next.len() {
            return;
        }
        next[resize.index] += delta;
        next[resize.index + 1] -= delta;
        let next = clamp_adjacent_split_sizes(&next, resize.index, MIN_CHILD_SIZE);
        if next != resize.preview {
            resize.preview = next;
            cx.notify();
        }
    }

    pub(super) fn update_pane_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.pane_drag.as_mut() else {
            return;
        };
        drag.position = position;
        if !drag.active {
            let dx = f32::from(position.x - drag.origin.x);
            let dy = f32::from(position.y - drag.origin.y);
            if dx.hypot(dy) < DRAG_ACTIVATION_DISTANCE {
                return;
            }
            drag.active = true;
        }
        let geometry = self.geometry.borrow();
        let target = geometry
            .panes
            .iter()
            .find(|(_, bounds)| bounds.contains(&position))
            .or_else(|| {
                geometry.panes.iter().min_by(|a, b| {
                    distance_to_bounds(position, *a.1)
                        .total_cmp(&distance_to_bounds(position, *b.1))
                })
            })
            .map(|(login, bounds)| (login.clone(), drop_edge(position, *bounds)));
        drag.target = target.filter(|(login, _)| *login != drag.source);
        drop(geometry);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    #[test]
    fn pane_neighbors_follow_resized_rows_and_columns() {
        let mut geometry = super::super::Geometry::default();
        for (name, x, y, width, height) in [
            ("left", 0., 0., 200., 600.),
            ("top", 201., 0., 400., 180.),
            ("bottom", 201., 181., 400., 419.),
            ("right", 602., 0., 100., 600.),
        ] {
            geometry.panes.insert(
                name.into(),
                Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
            );
        }
        use SplitLayoutEdge::*;
        assert_eq!(geometry.neighbor("left", Right), Some("bottom"));
        assert_eq!(geometry.neighbor("top", Bottom), Some("bottom"));
        assert_eq!(geometry.neighbor("bottom", Top), Some("top"));
        assert_eq!(geometry.neighbor("bottom", Left), Some("left"));
        assert_eq!(geometry.neighbor("right", Right), None);
        assert_eq!(geometry.neighbor("right", Top), None);
    }

    #[test]
    fn drop_edge_picks_nearest_side() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        assert_eq!(
            drop_edge(point(px(50.), px(5.)), bounds),
            SplitLayoutEdge::Top
        );
        assert_eq!(
            drop_edge(point(px(95.), px(50.)), bounds),
            SplitLayoutEdge::Right
        );
        assert_eq!(
            drop_edge(point(px(50.), px(97.)), bounds),
            SplitLayoutEdge::Bottom
        );
        assert_eq!(
            drop_edge(point(px(2.), px(50.)), bounds),
            SplitLayoutEdge::Left
        );
    }

    #[test]
    fn path_keys_join_indices() {
        assert_eq!(path_key(&[]), "");
        assert_eq!(path_key(&[0, 2, 1]), "0.2.1");
    }
}
