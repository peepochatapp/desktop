use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui_kit::base::ScrollbarHandle;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, FollowMode, FontWeight, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div, list,
    prelude::FluentBuilder, px, size,
};
use peepochat_config::AppConfig;
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_irc::threads::reply_for_message;
use peepochat_model::{AutomodHeldMessage, BlockedUsers, ChatMessage, TimelineEntry, TimelineItem};
use peepochat_twitch::profile_image::sized_profile_image_url;

use super::chatters::Chatters;
use super::composer::{Composer, ComposerEvent};
use super::emote_card::{EmoteHandler, EmoteMenu};
use super::emote_picker::{EmotePicker, EmotePickerEvent, PICKER_WIDTH};
use super::highlights::PingMatcher;
use super::link_menu::{LinkHandler, LinkMenu};
use super::modes::ModesMenu;
use super::presentation::{ChatMetrics, chat_font_family};
use super::reply_tray::ReplyTray;
use super::row::{
    BodyModel, ModerationContext, RowCallbacks, RowEnv, RowMenus, RowState, UserTarget,
    build_chat_body, build_system_details, lucide,
};
use super::selection::{ChatSelection, SelectionController};
use super::user_card::UserCard;
use crate::images::{ImageStore, remote_image};
use crate::session::{ModerationAction, NoticeLevel, Room, RoomStatus, Session, SessionEvent};
use crate::theme::{ActivePalette, Palette, radius, resolve_font_family, ui_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button, surface};
use crate::ui::menu::{
    Dismissible, Menu, MenuEntry, MenuItem, Phase, TriggerBounds, capture_bounds, popup_at,
};
use crate::ui::motion;
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;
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
const MAX_CACHED_BODIES: usize = 256;
const BODY_CACHE_MARGIN: usize = 64;
pub const SELECTION_KEY_CONTEXT: &str = "ChatPane";

gpui_kit::actions!(chat_pane, [CopySelection, ClearSelection]);

