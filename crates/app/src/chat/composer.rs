use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, Paste, Textarea, TextareaState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, Keystroke, ParentElement, Render, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use peepochat_emotes::completion::{
    ColonCompletionOptions, EmoteCompletionSearchMode, EmoteTabCompleterState,
    apply_emote_suggestion, find_colon_emote_suggestions, find_tab_emote_matches,
    get_word_at_cursor, insert_emote_at_end, is_tab_state_current, next_suggestion_index,
    prev_suggestion_index, tab_complete,
};
use peepochat_irc::chatters::{
    CHATTER_COMPLETION_MAX, Chatter, ChatterSuggestion, chatter_suggestions,
};
use peepochat_irc::send::SendBlockKind;
use peepochat_model::{CatalogEmote, ChatReply};
use peepochat_twitch::commands::completion::{
    CommandCompleterState, SuggestionDirection, apply_command_suggestion, find_command_suggestions,
    get_command_suggestion_index, should_complete_command_on_submit,
    should_suppress_emote_completion,
};

use super::notice_banner::{
    BANNER_DURATION, BANNER_OFFSET, BannerKind, BannerProps, BannerTick, BannerTimer, render_banner,
};
use super::row::{UserTarget, lucide};
use super::sent_history::SentHistory;
use crate::images::remote_image;
use crate::session::{AuthState, NoticeLevel, PendingSend, Room, RoomEvent, SendOutcome, Session};
use crate::spellcheck::Spellcheck;
use crate::theme::{ActivePalette, radius};
use crate::ui::button::{shine_surface, surface};
use crate::ui::menu::{TriggerBounds, capture_bounds};
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui_state::UiPrefs;

mod attachments;
mod modes;
mod spelling;

const MESSAGE_LIMIT: usize = 500;
const NOTICE_DURATION: Duration = Duration::from_secs(6);
const HINT_DURATION: Duration = Duration::from_secs(3);
const TAB_MATCH_LIMIT: usize = 50;
const SUGGESTIONS_MAX_HEIGHT: f32 = 224.;

#[derive(Clone)]
struct Notice {
    level: Option<NoticeLevel>,
    message: String,
}

#[derive(Default)]
struct ColonState {
    suggestions: Vec<Arc<CatalogEmote>>,
    replace_range: Option<std::ops::Range<usize>>,
    current: usize,
}

#[derive(Default)]
struct ChatterState {
    suggestions: Vec<ChatterSuggestion>,
    replace_range: Option<std::ops::Range<usize>>,
    current: usize,
}

pub enum ComposerEvent {
    OpenEmotePicker,
    OpenUserCard(UserTarget),
    ReplyChanged,
}

