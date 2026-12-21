use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::Placement;
use gpui_kit::{
    Anchor, AnyElement, App, Context, ElementId, Entity, EntityId, FontWeight, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px, rgb,
};
use peepochat_config::sidebar_order::{
    CHANNEL_ORDER_PREFIX, SPLIT_ORDER_PREFIX, normalize_sidebar_order,
};
use peepochat_config::{
    AppConfig, ChatSplit, TwitchChannel, active_channel_login, is_split_view_active,
    is_unread_indicator_enabled_for_channel, is_unread_indicator_enabled_for_split, ops,
};
use peepochat_twitch::profile_image::sized_profile_image_url;

use super::{Workspace, WorkspaceMenu};
use crate::chat::row::lucide;
use crate::images::remote_image;
use crate::session::Room;
use crate::theme::{ActivePalette, Palette};
use crate::ui::button::surface;
use crate::ui::menu::{Menu, MenuEntry, MenuItem, popup_at};
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

pub(super) const SIDEBAR_WIDTH: Pixels = px(70.);
const TILE: Pixels = px(44.);
const TILE_DURATION: Duration = Duration::from_millis(200);
const INDICATOR_DURATION: Duration = Duration::from_millis(200);
const ROW_GAP: Pixels = px(12.);
const ROW_PITCH: Pixels = px(56.);
const LIST_PADDING: f32 = 12.;
const SORT_DURATION: Duration = Duration::from_millis(200);
const DRAG_THRESHOLD: f32 = 4.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RoomIndicators {
    pub(super) unread: bool,
    pub(super) live: bool,
}

impl RoomIndicators {
    fn of(room: &Room) -> Self {
        Self {
            unread: room.has_unread,
            live: room.stream.is_some(),
        }
    }
}

pub(super) struct WatchedRoom {
    room: EntityId,
    indicators: RoomIndicators,
    _subscription: Subscription,
}

pub(super) enum SidebarEntry {
    Channel(TwitchChannel),
    Split(ChatSplit, Vec<TwitchChannel>),
}

pub(super) struct SidebarDrag {
    key: String,
    origin: usize,
    count: usize,
    start_y: Pixels,
    delta: Pixels,
    pub(super) active: bool,
}

impl SidebarDrag {
    fn offset(&self) -> f32 {
        clamp_drag_offset(self.origin, self.count, f32::from(self.delta))
    }

    fn target(&self) -> usize {
        sortable_target(self.origin, self.count, self.offset())
    }
}

fn clamp_drag_offset(origin: usize, count: usize, delta: f32) -> f32 {
    let pitch = f32::from(ROW_PITCH);
    let min = -(origin as f32) * pitch;
    let max = count.saturating_sub(origin + 1) as f32 * pitch;
    delta.clamp(min, max)
}

fn sortable_target(origin: usize, count: usize, offset: f32) -> usize {
    if count == 0 {
        return 0;
    }
    let steps = (offset / f32::from(ROW_PITCH)).round() as isize;
    (origin as isize + steps).clamp(0, count as isize - 1) as usize
}

fn sortable_shift(index: usize, origin: usize, target: usize) -> f32 {
    let pitch = f32::from(ROW_PITCH);
    if origin < target && index > origin && index <= target {
        -pitch
    } else if target < origin && index >= target && index < origin {
        pitch
    } else {
        0.
    }
}

pub(super) fn sidebar_entries(config: &AppConfig) -> Vec<(String, SidebarEntry)> {
    let find_channel = |login: &str| {
        config
            .twitch
            .channels
            .iter()
            .find(|channel| channel.login == login)
            .cloned()
            .unwrap_or_else(|| peepochat_config::create_twitch_channel(login, None, None))
    };
    normalize_sidebar_order(config)
        .into_iter()
        .filter_map(|key| {
            if let Some(id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
                let split = config
                    .layout
                    .splits
                    .iter()
                    .find(|split| split.id == id)?
                    .clone();
                let channels = split
                    .channels
                    .iter()
                    .map(|login| find_channel(login))
                    .collect();
                return Some((key, SidebarEntry::Split(split, channels)));
            }
            let login = key.strip_prefix(CHANNEL_ORDER_PREFIX)?;
            let channel = config
                .twitch
                .channels
                .iter()
                .find(|channel| channel.login == login)?;
            Some((key.clone(), SidebarEntry::Channel(channel.clone())))
        })
        .collect()
}

pub(super) fn channel_label(channel: &TwitchChannel) -> String {
    channel
        .display_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| channel.login.clone())
}

fn avatar_fill(
    login: &str,
    url: Option<&str>,
    size: Pixels,
    radius: Pixels,
    palette: &Palette,
) -> AnyElement {
    match url.filter(|url| !url.is_empty()) {
        Some(url) => remote_image(url.to_owned())
            .sized_variant(sized_profile_image_url)
            .size(size)
            .rounded(radius)
            .into_any_element(),
        None => div()
            .size(size)
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius)
            .bg(palette.primary.opacity(0.15))
            .tw_text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.primary)
            .child(login.chars().take(2).collect::<String>().to_uppercase())
            .into_any_element(),
    }
}