pub enum PaneEvent {
    SearchUser(String),
    JumpToMessage(String),
    Mention(String),
    RemoveFromSplit(String),
    HeaderPressed(Point<Pixels>),
    WatchStream(String),
    SwitchChat(String),
    ClosePlayer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerPaneHeader {
    pub chat_switcher: Vec<String>,
    pub can_watch: bool,
    pub is_watching: bool,
    pub close_player: bool,
}

pub(super) type ConfigSnapshot = (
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

pub(super) fn config_snapshot(config: &AppConfig) -> ConfigSnapshot {
    (
        config.chat.clone(),
        config.nicknames.clone(),
        config.highlights.clone(),
        config.twitch.account.clone(),
    )
}

pub(super) fn config_matches_snapshot(config: &AppConfig, snapshot: &ConfigSnapshot) -> bool {
    config.chat == snapshot.0
        && config.nicknames == snapshot.1
        && config.highlights == snapshot.2
        && config.twitch.account == snapshot.3
}

pub(super) struct Entry {
    pub(super) id: SharedString,
    pub(super) item: TimelineItem,
    pub(super) body: Option<Option<Rc<BodyModel>>>,
    ping: Option<Option<std::ops::Range<usize>>>,
    alternate: bool,
}

impl Entry {
    fn new(item: TimelineItem, alternate: bool, pings: &PingMatcher) -> Self {
        let id = SharedString::from(item.id().to_owned());
        let ping = entry_ping(&item, pings);
        Self {
            id,
            item,
            body: None,
            ping,
            alternate,
        }
    }

    pub(super) fn match_ping(&mut self, pings: &PingMatcher) {
        self.ping = entry_ping(&self.item, pings);
    }

    pub(super) fn row_state(&self) -> RowState {
        RowState {
            is_alternate: self.alternate,
            ping_range: self.ping.clone(),
        }
    }

    pub(super) fn body(
        &mut self,
        catalog: &EmoteCatalog,
        zero_width: bool,
        cached_bodies: &mut usize,
    ) -> Option<Rc<BodyModel>> {
        if self.body.is_none() {
            let body = match &self.item.entry {
                TimelineEntry::Chat(message) => Some(build_chat_body(message, catalog, zero_width)),
                TimelineEntry::System(message) => {
                    build_system_details(message, catalog, zero_width)
                }
                TimelineEntry::Automod(held) => {
                    Some(build_chat_body(&held.message, catalog, zero_width))
                }
                TimelineEntry::Suspicious(suspicious) => {
                    Some(build_chat_body(&suspicious.message, catalog, zero_width))
                }
            };
            self.body = Some(body.map(Rc::new));
            *cached_bodies += 1;
        }
        self.body.clone().flatten()
    }

    pub(super) fn copy_text(&self) -> String {
        let message = match &self.item.entry {
            TimelineEntry::System(message) => return message.text.clone(),
            TimelineEntry::Chat(message) => message.as_ref(),
            TimelineEntry::Automod(held) => &held.message,
            TimelineEntry::Suspicious(suspicious) => &suspicious.message,
        };
        format!("{}: {}", message.display_name, message.text)
    }
}

pub(super) enum TimelineSync {
    Reset,
    Splices(Vec<(std::ops::Range<usize>, usize)>),
}

pub(super) fn sync_entries_with_items(
    entries: &mut Vec<Entry>,
    items: &[TimelineItem],
    pings: &PingMatcher,
    cached_bodies: &mut usize,
) -> TimelineSync {
    if entries.is_empty() {
        if items.is_empty() {
            return TimelineSync::Splices(Vec::new());
        }
        let mut alternate = false;
        entries.reserve(items.len());
        for item in items {
            entries.push(Entry::new(item.clone(), alternate, pings));
            alternate = !alternate;
        }
        return TimelineSync::Splices(vec![(0..0, items.len())]);
    }
    if items.is_empty() {
        let len = entries.len();
        entries.clear();
        *cached_bodies = 0;
        return TimelineSync::Splices(vec![(0..len, 0)]);
    }

    if let Some(drop_front) = entries
        .iter()
        .position(|entry| entry.id.as_ref() == items[0].id())
    {
        let overlap = entries.len() - drop_front;
        if overlap <= items.len()
            && entries[drop_front..]
                .iter()
                .zip(&items[..overlap])
                .all(|(entry, item)| same_entry(&entry.item, item))
        {
            let mut splices = Vec::new();
            if drop_front > 0 {
                let dropped_bodies = entries[..drop_front]
                    .iter()
                    .filter(|entry| entry.body.is_some())
                    .count();
                *cached_bodies = cached_bodies.saturating_sub(dropped_bodies);
                entries.drain(..drop_front);
                splices.push((0..drop_front, 0));
            }
            let appended = items.len() - overlap;
            if appended > 0 {
                let mut alternate = entries.last().is_some_and(|entry| !entry.alternate);
                entries.reserve(appended);
                for item in &items[overlap..] {
                    entries.push(Entry::new(item.clone(), alternate, pings));
                    alternate = !alternate;
                }
                splices.push((overlap..overlap, appended));
            }
            return TimelineSync::Splices(splices);
        }
    }

    let new_ids: HashSet<&str> = items.iter().map(TimelineItem::id).collect();
    let old_ids: HashSet<SharedString> = entries.iter().map(|entry| entry.id.clone()).collect();

    let mut old = std::mem::take(entries).into_iter().peekable();
    let mut next: Vec<Entry> = Vec::with_capacity(items.len());
    let mut splices: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
    let mut index = 0usize;
    let mut new_index = 0usize;
    let mut reset = false;

    while old.peek().is_some() || new_index < items.len() {
        let current = old.peek();
        if let (Some(entry), Some(item)) = (current, items.get(new_index))
            && entry.id.as_ref() == item.id()
        {
            let mut entry = old.next().expect("peeked entry");
            if !same_entry(&entry.item, item) {
                if entry.body.is_some() {
                    *cached_bodies = cached_bodies.saturating_sub(1);
                }
                let alternate = entry.alternate;
                entry = Entry::new(item.clone(), alternate, pings);
                splices.push((index..index + 1, 1));
            }
            next.push(entry);
            index += 1;
            new_index += 1;
            continue;
        }
        if let Some(entry) = current
            && !new_ids.contains(entry.id.as_ref())
        {
            let mut removed = 0;
            while old
                .peek()
                .is_some_and(|entry| !new_ids.contains(entry.id.as_ref()))
            {
                if let Some(dropped) = old.next()
                    && dropped.body.is_some()
                {
                    *cached_bodies = cached_bodies.saturating_sub(1);
                }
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
                next.push(Entry::new(item.clone(), alternate, pings));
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
        *entries = items
            .iter()
            .map(|item| {
                let entry = Entry::new(item.clone(), alternate, pings);
                alternate = !alternate;
                entry
            })
            .collect();
        *cached_bodies = 0;
        return TimelineSync::Reset;
    }

    *entries = next;
    TimelineSync::Splices(splices)
}

fn count_new_messages(previous_ids: &[SharedString], entries: &[Entry]) -> usize {
    let previous_ids: HashSet<&SharedString> = previous_ids.iter().collect();
    entries
        .iter()
        .rev()
        .take_while(|entry| !previous_ids.contains(&entry.id))
        .filter(|entry| !entry.item.is_historical)
        .count()
}

fn paused_label(new_messages: usize) -> SharedString {
    match new_messages {
        0 => "Scrolling Paused".into(),
        1 => "1 New Message".into(),
        count => format!("{} New Messages", format_viewer_count(count as u64)).into(),
    }
}

pub(super) fn prune_offscreen_bodies(
    entries: &mut [Entry],
    cached_bodies: &mut usize,
    rendered_range: Option<(usize, usize)>,
) {
    if *cached_bodies <= MAX_CACHED_BODIES {
        return;
    }
    let Some((min_row, max_row)) = rendered_range else {
        return;
    };
    let keep_start = min_row.saturating_sub(BODY_CACHE_MARGIN);
    let keep_end = max_row.saturating_add(BODY_CACHE_MARGIN);
    for (index, entry) in entries.iter_mut().enumerate() {
        if (index < keep_start || index > keep_end) && entry.body.take().is_some() {
            *cached_bodies = cached_bodies.saturating_sub(1);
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

pub(crate) fn same_entry(left: &TimelineItem, right: &TimelineItem) -> bool {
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
    Emote(EmoteMenu),
    Link(LinkMenu),
    Options(Point<Pixels>),
    ChatSwitcher(Point<Pixels>),
    Timeout {
        message: Arc<ChatMessage>,
        position: Point<Pixels>,
        trigger: Option<Bounds<Pixels>>,
    },
}

#[derive(Clone, PartialEq)]
pub(super) struct EnvKey {
    look: crate::theme::Look,
    badges: usize,
    member_badges: usize,
    room_id: Option<String>,
    self_state: Option<peepochat_model::SelfChatState>,
    account: Option<(String, Vec<String>)>,
    hidden_users: Option<usize>,
    catalog: usize,
    scale_factor: u32,
    system_clock: peepochat_config::ClockFormat,
}

impl EnvKey {
    pub(super) fn matches(
        &self,
        session: &Entity<Session>,
        room: &Entity<Room>,
        window: &Window,
        cx: &App,
    ) -> bool {
        let room = room.read(cx);
        let session = session.read(cx);
        let account_matches = match (&self.account, session.account()) {
            (Some((id, scopes)), Some(account)) => *id == account.id && *scopes == account.scopes,
            (None, None) => true,
            _ => false,
        };
        self.look == *cx.look()
            && self.badges == Arc::as_ptr(&room.badges) as usize
            && self.member_badges == Arc::as_ptr(&session.member_badges()) as usize
            && self.room_id.as_deref() == room.room_id.as_deref()
            && self.self_state == room.self_state
            && account_matches
            && self.hidden_users
                == session
                    .hidden_users()
                    .map(|hidden| Arc::as_ptr(&hidden) as usize)
            && self.catalog == Arc::as_ptr(&room.catalog) as usize
            && self.scale_factor == window.scale_factor().to_bits()
            && self.system_clock == crate::clock::system(cx)
    }

    pub(super) fn new(
        session: &Entity<Session>,
        room: &Entity<Room>,
        window: &Window,
        cx: &App,
    ) -> Self {
        let room = room.read(cx);
        let session = session.read(cx);
        Self {
            look: cx.look().clone(),
            badges: Arc::as_ptr(&room.badges) as usize,
            member_badges: Arc::as_ptr(&session.member_badges()) as usize,
            room_id: room.room_id.clone(),
            self_state: room.self_state.clone(),
            account: session
                .account()
                .map(|account| (account.id.clone(), account.scopes.clone())),
            hidden_users: session
                .hidden_users()
                .map(|hidden| Arc::as_ptr(&hidden) as usize),
            catalog: Arc::as_ptr(&room.catalog) as usize,
            scale_factor: window.scale_factor().to_bits(),
            system_clock: crate::clock::system(cx),
        }
    }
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
    modes: Entity<ModesMenu>,
    pub(crate) hint_keys: crate::shell::hints::HintKeys,
    list: ListState,
    jump: Option<(String, Task<()>)>,
    entries: Vec<Entry>,
    cached_bodies: usize,
    rendered_range: Option<(usize, usize)>,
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
    player_header: PlayerPaneHeader,
    menu: Dismissible<PaneMenu>,
    emote_picker: Dismissible<Entity<EmotePicker>>,
    reply_tray: Option<ReplyTray>,
    reply_scroll: gpui_kit::ScrollHandle,
    following: bool,
    new_messages: usize,
    resume: Option<ResumeScroll>,
    scrollbar_moved: Rc<Cell<bool>>,
    uptime_task: Option<Task<()>>,
    selection: SelectionController,
    row_ids: Vec<SharedString>,
    options_trigger: TriggerBounds,
    switcher_trigger: TriggerBounds,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaneEvent> for ChatPane {}

impl Focusable for ChatPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.selection.focus_handle.clone()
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
        let modes = cx.new(|cx| ModesMenu::new(login.clone(), room.clone(), session.clone(), cx));
        let list = ListState::new(0, ListAlignment::Bottom, px(LIST_OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        track_follow_state(&list, cx.weak_entity(), |pane: &mut Self, following| {
            let changed = pane.following != following;
            pane.following = following;
            changed
        });
        let subscriptions = vec![
            cx.observe(&room, |_, _, cx| cx.notify()),
            cx.observe(&modes, |_, _, cx| cx.notify()),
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
            modes,
            list,
            jump: None,
            entries: Vec::new(),
            cached_bodies: 0,
            rendered_range: None,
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
            player_header: PlayerPaneHeader {
                can_watch: true,
                ..Default::default()
            },
            menu: Dismissible::default(),
            hint_keys: Default::default(),
            chatters_window: None,
            emote_picker: Dismissible::default(),
            reply_tray: None,
            reply_scroll: gpui_kit::ScrollHandle::new(),
            following: true,
            new_messages: 0,
            resume: None,
            scrollbar_moved: Rc::default(),
            uptime_task: None,
            selection: SelectionController::new(selection, cx),
            row_ids: Vec::new(),
            options_trigger: TriggerBounds::default(),
            switcher_trigger: TriggerBounds::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn login(&self) -> &str {
        &self.login
    }

    pub(crate) fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    #[cfg(test)]
    pub(crate) fn modes(&self) -> &Entity<ModesMenu> {
        &self.modes
    }

    pub(crate) fn set_hint_keys(
        &mut self,
        keys: crate::shell::hints::HintKeys,
        cx: &mut Context<Self>,
    ) {
        self.hint_keys = keys;
        self.composer.update(cx, |composer, cx| {
            composer.hint_keys = keys;
            cx.notify();
        });
        self.modes
            .update(cx, |modes, cx| modes.set_hint_keys(keys, cx));
        cx.notify();
    }

    pub fn set_removable(&mut self, removable: bool, cx: &mut Context<Self>) {
        if self.removable != removable {
            self.removable = removable;
            cx.notify();
        }
    }

    pub fn set_player_header(&mut self, header: PlayerPaneHeader, cx: &mut Context<Self>) {
        if self.player_header != header {
            self.player_header = header;
            if self.player_header.chat_switcher.len() < 2
                && matches!(self.menu.get(), Some(PaneMenu::ChatSwitcher(_)))
            {
                self.menu.close(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn on_hidden(&mut self) {
        self.uptime_task = None;
        self.reply_tray = None;
        if self.cached_bodies > 0 {
            for entry in &mut self.entries {
                entry.body = None;
            }
            self.cached_bodies = 0;
        }
        self.rendered_range = None;
        self.selection.state.clear_inactive_cache();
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
        if let Some(picker) = self.emote_picker.get() {
            if picker.focus_handle(cx).contains_focused(window, cx) {
                self.composer
                    .update(cx, |composer, cx| composer.focus(window, cx));
            }
            self.emote_picker.close(cx);
            cx.notify();
            return false;
        }
        let session = self.session.clone();
        let room = self.room.clone();
        let trigger = self.composer.read(cx).emote_trigger();
        let picker = cx.new(|cx| EmotePicker::new(session, room, trigger, window, cx));
        cx.subscribe_in(
            &picker,
            window,
            |pane, picker, event: &EmotePickerEvent, window, cx| match event {
                _ if pane.emote_picker.get() != Some(picker) => {}
                EmotePickerEvent::Pick(code) => {
                    let code = code.clone();
                    pane.composer
                        .update(cx, |composer, cx| composer.append_token(&code, window, cx));
                }
                EmotePickerEvent::Menu(menu) => {
                    pane.menu.open(PaneMenu::Emote(menu.clone()));
                    cx.notify();
                }
                EmotePickerEvent::Dismiss => {
                    pane.emote_picker.close(cx);
                    pane.composer
                        .update(cx, |composer, cx| composer.focus(window, cx));
                    cx.notify();
                }
            },
        )
        .detach();
        self.emote_picker.open(picker);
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
        let timeout_menu = {
            let weak = weak.clone();
            move |message: Arc<ChatMessage>,
                  position: Point<Pixels>,
                  trigger: Option<Bounds<Pixels>>,
                  _: &mut Window,
                  cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    let open = matches!(
                        pane.menu.get(),
                        Some(PaneMenu::Timeout { message: current, .. }) if current.id == message.id
                    );
                    pane.menu.set(
                        (!open).then_some(PaneMenu::Timeout {
                            message,
                            position,
                            trigger,
                        }),
                        cx,
                    );
                    cx.notify();
                });
            }
        };
        let link_menu: LinkHandler = {
            let weak = weak.clone();
            Box::new(move |menu, _, cx| {
                let _ = weak.update(cx, |pane, cx| {
                    pane.menu.open(PaneMenu::Link(menu));
                    cx.notify();
                });
            })
        };
        let emote: EmoteHandler = Box::new(move |menu, button, window, cx| {
            let _ = weak.update(cx, |pane, cx| {
                if button == gpui_kit::MouseButton::Right {
                    pane.menu.open(PaneMenu::Emote(menu));
                } else {
                    pane.menu.close(cx);
                    menu.open(&pane.session, window, cx);
                }
                cx.notify();
            });
        });
        Self::row_callbacks(
            login,
            session,
            Box::new(open_user),
            Box::new(reply),
            RowMenus {
                emote,
                link: link_menu,
                timeout: Box::new(timeout_menu),
            },
            cx,
        )
    }

    pub(crate) fn row_callbacks<V: 'static>(
        login: &str,
        session: &Entity<Session>,
        open_user: super::row::UserHandler,
        reply: super::row::MessageHandler,
        menus: RowMenus,
        cx: &Context<V>,
    ) -> Rc<RowCallbacks> {
        let weak = cx.weak_entity();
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
            menus,
            open_user,
            reply,
            delete: Box::new(delete),
            ban: Box::new(ban),
            automod: Box::new(automod),
            automod_pending,
        })
    }

    pub(crate) fn build_env(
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
            search: None,
            jump: None,
            palette: *cx.palette(),
            metrics: ChatMetrics::from_config(&config.chat),
            font_family: resolve_font_family(&chat_font_family(&config.chat, ui_font(cx)), cx),
            timestamp_clock: config
                .chat
                .message_timestamp_format
                .for_messages(crate::clock::system(cx)),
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

    fn refresh_env(&mut self, window: &Window, cx: &mut Context<Self>) {
        let config_changed = {
            let config = self.session.read(cx).config();
            !config_matches_snapshot(config, &self.config_snapshot)
        };
        if !config_changed
            && self
                .env_key
                .as_ref()
                .is_some_and(|key| key.matches(&self.session, &self.room, window, cx))
        {
            return;
        }
        let key = EnvKey::new(&self.session, &self.room, window, cx);
        let config = self.session.read(cx).config().clone();
        if config_changed {
            self.config_snapshot = config_snapshot(&config);
            self.pings = Rc::new(PingMatcher::for_row_highlights(&config));
            for entry in &mut self.entries {
                entry.match_ping(&self.pings);
            }
        }
        let callbacks = self.env.callbacks.clone();
        self.env = Rc::new(Self::build_env(
            &config,
            &self.session,
            &self.room,
            callbacks,
            self.selection.state.clone(),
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
            self.cached_bodies = 0;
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
        if !self.following {
            self.new_messages += count_new_messages(&self.row_ids, &self.entries);
        }
        self.row_ids.clear();
        self.row_ids
            .extend(self.entries.iter().map(|entry| entry.id.clone()));
        self.selection.state.set_order(self.row_ids.iter().cloned());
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
        let pings = self.pings.clone();
        match sync_entries_with_items(&mut self.entries, items, &pings, &mut self.cached_bodies) {
            TimelineSync::Reset => {
                self.list.reset(self.entries.len());
                if self.following {
                    self.list.set_follow_mode(FollowMode::Tail);
                }
            }
            TimelineSync::Splices(splices) => {
                if !self.following
                    && self.list.logical_scroll_top().item_ix == self.list.item_count()
                {
                    self.list
                        .scroll_by(-self.list.viewport_bounds().size.height);
                }
                for (range, count) in splices {
                    self.list.splice(range, count);
                }
            }
        }
    }

    pub(crate) fn channel_url(&self) -> String {
        format!("https://www.twitch.tv/{}", self.login)
    }

    pub(crate) fn logs_url(&self) -> String {
        format!("{CHATLOGS_URL}/?channel={}", self.login)
    }

    pub(crate) fn toggle_chat_modes(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.menu.close(cx);
        self.modes.update(cx, |modes, cx| modes.toggle(cx));
        cx.notify();
    }

    fn channel<'a>(&self, cx: &'a App) -> Option<&'a peepochat_config::TwitchChannel> {
        self.session.read(cx).channel(&self.login)
    }

    pub(crate) fn open_chatters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self
            .channel(cx)
            .and_then(|channel| channel.display_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.login.clone());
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

    pub(crate) fn open_user_card(
        &mut self,
        target: UserTarget,
        position: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu.close(cx);
        cx.notify();
        let (initial, minimum) =
            UserCard::window_sizes(&target, self.session.read(cx), self.room.read(cx));
        let options = windows::floating_options(window, position, initial, minimum, cx);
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
        let element = tray.render(&self.env, &self.composer, &self.reply_scroll);
        self.reply_tray = Some(tray);
        Some(element)
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        self.rendered_range = Some(match self.rendered_range {
            Some((min, max)) => (min.min(index), max.max(index)),
            None => (index, index),
        });
        let Some(entry) = self.entries.get_mut(index) else {
            return div().into_any_element();
        };
        let state = entry.row_state();
        let catalog = &self.room.read(cx).catalog;
        let body = entry.body(catalog, self.body_key.1, &mut self.cached_bodies);
        let row = self.env.render_item(&entry.item, body.as_deref(), &state);
        if self
            .jump
            .as_ref()
            .is_some_and(|(id, _)| id == entry.item.id())
        {
            div()
                .relative()
                .child(row)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(cx.palette().primary.opacity(0.22)),
                )
                .into_any_element()
        } else {
            row
        }
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selection.state.has_selection() {
            cx.propagate();
            return;
        }
        let entries = &self.entries;
        let text = self.selection.state.copy_text(&self.row_ids, |index| {
            entries
                .get(index)
                .map_or_else(String::new, Entry::copy_text)
        });
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    #[cfg(test)]
    pub(crate) fn jump_position(&self) -> Option<(&str, usize)> {
        self.jump
            .as_ref()
            .map(|(id, _)| (id.as_str(), self.list.logical_scroll_top().item_ix))
    }

    pub(crate) fn jump_to_message(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sync_entries(cx);
        self.jump = None;
        let Some(index) = self.entries.iter().position(|entry| entry.item.id() == id) else {
            self.session.update(cx, |session, cx| {
                session.notice(
                    NoticeLevel::Error,
                    "This message is no longer available in chat.",
                    cx,
                )
            });
            cx.notify();
            return;
        };
        self.resume = None;
        self.following = false;
        self.list.scroll_to(gpui_kit::ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        self.jump = Some((
            id.to_owned(),
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |pane, cx| {
                    pane.jump = None;
                    cx.notify();
                });
            }),
        ));
        cx.notify();
    }

    pub(crate) fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.resume = None;
        self.jump = None;
        self.following = true;
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    pub(crate) fn toggle_scrolling(&mut self, cx: &mut Context<Self>) {
        if self.following {
            self.resume = None;
            self.following = false;
            self.list.set_follow_mode(FollowMode::Normal);
            cx.notify();
        } else {
            self.resume_scroll(cx);
        }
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
        let channel = self.channel(cx);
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
                .text_color(palette.live_foreground)
                .child("LIVE")
                .child(
                    lucide(if expanded {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    })
                    .size(px(12.))
                    .text_color(palette.live_foreground),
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
                            .child(label),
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
                    .when(self.player_header.chat_switcher.len() >= 2, |this| {
                        let switcher_open =
                            matches!(self.menu.get(), Some(PaneMenu::ChatSwitcher(_)));
                        this.child(
                            surface("pane-chat-switcher")
                                .colors(
                                    if switcher_open {
                                        palette.foreground.opacity(0.1)
                                    } else {
                                        gpui_kit::transparent_black()
                                    },
                                    palette.accent,
                                )
                                .foreground(
                                    if switcher_open {
                                        palette.foreground
                                    } else {
                                        palette.muted_foreground
                                    },
                                    palette.foreground,
                                )
                                .relative()
                                .h(px(24.))
                                .px_1()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .tw_rounded_md()
                                .cursor_pointer()
                                .app_tooltip(Tooltip::text("Switch chat"))
                                .child(capture_bounds(self.switcher_trigger.clone()))
                                .child(lucide("messages-square").size(px(14.)))
                                .child(lucide("chevron-down").size(px(12.)))
                                .on_click(cx.listener(
                                    |pane, event: &gpui_kit::ClickEvent, _, cx| {
                                        if matches!(
                                            pane.menu.get(),
                                            Some(PaneMenu::ChatSwitcher(_))
                                        ) {
                                            pane.menu.close(cx);
                                        } else {
                                            pane.menu
                                                .open(PaneMenu::ChatSwitcher(event.position()));
                                        }
                                        cx.notify();
                                    },
                                )),
                        )
                    })
                    .when(self.modes.read(cx).is_visible(cx), |this| {
                        this.child(self.modes.clone())
                    })
                    .child(
                        icon_button("pane-options", "ellipsis")
                            .relative()
                            .child(capture_bounds(self.options_trigger.clone()))
                            .on_click(cx.listener(|pane, event: &gpui_kit::ClickEvent, _, cx| {
                                if matches!(pane.menu.get(), Some(PaneMenu::Options(_))) {
                                    pane.menu.close(cx);
                                } else {
                                    pane.menu.open(PaneMenu::Options(event.position()));
                                }
                                cx.notify();
                            })),
                    )
                    .when(self.removable, |this| {
                        this.child(icon_button("pane-remove", "x").on_click(cx.listener(
                            |pane, _, _, cx| {
                                cx.emit(PaneEvent::RemoveFromSplit(pane.login.clone()));
                            },
                        )))
                    })
                    .when(self.player_header.close_player, |this| {
                        this.child(
                            icon_button("pane-close-player", "x")
                                .app_tooltip(Tooltip::text("Close player"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(PaneEvent::ClosePlayer);
                                })),
                        )
                    }),
            )
    }

    fn render_stream_info(&self, cx: &App) -> Option<AnyElement> {
        if !self.stream_info_expanded {
            return None;
        }
        let palette = *cx.palette();
        let config = &self.session.read(cx).config().chat.stream_info;
        let room = self.room.read(cx);
        let stream = room.stream.as_ref();
        let live = stream.is_some();
        let (title, category) = if let Some(stream) = stream {
            (stream.title.as_str(), stream.game_name.as_str())
        } else if let Some(info) = &room.offline_info {
            (info.title.as_str(), info.game_name.as_str())
        } else {
            ("", "")
        };
        let headline = format_stream_headline(
            title,
            category,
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
        let uptime = stream.map(|stream| {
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
                .when_some(stream.filter(|_| show_viewers), |this, stream| {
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
                            .id("stream-headline")
                            .child(headline.clone())
                            .app_tooltip(stream_tooltip(
                                headline,
                                stream.map(|s| s.thumbnail_url.clone()),
                            )),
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

    fn render_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (menu, phase) = self.menu.visible(window, cx)?;
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |pane, cx| {
                    pane.menu.close(cx);
                    cx.notify();
                });
            }
        };
        match menu {
            PaneMenu::Emote(menu) => Some(menu.render(weak, &self.session, phase, dismiss, cx)),
            PaneMenu::Link(menu) => Some(menu.render(&self.session, phase, dismiss, cx)),
            PaneMenu::Options(position) => {
                let login = self.login.clone();
                let session = self.session.downgrade();
                let open_chatters = {
                    let weak = weak.clone();
                    move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |pane, cx| pane.open_chatters(window, cx));
                    }
                };
                let mut actions = vec![MenuItem::new("Chatters", open_chatters).icon("users")];
                if self.player_header.can_watch {
                    let watch_weak = weak.clone();
                    let watch_login = login.clone();
                    actions.push(
                        MenuItem::new(
                            if self.player_header.is_watching {
                                "Go to stream"
                            } else {
                                "Watch"
                            },
                            move |_, cx| {
                                let _ = watch_weak.update(cx, |_, cx| {
                                    cx.emit(PaneEvent::WatchStream(watch_login.clone()));
                                });
                            },
                        )
                        .icon("play"),
                    );
                }
                let reload = {
                    let login = login.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = session
                            .update(cx, |session, cx| session.reload_room_emotes(&login, cx));
                    }
                };
                let channel_url = self.channel_url();
                let logs_url = self.logs_url();
                use crate::shell::hotkeys;
                let with_hint = |item, action: &dyn gpui_kit::Action| {
                    self.hint_keys.menu_item(item, action, cx)
                };
                let menu = Menu::new("pane-options-menu", dismiss)
                    .phase(phase)
                    .trigger(self.options_trigger.get())
                    .entry(MenuEntry::Actions(actions))
                    .separator()
                    .entry(with_hint(
                        MenuItem::new("Reload emotes", reload).icon("refresh-ccw"),
                        &hotkeys::ReloadEmotes,
                    ))
                    .separator()
                    .entry(with_hint(
                        MenuItem::new("Open channel page", move |_, cx| cx.open_url(&channel_url))
                            .icon("external-link"),
                        &hotkeys::OpenTwitch,
                    ))
                    .entry(with_hint(
                        MenuItem::new("Open in Chatlogs", move |_, cx| cx.open_url(&logs_url))
                            .icon("external-link"),
                        &hotkeys::OpenChatlogs,
                    ))
                    .render(cx);
                let anchor = self.options_trigger.get().map_or(*position, |bounds| {
                    gpui_kit::point(bounds.right(), bounds.bottom() + px(2.))
                });
                Some(popup_at(anchor, Anchor::TopRight, menu))
            }
            PaneMenu::ChatSwitcher(position) => {
                let palette = *cx.palette();
                let session = self.session.read(cx);
                let mut menu = Menu::new("pane-chat-switcher-menu", dismiss)
                    .phase(phase)
                    .width(px(224.))
                    .trigger(self.switcher_trigger.get())
                    .entry(MenuEntry::Label("Show chat for".into()));
                for login in &self.player_header.chat_switcher {
                    let channel = session.channel(login);
                    let label = channel
                        .and_then(|c| c.display_name.clone())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| login.clone());
                    let profile = channel.and_then(|c| c.profile_image_url.clone());
                    let viewers = session
                        .room(login)
                        .and_then(|room| room.read(cx).stream.as_ref().map(|s| s.viewer_count));
                    let target = login.clone();
                    let switch_weak = weak.clone();
                    let mut item = MenuItem::new(label, move |_, cx| {
                        let _ = switch_weak.update(cx, |_, cx| {
                            cx.emit(PaneEvent::SwitchChat(target.clone()));
                        });
                    })
                    .leading(channel_avatar(
                        login,
                        profile.as_deref(),
                        px(18.),
                        cx,
                    ));
                    if let Some(count) = viewers {
                        item = item.trailing(
                            div()
                                .flex_shrink_0()
                                .tw_text_xs()
                                .text_color(palette.live)
                                .child(format_viewer_count(count)),
                        );
                    }
                    menu = menu.entry(MenuEntry::Radio(item, login == &self.login));
                }
                let anchor = self.switcher_trigger.get().map_or(*position, |bounds| {
                    gpui_kit::point(bounds.right(), bounds.bottom() + px(2.))
                });
                Some(popup_at(anchor, Anchor::TopRight, menu.render(cx)))
            }
            PaneMenu::Timeout {
                message,
                position,
                trigger,
            } => Some(Self::timeout_menu(
                &self.session,
                &self.login,
                message,
                *position,
                *trigger,
                Menu::new("timeout-menu", dismiss).phase(phase),
                cx,
            )),
        }
    }

    pub(crate) fn timeout_menu(
        session: &Entity<Session>,
        login: &str,
        message: &Arc<ChatMessage>,
        position: Point<Pixels>,
        trigger: Option<Bounds<Pixels>>,
        menu: Menu,
        cx: &App,
    ) -> AnyElement {
        let mut menu = menu
            .trigger(trigger)
            .width(px(160.))
            .entry(MenuEntry::Label("Timeout".into()));
        for (label, seconds) in TIMEOUT_PRESETS {
            let session = session.downgrade();
            let login = login.to_owned();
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
        popup_at(position, Anchor::TopRight, menu.render(cx))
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
        prune_offscreen_bodies(
            &mut self.entries,
            &mut self.cached_bodies,
            self.rendered_range,
        );
        self.rendered_range = None;
        self.refresh_env(window, cx);
        self.sync_entries(cx);
        self.selection.begin_frame(&self.list, window, cx);
        if self.scrollbar_moved.take() {
            self.resume = None;
            self.following = self.list.is_following_tail()
                || self.scroll_top() >= self.list.max_offset_for_scrollbar().y - px(1.);
        }
        if self.following || self.entries.is_empty() {
            self.new_messages = 0;
        }
        if self.following && self.resume.is_none() && !self.list.is_following_tail() {
            self.list.set_follow_mode(FollowMode::Tail);
        }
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

        let can_attach = self.composer.read(cx).can_attach(cx);
        let picker = self
            .emote_picker
            .visible(window, cx)
            .map(|(picker, phase)| (picker.clone(), phase));

        div()
            .id(SharedString::from(format!("pane-{}", self.login)))
            .when(can_attach, |this| {
                this.on_drop(cx.listener(|pane, paths: &ExternalPaths, window, cx| {
                    cx.stop_propagation();
                    pane.composer.update(cx, |composer, cx| {
                        composer.attach_paths(paths.paths(), window, cx)
                    });
                }))
            })
            .track_focus(&self.selection.focus_handle)
            .key_context(SELECTION_KEY_CONTEXT)
            .on_action(cx.listener(|pane, _: &CopySelection, _, cx| pane.copy_selection(cx)))
            .on_action(
                cx.listener(|pane, _: &gpui_kit::component::input::Copy, _, cx| {
                    pane.copy_selection(cx)
                }),
            )
            .on_action(cx.listener(|pane, _: &ClearSelection, _, cx| {
                if pane.selection.state.clear() {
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
                    .child(self.selection.listener(|pane| &mut pane.selection, cx))
                    .child(messages)
                    .when(has_entries, |this| {
                        this.child(vertical_scrollbar(
                            "chat-scrollbar",
                            &PaneScroll {
                                list: self.list.clone(),
                                moved: self.scrollbar_moved.clone(),
                            },
                        ))
                    })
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
                                    .block_mouse_except_scroll()
                                    .on_click(cx.listener(|pane, _, _, cx| pane.resume_scroll(cx)))
                                    .relative()
                                    .child(paused_label(self.new_messages))
                                    .children(
                                        self.hint_keys
                                            .badge(&crate::shell::hotkeys::ToggleScrolling, cx),
                                    ),
                                ),
                        )
                    }),
            )
            .children(self.render_reply_tray(cx))
            .child(self.composer.clone())
            .children(picker.map(|(picker, phase)| {
                let progress = match phase {
                    Phase::Open => motion::presence_progress(motion::presence(
                        "emote-picker",
                        true,
                        motion::animate(motion::POPOVER_DURATION),
                        window,
                        cx,
                    )),
                    Phase::Closing(opacity) => opacity,
                };
                let entrance = motion::Entrance::new(
                    progress,
                    Some(motion::SlideFrom::Bottom),
                    motion::SLIDE_DISTANCE,
                );
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .bottom(px(64.) - entrance.offset_y)
                    .opacity(entrance.opacity)
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .relative()
                            .w(px(PICKER_WIDTH))
                            .max_w_full()
                            .child(picker)
                            .when(!phase.is_open(), |this| {
                                this.child(div().absolute().inset_0().occlude())
                            }),
                    )
            }))
            .children(self.render_menu(window, cx))
            .when(can_attach, |this| this.child(render_drop_overlay(&palette)))
    }
}

fn render_drop_overlay(palette: &Palette) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .p_2()
        .invisible()
        .drag_over::<ExternalPaths>(|style, _, _, _| style.visible())
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .tw_rounded_lg()
                .border_2()
                .border_dashed()
                .border_color(palette.primary)
                .bg(palette.background.opacity(0.85))
                .tw_text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.foreground)
                .child(lucide("upload").size(px(24.)))
                .child("Drop to attach"),
        )
        .into_any_element()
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

#[derive(Clone)]
struct PaneScroll {
    list: ListState,
    moved: Rc<Cell<bool>>,
}

impl ScrollbarHandle for PaneScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        self.list.scroll_px_offset_for_scrollbar()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.list.set_offset_from_scrollbar(offset);
        self.moved.set(true);
    }

    fn content_size(&self) -> gpui_kit::Size<Pixels> {
        self.list.viewport_bounds().size + self.list.max_offset_for_scrollbar().into()
    }

    fn start_drag(&self) {
        self.list.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.list.scrollbar_drag_ended();
        self.moved.set(true);
    }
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
            .sized_variant(sized_profile_image_url)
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

