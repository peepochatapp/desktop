use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Bounds, ClipboardItem, Context, DispatchPhase, Entity,
    EventEmitter, FocusHandle, Focusable, FollowMode, FontWeight, HitboxBehavior,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, canvas, div, list,
    point, prelude::FluentBuilder, px, size,
};
use peepochat_config::AppConfig;
use peepochat_irc::threads::reply_for_message;
use peepochat_model::{AutomodHeldMessage, BlockedUsers, ChatMessage, TimelineEntry, TimelineItem};

use super::chatters::Chatters;
use super::composer::{Composer, ComposerEvent};
use super::emote_picker::{EmotePicker, EmotePickerEvent};
use super::highlights::PingMatcher;
use super::presentation::{ChatMetrics, chat_font_family};
use super::reply_tray::ReplyTray;
use super::row::{
    BodyModel, ModerationContext, RowCallbacks, RowEnv, RowState, UserTarget, build_chat_body,
    build_system_details, lucide,
};
use super::selection::{ChatSelection, Granularity};
use super::user_card::UserCard;
use crate::images::{ImageStore, remote_image};
use crate::session::{ModerationAction, NoticeLevel, Room, RoomStatus, Session, SessionEvent};
use crate::theme::{ActivePalette, resolve_font_family};
use crate::ui::button::{ButtonSize, ButtonVariant, button, surface};
use crate::ui::menu::{Menu, MenuEntry, MenuItem, TriggerBounds, capture_bounds, popup_at};
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows;

pub const TIMEOUT_PRESETS: [(&str, u64); 7] = [
    ("30s", 30),
    ("1m", 60),
    ("10m", 600),
    ("1h", 3600),
    ("12h", 43_200),
    ("1d", 86_400),
    ("7d", 604_800),
];

const CHATLOGS_URL: &str = "https://logs.rcw.lol";
const LIST_OVERDRAW: f32 = 600.;
const SELECTION_SCROLL_MAX: f32 = 24.;
pub const SELECTION_KEY_CONTEXT: &str = "ChatPane";

gpui_kit::actions!(chat_pane, [CopySelection, ClearSelection]);

pub enum PaneEvent {
    Mention(String),
    RemoveFromSplit(String),
    HeaderPressed(Point<Pixels>),
}

type ConfigSnapshot = (
    peepochat_config::ChatConfig,
    peepochat_config::NicknamesConfig,
    peepochat_config::HighlightsConfig,
    Option<peepochat_config::TwitchAccount>,
);

fn is_hidden_item(item: &TimelineItem, hidden: &BlockedUsers) -> bool {
    item.chat_like()
        .is_some_and(|message| hidden.matches_message(message))
}

pub fn visible_items(items: &[TimelineItem], hidden: &BlockedUsers) -> Vec<TimelineItem> {
    items
        .iter()
        .filter(|item| !is_hidden_item(item, hidden))
        .cloned()
        .collect()
}

fn config_snapshot(config: &AppConfig) -> ConfigSnapshot {
    (
        config.chat.clone(),
        config.nicknames.clone(),
        config.highlights.clone(),
        config.twitch.account.clone(),
    )
}

struct Entry {
    item: TimelineItem,
    body: Option<Option<Rc<BodyModel>>>,
    ping: Option<Option<std::ops::Range<usize>>>,
    alternate: bool,
}

impl Entry {
    fn new(item: TimelineItem, alternate: bool, pings: &PingMatcher) -> Self {
        let ping = entry_ping(&item, pings);
        Self {
            item,
            body: None,
            ping,
            alternate,
        }
    }
}

fn entry_ping(item: &TimelineItem, pings: &PingMatcher) -> Option<Option<std::ops::Range<usize>>> {
    match &item.entry {
        TimelineEntry::Chat(message) => pings.match_message(message).map(|ping| ping.range),
        TimelineEntry::Suspicious(message) => {
            pings.match_message(&message.message).map(|ping| ping.range)
        }
        TimelineEntry::System(_) | TimelineEntry::Automod(_) => None,
    }
}

