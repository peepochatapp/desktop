use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb,
};
use peepochat_config::sidebar_order::{
    CHANNEL_ORDER_PREFIX, SPLIT_ORDER_PREFIX, normalize_sidebar_order,
};
use peepochat_config::{
    AppConfig, ChatSplit, TwitchChannel, active_channel_login, is_split_view_active,
    is_unread_indicator_enabled_for_channel, is_unread_indicator_enabled_for_split, ops,
};

use super::{Workspace, WorkspaceMenu};
use crate::chat::row::lucide;
use crate::images::remote_image;
use crate::theme::{ActivePalette, Palette};
use crate::ui::menu::{Menu, MenuEntry, MenuItem, popup_at};

const SIDEBAR_WIDTH: Pixels = px(70.);
const TILE: Pixels = px(44.);

enum SidebarEntry {
    Channel(TwitchChannel),
    Split(ChatSplit, Vec<TwitchChannel>),
}

#[derive(Clone)]
struct SidebarDrag {
    key: String,
    avatars: Vec<(String, Option<String>)>,
}

struct SidebarDragPreview {
    avatars: Vec<(String, Option<String>)>,
}

impl Render for SidebarDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        div()
            .size(TILE)
            .opacity(0.85)
            .rounded(px(22.))
            .bg(palette.secondary)
            .shadow_lg()
            .child(tile_content(&self.avatars, px(22.), &palette))
    }
}

