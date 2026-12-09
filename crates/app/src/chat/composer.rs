use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
    px,
};
use peepochat_emotes::completion::{
    ColonCompletionOptions, EmoteCompletionSearchMode, EmoteTabCompleterState,
    apply_emote_suggestion, find_colon_emote_suggestions, find_tab_emote_matches,
    get_word_at_cursor, insert_emote_at_end, is_tab_state_current, next_suggestion_index,
    prev_suggestion_index,
};
use peepochat_model::{CatalogEmote, ChatMessage};

use super::row::lucide;
use crate::images::remote_image;
use crate::session::{AuthState, NoticeLevel, Room, SendOutcome, Session};
use crate::theme::ActivePalette;
use crate::ui::button::{shine_surface, surface};
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};

const MESSAGE_LIMIT: usize = 500;
const NOTICE_DURATION: Duration = Duration::from_secs(6);
const TAB_MATCH_LIMIT: usize = 50;

#[derive(Clone)]
pub struct ReplyTarget {
    pub message_id: String,
    pub display_name: String,
    pub body: String,
}

impl ReplyTarget {
    pub fn from_message(message: &ChatMessage) -> Self {
        Self {
            message_id: message.id.clone(),
            display_name: message.display_name.clone(),
            body: message.text.clone(),
        }
    }
}

struct Notice {
    level: NoticeLevel,
    message: String,
}

#[derive(Default)]
struct ColonState {
    suggestions: Vec<Arc<CatalogEmote>>,
    replace_range: Option<std::ops::Range<usize>>,
    current: usize,
}

pub enum ComposerEvent {
    OpenEmotePicker,
}