fn same_entry(left: &TimelineItem, right: &TimelineItem) -> bool {
    if left.is_historical != right.is_historical {
        return false;
    }
    match (&left.entry, &right.entry) {
        (TimelineEntry::Chat(a), TimelineEntry::Chat(b)) => Arc::ptr_eq(a, b),
        (TimelineEntry::System(a), TimelineEntry::System(b)) => Arc::ptr_eq(a, b),
        (TimelineEntry::Automod(a), TimelineEntry::Automod(b)) => Arc::ptr_eq(a, b),
        (TimelineEntry::Suspicious(a), TimelineEntry::Suspicious(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

enum PaneMenu {
    Options(Point<Pixels>),
    Timeout {
        message: Arc<ChatMessage>,
        position: Point<Pixels>,
        trigger: Option<Bounds<Pixels>>,
    },
}

#[derive(Clone, PartialEq)]
struct EnvKey {
    palette: crate::theme::Palette,
    badges: usize,
    member_badges: usize,
    room_id: Option<String>,
    self_state: Option<peepochat_model::SelfChatState>,
    account: Option<String>,
    hidden_users: Option<usize>,
    catalog: usize,
    scale_factor: u32,
}

enum ChattersWindow {
    Opening,
    Open(gpui_kit::AnyWindowHandle),
}

pub struct ChatPane {
    chatters_window: Option<ChattersWindow>,
    login: String,
    session: Entity<Session>,
    room: Entity<Room>,
    composer: Entity<Composer>,
    list: ListState,
    entries: Vec<Entry>,
    seen_revision: Option<u64>,
    seen_hidden: Option<usize>,
    env: Rc<RowEnv>,
    env_key: Option<EnvKey>,
    config_snapshot: ConfigSnapshot,
    pings: Rc<PingMatcher>,
    body_key: (u64, bool),
    image_generation: u64,
    stream_info_expanded: bool,
    removable: bool,
    menu: Option<PaneMenu>,
    emote_picker: Option<Entity<EmotePicker>>,
    reply_tray: Option<ReplyTray>,
    following: bool,
    resume: Option<ResumeScroll>,
    focus_handle: FocusHandle,
    uptime_task: Option<Task<()>>,
    selection: ChatSelection,
    row_ids: Vec<SharedString>,
    selection_pointer: Option<Point<Pixels>>,
    messages_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    options_trigger: TriggerBounds,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaneEvent> for ChatPane {}

impl Focusable for ChatPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ChatPane {
    pub fn new(
        login: String,
        session: Entity<Session>,
        room: Entity<Room>,
        removable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer =
            cx.new(|cx| Composer::new(login.clone(), room.clone(), session.clone(), window, cx));
        let list = ListState::new(0, ListAlignment::Bottom, px(LIST_OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        track_follow_state(&list, cx.weak_entity(), |pane: &mut Self, following| {
            let changed = pane.following != following;
            pane.following = following;
            changed
        });
        let subscriptions = vec![
            cx.observe(&room, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &composer,
                window,
                |pane, _, event: &ComposerEvent, window, cx| match event {
                    ComposerEvent::OpenEmotePicker => {
                        pane.toggle_emote_picker(window, cx);
                    }
                    ComposerEvent::OpenUserCard(target) => {
                        pane.open_user_card(target.clone(), None, window, cx);
                    }
                    ComposerEvent::ReplyChanged => cx.notify(),
                },
            ),
            cx.subscribe(&session, |_, _, event: &SessionEvent, cx| match event {
                SessionEvent::ConfigChanged | SessionEvent::AuthChanged => cx.notify(),
                SessionEvent::Notice { .. } | SessionEvent::Alert(_) => {}
            }),
        ];
        let config = session.read(cx).config().clone();
        let callbacks = Self::callbacks(&login, &session, cx);
        let selection = ChatSelection::default();
        let env = Rc::new(Self::build_env(
            &config,
            &session,
            &room,
            callbacks,
            selection.clone(),
            window,
            cx,
        ));
        Self {
            login,
            session,
            room,
            composer,
            list,
            entries: Vec::new(),
            seen_revision: None,
            seen_hidden: None,
            env,
            env_key: None,
            config_snapshot: config_snapshot(&config),
            pings: Rc::new(PingMatcher::for_row_highlights(&config)),
            body_key: (0, config.chat.emotes.zero_width_emotes_enabled),
            image_generation: ImageStore::generation(),
            stream_info_expanded: false,
            removable,
            menu: None,
            chatters_window: None,
            emote_picker: None,
            reply_tray: None,
            following: true,
            resume: None,
            focus_handle: cx.focus_handle(),
            uptime_task: None,
            selection,
            row_ids: Vec::new(),
            selection_pointer: None,
            messages_bounds: Rc::default(),
            options_trigger: TriggerBounds::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn login(&self) -> &str {
        &self.login
    }

    pub(crate) fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    pub fn set_removable(&mut self, removable: bool, cx: &mut Context<Self>) {
        if self.removable != removable {
            self.removable = removable;
            cx.notify();
        }
    }

    pub(crate) fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
    }

    pub(crate) fn composer_focused(&self, window: &Window, cx: &App) -> bool {
        self.composer.focus_handle(cx).contains_focused(window, cx)
    }

    pub(crate) fn toggle_emote_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.emote_picker.take().is_some() {
            cx.notify();
            return false;
        }
        let room = self.room.clone();
        let trigger = self.composer.read(cx).emote_trigger();
        let picker = cx.new(|cx| EmotePicker::new(room, trigger, window, cx));
        cx.subscribe_in(
            &picker,
            window,
            |pane, _, event: &EmotePickerEvent, window, cx| match event {
                EmotePickerEvent::Pick(code) => {
                    let code = code.clone();
                    pane.composer
                        .update(cx, |composer, cx| composer.append_token(&code, window, cx));
                }
                EmotePickerEvent::Dismiss => {
                    pane.emote_picker = None;
                    pane.composer
                        .update(cx, |composer, cx| composer.focus(window, cx));
                    cx.notify();
                }
            },
        )
        .detach();
        self.emote_picker = Some(picker);
        cx.notify();
        true
    }

    fn callbacks(
        login: &str,
        session: &Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Rc<RowCallbacks> {
        let weak = cx.weak_entity();
        let open_user = {
            let weak = weak.clone();
            move |target: UserTarget, position: Point<Pixels>, window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    pane.open_user_card(target, Some(position), window, cx)
                });
            }
        };
        let reply = {
            let weak = weak.clone();
            move |message: Arc<ChatMessage>, window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    pane.composer.update(cx, |composer, cx| {
                        composer.set_reply(Some(reply_for_message(&message)), window, cx);
                    });
                });
            }
        };
        let delete = {
            let session = session.downgrade();
            let login = login.to_owned();
            move |message: Arc<ChatMessage>, _: &mut Window, cx: &mut App| {
                let _ = session.update(cx, |session, cx| {
                    session.delete_message(&login, &message.id, cx)
                });
            }
        };
        let ban = {
            let session = session.downgrade();
            let login = login.to_owned();
            move |message: Arc<ChatMessage>, duration: Option<u64>, _: &mut Window, cx: &mut App| {
                let Some(user_id) = message.user_id.clone() else {
                    return;
                };
                let _ = session.update(cx, |session, cx| {
                    let action = duration.map_or(ModerationAction::Ban, ModerationAction::Timeout);
                    session
                        .moderate_user(&login, &user_id, &message.display_name, action, cx)
                        .detach();
                });
            }
        };
        let timeout_menu = {
            let weak = weak.clone();
            move |message: Arc<ChatMessage>,
                  position: Point<Pixels>,
                  trigger: Option<Bounds<Pixels>>,
                  _: &mut Window,
                  cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    let open = matches!(
                        &pane.menu,
                        Some(PaneMenu::Timeout { message: current, .. }) if current.id == message.id
                    );
                    pane.menu = (!open).then_some(PaneMenu::Timeout {
                        message,
                        position,
                        trigger,
                    });
                    cx.notify();
                });
            }
        };
        let automod_pending: Rc<RefCell<HashMap<String, bool>>> = Rc::default();
        let automod = {
            let weak = weak.clone();
            let session = session.downgrade();
            let login = login.to_owned();
            let pending = automod_pending.clone();
            move |held: Arc<AutomodHeldMessage>, allow: bool, _: &mut Window, cx: &mut App| {
                if pending.borrow().contains_key(&held.id) {
                    return;
                }
                let Ok(request) = session.update(cx, |session, cx| {
                    session.manage_automod(&login, &held, allow, cx)
                }) else {
                    return;
                };
                pending.borrow_mut().insert(held.id.clone(), allow);
                let pending = pending.clone();
                let _ = weak.update(cx, |_, cx| {
                    cx.notify();
                    cx.spawn(async move |pane, cx| {
                        request.await;
                        pending.borrow_mut().remove(&held.id);
                        let _ = pane.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                });
            }
        };
        Rc::new(RowCallbacks {
            open_user: Box::new(open_user),
            reply: Box::new(reply),
            delete: Box::new(delete),
            ban: Box::new(ban),
            timeout_menu: Box::new(timeout_menu),
            automod: Box::new(automod),
            automod_pending,
        })
    }

    fn build_env(
        config: &AppConfig,
        session: &Entity<Session>,
        room: &Entity<Room>,
        callbacks: Rc<RowCallbacks>,
        selection: ChatSelection,
        window: &Window,
        cx: &App,
    ) -> RowEnv {
        let session = session.read(cx);
        let room = room.read(cx);
        let nicknames: HashMap<String, String> = config
            .nicknames
            .entries
            .iter()
            .map(|entry| (entry.login.to_lowercase(), entry.nickname.clone()))
            .collect();
        RowEnv {
            palette: *cx.palette(),
            metrics: ChatMetrics::from_config(&config.chat),
            font_family: resolve_font_family(&chat_font_family(&config.chat), cx),
            timestamp_format: config.chat.message_timestamp_format,
            deleted_behavior: config.chat.deleted_messages_behavior,
            gif_appearance: config.chat.gif_message_appearance,
            alternating_rows: config.chat.alternating_row_backgrounds,
            separators: config.chat.message_separators,
            badges: room.badges.clone(),
            member_badges: session.member_badges(),
            show_twitch_badges: config.chat.badges.twitch_enabled,
            show_member_badges: config.chat.badges.owo_member_enabled,
            quick_actions: config.chat.message_quick_actions.clone(),
            moderation: ModerationContext::new(session, room),
            nicknames: Arc::new(nicknames),
            chatter_colors: room.chatter_colors.clone(),
            scale_factor: window.scale_factor(),
            callbacks,
            name_colors: RefCell::new(HashMap::new()),
            selection,
            hidden_users: session.hidden_users(),
            catalog: room.catalog.clone(),
        }
    }

    fn env_key(&self, window: &Window, cx: &App) -> EnvKey {
        let room = self.room.read(cx);
        let session = self.session.read(cx);
        EnvKey {
            palette: *cx.palette(),
            badges: Arc::as_ptr(&room.badges) as usize,
            member_badges: Arc::as_ptr(&session.member_badges()) as usize,
            room_id: room.room_id.clone(),
            self_state: room.self_state.clone(),
            account: session
                .account()
                .map(|account| format!("{}:{}", account.id, account.scopes.join(" "))),
            hidden_users: session
                .hidden_users()
                .map(|hidden| Arc::as_ptr(&hidden) as usize),
            catalog: Arc::as_ptr(&room.catalog) as usize,
            scale_factor: window.scale_factor().to_bits(),
        }
    }

    fn refresh_env(&mut self, window: &Window, cx: &mut Context<Self>) {
        let key = self.env_key(window, cx);
        let config = self.session.read(cx).config();
        let snapshot = config_snapshot(config);
        let config_changed = snapshot != self.config_snapshot;
        if !config_changed && self.env_key.as_ref() == Some(&key) {
            return;
        }
        let config = config.clone();
        self.config_snapshot = snapshot;
        if config_changed {
            self.pings = Rc::new(PingMatcher::for_row_highlights(&config));
            for entry in &mut self.entries {
                entry.ping = entry_ping(&entry.item, &self.pings);
            }
        }
        let callbacks = self.env.callbacks.clone();
        self.env = Rc::new(Self::build_env(
            &config,
            &self.session,
            &self.room,
            callbacks,
            self.selection.clone(),
            window,
            cx,
        ));
        self.env_key = Some(key);
        self.list.remeasure();
    }

    fn refresh_bodies(&mut self, cx: &App) {
        let version = self.room.read(cx).catalog.version();
        let zero_width = self
            .session
            .read(cx)
            .config()
            .chat
            .emotes
            .zero_width_emotes_enabled;
        let key = (version, zero_width);
        if key != self.body_key {
            self.body_key = key;
            for entry in &mut self.entries {
                entry.body = None;
            }
            self.list.remeasure();
        }
        let generation = ImageStore::generation();
        if generation != self.image_generation {
            self.image_generation = generation;
            self.list.remeasure();
        }
    }

    fn sync_entries(&mut self, cx: &App) {
        let revision = self.room.read(cx).timeline.revision();
        let hidden = self.session.read(cx).hidden_users();
        let hidden_key = hidden.as_ref().map(|hidden| Arc::as_ptr(hidden) as usize);
        if self.seen_revision == Some(revision) && self.seen_hidden == hidden_key {
            return;
        }
        self.seen_revision = Some(revision);
        self.seen_hidden = hidden_key;
        self.apply_timeline(hidden.as_deref(), cx);
        self.row_ids = self
            .entries
            .iter()
            .map(|entry| SharedString::from(entry.item.id().to_owned()))
            .collect();
        self.selection.set_order(self.row_ids.iter().cloned());
    }

    fn apply_timeline(&mut self, hidden: Option<&BlockedUsers>, cx: &App) {
        let room = self.room.read(cx);
        let filtered;
        let items = match hidden {
            Some(hidden) => {
                filtered = visible_items(room.timeline.items(), hidden);
                filtered.as_slice()
            }
            None => room.timeline.items(),
        };
        let new_ids: HashSet<&str> = items.iter().map(TimelineItem::id).collect();
        let old_ids: HashSet<String> = self
            .entries
            .iter()
            .map(|entry| entry.item.id().to_owned())
            .collect();
        let pings = self.pings.clone();

        let mut old = std::mem::take(&mut self.entries).into_iter().peekable();
        let mut next: Vec<Entry> = Vec::with_capacity(items.len());
        let mut splices: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
        let mut index = 0usize;
        let mut new_index = 0usize;
        let mut reset = false;

        while old.peek().is_some() || new_index < items.len() {
            let current = old.peek();
            if let (Some(entry), Some(item)) = (current, items.get(new_index))
                && entry.item.id() == item.id()
            {
                let mut entry = old.next().expect("peeked entry");
                if !same_entry(&entry.item, item) {
                    let alternate = entry.alternate;
                    entry = Entry::new(item.clone(), alternate, &pings);
                    splices.push((index..index + 1, 1));
                }
                next.push(entry);
                index += 1;
                new_index += 1;
                continue;
            }
            if let Some(entry) = current
                && !new_ids.contains(entry.item.id())
            {
                let mut removed = 0;
                while old
                    .peek()
                    .is_some_and(|entry| !new_ids.contains(entry.item.id()))
                {
                    old.next();
                    removed += 1;
                }
                splices.push((index..index + removed, 0));
                continue;
            }
            if let Some(item) = items.get(new_index)
                && !old_ids.contains(item.id())
            {
                let start = new_index;
                while items
                    .get(new_index)
                    .is_some_and(|item| !old_ids.contains(item.id()))
                {
                    new_index += 1;
                }
                let count = new_index - start;
                let following_alternate = old.peek().map(|entry| entry.alternate);
                let previous_alternate = next.last().map(|entry| entry.alternate);
                let mut alternate = match (previous_alternate, following_alternate) {
                    (Some(previous), _) => !previous,
                    (None, Some(following)) => {
                        if count.is_multiple_of(2) {
                            following
                        } else {
                            !following
                        }
                    }
                    (None, None) => false,
                };
                for item in &items[start..new_index] {
                    next.push(Entry::new(item.clone(), alternate, &pings));
                    alternate = !alternate;
                }
                splices.push((index..index, count));
                index += count;
                continue;
            }
            reset = true;
            break;
        }

        if reset {
            let mut alternate = false;
            self.entries = items
                .iter()
                .map(|item| {
                    let entry = Entry::new(item.clone(), alternate, &pings);
                    alternate = !alternate;
                    entry
                })
                .collect();
            self.list.reset(self.entries.len());
            if self.following {
                self.list.set_follow_mode(FollowMode::Tail);
            }
            return;
        }

        self.entries = next;
        for (range, count) in splices {
            self.list.splice(range, count);
        }
    }

    pub(crate) fn open_chatters(
        &mut self,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.chatters_window {
            Some(ChattersWindow::Opening) => return,
            Some(ChattersWindow::Open(handle))
                if handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok() =>
            {
                return;
            }
            _ => {}
        }
        let options = windows::secondary_options(
            window,
            None,
            size(px(320.), px(560.)),
            size(px(280.), px(280.)),
            cx,
        );
        let owner = cx.entity();
        let session = self.session.clone();
        let room = self.room.clone();
        self.chatters_window = Some(ChattersWindow::Opening);
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Chatters::new(&owner, label, session, room, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |pane, cx| {
                pane.chatters_window = match result {
                    Ok((handle, _)) => Some(ChattersWindow::Open(handle)),
                    Err(error) => {
                        tracing::error!(%error, "failed to open chatters");
                        pane.session.update(cx, |session, cx| {
                            session.notice(NoticeLevel::Error, "Could not open chatters.", cx)
                        });
                        None
                    }
                };
            });
        })
        .detach();
    }

    pub(super) fn open_user_card(
        &mut self,
        target: UserTarget,
        position: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        cx.notify();
        let options = windows::secondary_options(
            window,
            position,
            size(px(400.), px(560.)),
            size(px(352.), px(352.)),
            cx,
        );
        let owner = cx.entity();
        let session = self.session.clone();
        let room = self.room.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| UserCard::new(&owner, target, session, room, window, cx))
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = opening.await {
                tracing::error!(%error, "failed to open user card");
                let _ = this.update(cx, |pane, cx| {
                    pane.session.update(cx, |session, cx| {
                        session.notice(NoticeLevel::Error, "Could not open user card.", cx)
                    });
                });
            }
        })
        .detach();
    }

    fn render_reply_tray(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cached = self.reply_tray.take();
        let reply = self.composer.read(cx).reply()?.clone();
        let hidden = self.session.read(cx).hidden_users();
        let room = self.room.read(cx);
        let tray = ReplyTray::sync(
            cached,
            room.timeline.items(),
            room.timeline.revision(),
            hidden.as_ref(),
            &reply,
            &room.catalog,
            self.body_key,
        );
        if tray.selected_deleted() {
            self.composer
                .update(cx, |composer, cx| composer.replace_reply(None, cx));
            return None;
        }
        let element = tray.render(&self.env, &self.composer);
        self.reply_tray = Some(tray);
        Some(element)
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.entries.get_mut(index) else {
            return div().into_any_element();
        };
        if entry.body.is_none() {
            let room = self.room.read(cx);
            let zero_width = self.body_key.1;
            entry.body = Some(match &entry.item.entry {
                TimelineEntry::Chat(message) => {
                    Some(Rc::new(build_chat_body(message, &room.catalog, zero_width)))
                }
                TimelineEntry::System(message) => {
                    build_system_details(message, &room.catalog, zero_width).map(Rc::new)
                }
                TimelineEntry::Automod(held) => Some(Rc::new(build_chat_body(
                    &held.message,
                    &room.catalog,
                    zero_width,
                ))),
                TimelineEntry::Suspicious(suspicious) => Some(Rc::new(build_chat_body(
                    &suspicious.message,
                    &room.catalog,
                    zero_width,
                ))),
            });
        }
        let body = entry.body.clone().flatten();
        let state = RowState {
            is_alternate: entry.alternate,
            ping_range: entry.ping.clone(),
        };
        self.env.render_item(&entry.item, body.as_deref(), &state)
    }

    fn begin_selection(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(point) = self.selection.hit(event.position) else {
            if self.selection.clear() {
                cx.notify();
            }
            return;
        };
        if event.modifiers.shift && self.selection.has_selection() {
            self.selection.resume(point);
        } else {
            let granularity = match event.click_count {
                0 | 1 => Granularity::Character,
                2 => Granularity::Word,
                _ => Granularity::Flow,
            };
            self.selection.start(point, granularity);
        }
        self.selection_pointer = Some(event.position);
        cx.notify();
    }

    fn drag_selection(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.selection_pointer = Some(position);
        let target = match self.messages_bounds.get() {
            Some(bounds) => point(
                position.x,
                position.y.clamp(bounds.top(), bounds.bottom() - px(1.)),
            ),
            None => position,
        };
        if let Some(point) = self.selection.hit(target)
            && self.selection.extend(point)
        {
            cx.notify();
        }
    }

    fn end_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selection_pointer = None;
        if self.selection.finish() {
            if self.selection.has_selection() {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    fn step_selection_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_selecting() {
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
        self.list.scroll_by(step);
        self.drag_selection(pointer, cx);
        window.request_animation_frame();
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selection.has_selection() {
            cx.propagate();
            return;
        }
        let entries = &self.entries;
        let text = self.selection.copy_text(&self.row_ids, |index| {
            entries
                .get(index)
                .map_or_else(String::new, |entry| match &entry.item.entry {
                    TimelineEntry::Chat(message) => {
                        format!("{}: {}", message.display_name, message.text)
                    }
                    TimelineEntry::System(message) => message.text.clone(),
                    TimelineEntry::Automod(held) => {
                        format!("{}: {}", held.message.display_name, held.message.text)
                    }
                    TimelineEntry::Suspicious(suspicious) => format!(
                        "{}: {}",
                        suspicious.message.display_name, suspicious.message.text
                    ),
                })
        });
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn render_selection_listener(&self, cx: &mut Context<Self>) -> AnyElement {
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
                        let _ = down.update(cx, |pane, cx| {
                            pane.begin_selection(event, cx);
                            if pane.selection.has_selection() {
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
                    let _ = moved.update(cx, |pane, cx| {
                        if !pane.selection.is_selecting() {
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
                        let _ = up.update(cx, |pane, cx| pane.end_selection(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    fn resume_scroll(&mut self, cx: &mut Context<Self>) {
        self.following = true;
        self.resume = Some(ResumeScroll {
            started_at: Instant::now(),
            from: self.scroll_top(),
        });
        cx.notify();
    }

    fn scroll_top(&self) -> Pixels {
        -self.list.scroll_px_offset_for_scrollbar().y
    }

    fn step_resume_scroll(&mut self, window: &mut Window) {
        let Some(resume) = self.resume else {
            return;
        };
        if !self.following || self.list.is_following_tail() {
            self.resume = None;
            return;
        }
        let progress = resume.started_at.elapsed().as_secs_f32() / RESUME_SCROLL_DURATION;
        if progress >= 1. {
            self.resume = None;
            self.list.set_follow_mode(FollowMode::Tail);
            return;
        }
        let eased = progress * progress * (3. - 2. * progress);
        let end = self.list.max_offset_for_scrollbar().y;
        let target = resume.from + (end - resume.from) * eased;
        let delta = target - self.scroll_top();
        if delta > px(0.) {
            self.list.scroll_by(delta);
        }
        window.request_animation_frame();
    }

    fn sync_uptime_timer(&mut self, live: bool, cx: &mut Context<Self>) {
        let wants_timer = live && self.stream_info_expanded;
        if wants_timer == self.uptime_task.is_some() {
            return;
        }
        self.uptime_task = wants_timer.then(|| {
            cx.spawn(async move |this: WeakEntity<Self>, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let config = session.config();
        let channel = config
            .twitch
            .channels
            .iter()
            .find(|channel| channel.login == self.login);
        let label = channel
            .and_then(|channel| channel.display_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.login.clone());
        let profile = channel.and_then(|channel| channel.profile_image_url.clone());
        let room = self.room.read(cx);
        let joined = room.status == RoomStatus::Joined;
        let live = room.stream.is_some();
        let expanded = self.stream_info_expanded;

        let avatar = channel_avatar(&self.login, profile.as_deref(), px(24.), cx);
        let live_badge = live.then(|| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.))
                .tw_rounded_sm()
                .bg(palette.live)
                .px_1()
                .py(px(1.))
                .text_size(px(8.))
                .line_height(px(8.))
                .font_weight(FontWeight::BOLD)
                .text_color(gpui_kit::white())
                .child("LIVE")
                .child(
                    lucide(if expanded {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    })
                    .size(px(12.))
                    .text_color(gpui_kit::white()),
                )
        });

        let icon_button = |id: &'static str, icon: &'static str| {
            surface(id)
                .colors(gpui_kit::transparent_black(), palette.accent)
                .foreground(palette.muted_foreground, palette.foreground)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .tw_rounded_md()
                .child(lucide(icon).size(px(14.)))
        };

        div()
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.sidebar)
            .px_3()
            .when(self.removable, |this| this.cursor_grab())
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|_, event: &gpui_kit::MouseDownEvent, _, cx| {
                    cx.emit(PaneEvent::HeaderPressed(event.position));
                }),
            )
            .child(
                surface("stream-info-toggle")
                    .colors(gpui_kit::transparent_black(), palette.muted.opacity(0.7))
                    .cursor_pointer()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .tw_rounded_md()
                    .py(px(2.))
                    .pr_1()
                    .pl_1()
                    .ml_neg_1()
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.stream_info_expanded = !pane.stream_info_expanded;
                        cx.notify();
                    }))
                    .child(avatar)
                    .child(
                        div()
                            .truncate()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(label.clone()),
                    )
                    .children(live_badge),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .cursor_default()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .when(!joined, |this| {
                        this.child(
                            div()
                                .tw_text_xs()
                                .text_color(palette.muted_foreground)
                                .child("Connecting…"),
                        )
                    })
                    .child(
                        icon_button("pane-chatters", "users")
                            .app_tooltip(Tooltip::text("Chatters"))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.open_chatters(label.clone(), window, cx)
                            })),
                    )
                    .child(
                        icon_button("pane-options", "ellipsis")
                            .relative()
                            .child(capture_bounds(self.options_trigger.clone()))
                            .on_click(cx.listener(|pane, event: &gpui_kit::ClickEvent, _, cx| {
                                pane.menu = match pane.menu {
                                    Some(PaneMenu::Options(_)) => None,
                                    _ => Some(PaneMenu::Options(event.position())),
                                };
                                cx.notify();
                            })),
                    )
                    .when(self.removable, |this| {
                        this.child(icon_button("pane-remove", "x").on_click(cx.listener(
                            |pane, _, _, cx| {
                                cx.emit(PaneEvent::RemoveFromSplit(pane.login.clone()));
                            },
                        )))
                    }),
            )
    }

    fn render_stream_info(&self, cx: &App) -> Option<AnyElement> {
        if !self.stream_info_expanded {
            return None;
        }
        let palette = *cx.palette();
        let config = &self.session.read(cx).config().chat.stream_info;
        let stream = self.room.read(cx).stream.clone();
        let live = stream.is_some();
        let headline = format_stream_headline(
            stream.as_ref().map_or("", |stream| stream.title.as_str()),
            stream
                .as_ref()
                .map_or("", |stream| stream.game_name.as_str()),
            config.title_enabled,
            config.category_enabled,
            live,
        );
        let show_viewers = live && config.viewer_count_enabled;
        let show_uptime = live && config.uptime_enabled;
        let show_headline = !headline.is_empty();
        if !show_viewers && !show_uptime && !show_headline {
            return None;
        }
        let uptime = stream.as_ref().map(|stream| {
            format_stream_uptime((Utc::now() - stream.started_at).num_milliseconds())
        });
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(palette.border)
                .bg(palette.background)
                .px_3()
                .py_1p5()
                .tw_text_xs()
                .text_color(palette.muted_foreground)
                .when_some(stream.as_ref().filter(|_| show_viewers), |this, stream| {
                    this.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .text_color(palette.live)
                            .child(lucide("eye").size(px(12.)).text_color(palette.live))
                            .child(format_viewer_count(stream.viewer_count)),
                    )
                })
                .when(show_headline, |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_center()
                            .text_color(palette.foreground.opacity(0.8))
                            .child(headline),
                    )
                })
                .when(show_uptime, |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .when(!show_headline, |this| this.ml_auto())
                            .child(lucide("clock").size(px(12.)))
                            .child(uptime.unwrap_or_else(|| "—".into())),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    pane.menu = None;
                    cx.notify();
                });
            }
        };
        match menu {
            PaneMenu::Options(position) => {
                let login = self.login.clone();
                let session = self.session.downgrade();
                let reload = {
                    let login = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = session
                            .update(cx, |session, cx| session.reload_room_emotes(&login, cx));
                    }
                };
                let channel_url = format!("https://www.twitch.tv/{login}");
                let logs_url = format!("{CHATLOGS_URL}/?channel={login}");
                let menu = Menu::new("pane-options-menu", dismiss)
                    .trigger(self.options_trigger.get())
                    .entry(MenuItem::new("Reload emotes", reload).icon("refresh-ccw"))
                    .separator()
                    .entry(
                        MenuItem::new("Open channel page", move |_, cx| cx.open_url(&channel_url))
                            .icon("external-link"),
                    )
                    .entry(
                        MenuItem::new("Open in Chatlogs", move |_, cx| cx.open_url(&logs_url))
                            .icon("external-link"),
                    )
                    .render(cx);
                Some(popup_at(*position, Anchor::TopRight, menu))
            }
            PaneMenu::Timeout {
                message,
                position,
                trigger,
            } => {
                let mut menu = Menu::new("timeout-menu", dismiss)
                    .trigger(*trigger)
                    .width(px(160.))
                    .entry(MenuEntry::Label("Timeout".into()));
                for (label, seconds) in TIMEOUT_PRESETS {
                    let session = self.session.downgrade();
                    let login = self.login.clone();
                    let message = message.clone();
                    menu = menu.entry(MenuItem::new(label, move |_, cx| {
                        let Some(user_id) = message.user_id.clone() else {
                            return;
                        };
                        let _ = session.update(cx, |session, cx| {
                            session
                                .moderate_user(
                                    &login,
                                    &user_id,
                                    &message.display_name,
                                    ModerationAction::Timeout(seconds),
                                    cx,
                                )
                                .detach();
                        });
                    }));
                }
                Some(popup_at(*position, Anchor::TopRight, menu.render(cx)))
            }
        }
    }

    fn render_empty(&self, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        let joined = self.room.read(cx).status == RoomStatus::Joined;
        let description = if joined {
            "Messages will appear here once chat activity starts.".to_owned()
        } else {
            format!("Connecting to #{}…", self.login)
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_8()
                    .child(
                        div()
                            .rounded_full()
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.muted.opacity(0.4))
                            .p_3()
                            .child(
                                lucide("messages-square")
                                    .size(px(20.))
                                    .text_color(palette.muted_foreground),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.foreground)
                                    .child("No messages yet"),
                            )
                            .child(
                                div()
                                    .max_w(px(320.))
                                    .text_center()
                                    .tw_text_sm()
                                    .text_color(palette.muted_foreground)
                                    .child(description),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_env(window, cx);
        self.sync_entries(cx);
        self.step_selection_scroll(window, cx);
        self.selection.begin_frame();
        self.step_resume_scroll(window);
        self.refresh_bodies(cx);
        let live = self.room.read(cx).stream.is_some();
        self.sync_uptime_timer(live, cx);
        let palette = *cx.palette();
        let has_entries = !self.entries.is_empty();
        let paused = has_entries && !self.following;

        let messages: AnyElement = if has_entries {
            list(
                self.list.clone(),
                cx.processor(|pane, index: usize, _, cx| pane.render_row(index, cx)),
            )
            .size_full()
            .into_any_element()
        } else {
            self.render_empty(cx)
        };

        div()
            .id(SharedString::from(format!("pane-{}", self.login)))
            .track_focus(&self.focus_handle)
            .key_context(SELECTION_KEY_CONTEXT)
            .on_action(cx.listener(|pane, _: &CopySelection, _, cx| pane.copy_selection(cx)))
            .on_action(cx.listener(|pane, _: &ClearSelection, _, cx| {
                if pane.selection.clear() {
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .size_full()
            .relative()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.chat_background)
            .child(self.render_header(cx))
            .children(self.render_stream_info(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.render_selection_listener(cx))
                    .child(messages)
                    .when(paused, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_3()
                                .flex()
                                .justify_center()
                                .px_3()
                                .child(
                                    button(
                                        "resume-scroll",
                                        ButtonVariant::Default,
                                        ButtonSize::Sm,
                                        cx,
                                    )
                                    .shadow_md()
                                    .on_click(cx.listener(|pane, _, _, cx| pane.resume_scroll(cx)))
                                    .child("Scrolling Paused"),
                                ),
                        )
                    }),
            )
            .children(self.render_reply_tray(cx))
            .child(self.composer.clone())
            .children(self.emote_picker.clone().map(|picker| {
                let entrance = motion::Entrance::new(
                    motion::presence_progress(motion::presence(
                        "emote-picker",
                        true,
                        motion::animate(motion::POPOVER_DURATION),
                        window,
                        cx,
                    )),
                    Some(motion::SlideFrom::Bottom),
                    motion::SLIDE_DISTANCE,
                );
                div()
                    .absolute()
                    .right(px(8.))
                    .bottom(px(64.) - entrance.offset_y)
                    .opacity(entrance.opacity)
                    .max_w(gpui_kit::relative(1.))
                    .child(picker)
            }))
            .children(self.render_menu(cx))
    }
}

const RESUME_SCROLL_DURATION: f32 = 0.3;

fn track_follow_state<V: 'static>(
    list: &ListState,
    view: WeakEntity<V>,
    apply: fn(&mut V, bool) -> bool,
) {
    list.set_scroll_handler(move |event, _, cx| {
        let following = event.is_following_tail || !event.is_scrolled;
        let _ = view.update(cx, |view, cx| {
            if apply(view, following) {
                cx.notify();
            }
        });
    });
}

