use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AnyWindowHandle, AppContext, ClickEvent, Context, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, Keystroke, ListAlignment, ListState, Modifiers,
    ModifiersChangedEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, div, list, prelude::FluentBuilder, px,
};
use peepochat_config::ops;
use peepochat_twitch::channel::{
    FollowedChannelListRow, FollowedChannelRow, build_followed_channel_list_rows,
    followed_channel_list_row_key, is_selectable_followed_channel_list_row,
};

use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::session::{Session, SessionEvent};
use crate::shell::Workspace;
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button, surface};
use crate::ui::spinner::spinner;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows::WindowFrame;

enum FollowsState {
    Loading,
    Ready(Vec<FollowedChannelRow>),
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    Add { keep_open: bool },
    Watch,
    AddAndWatch,
}

impl RowAction {
    const ADD: Self = Self::Add { keep_open: false };

    fn from_modifiers(modifiers: Modifiers) -> Option<Self> {
        match (modifiers.shift, modifiers.control || modifiers.platform) {
            (true, true) => Some(Self::AddAndWatch),
            (true, false) => Some(Self::Watch),
            (false, true) => Some(Self::Add { keep_open: true }),
            (false, false) => None,
        }
    }

    fn icon(self, added: bool) -> &'static str {
        match self {
            Self::Watch | Self::AddAndWatch => "play",
            Self::Add { .. } if added => "arrow-right-left",
            Self::Add { .. } => "plus",
        }
    }

    fn label(self, added: bool) -> &'static str {
        match self {
            Self::AddAndWatch if !added => "Add & Watch",
            Self::Watch | Self::AddAndWatch => "Watch",
            Self::Add { .. } if added => "Switch",
            Self::Add { .. } => "Add",
        }
    }
}