fn sidebar_entries(config: &AppConfig) -> Vec<(String, SidebarEntry)> {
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

fn channel_label(channel: &TwitchChannel) -> String {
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
            .text_xs()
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
                .rounded(px(5.))
                .border_2()
                .border_color(palette.sidebar)
                .child(
                    div()
                        .rounded_sm()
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

fn indicator(active: bool, unread: bool, hovered: bool, palette: &Palette) -> AnyElement {
    let color: Hsla = palette.sidebar_foreground;
    let bar = div().bg(color).shadow(vec![gpui_kit::BoxShadow {
        color: gpui_kit::black().opacity(0.35),
        offset: gpui_kit::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: false,
    }]);
    let bar = if active {
        bar.w(px(3.)).h(px(32.)).rounded_r_full()
    } else if hovered {
        bar.w(px(3.)).h(px(20.)).rounded_r_full()
    } else if unread {
        bar.size(px(8.)).rounded_full().ml(px(-4.))
    } else {
        return div().into_any_element();
    };
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .child(bar)
        .into_any_element()
}

impl Workspace {
    pub(super) fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let config = self.config(cx).clone();
        let split_active = is_split_view_active(&config);
        let active_login = active_channel_login(&config);
        let active_split_id = config.layout.active_split_id.clone();
        let session = self.session.read(cx);

        let live_indicators = config.highlights.live_indicators_enabled;
        let room_flags = |login: &str| {
            session.room(login).map_or((false, false, false), |room| {
                let room = room.read(cx);
                (
                    room.has_unread,
                    room.has_mention,
                    live_indicators && room.stream.is_some(),
                )
            })
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        for (key, entry) in sidebar_entries(&config) {
            let hovered = self.hovered_sidebar.as_deref() == Some(key.as_str());
            let (active, unread, ping, live, avatars, label, is_split) = match &entry {
                SidebarEntry::Channel(channel) => {
                    let (unread, ping, live) = room_flags(&channel.login);
                    let unread =
                        unread && is_unread_indicator_enabled_for_channel(&config, &channel.login);
                    (
                        !split_active && channel.login == active_login,
                        unread,
                        ping,
                        live,
                        vec![(channel.login.clone(), channel.profile_image_url.clone())],
                        channel_label(channel),
                        false,
                    )
                }
                SidebarEntry::Split(split, channels) => {
                    let mut unread = false;
                    let mut ping = false;
                    let mut live = false;
                    for channel in channels {
                        let flags = room_flags(&channel.login);
                        unread |= flags.0;
                        ping |= flags.1;
                        live |= flags.2;
                    }
                    let unread =
                        unread && is_unread_indicator_enabled_for_split(&config, &split.id);
                    (
                        split_active && active_split_id.as_deref() == Some(split.id.as_str()),
                        unread,
                        ping,
                        live,
                        channels
                            .iter()
                            .map(|channel| {
                                (channel.login.clone(), channel.profile_image_url.clone())
                            })
                            .collect(),
                        channels
                            .iter()
                            .map(channel_label)
                            .collect::<Vec<_>>()
                            .join(", "),
                        true,
                    )
                }
            };
            let radius = if active {
                px(15.2)
            } else if hovered {
                px(18.4)
            } else {
                px(22.)
            };
            let tile = div()
                .relative()
                .size(TILE)
                .flex_shrink_0()
                .rounded(radius)
                .bg(if is_split && active {
                    palette.sidebar_foreground.opacity(0.15)
                } else {
                    palette.secondary
                })
                .child(tile_content(&avatars, radius, &palette))
                .when(ping, |this| this.child(ping_badge(&palette)))
                .when(live, |this| this.child(live_badge(&palette)));

            let select_key = key.clone();
            let menu_key = key.clone();
            let hover_key = key.clone();
            let drop_key = key.clone();
            let drag = SidebarDrag {
                key: key.clone(),
                avatars: avatars.clone(),
            };
            let tooltip = SharedString::from(label);
            rows.push(
                div()
                    .id(SharedString::from(format!("sidebar-{key}")))
                    .relative()
                    .h(TILE)
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(indicator(
                        active,
                        unread && !active,
                        hovered && !active,
                        &palette,
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!("sidebar-tile-{key}")))
                            .cursor_pointer()
                            .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                                let next = hovered.then(|| hover_key.clone());
                                if workspace.hovered_sidebar != next
                                    && (*hovered
                                        || workspace.hovered_sidebar.as_deref()
                                            == Some(hover_key.as_str()))
                                {
                                    workspace.hovered_sidebar = next;
                                    cx.notify();
                                }
                            }))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |workspace, _, _, cx| {
                                workspace.select_sidebar_entry(&select_key, cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                                    workspace.open_sidebar_menu(&menu_key, event.position, cx);
                                }),
                            )
                            .on_drag(drag, |drag, _, _, cx| {
                                cx.new(|_| SidebarDragPreview {
                                    avatars: drag.avatars.clone(),
                                })
                            })
                            .child(tile),
                    )
                    .drag_over::<SidebarDrag>(move |style, _, _, _| {
                        style.bg(palette.sidebar_accent)
                    })
                    .on_drop(cx.listener(move |workspace, drag: &SidebarDrag, _, cx| {
                        if drag.key != drop_key {
                            let (from, to) = (drag.key.clone(), drop_key.clone());
                            workspace.update_config(cx, |config| {
                                ops::reorder_sidebar(config, &from, &to)
                            });
                        }
                    }))
                    .into_any_element(),
            );
        }

        let add_button = div()
            .id("add-channel")
            .size(TILE)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .map(|this| {
                if palette.is_dark {
                    this.border_color(palette.input)
                        .bg(palette.input.opacity(0.3))
                        .hover(move |style| style.bg(palette.input.opacity(0.5)))
                } else {
                    this.border_color(palette.border)
                        .bg(palette.background)
                        .hover(move |style| style.bg(palette.muted))
                }
            })
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Add channel").build(window, cx)
            })
            .on_click(
                cx.listener(|workspace, _, window, cx| workspace.open_add_channel(window, cx)),
            )
            .child(lucide("plus").size(px(20.)).text_color(palette.foreground));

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
            .child(
                div()
                    .id("sidebar-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(rows),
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

    fn select_sidebar_entry(&mut self, key: &str, cx: &mut Context<Self>) {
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
        self.menu = if let Some(split_id) = key.strip_prefix(SPLIT_ORDER_PREFIX) {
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
        cx.notify();
    }

    fn mark_read(&self, logins: &[String], cx: &mut App) {
        let session = self.session.read(cx);
        let rooms: Vec<_> = logins
            .iter()
            .filter_map(|login| session.room(login))
            .collect();
        for room in rooms {
            room.update(cx, |room, cx| room.clear_unread(cx));
        }
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.menu = None;
                    cx.notify();
                });
            }
        };
        let config = self.config(cx).clone();
        let session = self.session.read(cx);
        let has_news = |login: &str| {
            session
                .room(login)
                .is_some_and(|room| room.read(cx).has_unread || room.read(cx).has_mention)
        };
        match menu {
            WorkspaceMenu::Account { position } => self.render_account_menu(*position, cx),
            WorkspaceMenu::Channel { login, position } => {
                let channel = config
                    .twitch
                    .channels
                    .iter()
                    .find(|channel| &channel.login == login)?;
                let label = channel_label(channel);
                let unread_enabled = is_unread_indicator_enabled_for_channel(&config, login);
                let split_view = is_split_view_active(&config);
                let active_login = active_channel_login(&config);
                let in_active_split = peepochat_config::active_split(&config)
                    .is_some_and(|split| split.channels.contains(login));
                let can_add_to_split = split_view && !in_active_split;
                let can_split = can_add_to_split
                    || (!split_view && !active_login.is_empty() && &active_login != login);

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
                let mut menu = Menu::new("channel-menu", dismiss)
                    .entry(
                        MenuItem::new("Mark as read", mark)
                            .icon("check-check")
                            .disabled(!has_news(login)),
                    )
                    .separator();
                if can_split {
                    menu = menu
                        .entry(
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
                            }),
                        )
                        .separator();
                }
                let menu = menu
                    .entry(MenuEntry::Checkbox(
                        MenuItem::new("Unread indicator", toggle_unread),
                        unread_enabled,
                    ))
                    .separator()
                    .entry(
                        MenuItem::new(format!("Remove {label}"), remove)
                            .icon("trash")
                            .destructive(),
                    )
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
                let menu = Menu::new("split-menu", dismiss)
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
        }
    }
}