pub struct Composer {
    login: String,
    room: Entity<Room>,
    session: Entity<Session>,
    input: Entity<TextareaState>,
    reply: Option<ChatReply>,
    notice: Option<Notice>,
    notice_ghost: Option<Notice>,
    notice_task: Option<Task<()>>,
    banner_timer: Option<BannerTimer>,
    banner_hovered: bool,
    banner_ghost: Option<BannerGhost>,
    modes: modes::ModesMenu,
    pub(super) hint_keys: crate::shell::hints::HintKeys,
    emote_trigger: TriggerBounds,
    colon: ColonState,
    command: CommandCompleterState,
    chatter: ChatterState,
    suggestion_scroll: ScrollHandle,
    history: SentHistory,
    tab: Option<EmoteTabCompleterState>,
    suppress_change: bool,
    sending: bool,
    attachments: attachments::Attachments,
    upload: Option<attachments::Upload>,
    paste_task: Option<Task<()>>,
    applied_placeholder: Option<String>,
    applied_spelling: Option<spelling::AppliedSpelling>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

fn is_hidden_chatter(hidden: Option<&peepochat_model::BlockedUsers>, chatter: &Chatter) -> bool {
    hidden.is_some_and(|hidden| hidden.contains(chatter.user_id.as_deref(), &chatter.login))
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
                        InputEvent::Change => this.on_change(window, cx),
                        _ => {}
                    }
                }),
                cx.observe(&session, |_, _, cx| cx.notify()),
                cx.subscribe_in(
                    &room,
                    window,
                    |this, _, event: &RoomEvent, window, cx| match event {
                        RoomEvent::ComposerChanged | RoomEvent::RoomIdResolved => cx.notify(),
                        RoomEvent::SendRejected { restore } => {
                            this.restore_rejected((**restore).clone(), window, cx)
                        }
                    },
                ),
            ];
        let input_focus = input.read(cx).focus_handle(cx);
        let weak = cx.weak_entity();
        let mut subscriptions = subscriptions;
        subscriptions.push(cx.on_release(|this, cx| this.attachments.clear(None, cx)));
        subscriptions.push(cx.observe_global::<UiPrefs>(|_, cx| cx.notify()));
        subscriptions.push(cx.observe_global::<Spellcheck>(|_, cx| cx.notify()));
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            if !input_focus.is_focused(window) {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.on_keystroke(&event.keystroke, window, cx)
            });
        }));
        let mut composer = Self {
            login,
            room,
            session,
            input,
            reply: None,
            notice: None,
            notice_ghost: None,
            notice_task: None,
            banner_timer: None,
            banner_hovered: false,
            banner_ghost: None,
            modes: modes::ModesMenu::default(),
            hint_keys: Default::default(),
            emote_trigger: TriggerBounds::default(),
            colon: ColonState::default(),
            command: CommandCompleterState::default(),
            chatter: ChatterState::default(),
            suggestion_scroll: ScrollHandle::new(),
            history: SentHistory::default(),
            tab: None,
            suppress_change: false,
            sending: false,
            attachments: attachments::Attachments::default(),
            upload: None,
            paste_task: None,
            applied_placeholder: None,
            applied_spelling: None,
            _subscriptions: subscriptions,
        };
        composer.sync_placeholder(window, cx);
        composer
    }

    fn ban_block(&self, cx: &App) -> Option<String> {
        self.room
            .read(cx)
            .active_send_block()
            .filter(|block| block.kind == SendBlockKind::Ban)
            .map(|block| block.message.clone())
    }

    fn placeholder(&self, cx: &App) -> String {
        let session = self.session.read(cx);
        match session.auth() {
            AuthState::LoggedOut | AuthState::Expired => {
                "Sign in with Twitch to send messages".into()
            }
            _ if !session.can_send() => format!("Connecting to #{}…", self.login),
            _ => self
                .ban_block(cx)
                .unwrap_or_else(|| format!("Message #{}", self.login)),
        }
    }

    fn restore_rejected(
        &mut self,
        pending: PendingSend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input.read(cx).value().trim().is_empty() {
            return;
        }
        self.tab = None;
        let caret = pending.composed.len();
        self.set_text(pending.composed, caret, window, cx);
        if self.reply.is_none() {
            self.replace_reply(pending.reply, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_banner_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.modes.close();
        self.banner_hovered = hovered;
        cx.notify();
    }

    fn dismiss_banner(&mut self, id: &str, cx: &mut Context<Self>) {
        self.banner_hovered = false;
        self.room
            .update(cx, |room, cx| room.dismiss_composer_notice(id, cx));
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

    pub fn emote_trigger(&self) -> TriggerBounds {
        self.emote_trigger.clone()
    }

    pub fn reply(&self) -> Option<&ChatReply> {
        self.reply.as_ref()
    }

    pub fn set_reply(
        &mut self,
        reply: Option<ChatReply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_reply(reply, cx);
        self.focus(window, cx);
    }

    pub fn replace_reply(&mut self, reply: Option<ChatReply>, cx: &mut Context<Self>) {
        if self.reply == reply {
            return;
        }
        self.reply = reply;
        cx.emit(ComposerEvent::ReplyChanged);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn draft(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub(crate) fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text(text.to_owned(), text.len(), window, cx);
        self.focus(window, cx);
    }

    pub fn append_token(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.upload.is_some() {
            return;
        }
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
        let content = self.attachments.content(&text);
        self.input.update(cx, |input, cx| {
            input.set_value(content, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
        self.suppress_change = false;
        self.refresh_completers(cx);
    }

    fn on_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.suppress_change {
            return;
        }
        self.sync_attachments(window, cx);
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        if !is_tab_state_current(self.tab.as_ref(), &value, cursor) {
            self.tab = None;
        }
        self.refresh_completers(cx);
    }

    fn refresh_completers(&mut self, cx: &mut Context<Self>) {
        self.refresh_command(cx);
        self.refresh_chatter(cx);
        self.refresh_colon(cx);
    }

    fn refresh_command(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        let mut next = find_command_suggestions(&value, cursor);
        if !self.command.active && !next.active {
            return;
        }
        let same_list = next.suggestions.len() == self.command.suggestions.len()
            && next
                .suggestions
                .iter()
                .zip(&self.command.suggestions)
                .all(|(left, right)| left.name == right.name);
        if same_list {
            next.current = self
                .command
                .current
                .min(next.suggestions.len().saturating_sub(1));
        } else {
            self.suggestion_scroll.scroll_to_item(0);
        }
        self.command = next;
        cx.notify();
    }

    fn command_open(&self) -> bool {
        self.command.active
            && (!self.command.suggestions.is_empty()
                || self.command.usage_hint.is_some()
                || self.command.usage_hint_detail.is_some())
    }

    fn command_list_open(&self) -> bool {
        self.command.active && !self.command.suggestions.is_empty()
    }

    fn apply_command(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggestion) = self.command.suggestions.get(index).cloned() else {
            return;
        };
        let Some(range) = self.command.replace_range.clone() else {
            return;
        };
        let value = self.input.read(cx).value().to_string();
        let applied = apply_command_suggestion(&value, range, &suggestion);
        self.command = CommandCompleterState::default();
        self.set_text(applied.value, applied.caret, window, cx);
        self.focus(window, cx);
    }

    fn move_command(&mut self, direction: SuggestionDirection, cx: &mut Context<Self>) {
        self.command.current = get_command_suggestion_index(
            self.command.current,
            self.command.suggestions.len(),
            direction,
        );
        self.suggestion_scroll.scroll_to_item(self.command.current);
        cx.notify();
    }

    fn nicknames(&self, cx: &App) -> HashMap<String, String> {
        self.session
            .read(cx)
            .config()
            .nicknames
            .entries
            .iter()
            .map(|entry| (entry.login.to_lowercase(), entry.nickname.clone()))
            .collect()
    }

    fn refresh_chatter(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        let Some(word) =
            get_word_at_cursor(&value, cursor).filter(|word| word.word.starts_with('@'))
        else {
            if !self.chatter.suggestions.is_empty() || self.chatter.replace_range.is_some() {
                self.chatter = ChatterState::default();
                cx.notify();
            }
            return;
        };
        let query = word.word[1..].trim_end_matches(' ');
        let nicknames = self.nicknames(cx);
        let hidden = self.session.read(cx).hidden_users();
        let suggestions = chatter_suggestions(
            &self.room.read(cx).chatters,
            query,
            &nicknames,
            |chatter| is_hidden_chatter(hidden.as_deref(), chatter),
            CHATTER_COMPLETION_MAX,
        );
        let previous = self
            .chatter
            .suggestions
            .first()
            .map(|suggestion| suggestion.login.clone());
        let current =
            if suggestions.first().map(|suggestion| &suggestion.login) == previous.as_ref() {
                self.chatter
                    .current
                    .min(suggestions.len().saturating_sub(1))
            } else {
                self.suggestion_scroll.scroll_to_item(0);
                0
            };
        self.chatter = ChatterState {
            suggestions,
            replace_range: Some(word.range),
            current,
        };
        cx.notify();
    }

    fn apply_chatter(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggestion) = self.chatter.suggestions.get(index).cloned() else {
            return;
        };
        let value = self.input.read(cx).value().to_string();
        let applied = apply_emote_suggestion(
            &value,
            self.chatter.replace_range.clone(),
            &suggestion.mention_value(),
            true,
        );
        self.chatter = ChatterState::default();
        self.tab = None;
        self.set_text(applied.value, applied.caret, window, cx);
        self.chatter = ChatterState::default();
        self.focus(window, cx);
        cx.notify();
    }

    fn refresh_colon(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let cursor = self.input.read(cx).cursor();
        if should_suppress_emote_completion(&value) {
            if !self.colon.suggestions.is_empty() || self.colon.replace_range.is_some() {
                self.colon = ColonState::default();
                cx.notify();
            }
            return;
        }
        let result = {
            let room = self.room.read(cx);
            find_colon_emote_suggestions(
                &value,
                cursor,
                room.catalog.completion_candidates(),
                ColonCompletionOptions::default(),
            )
        };
        if self.colon.suggestions.is_empty()
            && result.suggestions.is_empty()
            && self.colon.replace_range == result.replace_range
        {
            return;
        }
        let previous = self.colon.suggestions.first().map(|emote| emote.id.clone());
        let current = if result.suggestions.first().map(|emote| &emote.id) == previous.as_ref() {
            self.colon
                .current
                .min(result.suggestions.len().saturating_sub(1))
        } else {
            self.suggestion_scroll.scroll_to_item(0);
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
        self.focus(window, cx);
        cx.notify();
    }

    fn tab_complete(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value().to_string();
        let cursor = self.input.read(cx).cursor();
        let completed = tab_complete(&value, cursor, self.tab.as_ref(), reverse, |word| {
            let mut matches = {
                let room = self.room.read(cx);
                find_tab_emote_matches(
                    room.catalog.completion_candidates(),
                    word,
                    EmoteCompletionSearchMode::StartsWith,
                    TAB_MATCH_LIMIT,
                )
            };
            matches.extend(self.chatter_matches(word, cx));
            matches
        });
        let Some((applied, state)) = completed else {
            return;
        };
        self.set_text(applied.value, applied.caret, window, cx);
        self.tab = Some(state);
    }

    fn chatter_matches(&self, word: &str, cx: &App) -> Vec<Arc<CatalogEmote>> {
        let (prefix, query) = match word.strip_prefix('@') {
            Some(rest) => ("@", rest),
            None => ("", word),
        };
        if query.is_empty() {
            return Vec::new();
        }
        let nicknames = self.nicknames(cx);
        let hidden = self.session.read(cx).hidden_users();
        chatter_suggestions(
            &self.room.read(cx).chatters,
            query,
            &nicknames,
            |chatter| is_hidden_chatter(hidden.as_deref(), chatter),
            TAB_MATCH_LIMIT,
        )
        .into_iter()
        .map(|suggestion| {
            Arc::new(CatalogEmote {
                id: format!("chatter:{}", suggestion.login),
                code: format!("{prefix}{}", suggestion.mention),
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

    fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke.key.as_str();
        let modifiers = &keystroke.modifiers;
        if modifiers.platform || modifiers.function {
            return;
        }
        if self.upload.is_some() {
            if key == "tab" {
                cx.stop_propagation();
            }
            return;
        }
        let colon_open = !self.colon.suggestions.is_empty();
        let chatter_open = !self.chatter.suggestions.is_empty();
        let command_list_open = self.command_list_open();
        match key {
            "tab" if !modifiers.control && !modifiers.alt => {
                cx.stop_propagation();
                let value = self.input.read(cx).value();
                if should_complete_command_on_submit(&value, &self.command) {
                    let index = self.command.current;
                    self.apply_command(index, window, cx);
                } else if chatter_open {
                    let index = self.chatter.current;
                    self.apply_chatter(index, window, cx);
                } else if colon_open {
                    let index = self.colon.current;
                    self.apply_colon(index, window, cx);
                } else {
                    self.tab_complete(modifiers.shift, window, cx);
                }
            }
            "up" if command_list_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.move_command(SuggestionDirection::Prev, cx);
            }
            "down" if command_list_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.move_command(SuggestionDirection::Next, cx);
            }
            "up" if chatter_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.chatter.current =
                    prev_suggestion_index(self.chatter.current, self.chatter.suggestions.len());
                self.suggestion_scroll.scroll_to_item(self.chatter.current);
                cx.notify();
            }
            "down" if chatter_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.chatter.current =
                    next_suggestion_index(self.chatter.current, self.chatter.suggestions.len());
                self.suggestion_scroll.scroll_to_item(self.chatter.current);
                cx.notify();
            }
            "up" if colon_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.colon.current =
                    prev_suggestion_index(self.colon.current, self.colon.suggestions.len());
                self.suggestion_scroll.scroll_to_item(self.colon.current);
                cx.notify();
            }
            "down" if colon_open && !modifiers.modified() => {
                cx.stop_propagation();
                self.colon.current =
                    next_suggestion_index(self.colon.current, self.colon.suggestions.len());
                self.suggestion_scroll.scroll_to_item(self.colon.current);
                cx.notify();
            }
            "up" if !modifiers.modified() => {
                let value = self.input.read(cx).value().to_string();
                let cursor = self.input.read(cx).cursor().min(value.len());
                if value
                    .get(..cursor)
                    .is_none_or(|before| before.contains('\n'))
                {
                    return;
                }
                let Some(recalled) = self.history.previous(&value).map(str::to_owned) else {
                    return;
                };
                cx.stop_propagation();
                self.tab = None;
                let caret = recalled.len();
                self.set_text(recalled, caret, window, cx);
            }
            "down" if self.history.is_browsing() && !modifiers.modified() => {
                let value = self.input.read(cx).value().to_string();
                let cursor = self.input.read(cx).cursor().min(value.len());
                if value.get(cursor..).is_none_or(|after| after.contains('\n')) {
                    return;
                }
                let Some(recalled) = self.history.next() else {
                    return;
                };
                cx.stop_propagation();
                self.tab = None;
                let caret = recalled.len();
                self.set_text(recalled, caret, window, cx);
            }
            "escape" if !modifiers.modified() => {
                if chatter_open {
                    cx.stop_propagation();
                    self.chatter = ChatterState::default();
                    cx.notify();
                } else if colon_open {
                    cx.stop_propagation();
                    self.colon = ColonState::default();
                    cx.notify();
                } else if self.command_open() {
                    cx.stop_propagation();
                    self.command = CommandCompleterState::default();
                    cx.notify();
                } else if self.reply.is_some() {
                    cx.stop_propagation();
                    self.replace_reply(None, cx);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chatter.suggestions.is_empty() {
            let index = self.chatter.current;
            self.apply_chatter(index, window, cx);
            return;
        }
        if !self.colon.suggestions.is_empty() {
            let index = self.colon.current;
            self.apply_colon(index, window, cx);
            return;
        }
        let value = self.input.read(cx).value();
        if should_complete_command_on_submit(&value, &self.command) {
            let index = self.command.current;
            self.apply_command(index, window, cx);
            return;
        }
        if self.sending || self.upload.is_some() || self.paste_task.is_some() {
            return;
        }
        if value.trim().is_empty() {
            return;
        }
        if self.attachments.count(&value) > attachments::MAX_ATTACHMENTS {
            self.show_attachment_limit(cx);
            return;
        }
        let text = attachments::without_markers(value.trim());
        if text.chars().count() > MESSAGE_LIMIT {
            self.show_notice(
                Some(NoticeLevel::Error),
                format!("Messages can be at most {MESSAGE_LIMIT} characters."),
                cx,
            );
            return;
        }
        if let Some(message) = self.ban_block(cx) {
            self.show_notice(Some(NoticeLevel::Error), message, cx);
            return;
        }
        let pending = self.attachments.pending(&value);
        if pending.is_empty() {
            self.deliver(self.reply.clone(), window, cx);
        } else {
            self.start_upload(pending, window, cx);
        }
    }

    fn deliver(&mut self, reply: Option<ChatReply>, window: &mut Window, cx: &mut Context<Self>) {
        let composed = self.attachments.resolve(self.input.read(cx).value().trim());
        let text = composed.replace(['\r', '\n'], " ");
        if text.trim().is_empty() {
            return;
        }
        if text.chars().count() > MESSAGE_LIMIT {
            self.show_notice(
                Some(NoticeLevel::Error),
                format!("Messages can be at most {MESSAGE_LIMIT} characters."),
                cx,
            );
            return;
        }
        if let Some(message) = self.ban_block(cx) {
            self.show_notice(Some(NoticeLevel::Error), message, cx);
            return;
        }
        let reply_id = reply.as_ref().map(|reply| reply.parent_message_id.clone());
        let login = self.login.clone();
        let task = self.session.update(cx, |session, cx| {
            session.send_message(&login, &text, reply_id, cx)
        });
        self.sending = true;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                let sent_reply = reply.clone();
                match outcome {
                    SendOutcome::Sent {
                        sent_text,
                        is_action,
                    } => {
                        this.room.update(cx, |room, _| {
                            room.set_pending_send(Some(PendingSend {
                                composed: composed.clone(),
                                sent_text,
                                is_action,
                                reply,
                                sent_at: Instant::now(),
                            }))
                        });
                        this.clear_after_send(composed, sent_reply, window, cx);
                    }
                    SendOutcome::OpenUserCard(target) => {
                        this.clear_after_send(composed, sent_reply, window, cx);
                        cx.emit(ComposerEvent::OpenUserCard(UserTarget {
                            user_id: target.user_id,
                            login: target.user_name,
                            display_name: target.display_name,
                        }));
                    }
                    SendOutcome::Done => this.clear_after_send(composed, sent_reply, window, cx),
                    SendOutcome::Hint { message } => this.show_notice(None, message, cx),
                    SendOutcome::Feedback { level, message } => {
                        if level != NoticeLevel::Error {
                            this.clear_after_send(composed, sent_reply, window, cx);
                        }
                        this.show_notice(Some(level), message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_after_send(
        &mut self,
        composed: String,
        sent_reply: Option<ChatReply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history.push(composed);
        if self.reply == sent_reply {
            self.replace_reply(None, cx);
        }
        self.tab = None;
        self.notice = None;
        self.notice_task = None;
        self.attachments.clear(Some(&mut *window), cx);
        self.set_text(String::new(), 0, window, cx);
    }

    fn show_notice(&mut self, level: Option<NoticeLevel>, message: String, cx: &mut Context<Self>) {
        if message.trim().is_empty() {
            return;
        }
        let duration = if level.is_some() {
            NOTICE_DURATION
        } else {
            HINT_DURATION
        };
        self.notice = Some(Notice { level, message });
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_suggestions(&self, scale_factor: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.chatter.suggestions.is_empty() {
            return Some(self.render_chatter_suggestions(cx));
        }
        if !self.colon.suggestions.is_empty() {
            return Some(self.render_emote_suggestions(scale_factor, cx));
        }
        if self.command_open() {
            return Some(self.render_command_suggestions(cx));
        }
        None
    }

    fn render_emote_suggestions(&self, scale_factor: f32, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let current = self.colon.current;
        let rows = self
            .colon
            .suggestions
            .iter()
            .enumerate()
            .map(|(index, emote)| {
                let url = emote.image.best_for_scale(scale_factor).to_owned();
                suggestion_row(
                    SharedString::from(format!("emote-suggestion-{index}")),
                    index == current,
                    &palette,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.apply_colon(index, window, cx)),
                )
                .child(
                    div()
                        .size(px(28.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(remote_image(url).size(px(28.))),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(emote.code.clone()),
                )
                .child(
                    div()
                        .ml_auto()
                        .flex_shrink_0()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(emote.provider.label()),
                )
            });
        suggestion_popup("emote-suggestions", &palette)
            .child(suggestion_list(
                "emote-suggestion-list",
                &self.suggestion_scroll,
                rows,
            ))
            .into_any_element()
    }

    fn render_chatter_suggestions(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let current = self.chatter.current;
        let rows = self
            .chatter
            .suggestions
            .iter()
            .enumerate()
            .map(|(index, suggestion)| {
                let secondary = match &suggestion.nickname {
                    Some(_) => Some(format!("({})", suggestion.login)),
                    None if suggestion.display_name.to_lowercase() != suggestion.login => {
                        Some(suggestion.login.clone())
                    }
                    None => None,
                };
                suggestion_row(
                    SharedString::from(format!("chatter-suggestion-{index}")),
                    index == current,
                    &palette,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.apply_chatter(index, window, cx)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            suggestion
                                .nickname
                                .clone()
                                .unwrap_or_else(|| suggestion.display_name.clone()),
                        ),
                )
                .children(secondary.map(|secondary| {
                    div()
                        .ml_auto()
                        .flex_shrink_0()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(secondary)
                }))
            });
        suggestion_popup("chatter-suggestions", &palette)
            .child(suggestion_list(
                "chatter-suggestion-list",
                &self.suggestion_scroll,
                rows,
            ))
            .into_any_element()
    }

    fn render_command_suggestions(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let current = self.command.current;
        let hint = (self.command.usage_hint.is_some() || self.command.usage_hint_detail.is_some())
            .then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2p5()
                    .py_2()
                    .when(!self.command.suggestions.is_empty(), |this| {
                        this.border_b_1().border_color(palette.border.opacity(0.6))
                    })
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .children(self.command.usage_hint.clone())
                    .children(self.command.usage_hint_detail.clone())
            });
        let rows = self
            .command
            .suggestions
            .iter()
            .enumerate()
            .map(|(index, suggestion)| {
                suggestion_row(
                    SharedString::from(format!("command-suggestion-{index}")),
                    index == current,
                    &palette,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.apply_command(index, window, cx)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .child(suggestion.display.clone()),
                )
                .when(!suggestion.usage.is_empty(), |this| {
                    this.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.muted_foreground)
                            .child(suggestion.usage),
                    )
                })
                .child(
                    div()
                        .ml_auto()
                        .flex_shrink_0()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(suggestion.description),
                )
            })
            .collect::<Vec<_>>();
        suggestion_popup("command-suggestions", &palette)
            .children(hint)
            .when(!rows.is_empty(), |this| {
                this.child(suggestion_list(
                    "command-suggestion-list",
                    &self.suggestion_scroll,
                    rows,
                ))
            })
            .into_any_element()
    }
}

fn suggestion_popup(id: &'static str, palette: &crate::theme::Palette) -> Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .absolute()
        .bottom_full()
        .left_0()
        .mb_1p5()
        .w_full()
        .max_h(px(SUGGESTIONS_MAX_HEIGHT))
        .flex()
        .flex_col()
        .overflow_hidden()
        .tw_rounded_lg()
        .border_1()
        .border_color(palette.border)
        .bg(palette.popover)
        .shadow_md()
}

fn suggestion_list(
    id: &'static str,
    scroll: &ScrollHandle,
    rows: impl IntoIterator<Item = impl IntoElement>,
) -> gpui_kit::Div {
    div().flex_1().min_h_0().flex().flex_col().py_1().child(
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(rows)
            .child(crate::ui::scroll::vertical_scrollbar(
                SharedString::from(format!("{id}-scrollbar")),
                scroll,
            )),
    )
}

fn suggestion_row(
    id: SharedString,
    selected: bool,
    palette: &crate::theme::Palette,
) -> Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1p5()
        .tw_text_sm()
        .cursor_pointer()
        .when(selected, |this| {
            this.bg(palette.accent)
                .text_color(palette.accent_foreground)
        })
        .when(!selected, |this| {
            this.hover(|style| style.bg(palette.muted))
        })
}

impl Composer {
    fn render_input_box(
        &self,
        can_send: bool,
        palette: &crate::theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = can_send && self.focus_handle(cx).contains_focused(window, cx);
        let tint = if palette.is_dark {
            palette.input.opacity(0.3)
        } else {
            palette.background.opacity(0.4)
        };
        let show_modes = self.show_modes_button(cx);
        let modes_button = show_modes.then(|| self.render_modes_button(palette, cx));
        let show_attach = UiPrefs::state(cx).file_uploader.enabled && can_send;
        let attach_button = show_attach.then(|| self.render_attach_button(palette, cx));
        let buttons = 1 + usize::from(show_modes) + usize::from(show_attach);
        div()
            .relative()
            .capture_action(cx.listener(|this, _: &Paste, window, cx| this.paste(window, cx)))
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border.opacity(if focused { 0.4 } else { 0.5 }))
            .bg(palette.chat_background.blend(tint))
            .when(focused, |this| {
                this.shadow(vec![gpui_kit::BoxShadow {
                    color: palette.border.opacity(0.4),
                    offset: gpui_kit::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: false,
                }])
            })
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .disabled(!can_send)
                    .readonly(self.upload.is_some())
                    .token(self.chip_renderer(cx))
                    .tw_text_sm()
                    .pr(px(2. + 28. * buttons as f32)),
            )
            .children(
                self.hint_keys
                    .badge(&crate::shell::hotkeys::FocusComposer, cx)
                    .map(|hint| div().absolute().left(px(10.)).bottom_0().child(hint)),
            )
            .child(
                div()
                    .absolute()
                    .right_1()
                    .bottom_1()
                    .flex()
                    .items_center()
                    .children(modes_button)
                    .children(attach_button)
                    .child(
                        surface("emote-picker-button")
                            .colors(gpui_kit::transparent_black(), palette.accent)
                            .foreground(palette.muted_foreground, palette.foreground)
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tw_rounded_md()
                            .cursor_pointer()
                            .relative()
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenEmotePicker)),
                            )
                            .child(capture_bounds(self.emote_trigger.clone()))
                            .child(lucide("face-slightly-smiling").size(px(16.)))
                            .children(
                                self.hint_keys
                                    .badge(&crate::shell::hotkeys::ToggleEmotePicker, cx),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn current_banner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(String, BannerKind, BannerDismiss, SharedString)> {
        if let Some(upload) = &self.upload {
            let message = upload.message();
            let progress = motion::value(
                "composer-upload-progress",
                upload.fraction(),
                motion::colors(),
                window,
                cx,
            );
            let cancel = motion::hover("composer-upload-cancel", motion::colors(), window, cx);
            let weak = cx.weak_entity();
            let dismiss: BannerDismiss = Rc::new(move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| this.cancel_upload(window, cx));
            });
            return Some((
                message,
                BannerKind::Upload { progress, cancel },
                dismiss,
                "upload".into(),
            ));
        }
        let room = self.room.read(cx);
        let blocked = room
            .active_send_block()
            .is_some_and(|block| block.kind == SendBlockKind::Ban);
        let front = room.composer_notices.front().filter(|_| !blocked).cloned();
        let queue_count = room.composer_notices.len();
        BannerTimer::sync(&mut self.banner_timer, front.as_ref());
        let notice = front?;
        let timer = self.banner_timer.as_mut()?;
        let active = window.is_window_active() && !self.banner_hovered;
        match timer.tick(active, Instant::now()) {
            BannerTick::Expired(id) => {
                cx.defer_in(window, move |this, _, cx| this.dismiss_banner(&id, cx));
            }
            BannerTick::Running => window.request_animation_frame(),
            BannerTick::Idle => {}
        }
        let kind = BannerKind::Notice {
            queue_count,
            elapsed: timer.progress(),
        };
        let weak = cx.weak_entity();
        let id = notice.id;
        let key = SharedString::from(format!("notice-{id}"));
        let dismiss: BannerDismiss = Rc::new(move |_, _, cx| {
            let _ = weak.update(cx, |this, cx| this.dismiss_banner(&id, cx));
        });
        Some((notice.message, kind, dismiss, key))
    }

    fn render_banner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, f32) {
        let current = self.current_banner(window, cx);
        let sample = motion::presence(
            "composer-banner",
            current.is_some(),
            motion::animate(BANNER_DURATION),
            window,
            cx,
        );
        let presence = motion::presence_progress(sample);
        if let Some((message, kind, dismiss, key)) = current {
            self.banner_ghost = Some(BannerGhost {
                message: message.clone(),
                kind: GhostKind::of(&kind),
            });
            let reveal = motion::presence_progress(motion::presence(
                gpui_kit::ElementId::Name(format!("composer-banner-{key}").into()),
                true,
                motion::animate(BANNER_DURATION),
                window,
                cx,
            ));
            let element = self.render_banner_kind(
                (message, kind),
                BannerMotion {
                    presence,
                    reveal,
                    interactive: true,
                },
                move |event, window, cx| dismiss(event, window, cx),
                window,
                cx,
            );
            return (Some(element), presence);
        }
        if !sample.should_render() {
            self.banner_ghost = None;
            return (None, 0.);
        }
        let Some(ghost) = self.banner_ghost.as_ref() else {
            return (None, presence);
        };
        let message = ghost.message.clone();
        let kind = match ghost.kind {
            GhostKind::Notice {
                queue_count,
                elapsed,
            } => BannerKind::Notice {
                queue_count,
                elapsed,
            },
            GhostKind::Upload { progress } => BannerKind::Upload {
                progress,
                cancel: motion::hover("composer-upload-cancel", motion::colors(), window, cx),
            },
        };
        let element = self.render_banner_kind(
            (message, kind),
            BannerMotion {
                presence,
                reveal: 1.,
                interactive: false,
            },
            |_, _, _| {},
            window,
            cx,
        );
        (Some(element), presence)
    }

    fn render_banner_kind(
        &self,
        (message, kind): (String, BannerKind),
        BannerMotion {
            presence,
            reveal,
            interactive,
        }: BannerMotion,
        on_dismiss: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let hovered = interactive && self.banner_hovered;
        let lift = motion::value(
            "composer-notice-lift",
            if hovered { 1. } else { 0. },
            motion::colors(),
            window,
            cx,
        );
        let weak = cx.weak_entity();
        render_banner(
            BannerProps {
                message,
                kind,
                hovered,
                lift,
                presence,
                reveal,
            },
            &palette,
            move |hovered, _, cx| {
                if !interactive {
                    return;
                }
                let hovered = *hovered;
                let _ = weak.update(cx, |this, cx| {
                    if this.banner_hovered != hovered {
                        this.banner_hovered = hovered;
                        cx.notify();
                    }
                });
            },
            on_dismiss,
        )
    }
}

type BannerDismiss = Rc<dyn Fn(&gpui_kit::ClickEvent, &mut Window, &mut App)>;

struct BannerMotion {
    presence: f32,
    reveal: f32,
    interactive: bool,
}

struct BannerGhost {
    message: String,
    kind: GhostKind,
}

#[derive(Clone, Copy)]
enum GhostKind {
    Notice { queue_count: usize, elapsed: f32 },
    Upload { progress: f32 },
}

impl GhostKind {
    fn of(kind: &BannerKind) -> Self {
        match kind {
            BannerKind::Notice {
                queue_count,
                elapsed,
            } => Self::Notice {
                queue_count: *queue_count,
                elapsed: *elapsed,
            },
            BannerKind::Upload { progress, .. } => Self::Upload {
                progress: *progress,
            },
        }
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholder(window, cx);
        self.sync_spelling(cx);
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let can_send = session.can_send() && self.ban_block(cx).is_none();
        let has_text = !self.input.read(cx).value().trim().is_empty();
        let suggestions = self.render_suggestions(window.scale_factor(), cx);
        let (banner, banner_presence) = self.render_banner(window, cx);
        let modes_popover = self.render_modes_popover(cx);
        let modes_select = self.render_modes_select(window, cx);

        let notice_sample = motion::presence(
            "composer-hint",
            self.notice.is_some(),
            motion::animate(motion::POPOVER_DURATION),
            window,
            cx,
        );
        if self.notice.is_some() {
            self.notice_ghost.clone_from(&self.notice);
        } else if !notice_sample.should_render() {
            self.notice_ghost = None;
        }
        let notice_progress = motion::presence_progress(notice_sample);
        let notice = self
            .notice
            .as_ref()
            .or(self.notice_ghost.as_ref())
            .map(|notice| {
                let color = match notice.level {
                    Some(NoticeLevel::Error) => palette.destructive,
                    Some(NoticeLevel::Success) | None => palette.muted_foreground,
                };
                div()
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .mb(px(6. - 4. * (1. - notice_progress)))
                    .opacity(notice_progress)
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
            .children(modes_popover)
            .children(modes_select)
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
                                    .mt(px(BANNER_OFFSET * banner_presence))
                                    .children(banner)
                                    .child(self.render_input_box(can_send, &palette, window, cx)),
                            ),
                    )
                    .child({
                        let enabled = can_send && has_text && self.upload.is_none();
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
                            .child(shine_surface(radius(10.), px(2.), brightness, &palette))
                            .child(lucide("send-horizontal").size(px(16.)).relative())
                    }),
            )
    }
}