pub struct Composer {
    login: String,
    room: Entity<Room>,
    session: Entity<Session>,
    input: Entity<TextareaState>,
    reply: Option<ReplyTarget>,
    notice: Option<Notice>,
    notice_task: Option<Task<()>>,
    colon: ColonState,
    tab: Option<EmoteTabCompleterState>,
    suppress_change: bool,
    sending: bool,
    applied_placeholder: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Composer {
    pub fn new(
        login: String,
        room: Entity<Room>,
        session: Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
        });
        let subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                        InputEvent::Change => this.on_change(cx),
                        _ => {}
                    }
                }),
                cx.observe(&session, |_, _, cx| cx.notify()),
            ];
        let mut composer = Self {
            login,
            room,
            session,
            input,
            reply: None,
            notice: None,
            notice_task: None,
            colon: ColonState::default(),
            tab: None,
            suppress_change: false,
            sending: false,
            applied_placeholder: None,
            _subscriptions: subscriptions,
        };
        composer.sync_placeholder(window, cx);
        composer
    }

    fn placeholder(&self, cx: &App) -> String {
        let session = self.session.read(cx);
        match session.auth() {
            AuthState::LoggedOut | AuthState::Expired => {
                "Sign in with Twitch to send messages".into()
            }
            _ if !session.can_send() => format!("Connecting to #{}…", self.login),
            _ => format!("Message #{}", self.login),
        }
    }

    pub fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = self.placeholder(cx);
        if self.applied_placeholder.as_deref() == Some(placeholder.as_str()) {
            return;
        }
        self.applied_placeholder = Some(placeholder.clone());
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn set_reply(
        &mut self,
        reply: Option<ReplyTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reply = reply;
        self.focus(window, cx);
        cx.notify();
    }

    pub fn insert_emote(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value().to_string();
        let next = insert_emote_at_end(&current, code);
        let caret = next.len();
        self.set_text(next, caret, window, cx);
        self.focus(window, cx);
    }

    fn set_text(
        &mut self,
        text: String,
        caret: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.suppress_change = true;
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
        self.suppress_change = false;
        self.refresh_colon(cx);
    }

    fn on_change(&mut self, cx: &mut Context<Self>) {
        if self.suppress_change {
            return;
        }
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        if !is_tab_state_current(self.tab.as_ref(), &value, cursor) {
            self.tab = None;
        }
        self.refresh_colon(cx);
    }

    fn candidates(&self, cx: &App) -> Vec<Arc<CatalogEmote>> {
        self.room.read(cx).catalog.completion_candidates().to_vec()
    }

    fn refresh_colon(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        let candidates = self.candidates(cx);
        let result = find_colon_emote_suggestions(
            &value,
            cursor,
            &candidates,
            ColonCompletionOptions::default(),
        );
        let previous = self.colon.suggestions.first().map(|emote| emote.id.clone());
        let current = if result.suggestions.first().map(|emote| &emote.id) == previous.as_ref() {
            self.colon
                .current
                .min(result.suggestions.len().saturating_sub(1))
        } else {
            0
        };
        self.colon = ColonState {
            suggestions: result.suggestions,
            replace_range: result.replace_range,
            current,
        };
        cx.notify();
    }

    fn apply_colon(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(emote) = self.colon.suggestions.get(index).cloned() else {
            return;
        };
        let value = self.input.read(cx).value().to_string();
        let applied =
            apply_emote_suggestion(&value, self.colon.replace_range.clone(), &emote.code, true);
        self.colon = ColonState::default();
        self.set_text(applied.value, applied.caret, window, cx);
        self.colon = ColonState::default();
        cx.notify();
    }

    fn tab_complete(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let value = self.input.read(cx).value().to_string();
        let cursor = self.input.read(cx).cursor();
        let state = if is_tab_state_current(self.tab.as_ref(), &value, cursor) {
            let mut state = self.tab.take().expect("tab state checked above");
            state.index = if reverse {
                prev_suggestion_index(state.index, state.matches.len())
            } else {
                next_suggestion_index(state.index, state.matches.len())
            };
            state
        } else {
            let Some(word) = get_word_at_cursor(&value, cursor) else {
                return false;
            };
            let mut matches = find_tab_emote_matches(
                &self.candidates(cx),
                &word.word,
                EmoteCompletionSearchMode::StartsWith,
                TAB_MATCH_LIMIT,
            );
            matches.extend(self.chatter_matches(&word.word, cx));
            if matches.is_empty() {
                return false;
            }
            EmoteTabCompleterState {
                index: if reverse { matches.len() - 1 } else { 0 },
                matches,
                replace_range: word.range,
                expected_word: String::new(),
            }
        };
        let Some(choice) = state.matches.get(state.index).cloned() else {
            return false;
        };
        let applied = apply_emote_suggestion(
            &value,
            Some(state.replace_range.clone()),
            &choice.code,
            true,
        );
        let end = state.replace_range.start + choice.code.len();
        let replace_range = state.replace_range.start..end;
        let expected_word = applied
            .value
            .get(replace_range.clone())
            .unwrap_or_default()
            .to_owned();
        self.set_text(applied.value, applied.caret, window, cx);
        self.tab = Some(EmoteTabCompleterState {
            replace_range,
            expected_word,
            ..state
        });
        true
    }

    fn chatter_matches(&self, word: &str, cx: &App) -> Vec<Arc<CatalogEmote>> {
        let (prefix, query) = match word.strip_prefix('@') {
            Some(rest) => ("@", rest),
            None => ("", word),
        };
        if query.is_empty() {
            return Vec::new();
        }
        let query = query.to_lowercase();
        let room = self.room.read(cx);
        let mut names: Vec<&String> = room
            .chatters
            .iter()
            .filter(|name| name.to_lowercase().starts_with(&query))
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
            .into_iter()
            .take(TAB_MATCH_LIMIT)
            .map(|name| {
                Arc::new(CatalogEmote {
                    id: format!("chatter:{name}"),
                    code: format!("{prefix}{name}"),
                    provider: peepochat_model::EmoteProvider::Twitch,
                    image: peepochat_model::EmoteImage::single(String::new()),
                    zero_width: false,
                    listed: true,
                    animated: None,
                    owner: None,
                    aliases: Vec::new(),
                })
            })
            .collect()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let colon_open = !self.colon.suggestions.is_empty();
        match key {
            "tab" if !modifiers.control && !modifiers.alt => {
                cx.stop_propagation();
                if colon_open {
                    let index = self.colon.current;
                    self.apply_colon(index, window, cx);
                } else {
                    self.tab_complete(modifiers.shift, window, cx);
                }
            }
            "up" if colon_open => {
                cx.stop_propagation();
                self.colon.current =
                    prev_suggestion_index(self.colon.current, self.colon.suggestions.len());
                cx.notify();
            }
            "down" if colon_open => {
                cx.stop_propagation();
                self.colon.current =
                    next_suggestion_index(self.colon.current, self.colon.suggestions.len());
                cx.notify();
            }
            "enter" if colon_open && !modifiers.shift => {
                cx.stop_propagation();
                let index = self.colon.current;
                self.apply_colon(index, window, cx);
            }
            "escape" => {
                if colon_open {
                    cx.stop_propagation();
                    self.colon = ColonState::default();
                    cx.notify();
                } else if self.reply.is_some() {
                    cx.stop_propagation();
                    self.reply = None;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let text = self.input.read(cx).value().to_string();
        let text = text.replace(['\r', '\n'], " ");
        if text.trim().is_empty() {
            return;
        }
        if text.chars().count() > MESSAGE_LIMIT {
            self.show_notice(
                NoticeLevel::Error,
                format!("Messages can be at most {MESSAGE_LIMIT} characters."),
                cx,
            );
            return;
        }
        let reply_id = self.reply.as_ref().map(|reply| reply.message_id.clone());
        let login = self.login.clone();
        let task = self.session.update(cx, |session, cx| {
            session.send_message(&login, &text, reply_id, cx)
        });
        self.sending = true;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match outcome {
                    SendOutcome::Sent => {
                        this.reply = None;
                        this.tab = None;
                        this.set_text(String::new(), 0, window, cx);
                    }
                    SendOutcome::Feedback { level, message } => {
                        if level != NoticeLevel::Error {
                            this.reply = None;
                            this.set_text(String::new(), 0, window, cx);
                        }
                        this.show_notice(level, message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_notice(&mut self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice { level, message });
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_DURATION).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.colon.suggestions.is_empty() {
            return None;
        }
        let palette = *cx.palette();
        let current = self.colon.current;
        let rows = self
            .colon
            .suggestions
            .iter()
            .enumerate()
            .map(|(index, emote)| {
                let selected = index == current;
                let url = emote.image.best_for_scale(2.0).to_owned();
                div()
                    .id(SharedString::from(format!("colon-{index}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .tw_rounded_md()
                    .cursor_pointer()
                    .when(selected, |this| this.bg(palette.accent))
                    .hover(|style| style.bg(palette.accent))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.apply_colon(index, window, cx)),
                    )
                    .child(
                        div()
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(remote_image(url).size(px(24.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .tw_text_sm()
                            .child(emote.code.clone()),
                    )
                    .child(
                        div()
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child(emote.provider.label()),
                    )
            });
        Some(
            div()
                .id("colon-suggestions")
                .absolute()
                .bottom_full()
                .left_0()
                .mb_1p5()
                .w_full()
                .max_h(px(260.))
                .overflow_y_scroll()
                .p_1()
                .tw_rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.popover)
                .shadow_md()
                .children(rows)
                .into_any_element(),
        )
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholder(window, cx);
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let can_send = session.can_send();
        let has_text = !self.input.read(cx).value().trim().is_empty();
        let suggestions = self.render_suggestions(cx);

        let reply_banner = self.reply.as_ref().map(|reply| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_color(palette.border)
                .tw_text_xs()
                .child(
                    lucide("corner-up-left")
                        .size(px(14.))
                        .text_color(palette.muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .text_color(palette.muted_foreground)
                                .child("Replying to")
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.foreground)
                                        .child(format!("@{}", reply.display_name)),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_color(palette.muted_foreground)
                                .child(reply.body.clone()),
                        ),
                )
                .child(
                    surface("cancel-reply")
                        .colors(gpui_kit::transparent_black(), palette.accent)
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tw_rounded_md()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reply = None;
                            cx.notify();
                        }))
                        .child(lucide("x").size(px(14.))),
                )
        });

        let notice = self.notice.as_ref().map(|notice| {
            let color = match notice.level {
                NoticeLevel::Error => palette.destructive,
                NoticeLevel::Success => palette.muted_foreground,
            };
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .mb_1p5()
                .w_full()
                .px_2p5()
                .py_2()
                .tw_rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.popover)
                .shadow_md()
                .tw_text_xs()
                .text_color(color)
                .child(notice.message.clone())
        });

        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .children(reply_banner)
            .child(
                div()
                    .relative()
                    .flex()
                    .items_end()
                    .gap_1()
                    .p_2()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .children(notice)
                            .children(suggestions)
                            .child(
                                div()
                                    .relative()
                                    .tw_rounded_lg()
                                    .border_1()
                                    .border_color(palette.border.opacity(0.5))
                                    .bg(palette.input.opacity(0.3))
                                    .capture_key_down(cx.listener(Self::on_key_down))
                                    .child(
                                        Textarea::new(&self.input)
                                            .appearance(false)
                                            .disabled(!can_send)
                                            .tw_text_sm()
                                            .pr(px(30.)),
                                    )
                                    .child(
                                        div().absolute().right_1().bottom_1().child(
                                            surface("emote-picker-button")
                                                .colors(
                                                    gpui_kit::transparent_black(),
                                                    palette.accent,
                                                )
                                                .foreground(
                                                    palette.muted_foreground,
                                                    palette.foreground,
                                                )
                                                .size(px(28.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .tw_rounded_md()
                                                .cursor_pointer()
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    cx.emit(ComposerEvent::OpenEmotePicker)
                                                }))
                                                .child(
                                                    lucide("face-slightly-smiling").size(px(16.)),
                                                ),
                                        ),
                                    ),
                            ),
                    )
                    .child({
                        let enabled = can_send && has_text;
                        let hover = motion::hover("send-button", motion::colors(), window, cx);
                        let brightness = if enabled {
                            1. + 0.1 * hover.progress
                        } else {
                            1.
                        };
                        div()
                            .id("send-button")
                            .relative()
                            .size(px(38.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(palette.shine_foreground)
                            .on_hover(hover.listener())
                            .when(!enabled, |this| this.opacity(0.5))
                            .when(enabled, |this| {
                                this.cursor_pointer().active(|style| style.top(px(1.)))
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                            .child(shine_surface(px(10.), px(2.), brightness, &palette))
                            .child(lucide("send-horizontal").size(px(16.)).relative())
                    }),
            )
    }
}