fn stream_preview_url(template: &str, minute: i64) -> String {
    let url = template
        .replace("{width}", "320")
        .replace("{height}", "180");
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}t={minute}")
}

fn stream_tooltip(headline: String, thumbnail: Option<String>) -> Tooltip {
    let headline = SharedString::from(headline);
    Tooltip::element(move |_, cx| {
        let preview = thumbnail
            .as_deref()
            .filter(|url| !url.is_empty() && UiPrefs::state(cx).stream_tooltip_preview)
            .map(|url| SharedString::from(stream_preview_url(url, Utc::now().timestamp() / 60)))
            .filter(|url| {
                matches!(
                    ImageStore::get(url, cx),
                    crate::images::ImageStatus::Ready(_)
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(preview, |this, url| {
                this.child(
                    remote_image(url)
                        .w(px(320.))
                        .h(px(180.))
                        .corner_radius(radius(4.)),
                )
            })
            .child(headline.clone())
    })
    .placement(gpui_kit::base::Placement::Bottom)
    .max_width(px(344.))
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
                channel: "forsen".into(),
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
    fn stream_preview_resolves_dimensions_and_refreshes_each_minute() {
        assert_eq!(
            stream_preview_url("https://example.org/{width}x{height}.jpg", 42),
            "https://example.org/320x180.jpg?t=42"
        );
        assert_eq!(
            stream_preview_url("https://example.org/live.jpg?a=b", 43),
            "https://example.org/live.jpg?a=b&t=43"
        );
    }

    #[test]
    fn headline_matches_web_rules() {
        assert_eq!(
            format_stream_headline("Hi", "Chess", true, true, false),
            "Chess — Hi"
        );
        assert_eq!(
            format_stream_headline("Hi", "Chess", false, true, false),
            "Chess"
        );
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

    #[test]
    fn timeline_sync_handles_fast_path_front_drain_tail_append_and_in_place_updates() {
        let pings = PingMatcher::for_row_highlights(&AppConfig::default());
        let mut entries = Vec::new();
        let mut cached_bodies = 0;

        let initial = vec![
            chat_item("1", "10", "alice"),
            chat_item("2", "20", "bob"),
            chat_item("3", "30", "carol"),
        ];
        let sync = sync_entries_with_items(&mut entries, &initial, &pings, &mut cached_bodies);
        assert!(matches!(sync, TimelineSync::Splices(ref s) if *s == vec![(0..0, 3)]));
        entries[0].body = Some(None);
        entries[1].body = Some(None);
        cached_bodies = 2;

        let shifted = vec![
            initial[1].clone(),
            initial[2].clone(),
            chat_item("4", "40", "dave"),
        ];
        let sync = sync_entries_with_items(&mut entries, &shifted, &pings, &mut cached_bodies);
        assert!(matches!(sync, TimelineSync::Splices(ref s) if *s == vec![(0..1, 0), (2..2, 1)]));
        assert_eq!(cached_bodies, 1);
        assert_eq!(
            entries.iter().map(|e| e.alternate).collect::<Vec<_>>(),
            vec![true, false, true]
        );

        let replaced = vec![
            chat_item("2", "20", "bob"),
            shifted[1].clone(),
            shifted[2].clone(),
        ];
        let sync = sync_entries_with_items(&mut entries, &replaced, &pings, &mut cached_bodies);
        assert!(matches!(sync, TimelineSync::Splices(ref s) if *s == vec![(0..1, 1)]));
        assert_eq!(cached_bodies, 0);
        assert!(entries[0].alternate);
    }

    #[test]
    fn new_messages_only_count_unseen_live_tail_entries() {
        let pings = PingMatcher::for_row_highlights(&AppConfig::default());
        let entries = |items: &[(&str, bool)]| -> Vec<Entry> {
            items
                .iter()
                .map(|(id, historical)| {
                    let mut item = chat_item(id, "10", "alice");
                    item.is_historical = *historical;
                    Entry::new(item, false, &pings)
                })
                .collect()
        };
        let previous: Vec<SharedString> = vec!["1".into(), "2".into(), "3".into()];
        let count = |items: &[(&str, bool)]| count_new_messages(&previous, &entries(items));

        assert_eq!(count(&[("1", false), ("2", false), ("3", false)]), 0);
        assert_eq!(count(&[("0", true), ("1", false), ("3", false)]), 0);
        assert_eq!(count(&[("3", false), ("4", false), ("5", false)]), 2);
        assert_eq!(count(&[("1", false), ("2", false), ("4", false)]), 1);
        assert_eq!(count(&[("2", false), ("1", false), ("4", false)]), 1);
        assert_eq!(count(&[("3", false), ("4", true), ("5", false)]), 1);
        assert_eq!(count(&[("8", false), ("9", false)]), 2);
    }

    #[test]
    fn paused_label_pluralizes_new_messages() {
        assert_eq!(paused_label(0), "Scrolling Paused");
        assert_eq!(paused_label(1), "1 New Message");
        assert_eq!(paused_label(2), "2 New Messages");
        assert_eq!(paused_label(1234), "1,234 New Messages");
    }

    #[test]
    fn prune_offscreen_bodies_keeps_visible_window_and_drops_distant_rows() {
        let pings = PingMatcher::for_row_highlights(&AppConfig::default());
        let mut entries: Vec<Entry> = (0..400)
            .map(|i| {
                let mut entry = Entry::new(chat_item(&i.to_string(), "1", "a"), i % 2 == 1, &pings);
                entry.body = Some(None);
                entry
            })
            .collect();
        let mut cached = entries.len();
        prune_offscreen_bodies(&mut entries, &mut cached, Some((200, 220)));

        assert_eq!(
            cached,
            (220 + BODY_CACHE_MARGIN) - (200 - BODY_CACHE_MARGIN) + 1
        );
        assert!(entries[0].body.is_none());
        assert!(entries[200 - BODY_CACHE_MARGIN - 1].body.is_none());
        assert!(entries[200 - BODY_CACHE_MARGIN].body.is_some());
        assert!(entries[220 + BODY_CACHE_MARGIN].body.is_some());
        assert!(entries[220 + BODY_CACHE_MARGIN + 1].body.is_none());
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
    fn scroll_shortcuts_hold_position_on_append_and_return_to_live_chat(cx: &mut TestAppContext) {
        use crate::shell::hotkeys;
        use crate::windows::tests::{counted_workspace, push_chat};
        let config = peepochat_config::ops::set_active_channel(&Default::default(), "channel");
        let app = counted_workspace(config, cx);
        let main = cx.windows()[0];
        let pane = app
            .workspace
            .read_with(cx, |workspace, _| workspace.pane_for("channel").unwrap());
        push_chat(&app.session, "channel", 0..50, cx);
        let top = pane.read_with(cx, |pane, _| pane.scroll_top());
        assert!(top > px(0.));
        cx.dispatch_action(main, hotkeys::ToggleScrolling);
        push_chat(&app.session, "channel", 50..53, cx);
        pane.read_with(cx, |pane, _| {
            assert!(!pane.following);
            assert_eq!(pane.new_messages, 3);
            assert!((pane.scroll_top() - top).abs() < px(1.));
        });
        cx.dispatch_action(main, hotkeys::JumpToLatest);
        pane.read_with(cx, |pane, _| {
            assert!(pane.following && pane.list.is_following_tail());
            assert_eq!(pane.new_messages, 0);
            assert!(pane.scroll_top() > top);
        });
        cx.dispatch_action(main, hotkeys::ToggleScrolling);
        cx.dispatch_action(main, hotkeys::ToggleScrolling);
        assert!(pane.read_with(cx, |pane, _| pane.following));
    }

    #[gpui_kit::test]
    fn emote_picker_fits_the_pane_at_the_minimum_window_size(cx: &mut TestAppContext) {
        use super::PICKER_WIDTH;
        use crate::windows::MAIN_MIN_SIZE;
        use crate::windows::tests::workspace;
        use gpui_kit::base::test_support::find;
        use gpui_kit::{SharedString, VisualTestContext};
        use peepochat_model::{CatalogEmote, EmoteImage, EmoteProvider};
        use std::sync::Arc;

        let (_dir, main, workspace, session) = workspace(cx);
        let emotes: Vec<_> = (0..16)
            .map(|index| {
                Arc::new(CatalogEmote {
                    id: index.to_string(),
                    code: format!("wave{index}"),
                    provider: EmoteProvider::Twitch,
                    image: EmoteImage::single(String::new()),
                    zero_width: false,
                    listed: true,
                    animated: None,
                    owner: None,
                    aliases: Vec::new(),
                })
            })
            .collect();
        let room = session.read_with(cx, |session, _| session.room("channel").unwrap());
        room.update(cx, |room, _| {
            room.catalog = Arc::new(
                peepochat_emotes::catalog::EmoteCatalog::from_sets_and_twitch(
                    &Default::default(),
                    &emotes,
                    &Default::default(),
                ),
            );
        });
        let pane = workspace.read_with(cx, |workspace, _| workspace.pane_for("channel").unwrap());
        let mut view = VisualTestContext::from_window(main, cx);
        view.update(|window, cx| {
            pane.update(cx, |pane, cx| pane.toggle_emote_picker(window, cx));
        });
        view.run_until_parked();
        view.simulate_input("wave");
        for (window_width, picker_width) in [(1000., PICKER_WIDTH), (400., 314.)] {
            cx.simulate_window_resize(main, size(px(window_width), MAIN_MIN_SIZE.height));
            view.run_until_parked();
            view.update(|window, _| {
                let picker = find(window, &[], &"emote-picker".into()).unwrap().bounds();
                assert_eq!(picker.size.width, px(picker_width));
                assert_eq!(picker.right(), px(window_width - 8.));
                for index in 0..emotes.len() {
                    let id = SharedString::from(format!("picker-Twitch-{index}"));
                    let cell = find(window, &[], &id.into()).unwrap().bounds();
                    assert!(cell.left() >= picker.left() && cell.right() <= picker.right());
                }
            });
        }
    }

    #[gpui_kit::test]
    fn resume_button_does_not_click_the_reply_underneath(cx: &mut TestAppContext) {
        use crate::shell::hotkeys;
        use crate::windows::tests::{click, counted_workspace, push_chat};
        use gpui_kit::VisualTestContext;
        use gpui_kit::base::test_support::find;
        let config = peepochat_config::ops::set_active_channel(&Default::default(), "channel");
        let app = counted_workspace(config, cx);
        let main = cx.windows()[0];
        let pane = app
            .workspace
            .read_with(cx, |workspace, _| workspace.pane_for("channel").unwrap());
        push_chat(&app.session, "channel", 0..50, cx);
        let body = "word\\s".repeat(60);
        let messages = peepochat_irc::recent::parse_recent_chat_messages(
            &[format!(
                "@id=answer;reply-parent-msg-id=channel-1;reply-parent-user-login=bob;reply-parent-display-name=Bob;reply-parent-msg-body={body} :alice!alice@alice.tmi.twitch.tv PRIVMSG #channel :@Bob hi"
            )],
            chrono::Utc::now(),
        );
        app.session.update(cx, |session, cx| {
            session.handle_read_events(
                messages
                    .into_iter()
                    .map(|message| peepochat_model::ChatEvent::Message(Box::new(message)))
                    .collect(),
                cx,
            )
        });
        push_chat(&app.session, "channel", 50..60, cx);
        cx.dispatch_action(main, hotkeys::ToggleScrolling);
        let mut view = VisualTestContext::from_window(main, cx);
        view.run_until_parked();
        let bounds = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|window, _| find(window, &[], &id.into()).unwrap().bounds())
        };
        let button = bounds(&mut view, "resume-scroll");
        let reply = bounds(&mut view, "reply-answer");
        pane.update(&mut view, |pane, cx| {
            let top = pane.scroll_top() + reply.center().y - button.center().y;
            pane.list.set_offset_from_scrollbar(point(px(0.), -top));
            cx.notify();
        });
        view.run_until_parked();
        assert!(bounds(&mut view, "reply-answer").contains(&button.center()));
        click(&mut view, "resume-scroll");
        view.run_until_parked();
        pane.read_with(&view, |pane, cx| {
            assert!(pane.following);
            assert!(pane.composer.read(cx).reply().is_none());
        });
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
