use std::collections::HashMap;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ListAlignment, ListState, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, list,
    prelude::FluentBuilder, px,
};
use peepochat_config::ops;
use peepochat_twitch::channel::{
    FollowedChannelListRow, FollowedChannelRow, build_followed_channel_list_rows,
    followed_channel_list_row_key, is_selectable_followed_channel_list_row,
};

use super::{dialog_frame, dialog_title};
use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::session::Session;
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::text::{ShadcnRadius, TailwindText};

pub enum AddChannelEvent {
    Dismiss,
}

enum FollowsState {
    Loading,
    Ready(Vec<FollowedChannelRow>),
    Unavailable(String),
}

pub struct AddChannelDialog {
    session: Entity<Session>,
    input: Entity<InputState>,
    follows: FollowsState,
    avatars: HashMap<String, String>,
    rows: Vec<FollowedChannelListRow>,
    active: Option<String>,
    list: ListState,
    query: String,
    submitting: bool,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AddChannelEvent> for AddChannelDialog {}

pub fn format_compact_count(count: u64) -> String {
    let (value, suffix) = match count {
        0..1_000 => return count.to_string(),
        1_000..1_000_000 => (count as f64 / 1_000.0, "K"),
        1_000_000..1_000_000_000 => (count as f64 / 1_000_000.0, "M"),
        _ => (count as f64 / 1_000_000_000.0, "B"),
    };
    let rounded = (value * 10.0).round() / 10.0;
    let text = format!("{rounded:.1}");
    format!("{}{suffix}", text.trim_end_matches(".0"))
}

impl AddChannelDialog {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search follows or add a channel"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscriptions = vec![cx.subscribe_in(
            &input,
            window,
            |dialog, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => dialog.on_query_changed(cx),
                InputEvent::PressEnter { .. } => dialog.submit_active(cx),
                _ => {}
            },
        )];
        let load = session.update(cx, |session, cx| session.load_follows(cx));
        let task = cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |dialog, cx| {
                match result {
                    Ok(follows) => {
                        dialog.avatars = follows.avatars;
                        dialog.follows = FollowsState::Ready(follows.rows);
                    }
                    Err(message) => dialog.follows = FollowsState::Unavailable(message),
                }
                dialog.rebuild_rows();
                cx.notify();
            });
        });
        let mut dialog = Self {
            session,
            input,
            follows: FollowsState::Loading,
            avatars: HashMap::new(),
            rows: Vec::new(),
            active: None,
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            query: String::new(),
            submitting: false,
            _load: Some(task),
            _subscriptions: subscriptions,
        };
        dialog.rebuild_rows();
        dialog
    }

    fn rebuild_rows(&mut self) {
        let followed: &[FollowedChannelRow] = match &self.follows {
            FollowsState::Ready(rows) => rows,
            _ => &[],
        };
        self.rows = build_followed_channel_list_rows(followed, &self.query);
        let selectable: Vec<String> = self
            .rows
            .iter()
            .filter(|row| is_selectable_followed_channel_list_row(row))
            .map(followed_channel_list_row_key)
            .collect();
        if self
            .active
            .as_ref()
            .is_none_or(|key| !selectable.contains(key))
        {
            self.active = selectable.first().cloned();
        }
        self.list.reset(self.rows.len());
    }

    fn on_query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        if query == self.query {
            return;
        }
        self.query = query;
        self.active = None;
        self.rebuild_rows();
        cx.notify();
    }

    fn row_login(row: &FollowedChannelListRow) -> Option<&str> {
        match row {
            FollowedChannelListRow::Channel(channel) => Some(&channel.login),
            FollowedChannelListRow::Add { login } => Some(login),
            FollowedChannelListRow::Header { .. } => None,
        }
    }

    fn submit_active(&mut self, cx: &mut Context<Self>) {
        let login = self
            .active
            .as_ref()
            .and_then(|key| {
                self.rows
                    .iter()
                    .find(|row| &followed_channel_list_row_key(row) == key)
            })
            .and_then(Self::row_login)
            .map(str::to_owned);
        if let Some(login) = login {
            self.add(login, cx);
        }
    }

    fn add(&mut self, login: String, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        let exists = self
            .session
            .read(cx)
            .config()
            .twitch
            .channels
            .iter()
            .any(|channel| channel.login == login);
        if exists {
            self.session.update(cx, |session, cx| {
                session.update_config(cx, |config| ops::set_active_channel(config, &login))
            });
            cx.emit(AddChannelEvent::Dismiss);
            return;
        }
        self.submitting = true;
        cx.notify();
        let task = self
            .session
            .update(cx, |session, cx| session.add_channel(&login, cx));
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |_, cx| cx.emit(AddChannelEvent::Dismiss));
        })
        .detach();
    }

    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let selectable: Vec<(usize, String)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| is_selectable_followed_channel_list_row(row))
            .map(|(index, row)| (index, followed_channel_list_row_key(row)))
            .collect();
        if selectable.is_empty() {
            return;
        }
        let current = self
            .active
            .as_ref()
            .and_then(|key| {
                selectable
                    .iter()
                    .position(|(_, candidate)| candidate == key)
            })
            .unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, selectable.len() as isize - 1) as usize;
        let (index, key) = selectable[next].clone();
        self.active = Some(key);
        self.list.scroll_to_reveal_item(index);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => {
                cx.stop_propagation();
                self.move_active(1, cx);
            }
            "up" => {
                cx.stop_propagation();
                self.move_active(-1, cx);
            }
            "escape" => {
                cx.stop_propagation();
                cx.emit(AddChannelEvent::Dismiss);
            }
            _ => {}
        }
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let Some(row) = self.rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let key = followed_channel_list_row_key(&row);
        let active = self.active.as_deref() == Some(key.as_str());
        let is_added = |login: &str, cx: &Context<Self>| {
            self.session
                .read(cx)
                .config()
                .twitch
                .channels
                .iter()
                .any(|channel| channel.login == login)
        };
        let is_last = index + 1 == self.rows.len();
        let row_shell = |id: String| {
            let hover_key = key.clone();
            div()
                .id(SharedString::from(id))
                .flex()
                .w_full()
                .when(is_last, |this| this.rounded_b(px(14.)))
                .items_center()
                .gap_3()
                .px_4()
                .py_1p5()
                .tw_text_sm()
                .cursor_pointer()
                .when(active, |this| {
                    this.bg(palette.accent)
                        .text_color(palette.accent_foreground)
                })
                .when(!active, |this| {
                    this.hover(move |style| style.bg(palette.muted))
                })
                .on_mouse_move(cx.listener(move |dialog, _, _, cx| {
                    if dialog.active.as_deref() != Some(hover_key.as_str()) {
                        dialog.active = Some(hover_key.clone());
                        cx.notify();
                    }
                }))
        };
        let action = |is_added: bool| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1p5()
                .tw_rounded_md()
                .bg(palette.background.opacity(0.8))
                .py(px(2.))
                .pl_1()
                .pr_2p5()
                .shadow_sm()
                .border_1()
                .border_color(palette.border.opacity(0.4))
                .child(
                    div()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            lucide(if is_added { "arrow-right-left" } else { "plus" })
                                .size(px(14.)),
                        ),
                )
                .child(
                    div()
                        .tw_text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.foreground)
                        .child(if is_added { "Switch" } else { "Add" }),
                )
        };
        match row {
            FollowedChannelListRow::Header { id, label, count } => div()
                .flex()
                .w_full()
                .items_baseline()
                .gap_1p5()
                .px_4()
                .pt_3()
                .pb_1()
                .tw_text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted_foreground)
                .when(id.as_str() == "live", |this| {
                    this.child(div().size_2().rounded_full().bg(palette.live))
                })
                .child(label.to_uppercase())
                .child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .child(count.to_string()),
                )
                .into_any_element(),
            FollowedChannelListRow::Add { login } => {
                let click_login = login.clone();
                row_shell(format!("add-row-{login}"))
                    .on_click(
                        cx.listener(move |dialog, _, _, cx| dialog.add(click_login.clone(), cx)),
                    )
                    .child(
                        div()
                            .size(px(32.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_dashed()
                            .border_color(palette.border)
                            .text_color(palette.muted_foreground)
                            .child(lucide("plus").size(px(16.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("Add {login}")),
                    )
                    .when(active, |this| this.child(action(is_added(&login, cx))))
                    .into_any_element()
            }
            FollowedChannelListRow::Channel(channel) => {
                let is_added = is_added(&channel.login, cx);
                let click_login = channel.login.clone();
                let avatar = self.avatars.get(&channel.login).cloned();
                let game = channel.game_name.trim().to_owned();
                let title = channel.title.trim().to_owned();
                let meta = (channel.live && (!game.is_empty() || !title.is_empty())).then(|| {
                    div()
                        .mt(px(2.))
                        .flex()
                        .min_w_0()
                        .items_baseline()
                        .gap_2()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .when(!game.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(relative_width(0.45))
                                    .truncate()
                                    .child(game.clone()),
                            )
                        })
                        .when(!game.is_empty() && !title.is_empty(), |this| {
                            this.child("·")
                        })
                        .when(!title.is_empty(), |this| {
                            this.child(div().flex_1().min_w_0().truncate().child(title.clone()))
                        })
                });
                row_shell(format!("channel-row-{}", channel.login))
                    .on_click(
                        cx.listener(move |dialog, _, _, cx| dialog.add(click_login.clone(), cx)),
                    )
                    .child(channel_avatar(
                        &channel.login,
                        avatar.as_deref(),
                        px(32.),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(channel.display_name.clone()),
                                    )
                                    .when(is_added, |this| {
                                        this.child(
                                            lucide("check")
                                                .size(px(14.))
                                                .text_color(palette.muted_foreground),
                                        )
                                    }),
                            )
                            .children(meta),
                    )
                    .when(channel.live && !active, |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_1()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.live)
                                .child(lucide("eye").size(px(12.)).text_color(palette.live))
                                .child(format_compact_count(channel.viewer_count)),
                        )
                    })
                    .when(active, |this| this.child(action(is_added)))
                    .into_any_element()
            }
        }
    }
}