pub struct AddChannelDialog {
    frame: WindowFrame,
    owner: WeakEntity<Workspace>,
    main: AnyWindowHandle,
    session: Entity<Session>,
    input: Entity<InputState>,
    follows: FollowsState,
    rows: Vec<FollowedChannelListRow>,
    active: Option<String>,
    focused_action: RowAction,
    held_action: Option<RowAction>,
    list: ListState,
    query: String,
    submitting: bool,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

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
    pub fn new(
        owner: &Entity<Workspace>,
        main: AnyWindowHandle,
        session: Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search follows or add a channel"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let focus = input.read(cx).focus_handle(cx);
        let weak = cx.weak_entity();
        let subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                if focus.is_focused(window) {
                    let _ = weak.update(cx, |dialog, cx| {
                        dialog.on_keystroke(&event.keystroke, window, cx)
                    });
                }
            }),
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.subscribe(&session, |dialog, _, event: &SessionEvent, cx| {
                if matches!(event, SessionEvent::AuthChanged)
                    && !matches!(dialog.follows, FollowsState::Ready(_))
                {
                    dialog.load_follows(cx);
                }
            }),
            cx.observe_window_activation(window, |dialog, window, cx| {
                if !window.is_window_active() {
                    dialog.set_held_action(None, cx);
                }
            }),
            cx.subscribe(&input, |dialog, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    dialog.on_query_changed(cx);
                }
            }),
        ];
        let mut dialog = Self {
            frame: WindowFrame::new(owner, "Add channel", window, cx).without_zoom(window),
            owner: owner.downgrade(),
            main,
            session,
            input,
            follows: FollowsState::Loading,
            rows: Vec::new(),
            active: None,
            focused_action: RowAction::ADD,
            held_action: None,
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            query: String::new(),
            submitting: false,
            _load: None,
            _subscriptions: subscriptions,
        };
        dialog.load_follows(cx);
        dialog.rebuild_rows();
        dialog
    }

    fn load_follows(&mut self, cx: &mut Context<Self>) {
        let load = self
            .session
            .update(cx, |session, cx| session.load_follows(cx));
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |dialog, cx| {
                match result {
                    Ok(rows) => dialog.follows = FollowsState::Ready(rows),
                    Err(message) => dialog.follows = FollowsState::Unavailable(message),
                }
                dialog.rebuild_rows();
                cx.notify();
            });
        }));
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
            self.focused_action = RowAction::ADD;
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

    fn active_login(&self) -> Option<String> {
        let key = self.active.as_ref()?;
        self.rows
            .iter()
            .find(|row| &followed_channel_list_row_key(row) == key)
            .and_then(Self::row_login)
            .map(str::to_owned)
    }

    fn set_active(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.active.as_deref() != Some(key) {
            self.active = Some(key.to_owned());
            self.focused_action = RowAction::ADD;
            cx.notify();
        }
    }

    fn set_focused_action(&mut self, action: RowAction, cx: &mut Context<Self>) {
        if self.focused_action != action {
            self.focused_action = action;
            cx.notify();
        }
    }

    fn set_held_action(&mut self, action: Option<RowAction>, cx: &mut Context<Self>) {
        if self.held_action != action {
            self.held_action = action;
            cx.notify();
        }
    }

    fn run(
        &mut self,
        login: String,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submitting {
            return;
        }
        if action == RowAction::Watch {
            self.watch(&login, window, cx);
            return;
        }
        if matches!(action, RowAction::Add { .. }) {
            let _ = self
                .owner
                .update(cx, |workspace, cx| workspace.hide_player(cx));
        }
        if self.session.read(cx).saved_channel(&login).is_some() {
            self.session.update(cx, |session, cx| {
                session.update_config(cx, |config| ops::set_active_channel(config, &login))
            });
            self.finish_add(&login, action, window, cx);
            return;
        }
        self.submitting = true;
        cx.notify();
        let task = self
            .session
            .update(cx, |session, cx| session.add_channel(&login, cx));
        cx.spawn_in(window, async move |this, cx| {
            task.await;
            let _ = this.update_in(cx, |dialog, window, cx| {
                dialog.submitting = false;
                dialog.finish_add(&login, action, window, cx);
            });
        })
        .detach();
    }

    fn finish_add(
        &mut self,
        login: &str,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            RowAction::Add { keep_open: true } => {
                self.input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
                self.on_query_changed(cx);
                cx.notify();
            }
            RowAction::Add { keep_open: false } => window.remove_window(),
            RowAction::Watch | RowAction::AddAndWatch => self.watch(login, window, cx),
        }
    }

    fn watch(&self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        let _ = self.main.update(cx, |_, main, cx| {
            let _ = owner.update(cx, |workspace, cx| workspace.watch_channel(login, main, cx));
        });
        window.remove_window();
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
        let next = (current + delta).rem_euclid(selectable.len() as isize) as usize;
        let (index, key) = &selectable[next];
        self.set_active(key, cx);
        self.list.scroll_to_reveal_item(*index);
    }

    fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let held = RowAction::from_modifiers(keystroke.modifiers);
        self.set_held_action(held, cx);
        if keystroke.modifiers.alt {
            return;
        }
        match keystroke.key.as_str() {
            "down" => self.move_active(1, cx),
            "up" => self.move_active(-1, cx),
            "left" if held.is_none() && self.active.is_some() => {
                self.set_focused_action(RowAction::Watch, cx)
            }
            "right" if held.is_none() && self.active.is_some() => {
                self.set_focused_action(RowAction::ADD, cx)
            }
            "enter" => {
                if let Some(login) = self.active_login() {
                    self.run(login, held.unwrap_or(self.focused_action), window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            window.remove_window();
        }
    }

    fn render_actions(&self, login: &str, added: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let container = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .tw_rounded_md()
            .bg(palette.background.opacity(0.8))
            .shadow_sm()
            .border_1()
            .border_color(palette.border.opacity(0.4));
        if let Some(action) = self.held_action {
            return container
                .gap_1p5()
                .py(px(2.))
                .pl_1()
                .pr_2p5()
                .text_color(palette.foreground)
                .child(
                    div()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(lucide(action.icon(added)).size(px(14.))),
                )
                .child(
                    div()
                        .tw_text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(action.label(added)),
                )
                .into_any_element();
        }
        let action_button = |id: &'static str, action: RowAction, cx: &mut Context<Self>| {
            let focused = self.focused_action == action;
            let login = login.to_owned();
            surface(id)
                .colors(
                    if focused {
                        palette.muted
                    } else {
                        gpui_kit::transparent_black()
                    },
                    palette.muted,
                )
                .foreground(
                    if focused {
                        palette.foreground
                    } else {
                        palette.muted_foreground
                    },
                    palette.foreground,
                )
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .tw_rounded_md()
                .cursor_pointer()
                .disabled(self.submitting)
                .on_mouse_move(
                    cx.listener(move |dialog, _, _, cx| dialog.set_focused_action(action, cx)),
                )
                .on_click(cx.listener(move |dialog, _, window, cx| {
                    cx.stop_propagation();
                    dialog.run(login.clone(), action, window, cx);
                }))
                .app_tooltip(Tooltip::text(action.label(added)))
                .child(lucide(action.icon(added)).size(px(14.)))
        };
        container
            .gap_1()
            .p(px(2.))
            .child(action_button("add-channel-watch", RowAction::Watch, cx))
            .child(action_button("add-channel-add", RowAction::ADD, cx))
            .into_any_element()
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let Some(row) = self.rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let key = followed_channel_list_row_key(&row);
        let active = self.active.as_deref() == Some(key.as_str());
        let row_shell = |id: String, login: &str| {
            let hover_key = key.clone();
            let login = login.to_owned();
            div()
                .id(SharedString::from(id))
                .flex()
                .w_full()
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
                .on_mouse_move(
                    cx.listener(move |dialog, _, _, cx| dialog.set_active(&hover_key, cx)),
                )
                .on_click(cx.listener(move |dialog, event: &ClickEvent, window, cx| {
                    let action = RowAction::from_modifiers(event.modifiers());
                    dialog.run(login.clone(), action.unwrap_or(RowAction::ADD), window, cx)
                }))
        };
        match row {
            FollowedChannelListRow::Header { id, label, count } => div()
                .flex()
                .w_full()
                .items_center()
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
                let is_added = self.session.read(cx).saved_channel(&login).is_some();
                row_shell(format!("add-row-{login}"), &login)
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
                    .when(active, |this| {
                        this.child(self.render_actions(&login, is_added, cx))
                    })
                    .into_any_element()
            }
            FollowedChannelListRow::Channel(channel) => {
                let session = self.session.read(cx);
                let is_added = session.saved_channel(&channel.login).is_some();
                let avatar = session.profile_image_url(&channel.login).map(str::to_owned);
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
                row_shell(format!("channel-row-{}", channel.login), &channel.login)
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
                    .when(active, |this| {
                        this.child(self.render_actions(&channel.login, is_added, cx))
                    })
                    .into_any_element()
            }
        }
    }
}

fn relative_width(fraction: f32) -> gpui_kit::DefiniteLength {
    gpui_kit::relative(fraction)
}

impl Render for AddChannelDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let has_query = !self.query.is_empty();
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
                        .child(if matches!(self.follows, FollowsState::Loading) {
                            spinner(px(16.), palette.muted_foreground).into_any_element()
                        } else {
                            lucide("search")
                                .size(px(16.))
                                .text_color(palette.muted_foreground)
                                .into_any_element()
                        }),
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
                .child(spinner(px(20.), palette.muted_foreground))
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

        self.frame
            .render(None, window, cx)
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(|dialog, event: &ModifiersChangedEvent, _, cx| {
                dialog.set_held_action(RowAction::from_modifiers(event.modifiers), cx)
            }))
            .child(search)
            .children(notice)
            .child(div().relative().flex_1().min_h_0().child(body).when(
                !self.rows.is_empty(),
                |el| {
                    el.child(crate::ui::scroll::vertical_scrollbar(
                        "add-channel-scrollbar",
                        &self.list,
                    ))
                },
            ))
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