fn tile_content(
    avatars: &[(String, Option<String>)],
    radius: Pixels,
    palette: &Palette,
) -> AnyElement {
    if avatars.len() <= 1 {
        let (login, url) = avatars.first().cloned().unwrap_or_default();
        return avatar_fill(&login, url.as_deref(), TILE, radius, palette);
    }
    let visible = &avatars[..avatars.len().min(4)];
    let count = visible.len();
    let size = match count {
        2 => px(21.6),
        3 => px(19.2),
        _ => px(17.6),
    };
    let ring = px(2.);
    let mut cluster = div().relative().size(TILE);
    for (index, (login, url)) in visible.iter().enumerate().rev() {
        let (left, top) = match (count, index) {
            (2, 0) => (px(2.), (TILE - size) / 2.),
            (2, _) => (px(18.4), (TILE - size) / 2.),
            (3, 0) => ((TILE - size) / 2., px(2.)),
            (3, 1) => (px(2.), TILE - size - px(2.)),
            (3, _) => (TILE - size - px(2.), TILE - size - px(2.)),
            (_, 0) => (px(2.), px(2.)),
            (_, 1) => (TILE - size - px(2.), px(2.)),
            (_, 2) => (px(2.), TILE - size - px(2.)),
            _ => (TILE - size - px(2.), TILE - size - px(2.)),
        };
        cluster = cluster.child(
            div()
                .absolute()
                .left(left - ring)
                .top(top - ring)
                .size(size + ring * 2.)
                .rounded_full()
                .border_2()
                .border_color(palette.sidebar)
                .bg(palette.secondary)
                .child(avatar_fill(login, url.as_deref(), size, size / 2., palette)),
        );
    }
    cluster.into_any_element()
}

struct SplitTooltipRow {
    login: String,
    label: String,
    profile_image_url: Option<String>,
    ping: bool,
    live: bool,
}

fn split_tooltip(rows: Vec<SplitTooltipRow>) -> Tooltip {
    let rows = Rc::new(rows);
    Tooltip::element(move |_, cx| {
        let palette = *cx.palette();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .py_0p5()
            .children(rows.iter().map(|row| split_tooltip_row(row, &palette)))
    })
    .placement(Placement::Right)
    .padding(px(10.), px(8.))
}