fn relative_width(fraction: f32) -> gpui_kit::DefiniteLength {
    gpui_kit::relative(fraction)
}

impl Render for AddChannelDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let has_query = !self.query.is_empty();
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap_3()
            .border_b_1()
            .border_color(palette.border)
            .p_3()
            .pl_4()
            .pr_2p5()
            .child(dialog_title("Add channel", cx))
            .child(
                button(
                    "add-channel-close",
                    ButtonVariant::Ghost,
                    ButtonSize::IconSm,
                    cx,
                )
                .child(lucide("x").size(px(16.)))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(AddChannelEvent::Dismiss))),
            );

        let search = div().flex_shrink_0().px_4().pt(px(14.)).pb_3().child(
            div()
                .relative()
                .child(
                    Input::new(&self.input)
                        .h(px(40.))
                        .pl(px(36.))
                        .pr(px(36.))
                        .tw_text_sm()
                        .disabled(self.submitting),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_3()
                        .flex()
                        .items_center()
                        .child(
                            lucide(if matches!(self.follows, FollowsState::Loading) {
                                "loader-circle"
                            } else {
                                "search"
                            })
                            .size(px(16.))
                            .text_color(palette.muted_foreground),
                        ),
                )
                .when(has_query, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(6.))
                            .flex()
                            .items_center()
                            .child(
                                button(
                                    "add-channel-clear",
                                    ButtonVariant::Ghost,
                                    ButtonSize::IconXs,
                                    cx,
                                )
                                .text_color(palette.muted_foreground)
                                .child(lucide("x").size(px(12.)))
                                .on_click(cx.listener(
                                    |dialog, _, window, cx| {
                                        dialog.input.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                            input.focus(window, cx);
                                        });
                                    },
                                )),
                            ),
                    )
                }),
        );

        let notice = match &self.follows {
            FollowsState::Unavailable(message) => Some(
                div()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(palette.border)
                    .px_4()
                    .py_2p5()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(message.clone()),
            ),
            _ => None,
        };

        let body: AnyElement = if !self.rows.is_empty() {
            list(
                self.list.clone(),
                cx.processor(|dialog, index: usize, _, cx| dialog.render_row(index, cx)),
            )
            .size_full()
            .into_any_element()
        } else if matches!(self.follows, FollowsState::Loading) {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    lucide("loader-circle")
                        .size(px(20.))
                        .text_color(palette.muted_foreground),
                )
                .child(
                    div()
                        .tw_text_sm()
                        .text_color(palette.muted_foreground)
                        .child("Loading follows..."),
                )
                .into_any_element()
        } else {
            let message = match &self.follows {
                FollowsState::Ready(rows) if !rows.is_empty() => "No followed channels match.",
                FollowsState::Ready(_) => "You aren't following any channels yet.",
                _ => "Type a channel name to add it.",
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2p5()
                .px_4()
                .child(
                    div()
                        .size(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(palette.muted)
                        .child(
                            lucide("users")
                                .size(px(20.))
                                .text_color(palette.muted_foreground),
                        ),
                )
                .child(
                    div()
                        .tw_text_sm()
                        .text_color(palette.muted_foreground)
                        .child(message),
                )
                .into_any_element()
        };

        dialog_frame("add-channel-dialog", px(512.), cx)
            .h(px(560.))
            .max_h(gpui_kit::relative(0.86))
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(header)
            .child(search)
            .children(notice)
            .child(div().relative().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::format_compact_count;

    #[test]
    fn compact_counts_match_intl_style() {
        assert_eq!(format_compact_count(999), "999");
        assert_eq!(format_compact_count(1_000), "1K");
        assert_eq!(format_compact_count(12_345), "12.3K");
        assert_eq!(format_compact_count(1_250_000), "1.3M");
    }
}
