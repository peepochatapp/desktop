use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ListAlignment, ListState, MouseButton, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div, list,
    prelude::FluentBuilder, px,
};
use peepochat_irc::chatters::{Chatter, ChatterIndex, mention_token};
use peepochat_model::BlockedUsers;

use super::pane::{ChatPane, PaneEvent};
use super::row::{UserTarget, lucide};
use super::user_card::{user_links, user_safety};
use crate::session::{Room, Session};
use crate::theme::ActivePalette;
use crate::ui::button::surface;
use crate::ui::menu::{Dismissible, Menu, MenuItem, popup_at};
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::spinner::spinner;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows::WindowFrame;

#[derive(Debug, PartialEq, Eq)]
enum Row {
    Header(&'static str, usize),
    User(String),
}

fn rows(
    index: &ChatterIndex,
    query: &str,
    recent: bool,
    hidden: Option<&BlockedUsers>,
) -> Vec<Row> {
    let mut groups: [Vec<&Chatter>; 4] = Default::default();
    for chatter in index.recent_matching(query) {
        if hidden.is_some_and(|h| h.contains(chatter.user_id.as_deref(), &chatter.login)) {
            continue;
        }
        let flags = chatter.flags;
        let group = if flags.is_broadcaster {
            0
        } else if flags.is_moderator {
            1
        } else if flags.is_vip {
            2
        } else {
            3
        };
        groups[group].push(chatter);
    }
    let mut rows = Vec::new();
    for (label, mut members) in ["Broadcaster", "Moderators", "VIPs", "Chatters"]
        .into_iter()
        .zip(groups)
    {
        if members.is_empty() {
            continue;
        }
        if !recent {
            members.sort_by_cached_key(|c| (c.display_name.to_lowercase(), c.login.as_str()));
        }
        rows.push(Row::Header(label, members.len()));
        rows.extend(members.into_iter().map(|c| Row::User(c.login.clone())));
    }
    rows
}

pub(super) struct Chatters {
    frame: WindowFrame,
    owner: WeakEntity<ChatPane>,
    session: Entity<Session>,
    room: Entity<Room>,
    input: Entity<InputState>,
    recent: bool,
    rows: Vec<Row>,
    list: ListState,
    menu: Dismissible<(Point<Pixels>, Chatter)>,
    pending: HashSet<String>,
    refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Chatters {
    pub(super) fn new(
        owner: &Entity<ChatPane>,
        label: String,
        session: Entity<Session>,
        room: Entity<Room>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search for chatters..."));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe(&input, |view, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    view.rebuild(true, cx);
                }
            }),
            cx.observe(&room, |view, _, cx| {
                if view.refresh.is_none() {
                    view.refresh = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(200))
                            .await;
                        let _ = this.update(cx, |view, cx| {
                            view.refresh = None;
                            view.rebuild(false, cx);
                        });
                    }));
                }
            }),
            cx.observe(&session, |view, _, cx| view.rebuild(false, cx)),
            cx.observe_window_activation(window, |view, window, cx| {
                if !window.is_window_active() && view.menu.close(cx) {
                    cx.notify();
                }
            }),
        ];
        let mut view = Self {
            frame: WindowFrame::new(owner, format!("Chatters in {label}"), window, cx)
                .without_zoom(window),
            owner: owner.downgrade(),
            session,
            room,
            input,
            recent: false,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            menu: Dismissible::default(),
            pending: HashSet::new(),
            refresh: None,
            _subscriptions: subscriptions,
        };
        view.rebuild(true, cx);
        view
    }

    fn rebuild(&mut self, reset: bool, cx: &mut Context<Self>) {
        let hidden = self.session.read(cx).hidden_users();
        let next = rows(
            &self.room.read(cx).chatters,
            &self.input.read(cx).value(),
            self.recent,
            hidden.as_deref(),
        );
        if reset || next != self.rows {
            let top = self.list.logical_scroll_top();
            self.list.reset(next.len());
            if !reset {
                self.list.scroll_to(top);
            }
            self.rows = next;
        }
        if reset {
            self.menu.clear();
        }
        cx.notify();
    }

    fn toggle_block(&mut self, chatter: &Chatter, cx: &mut Context<Self>) {
        let Some(id) = chatter.user_id.clone() else {
            return;
        };
        if !self.pending.insert(id.clone()) {
            return;
        }
        let task = self.session.update(cx, |session, cx| {
            let block = !session.is_user_blocked(Some(&id), &chatter.login);
            session.set_user_blocked(&id, &chatter.login, &chatter.display_name, block, cx)
        });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |view, cx| {
                view.pending.remove(&id);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_menu(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let ((position, chatter), phase) = self.menu.visible(window, cx)?;
        let weak = cx.weak_entity();
        let owner = self.owner.clone();
        let token = format!("@{}", mention_token(chatter));
        let menu = Menu::new("chatter-menu", move |_, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.menu.close(cx);
                cx.notify();
            });
        })
        .phase(phase)
        .width(px(208.))
        .entry(
            MenuItem::new("Mention user", move |_, cx| {
                let _ = owner.update(cx, |_, cx| cx.emit(PaneEvent::Mention(token.clone())));
            })
            .icon("at-sign"),
        );
        let menu = user_links(menu, &self.room.read(cx).login, &chatter.login);
        let weak = cx.weak_entity();
        let target = chatter.clone();
        let menu = user_safety(
            menu,
            self.session.read(cx),
            &chatter.login,
            chatter.user_id.as_deref(),
            chatter
                .user_id
                .as_ref()
                .is_some_and(|id| self.pending.contains(id)),
            move |cx| {
                let _ = weak.update(cx, |view, cx| view.toggle_block(&target, cx));
            },
        );
        Some(popup_at(*position, Anchor::TopLeft, menu.render(cx)))
    }

    fn render_row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let row = div().w_full().px_4().flex().items_center();
        match &self.rows[index] {
            Row::Header(label, count) => row
                .h(px(32.))
                .pt_2()
                .gap_1p5()
                .tw_text_xs()
                .text_color(palette.muted_foreground)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(label.to_uppercase()),
                )
                .child("—")
                .child(count.to_string())
                .into_any_element(),
            Row::User(login) => {
                let Some(chatter) = self.room.read(cx).chatters.get(login).cloned() else {
                    return row.h(px(36.)).into_any_element();
                };
                let owner = self.owner.clone();
                let target = UserTarget {
                    login: login.clone(),
                    user_id: chatter.user_id.clone(),
                    display_name: chatter.display_name.clone(),
                };
                row.id(SharedString::from(format!("chatter-{login}")))
                    .test_support()
                    .h(px(36.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(chatter.display_name.clone()),
                    )
                    .on_click(move |event, window, cx| {
                        let _ = owner.update(cx, |pane, cx| {
                            pane.open_user_card(target.clone(), Some(event.position()), window, cx)
                        });
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |view, event: &gpui_kit::MouseDownEvent, _, cx| {
                            view.menu.open((event.position, chatter.clone()));
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for Chatters {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let loading = self.room.read(cx).recent_loading;
        let empty = if loading {
            "Loading chatters..."
        } else if self.input.read(cx).value().trim().is_empty() {
            "Chatters appear here as they talk."
        } else {
            "No chatters match that name."
        };
        let controls = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(palette.border)
            .px_4()
            .py_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&self.input).h(px(32.)).tw_text_sm()),
            )
            .child(
                surface("chatter-sort")
                    .colors(gpui_kit::transparent_black(), palette.muted)
                    .foreground(palette.muted_foreground, palette.foreground)
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(px(26.))
                    .px_2()
                    .gap_1()
                    .tw_rounded_md()
                    .tw_text_xs()
                    .child("Sort")
                    .child(
                        lucide(if self.recent {
                            "clock"
                        } else {
                            "arrow-down-a-z"
                        })
                        .size(px(14.)),
                    )
                    .app_tooltip(Tooltip::text(if self.recent {
                        "Sort alphabetically"
                    } else {
                        "Sort by recent"
                    }))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.recent = !view.recent;
                        view.rebuild(true, cx);
                    })),
            );
        let body = if self.rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .px_4()
                .tw_text_sm()
                .text_color(palette.muted_foreground)
                .child(if loading {
                    spinner(px(20.), palette.muted_foreground).into_any_element()
                } else {
                    lucide("users").size(px(20.)).into_any_element()
                })
                .child(empty)
                .into_any_element()
        } else {
            list(
                self.list.clone(),
                cx.processor(|view, index, _, cx| view.render_row(index, cx)),
            )
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element()
        };
        self.frame
            .render(None, window, cx)
            .on_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if view.menu.close(cx) {
                            cx.notify();
                        } else {
                            window.remove_window();
                        }
                    }
                }),
            )
            .child(controls)
            .when(loading && !self.rows.is_empty(), |el| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .border_b_1()
                        .border_color(palette.border)
                        .child("Loading chatters..."),
                )
            })
            .child(body)
            .when(!self.rows.is_empty(), |el| {
                el.child(vertical_scrollbar("chatters-scrollbar", &self.list))
            })
            .children(self.render_menu(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Row::{Header, User},
        rows,
    };
    use peepochat_irc::chatters::{ChatterIndex, ChatterSighting};
    use peepochat_model::{BlockedUsers, MessageFlags};

    fn sighting<'a>(login: &'a str, name: &'a str) -> ChatterSighting<'a> {
        ChatterSighting {
            login,
            display_name: name,
            user_id: Some(login),
            color: None,
            flags: MessageFlags::default(),
        }
    }

    #[test]
    fn groups_once_by_latest_role_with_live_updates_taking_priority() {
        let mut index = ChatterIndex::new();
        let mut host = sighting("host", "Host");
        host.flags.is_broadcaster = true;
        host.flags.is_moderator = true;
        let mut vip = sighting("vip", "VIP");
        vip.flags.is_vip = true;
        let mut moderator = sighting("mod", "Mod");
        moderator.flags.is_moderator = true;
        moderator.flags.is_vip = true;
        index.note(host);
        index.note_historical([
            sighting("host", "Host"),
            sighting("mod", "Mod"),
            moderator,
            vip,
        ]);
        assert_eq!(
            rows(&index, "", false, None),
            vec![
                Header("Broadcaster", 1),
                User("host".into()),
                Header("Moderators", 1),
                User("mod".into()),
                Header("VIPs", 1),
                User("vip".into())
            ]
        );
        index.note(sighting("mod", "Mod"));
        assert_eq!(
            rows(&index, "mod", false, None),
            vec![Header("Chatters", 1), User("mod".into())]
        );
    }

    #[test]
    fn filters_before_counting_and_sorts_matching_names_by_display_or_activity() {
        let mut index = ChatterIndex::new();
        index.note(sighting("al", "Alice"));
        index.note(sighting("alex", "Zed"));
        index.note(sighting("third", "Alba"));
        let hidden = BlockedUsers::from_entries([("third", "third")]);
        assert_eq!(
            rows(&index, " @AL ", false, None),
            vec![
                Header("Chatters", 3),
                User("third".into()),
                User("al".into()),
                User("alex".into())
            ]
        );
        assert_eq!(
            rows(&index, "al", true, Some(&hidden)),
            vec![
                Header("Chatters", 2),
                User("alex".into()),
                User("al".into())
            ]
        );
        assert!(rows(&index, "ice", false, None).is_empty());
    }
}