fn split_tooltip_row(row: &SplitTooltipRow, palette: &Palette) -> AnyElement {
    let avatar = px(20.);
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .relative()
                .size(avatar)
                .flex_shrink_0()
                .child(
                    div()
                        .size(avatar)
                        .overflow_hidden()
                        .rounded_full()
                        .bg(palette.secondary)
                        .child(avatar_fill(
                            &row.login,
                            row.profile_image_url.as_deref(),
                            avatar,
                            avatar / 2.,
                            palette,
                        )),
                )
                .when(row.ping, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(-4.5))
                            .right(px(-4.5))
                            .size(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(palette.foreground)
                            .child(div().size(px(10.)).rounded_full().bg(rgb(0xf23f43))),
                    )
                }),
        )
        .child(div().min_w_0().truncate().child(row.label.clone()))
        .when(row.live, |this| {
            this.child(
                div()
                    .flex_shrink_0()
                    .tw_rounded_sm()
                    .bg(palette.live)
                    .px_1()
                    .py(px(1.))
                    .text_size(px(8.))
                    .line_height(px(8.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(gpui_kit::white())
                    .child("LIVE"),
            )
        })
        .into_any_element()
}

fn ping_badge(palette: &Palette) -> AnyElement {
    div()
        .absolute()
        .top(px(-4.5))
        .right(px(-4.5))
        .size(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(palette.sidebar)
        .child(div().size(px(10.)).rounded_full().bg(rgb(0xf23f43)))
        .into_any_element()
}

fn live_badge(palette: &Palette) -> AnyElement {
    div()
        .absolute()
        .bottom(px(-6.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .rounded(px(8.))
                .border_2()
                .border_color(palette.sidebar)
                .child(
                    div()
                        .tw_rounded_sm()
                        .bg(palette.live)
                        .px_1()
                        .py(px(1.))
                        .text_size(px(8.))
                        .line_height(px(8.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(gpui_kit::white())
                        .child("LIVE"),
                ),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
struct IndicatorShape {
    width: f32,
    height: f32,
    left_radius: f32,
    offset: f32,
    opacity: f32,
}

impl IndicatorShape {
    fn target(active: bool, unread: bool, hovered: bool) -> Self {
        let bar = |height: f32, opacity: f32| Self {
            width: 3.,
            height,
            left_radius: 0.,
            offset: 0.,
            opacity,
        };
        if active {
            bar(32., 1.)
        } else if hovered {
            bar(20., 1.)
        } else if unread {
            Self {
                width: 8.,
                height: 8.,
                left_radius: 4.,
                offset: -4.,
                opacity: 1.,
            }
        } else {
            bar(0., 0.)
        }
    }

    fn animate(self, key: &str, window: &mut Window, cx: &mut App) -> Self {
        let policy = || motion::cubic_bezier(INDICATOR_DURATION, 0.34, 1.56, 0.64, 1.);
        let mut channel = |name: &str, target: f32| {
            motion::value(
                SharedString::from(format!("sidebar-indicator-{name}-{key}")),
                target,
                policy(),
                window,
                cx,
            )
        };
        Self {
            width: channel("width", self.width).max(0.),
            height: channel("height", self.height).max(0.),
            left_radius: channel("radius", self.left_radius).max(0.),
            offset: channel("offset", self.offset),
            opacity: channel("opacity", self.opacity).clamp(0., 1.),
        }
    }

    fn render(self, palette: &Palette) -> AnyElement {
        let right_radius = px(self.width.min(self.height) / 2.);
        let left_radius = px(self.left_radius.min(self.width.min(self.height) / 2.));
        div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .child(
                div()
                    .ml(px(self.offset))
                    .w(px(self.width))
                    .h(px(self.height))
                    .rounded_tl(left_radius)
                    .rounded_bl(left_radius)
                    .rounded_tr(right_radius)
                    .rounded_br(right_radius)
                    .opacity(self.opacity)
                    .bg(palette.sidebar_foreground)
                    .shadow(vec![gpui_kit::BoxShadow {
                        color: gpui_kit::black().opacity(0.35),
                        offset: gpui_kit::point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.),
                        inset: false,
                    }]),
            )
            .into_any_element()
    }
}

impl Workspace {
    pub(super) fn sync_watched_rooms(&mut self, cx: &mut Context<Self>) {
        let rooms: Vec<(String, Entity<Room>)> = {
            let session = self.session.read(cx);
            self.watched_rooms.retain(|login, watched| {
                session
                    .room(login)
                    .is_some_and(|room| room.entity_id() == watched.room)
            });
            for login in &self.visible_panes {
                if let Some(watched) = self.watched_rooms.get_mut(login)
                    && let Some(room) = session.room(login)
                {
                    watched.indicators = RoomIndicators::of(room.read(cx));
                }
            }
            session
                .config()
                .twitch
                .channels
                .iter()
                .filter(|channel| !self.watched_rooms.contains_key(&channel.login))
                .filter_map(|channel| Some((channel.login.clone(), session.room(&channel.login)?)))
                .collect()
        };
        for (login, room) in rooms {
            let indicators = RoomIndicators::of(room.read(cx));
            let key = login.clone();
            let subscription = cx.observe(&room, move |workspace, room, cx| {
                let indicators = RoomIndicators::of(room.read(cx));
                if let Some(watched) = workspace.watched_rooms.get_mut(&key)
                    && watched.room == room.entity_id()
                    && watched.indicators != indicators
                {
                    watched.indicators = indicators;
                    cx.notify();
                }
            });
            self.watched_rooms.insert(
                login,
                WatchedRoom {
                    room: room.entity_id(),
                    indicators,
                    _subscription: subscription,
                },
            );
        }
    }

    fn room_indicators(&self, login: &str) -> Option<RoomIndicators> {
        self.watched_rooms
            .get(login)
            .map(|watched| watched.indicators)
    }

    pub(super) fn render_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        struct SidebarRow {
            key: String,
            active: bool,
            unread: bool,
            ping: bool,
            live: bool,
            avatars: Vec<(String, Option<String>)>,
            tooltip: Tooltip,
            is_split: bool,
        }

        let palette = *cx.palette();
        let items: Vec<SidebarRow> = {
            let session = self.session.read(cx);
            let config = session.config();
            let split_active = is_split_view_active(config);
            let player_active = self.watch.view_active && !self.watch.is_empty();
            let active_login = active_channel_login(config);
            let active_split_id = config.layout.active_split_id.as_deref();
            let live_indicators = config.highlights.live_indicators_enabled;
            let room_flags = |login: &str| {
                self.room_indicators(login)
                    .map_or((false, false, false), |indicators| {
                        (
                            indicators.unread,
                            session.pings.history.unread.contains_key(login),
                            live_indicators && indicators.live,
                        )
                    })
            };
            sidebar_entries(config)
                .into_iter()
                .map(|(key, entry)| match entry {
                    SidebarEntry::Channel(channel) => {
                        let (unread, ping, live) = room_flags(&channel.login);
                        let unread = unread
                            && is_unread_indicator_enabled_for_channel(config, &channel.login);
                        SidebarRow {
                            key,
                            active: !player_active
                                && !split_active
                                && channel.login == active_login,
                            unread,
                            ping,
                            live,
                            tooltip: Tooltip::text(channel_label(&channel))
                                .placement(Placement::Right),
                            avatars: vec![(channel.login, channel.profile_image_url)],
                            is_split: false,
                        }
                    }
                    SidebarEntry::Split(split, channels) => {
                        let mut unread = false;
                        let mut ping = false;
                        let mut live = false;
                        let mut avatars = Vec::with_capacity(channels.len());
                        let mut tooltip_rows = Vec::with_capacity(channels.len());
                        for channel in channels {
                            let flags = room_flags(&channel.login);
                            unread |= flags.0;
                            ping |= flags.1;
                            live |= flags.2;
                            tooltip_rows.push(SplitTooltipRow {
                                login: channel.login.clone(),
                                label: channel_label(&channel),
                                profile_image_url: channel.profile_image_url.clone(),
                                ping: flags.1,
                                live: flags.2,
                            });
                            avatars.push((channel.login, channel.profile_image_url));
                        }
                        let unread =
                            unread && is_unread_indicator_enabled_for_split(config, &split.id);
                        SidebarRow {
                            key,
                            active: !player_active
                                && split_active
                                && active_split_id == Some(split.id.as_str()),
                            unread,
                            ping,
                            live,
                            avatars,
                            tooltip: split_tooltip(tooltip_rows),
                            is_split: true,
                        }
                    }
                })
                .collect()
        };

        let count = items.len();
        let drag_view = self
            .sidebar_drag
            .as_ref()
            .filter(|drag| drag.active && drag.count == count)
            .map(|drag| (drag.key.clone(), drag.origin, drag.target(), drag.offset()));
        let generation = self.sidebar_generation;
        let mut rows: Vec<AnyElement> = Vec::with_capacity(count);
        let mut dragged_row: Option<AnyElement> = None;
        for (index, item) in items.into_iter().enumerate() {
            let SidebarRow {
                key,
                active,
                unread,
                ping,
                live,
                avatars,
                tooltip,
                is_split,
            } = item;
            let row_hover = motion::hover(
                ElementId::Name(format!("sidebar-row-{key}").into()),
                motion::colors(),
                window,
                cx,
            );
            let tile_hover = motion::hover(
                ElementId::Name(format!("sidebar-tile-hover-{key}").into()),
                motion::colors(),
                window,
                cx,
            );
            let row_hovered = row_hover.hovered(cx);
            let tile_hovered = tile_hover.hovered(cx);
            let tile_policy = || motion::cubic_bezier(TILE_DURATION, 0.3, 0.7, 0.4, 1.);
            let radius = px(motion::value(
                SharedString::from(format!("sidebar-radius-{key}")),
                if active {
                    15.2
                } else if tile_hovered {
                    18.4
                } else {
                    22.
                },
                tile_policy(),
                window,
                cx,
            ));
            let tile_bg = motion::color(
                SharedString::from(format!("sidebar-bg-{key}")),
                if is_split && active {
                    palette.sidebar_foreground.opacity(0.15)
                } else {
                    palette.secondary
                },
                tile_policy(),
                window,
                cx,
            );
            let indicator = IndicatorShape::target(active, unread && !active, row_hovered)
                .animate(&key, window, cx)
                .render(&palette);
            let tile = div()
                .relative()
                .size(TILE)
                .flex_shrink_0()
                .rounded(radius)
                .bg(tile_bg)
                .child(tile_content(&avatars, radius, &palette))
                .when(ping, |this| this.child(ping_badge(&palette)))
                .when(live, |this| this.child(live_badge(&palette)));

            let select_key = key.clone();
            let menu_key = key.clone();
            let press_key = key.clone();
            let dragging = drag_view
                .as_ref()
                .is_some_and(|(drag_key, ..)| drag_key == &key);
            let row = div()
                .id(SharedString::from(format!("sidebar-{key}")))
                .relative()
                .h(TILE)
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .on_hover(row_hover.listener())
                .child(indicator)
                .child(
                    div()
                        .id(SharedString::from(format!("sidebar-tile-{key}")))
                        .map(|this| {
                            if drag_view.is_some() {
                                this.cursor_grabbing()
                            } else {
                                this.cursor_pointer()
                            }
                        })
                        .on_hover(tile_hover.listener())
                        .when(drag_view.is_none(), |this| this.app_tooltip(tooltip))
                        .on_click(cx.listener(move |workspace, _, _, cx| {
                            if workspace
                                .sidebar_drag
                                .as_ref()
                                .is_some_and(|drag| drag.active)
                            {
                                return;
                            }
                            workspace.select_sidebar_entry(&select_key, cx)
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |workspace, event: &MouseDownEvent, _, _| {
                                workspace.begin_sidebar_drag(
                                    &press_key,
                                    index,
                                    count,
                                    event.position.y,
                                );
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                                workspace.open_sidebar_menu(&menu_key, event.position, cx);
                            }),
                        )
                        .relative()
                        .child(tile)
                        .children(self.sidebar_hint(index, cx)),
                );
            match &drag_view {
                Some((_, origin, _, offset)) if dragging => {
                    rows.push(div().h(TILE).w_full().flex_shrink_0().into_any_element());
                    dragged_row = Some(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(LIST_PADDING
                                + *origin as f32 * f32::from(ROW_PITCH)
                                + offset))
                            .opacity(0.6)
                            .child(row)
                            .into_any_element(),
                    );
                }
                Some((_, origin, target, _)) => {
                    let shift = motion::value(
                        SharedString::from(format!("sidebar-shift-{generation}-{key}")),
                        sortable_shift(index, *origin, *target),
                        motion::animate(SORT_DURATION),
                        window,
                        cx,
                    );
                    rows.push(row.top(px(shift)).into_any_element());
                }
                None => rows.push(row.into_any_element()),
            }
        }

        let add_button = surface("add-channel")
            .relative()
            .children(self.shortcut_hint(&super::hotkeys::AddChannel, cx))
            .map(|this| {
                if palette.is_dark {
                    this.colors(palette.input.opacity(0.3), palette.input.opacity(0.5))
                        .border_colors(palette.input, palette.input)
                } else {
                    this.colors(palette.background, palette.muted)
                        .border_colors(palette.border, palette.border)
                }
            })
            .size(TILE)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .app_tooltip(Tooltip::text("Add channel").placement(Placement::Right))
            .on_click(
                cx.listener(|workspace, _, window, cx| workspace.open_add_channel(window, cx)),
            )
            .child(lucide("plus").size(px(20.)).text_color(palette.foreground));

        let player_section = self.render_sidebar_players(window, cx);
        let scroll = crate::ui::scroll::scroll_handle("sidebar-scroll", window, cx);
        div()
            .w(SIDEBAR_WIDTH)
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(palette.sidebar_border)
            .bg(palette.sidebar)
            .text_color(palette.sidebar_foreground)
            .children(player_section)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("sidebar-list")
                            .relative()
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .py(px(LIST_PADDING))
                            .flex()
                            .flex_col()
                            .gap(ROW_GAP)
                            .children(rows)
                            .children(dragged_row),
                    )
                    .child(crate::ui::scroll::edge_fade(&scroll, palette.sidebar)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_2()
                    .child(add_button),
            )
            .into_any_element()
    }

    fn begin_sidebar_drag(&mut self, key: &str, origin: usize, count: usize, start_y: Pixels) {
        self.sidebar_drag = Some(SidebarDrag {
            key: key.to_owned(),
            origin,
            count,
            start_y,
            delta: Pixels::ZERO,
            active: false,
        });
    }

    pub(super) fn update_sidebar_drag(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_drag.as_mut() else {
            return;
        };
        drag.delta = y - drag.start_y;
        if !drag.active && f32::from(drag.delta).abs() < DRAG_THRESHOLD {
            return;
        }
        drag.active = true;
        cx.notify();
    }

    pub(super) fn finish_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        self.sidebar_generation = self.sidebar_generation.wrapping_add(1);
        let order = normalize_sidebar_order(self.config(cx));
        let target = drag.target();
        if order.len() == drag.count
            && target != drag.origin
            && order.get(drag.origin) == Some(&drag.key)
            && let Some(over) = order.get(target).cloned()
        {
            self.update_config(cx, |config| ops::reorder_sidebar(config, &drag.key, &over));
        }
        cx.notify();
    }

    pub(super) fn select_sidebar_entry(&mut self, key: &str, cx: &mut Context<Self>) {
        self.hide_player(cx);
        if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
            let split_id = split_id.to_owned();
            self.update_config(cx, |config| ops::select_split(config, &split_id));
        } else if let Some(login) = key.strip_prefix(CHANNEL_ORDER_PREFIX) {
            let login = login.to_owned();
            self.update_config(cx, |config| ops::set_active_channel(config, &login));
        }
    }

    fn open_sidebar_menu(
        &mut self,
        key: &str,
        position: gpui_kit::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let menu = if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
            Some(WorkspaceMenu::Split {
                split_id: split_id.to_owned(),
                position,
            })
        } else {
            key.strip_prefix(CHANNEL_ORDER_PREFIX)
                .map(|login| WorkspaceMenu::Channel {
                    login: login.to_owned(),
                    position,
                })
        };
        self.set_menu(menu, cx);
    }

    fn mark_read(&self, logins: &[String], cx: &mut App) {
        self.session.update(cx, |session, cx| {
            for login in logins {
                session.mark_channel_read(login, cx);
            }
        });
    }

    pub(super) fn render_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, phase) = self.menu.visible(window, cx)?;
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.close_menu(cx));
            }
        };
        let config = self.config(cx).clone();
        let session = self.session.read(cx);
        let has_news = |login: &str| {
            self.room_indicators(login).is_some_and(|indicators| {
                indicators.unread
                    || session.pings.history.unread.contains_key(login)
                    || session.pings.live.unread.contains_key(login)
            })
        };
        match menu {
            WorkspaceMenu::Notifications if phase.is_open() => {
                self.render_notifications(window, cx)
            }
            WorkspaceMenu::Notifications => None,
            WorkspaceMenu::Account => self.render_account_menu(phase, cx),
            WorkspaceMenu::App => self.render_app_menu(phase, cx),
            WorkspaceMenu::Channel { login, position } => {
                let channel = config
                    .twitch
                    .channels
                    .iter()
                    .find(|channel| &channel.login == login)?;
                let label = channel_label(channel);
                let unread_enabled = is_unread_indicator_enabled_for_channel(&config, login);
                let live_enabled =
                    peepochat_config::is_live_notifications_enabled_for_channel(&config, login);
                let toggle_live = {
                    let weak = weak.clone();
                    let key = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                let mut next = config.clone();
                                if let Some(entry) = next
                                    .twitch
                                    .channels
                                    .iter_mut()
                                    .find(|entry| entry.login == key)
                                {
                                    entry.live_notifications_enabled = Some(!live_enabled);
                                }
                                next
                            });
                        });
                    }
                };
                let player_active = self.watch.view_active && !self.watch.is_empty();
                let split_view = is_split_view_active(&config);
                let active_login = active_channel_login(&config);
                let in_active_split = peepochat_config::active_split(&config)
                    .is_some_and(|split| split.channels.contains(login));
                let can_add_to_split = split_view && !in_active_split;
                let can_split = can_add_to_split
                    || (!split_view && !active_login.is_empty() && &active_login != login);
                let split_disabled = player_active;

                let mark = {
                    let weak = weak.clone();
                    let logins = vec![login.clone()];
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| workspace.mark_read(&logins, cx));
                    }
                };
                let split = {
                    let weak = weak.clone();
                    let login = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let login = login.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                if is_split_view_active(config) {
                                    ops::add_split_channel(config, &login)
                                } else {
                                    let active = active_channel_login(config);
                                    ops::open_split_view(config, &[active, login.clone()])
                                }
                            });
                        });
                    }
                };
                let toggle_unread = {
                    let weak = weak.clone();
                    let login = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let login = login.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                let mut next = config.clone();
                                if let Some(channel) =
                                    next.twitch.channels.iter_mut().find(|c| c.login == login)
                                {
                                    channel.unread_indicator_enabled = Some(!unread_enabled);
                                }
                                next
                            });
                        });
                    }
                };
                let remove = {
                    let weak = weak.clone();
                    let login = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let login = login.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace
                                .update_config(cx, |config| ops::remove_channel(config, &login));
                        });
                    }
                };
                let watch = {
                    let weak = weak.clone();
                    let login = login.clone();
                    move |window: &mut Window, cx: &mut App| {
                        let login = login.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.open_player(&login, window, cx);
                        });
                    }
                };
                let watching = self.watch.is_watching(login);
                let mut actions = Vec::new();
                if can_split || split_disabled {
                    actions.push(
                        MenuItem::new(
                            if can_add_to_split {
                                "Add to Split"
                            } else {
                                "Split"
                            },
                            split,
                        )
                        .icon(if can_add_to_split {
                            "circle-plus"
                        } else {
                            "columns-2"
                        })
                        .disabled(split_disabled),
                    );
                }
                actions.push(
                    MenuItem::new(if watching { "Go to stream" } else { "Watch" }, watch)
                        .icon("play"),
                );
                let menu = Menu::new("channel-menu", dismiss)
                    .phase(phase)
                    .entry(
                        MenuItem::new("Mark as read", mark)
                            .icon("check-check")
                            .disabled(!has_news(login)),
                    )
                    .separator()
                    .entry(MenuEntry::Actions(actions))
                    .separator();
                let mut remove = MenuItem::new(format!("Remove {label}"), remove)
                    .icon("trash")
                    .destructive();
                if self
                    .hints
                    .target
                    .as_ref()
                    .and_then(|pane| pane.upgrade())
                    .is_some_and(|pane| pane.read(cx).login() == login)
                {
                    remove = self
                        .hint_keys()
                        .menu_item(remove, &super::hotkeys::CloseChannel, cx);
                }
                let menu = menu
                    .entry(MenuEntry::Checkbox(
                        MenuItem::new("Unread indicator", toggle_unread),
                        unread_enabled,
                    ))
                    .entry(MenuEntry::Checkbox(
                        MenuItem::new("Live notifications", toggle_live)
                            .disabled(!config.highlights.live_indicators_enabled),
                        live_enabled && config.highlights.live_indicators_enabled,
                    ))
                    .separator()
                    .entry(remove)
                    .render(cx);
                Some(popup_at(*position, Anchor::TopLeft, menu))
            }
            WorkspaceMenu::Split { split_id, position } => {
                let split = config
                    .layout
                    .splits
                    .iter()
                    .find(|split| &split.id == split_id)?
                    .clone();
                let unread_enabled = is_unread_indicator_enabled_for_split(&config, split_id);
                let live_enabled =
                    peepochat_config::is_live_notifications_enabled_for_split(&config, split_id);
                let toggle_live = {
                    let weak = weak.clone();
                    let key = split_id.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                let mut next = config.clone();
                                if let Some(entry) =
                                    next.layout.splits.iter_mut().find(|entry| entry.id == key)
                                {
                                    entry.live_notifications_enabled = Some(!live_enabled);
                                }
                                next
                            });
                        });
                    }
                };
                let news = split.channels.iter().any(|login| has_news(login));
                let mark = {
                    let weak = weak.clone();
                    let logins = split.channels.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| workspace.mark_read(&logins, cx));
                    }
                };
                let toggle_unread = {
                    let weak = weak.clone();
                    let split_id = split_id.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let split_id = split_id.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                let mut next = config.clone();
                                if let Some(split) =
                                    next.layout.splits.iter_mut().find(|s| s.id == split_id)
                                {
                                    split.unread_indicator_enabled = Some(!unread_enabled);
                                }
                                next
                            });
                        });
                    }
                };
                let ungroup = {
                    let weak = weak.clone();
                    let split_id = split_id.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let split_id = split_id.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| ops::unsplit(config, &split_id));
                        });
                    }
                };
                let delete = {
                    let weak = weak.clone();
                    let logins = split.channels.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let logins = logins.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.update_config(cx, |config| {
                                logins.iter().fold(config.clone(), |config, login| {
                                    ops::remove_channel(&config, login)
                                })
                            });
                        });
                    }
                };
                let watch_all = {
                    let weak = weak.clone();
                    let logins = split.channels.clone();
                    move |window: &mut Window, cx: &mut App| {
                        let logins = logins.clone();
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.open_split_players(&logins, window, cx);
                        });
                    }
                };
                let menu = Menu::new("split-menu", dismiss)
                    .phase(phase)
                    .entry(MenuItem::new("Watch all streams", watch_all).icon("play"))
                    .entry(
                        MenuItem::new("Mark as read", mark)
                            .icon("check-check")
                            .disabled(!news),
                    )
                    .separator()
                    .entry(MenuEntry::Checkbox(
                        MenuItem::new("Unread indicator", toggle_unread),
                        unread_enabled,
                    ))
                    .entry(MenuEntry::Checkbox(
                        MenuItem::new("Live notifications", toggle_live)
                            .disabled(!config.highlights.live_indicators_enabled),
                        live_enabled && config.highlights.live_indicators_enabled,
                    ))
                    .separator()
                    .entry(MenuItem::new("Ungroup split", ungroup).icon("ungroup"))
                    .entry(
                        MenuItem::new("Delete split", delete)
                            .icon("trash")
                            .destructive(),
                    )
                    .render(cx);
                Some(popup_at(*position, Anchor::TopLeft, menu))
            }
            WorkspaceMenu::Player { login, position } => {
                let mut menu = Menu::new("player-sidebar-menu", dismiss).phase(phase);
                if let Some(target) = login {
                    let close_one = {
                        let weak = weak.clone();
                        let target = target.clone();
                        move |_: &mut Window, cx: &mut App| {
                            let _ = weak.update(cx, |workspace, cx| {
                                workspace.close_player(&target, cx);
                            });
                        }
                    };
                    let popout = {
                        let weak = weak.clone();
                        let target = target.clone();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = weak.update(cx, |workspace, cx| {
                                workspace.popout_player(&target, window, cx);
                            });
                        }
                    };
                    menu = menu
                        .entry(MenuItem::new("Pop out stream", popout).icon("picture-in-picture-2"))
                        .entry(
                            MenuItem::new(format!("Close {target}"), close_one)
                                .icon("x")
                                .destructive(),
                        );
                } else {
                    for instance in &self.watch.instances {
                        let target = instance.login.clone();
                        let close_one = {
                            let weak = weak.clone();
                            let target = target.clone();
                            move |_: &mut Window, cx: &mut App| {
                                let _ = weak.update(cx, |workspace, cx| {
                                    workspace.close_player(&target, cx);
                                });
                            }
                        };
                        menu = menu
                            .entry(MenuItem::new(format!("Close {target}"), close_one).icon("x"));
                    }
                }
                let close_all = {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| workspace.close_all_players(cx));
                    }
                };
                let open_settings = {
                    let weak = weak.clone();
                    move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.open_settings_page(
                                crate::settings::SettingsPage::Player,
                                window,
                                cx,
                            );
                        });
                    }
                };
                let menu = menu
                    .separator()
                    .entry(MenuItem::new("Player settings", open_settings).icon("settings"))
                    .entry(
                        MenuItem::new("Close all streams", close_all)
                            .icon("trash")
                            .destructive(),
                    )
                    .render(cx);
                Some(popup_at(*position, Anchor::TopLeft, menu))
            }
        }
    }

    fn render_sidebar_players(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.watch.is_empty() {
            return None;
        }
        let palette = *cx.palette();
        let (multi, avatar_map): (bool, std::collections::HashMap<String, Option<String>>) = {
            let config = self.config(cx);
            let multi = config.player.mode == peepochat_config::PlayerMode::Multi;
            let map = config
                .twitch
                .channels
                .iter()
                .map(|c| (c.login.clone(), c.profile_image_url.clone()))
                .collect();
            (multi, map)
        };
        let avatar_of = |login: &str| avatar_map.get(login).cloned().flatten();

        let mut tiles: Vec<AnyElement> = Vec::new();
        if multi {
            let avatars: Vec<(String, Option<String>)> = self
                .watch
                .instances
                .iter()
                .map(|i| (i.login.clone(), avatar_of(&i.login)))
                .collect();
            let active = self.watch.view_active;
            let tooltip_text = if self.watch.instances.len() == 1 {
                format!("Watching {}", self.watch.instances[0].login)
            } else {
                format!("Watching {} streams", self.watch.instances.len())
            };
            tiles.push(self.render_player_sidebar_tile(
                "player-multi",
                None,
                &avatars,
                active,
                tooltip_text,
                window,
                cx,
            ));
        } else {
            for instance in &self.watch.instances {
                let active = self.watch.view_active
                    && self.watch.focused_login.as_deref() == Some(instance.login.as_str());
                let avatars = vec![(instance.login.clone(), avatar_of(&instance.login))];
                tiles.push(self.render_player_sidebar_tile(
                    &format!("player-{}", instance.login),
                    Some(instance.login.clone()),
                    &avatars,
                    active,
                    format!("Watching {}", instance.login),
                    window,
                    cx,
                ));
            }
        }

        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(ROW_GAP)
                .pt(px(LIST_PADDING))
                .pb_2()
                .children(tiles)
                .child(div().w(px(32.)).h_px().bg(palette.sidebar_border))
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_player_sidebar_tile(
        &self,
        key: &str,
        login: Option<String>,
        avatars: &[(String, Option<String>)],
        active: bool,
        tooltip_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let row_hover = motion::hover(
            ElementId::Name(format!("sidebar-row-{key}").into()),
            motion::colors(),
            window,
            cx,
        );
        let tile_hover = motion::hover(
            ElementId::Name(format!("sidebar-tile-hover-{key}").into()),
            motion::colors(),
            window,
            cx,
        );
        let row_hovered = row_hover.hovered(cx);
        let tile_hovered = tile_hover.hovered(cx);
        let tile_policy = || motion::cubic_bezier(TILE_DURATION, 0.3, 0.7, 0.4, 1.);
        let radius = px(motion::value(
            SharedString::from(format!("sidebar-radius-{key}")),
            if active {
                15.2
            } else if tile_hovered {
                18.4
            } else {
                22.
            },
            tile_policy(),
            window,
            cx,
        ));
        let indicator = IndicatorShape::target(active, false, row_hovered)
            .animate(key, window, cx)
            .render(&palette);
        let click_login = login.clone();
        let menu_login = login;
        let play_badge = div()
            .absolute()
            .right(px(-2.))
            .bottom(px(-2.))
            .size(px(18.))
            .rounded_full()
            .border_2()
            .border_color(palette.sidebar)
            .bg(palette.primary)
            .flex()
            .items_center()
            .justify_center()
            .child(
                lucide("play")
                    .size(px(10.))
                    .text_color(palette.primary_foreground),
            );

        div()
            .id(SharedString::from(format!("sidebar-{key}")))
            .relative()
            .h(TILE)
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .on_hover(row_hover.listener())
            .child(indicator)
            .child(
                div()
                    .id(SharedString::from(format!("sidebar-tile-{key}")))
                    .cursor_pointer()
                    .on_hover(tile_hover.listener())
                    .app_tooltip(Tooltip::text(tooltip_text).placement(Placement::Right))
                    .on_click(cx.listener(move |workspace, _, _, cx| {
                        workspace.show_player(click_login.as_deref(), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                            workspace.set_menu(
                                Some(WorkspaceMenu::Player {
                                    login: menu_login.clone(),
                                    position: event.position,
                                }),
                                cx,
                            );
                        }),
                    )
                    .relative()
                    .size(TILE)
                    .rounded(radius)
                    .bg(palette.secondary)
                    .child(tile_content(avatars, radius, &palette))
                    .child(play_badge),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tests::{counted_workspace, push_chat};
    use gpui_kit::TestAppContext;

    fn indicators(
        workspace: &Entity<Workspace>,
        login: &str,
        cx: &mut TestAppContext,
    ) -> Option<RoomIndicators> {
        workspace.read_with(cx, |workspace, _| workspace.room_indicators(login))
    }

    #[gpui_kit::test]
    fn hidden_room_activity_redraws_only_when_its_indicators_change(cx: &mut TestAppContext) {
        let mut config = ops::set_active_channel(&AppConfig::default(), "other");
        config = ops::set_active_channel(&config, "channel");
        config.highlights.unread_indicators_enabled = true;
        config.highlights.live_indicators_enabled = true;
        let view = counted_workspace(config, cx);
        push_chat(&view.session, "channel", 0..5, cx);
        assert_eq!(
            indicators(&view.workspace, "other", cx),
            Some(RoomIndicators::default())
        );

        let before = view.draws.get();
        push_chat(&view.session, "other", 0..20, cx);
        assert_eq!(view.draws.get() - before, 1);
        assert_eq!(
            indicators(&view.workspace, "other", cx),
            Some(RoomIndicators {
                unread: true,
                live: false
            })
        );

        let room = view
            .session
            .read_with(cx, |session, _| session.room("other").unwrap());
        let before = view.draws.get();
        room.update(cx, |room, cx| {
            room.stream = Some(peepochat_model::LiveStream {
                user_id: "1".into(),
                user_login: "other".into(),
                user_name: "Other".into(),
                title: String::new(),
                game_name: String::new(),
                viewer_count: 1,
                started_at: chrono::Utc::now(),
                thumbnail_url: String::new(),
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(view.draws.get() - before, 1);
        assert_eq!(
            indicators(&view.workspace, "other", cx),
            Some(RoomIndicators {
                unread: true,
                live: true
            })
        );

        view.workspace
            .update(cx, |workspace, cx| workspace.show_channel("other", cx));
        cx.run_until_parked();
        assert_eq!(
            indicators(&view.workspace, "other", cx),
            Some(RoomIndicators {
                unread: false,
                live: true
            })
        );
        assert!(!room.read_with(cx, |room, _| room.has_unread));

        let before = view.draws.get();
        push_chat(&view.session, "channel", 5..15, cx);
        assert_eq!(view.draws.get() - before, 1);
        push_chat(&view.session, "other", 20..30, cx);
        assert_eq!(view.draws.get() - before, 11);
    }

    #[test]
    fn target_follows_the_dragged_offset() {
        assert_eq!(sortable_target(0, 4, 0.), 0);
        assert_eq!(sortable_target(0, 4, 27.), 0);
        assert_eq!(sortable_target(0, 4, 29.), 1);
        assert_eq!(sortable_target(0, 4, 112.), 2);
        assert_eq!(sortable_target(3, 4, -168.), 0);
        assert_eq!(sortable_target(1, 4, 10_000.), 3);
        assert_eq!(sortable_target(0, 0, 50.), 0);
    }

    #[test]
    fn offset_is_restricted_to_the_list() {
        assert_eq!(clamp_drag_offset(1, 3, -500.), -56.);
        assert_eq!(clamp_drag_offset(1, 3, 500.), 56.);
        assert_eq!(clamp_drag_offset(0, 1, 30.), 0.);
    }

    #[test]
    fn items_between_origin_and_target_make_room() {
        assert_eq!(sortable_shift(0, 0, 2), 0.);
        assert_eq!(sortable_shift(1, 0, 2), -56.);
        assert_eq!(sortable_shift(2, 0, 2), -56.);
        assert_eq!(sortable_shift(3, 0, 2), 0.);
        assert_eq!(sortable_shift(0, 3, 1), 0.);
        assert_eq!(sortable_shift(1, 3, 1), 56.);
        assert_eq!(sortable_shift(2, 3, 1), 56.);
        assert_eq!(sortable_shift(3, 3, 1), 0.);
    }
}