#[derive(Clone, Copy)]
struct ResumeScroll {
    started_at: Instant,
    from: Pixels,
}

pub fn channel_avatar(login: &str, url: Option<&str>, size: Pixels, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    match url.filter(|url| !url.is_empty()) {
        Some(url) => remote_image(url.to_owned())
            .size(size)
            .flex_shrink_0()
            .rounded_full()
            .into_any_element(),
        None => div()
            .size(size)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(palette.primary.opacity(0.15))
            .text_size(size * (10. / 24.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.primary)
            .child(login.chars().take(2).collect::<String>().to_uppercase())
            .into_any_element(),
    }
}

pub fn format_stream_headline(
    title: &str,
    game: &str,
    show_title: bool,
    show_category: bool,
    live: bool,
) -> String {
    let mut parts = Vec::new();
    let title = title.trim();
    let game = game.trim();
    if show_category && !game.is_empty() {
        parts.push(game);
    }
    if show_title && !title.is_empty() {
        parts.push(title);
    }
    if !parts.is_empty() {
        return parts.join(" — ");
    }
    if !live {
        return "Offline".into();
    }
    if show_title {
        return "Untitled stream".into();
    }
    String::new()
}

pub fn format_stream_uptime(duration_ms: i64) -> String {
    let total = (duration_ms / 1000).max(0);
    let days = total / 86_400;
    let hours = (total % 86_400) / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

pub fn format_viewer_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn copy_text(text: impl Into<String>, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat_item(id: &str, user_id: &str, login: &str) -> TimelineItem {
        TimelineItem::chat(
            ChatMessage {
                id: id.to_owned(),
                channel: "forsen".to_owned(),
                room_id: None,
                source_room_id: None,
                user_id: Some(user_id.to_owned()),
                user_name: login.to_owned(),
                display_name: login.to_owned(),
                text: "hi".to_owned(),
                color: None,
                received_at: chrono::Utc::now(),
                badges: Vec::new(),
                badge_info: Vec::new(),
                emotes: Vec::new(),
                gifs: Vec::new(),
                reply: None,
                bits: None,
                deleted_at: None,
                flags: Default::default(),
            },
            false,
        )
    }

    #[test]
    fn hidden_users_are_filtered_without_touching_the_timeline() {
        let items = vec![
            chat_item("1", "10", "alice"),
            chat_item("2", "20", "nightbot"),
            chat_item("3", "30", "bob"),
        ];
        let hidden = BlockedUsers::from_entries([("20", "nightbot")]);
        let visible = visible_items(&items, &hidden);
        let visible: Vec<&str> = visible.iter().map(TimelineItem::id).collect();
        assert_eq!(visible, vec!["1", "3"]);
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn headline_matches_web_rules() {
        assert_eq!(format_stream_headline("", "", true, true, false), "Offline");
        assert_eq!(
            format_stream_headline("", "", true, true, true),
            "Untitled stream"
        );
        assert_eq!(format_stream_headline("", "", false, true, true), "");
        assert_eq!(
            format_stream_headline("Hi", "Chess", true, true, true),
            "Chess — Hi"
        );
    }

    #[test]
    fn uptime_and_viewers_format() {
        assert_eq!(format_stream_uptime(42_000), "42s");
        assert_eq!(format_stream_uptime(125_000), "2m");
        assert_eq!(format_stream_uptime(3_725_000), "1h 2m");
        assert_eq!(format_stream_uptime(90_000_000), "1d 1h");
        assert_eq!(format_viewer_count(1234567), "1,234,567");
        assert_eq!(format_viewer_count(999), "999");
    }
}

#[cfg(test)]
mod scroll_tests {
    use gpui_kit::{
        AppContext, Context, FollowMode, IntoElement, ListAlignment, ListState, ParentElement,
        Render, ScrollDelta, ScrollEvent, Styled, TestAppContext, Window, div, list, point, px,
        size,
    };

    use super::track_follow_state;

    struct Feed {
        list: ListState,
        following: bool,
        notified: usize,
    }

    impl Render for Feed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.list.clone(), |index, _, _| {
                div()
                    .h(px(20.))
                    .w_full()
                    .child(format!("row {index}"))
                    .into_any_element()
            })
            .size_full()
        }
    }

    #[gpui_kit::test]
    fn wheel_scrolling_updates_follow_state_without_reentrancy(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(200, ListAlignment::Bottom, px(100.));
        state.set_follow_mode(FollowMode::Tail);
        let feed = cx.new(|cx| {
            track_follow_state(&state, cx.weak_entity(), |feed: &mut Feed, following| {
                feed.notified += 1;
                let changed = feed.following != following;
                feed.following = following;
                changed
            });
            Feed {
                list: state.clone(),
                following: true,
                notified: 0,
            }
        });
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            let feed = feed.clone();
            cx.draw(
                point(px(0.), px(0.)),
                size(px(200.), px(200.)),
                move |_, _| feed.into_any_element(),
            );
        };

        draw(cx);
        cx.simulate_event(ScrollEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(400.))),
            ..Default::default()
        });
        draw(cx);
        assert!(feed.read_with(cx, |feed, _| feed.notified) > 0);
        assert!(!feed.read_with(cx, |feed, _| feed.following));

        cx.simulate_event(ScrollEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
            ..Default::default()
        });
        draw(cx);
        assert!(feed.read_with(cx, |feed, _| feed.following));
    }
}
