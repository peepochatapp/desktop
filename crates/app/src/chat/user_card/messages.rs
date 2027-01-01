use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, FollowMode, FontWeight, InteractiveElement,
    IntoElement, ListAlignment, ListState, MouseButton, ParentElement, Pixels, Point, SharedString,
    Styled, WeakEntity, Window, div, list, prelude::FluentBuilder, px,
};
use peepochat_config::{MessageQuickActionId, MessageQuickActionsConfig};
use peepochat_model::{ChatMessage, SystemEventKind, TimelineEntry, TimelineItem};

use super::UserCard;
use crate::chat::emote_card::{EmoteHandler, EmoteMenu};
use crate::chat::highlights::PingMatcher;
use crate::chat::link_menu::LinkMenu;
use crate::chat::pane::{
    ChatPane, ClearSelection, ConfigSnapshot, CopySelection, Entry, EnvKey, PaneEvent,
    SELECTION_KEY_CONTEXT, TimelineSync, config_matches_snapshot, config_snapshot, copy_text,
    format_viewer_count, prune_offscreen_bodies, sync_entries_with_items,
};
use crate::chat::row::{RowCallbacks, RowEnv, RowMenus, UserTarget};
use crate::chat::selection::{ChatSelection, SelectionController};
use crate::images::ImageStore;
use crate::session::Session;
use crate::theme::ActivePalette;
use crate::ui::menu::Dismissible;
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::text::TailwindText;

const LIST_OVERDRAW: Pixels = px(300.);
const MIN_HEIGHT: Pixels = px(150.);
const ACTION_STRIP_CLEARANCE: Pixels = px(14.);

enum MessageMenu {
    Emote(EmoteMenu),
    Link(LinkMenu),
}

struct Environment {
    env: Rc<RowEnv>,
    key: EnvKey,
    config: ConfigSnapshot,
}

pub(super) struct Messages {
    list: ListState,
    entries: Vec<Entry>,
    row_ids: Vec<SharedString>,
    cached_bodies: usize,
    rendered_range: Option<(usize, usize)>,
    seen_revision: Option<u64>,
    body_key: (u64, bool),
    image_generation: u64,
    callbacks: Rc<RowCallbacks>,
    environment: Option<Environment>,
    pings: PingMatcher,
    selection: SelectionController,
    menu: Dismissible<MessageMenu>,
}

fn is_authored_by(item: &TimelineItem, login: &str) -> bool {
    let author = match &item.entry {
        TimelineEntry::Chat(message) => &message.user_name,
        TimelineEntry::Automod(held) => &held.message.user_name,
        TimelineEntry::Suspicious(suspicious) => &suspicious.message.user_name,
        TimelineEntry::System(message) => {
            let has_text = match message.event {
                SystemEventKind::Announcement => true,
                SystemEventKind::Subscription => message
                    .details
                    .as_deref()
                    .is_some_and(|details| !details.is_empty()),
                _ => false,
            };
            match &message.actor {
                Some(actor) if has_text => &actor.user_name,
                _ => return false,
            }
        }
    };
    author.eq_ignore_ascii_case(login)
}

fn card_quick_actions() -> MessageQuickActionsConfig {
    MessageQuickActionsConfig {
        copy_enabled: true,
        reply_enabled: false,
        delete_enabled: true,
        timeout_enabled: false,
        ban_enabled: false,
        order: vec![MessageQuickActionId::Copy, MessageQuickActionId::Delete],
    }
}

fn callbacks(
    owner: &WeakEntity<ChatPane>,
    channel: &str,
    login: &str,
    session: &Entity<Session>,
    cx: &Context<UserCard>,
) -> Rc<RowCallbacks> {
    let open_user = {
        let owner = owner.clone();
        let login = login.to_owned();
        move |target: UserTarget, position: Point<Pixels>, window: &mut Window, cx: &mut App| {
            if target.login.eq_ignore_ascii_case(&login) {
                return;
            }
            let _ = owner.update(cx, |pane, cx| {
                pane.open_user_card(target, Some(position), window, cx)
            });
        }
    };
    let weak = cx.weak_entity();
    let emote: EmoteHandler = {
        let owner = owner.clone();
        let session = session.downgrade();
        let weak = weak.clone();
        Box::new(move |menu, button, window, cx| {
            if button == MouseButton::Right {
                let _ = weak.update(cx, |card, cx| {
                    card.messages.menu.open(MessageMenu::Emote(menu));
                    cx.notify();
                });
            } else if let Some(session) = session.upgrade() {
                let _ = owner.update(cx, |_, cx| menu.open(&session, window, cx));
            }
        })
    };
    let link = move |menu: LinkMenu, _: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |card, cx| {
            card.messages.menu.open(MessageMenu::Link(menu));
            cx.notify();
        });
    };
    ChatPane::row_callbacks(
        channel,
        session,
        Box::new(open_user),
        Box::new(|_: Arc<ChatMessage>, _: &mut Window, _: &mut App| {}),
        RowMenus {
            emote,
            link: Box::new(link),
            timeout: Box::new(
                |_: Arc<ChatMessage>,
                 _: Point<Pixels>,
                 _: Option<Bounds<Pixels>>,
                 _: &mut Window,
                 _: &mut App| {},
            ),
        },
        cx,
    )
}

impl Messages {
    pub(super) fn new(
        owner: &WeakEntity<ChatPane>,
        channel: &str,
        login: &str,
        session: &Entity<Session>,
        cx: &mut Context<UserCard>,
    ) -> Self {
        let list = ListState::new(0, ListAlignment::Top, LIST_OVERDRAW);
        list.set_follow_mode(FollowMode::Tail);
        Self {
            list,
            entries: Vec::new(),
            row_ids: Vec::new(),
            cached_bodies: 0,
            rendered_range: None,
            seen_revision: None,
            body_key: (0, false),
            image_generation: ImageStore::generation(),
            callbacks: callbacks(owner, channel, login, session, cx),
            environment: None,
            pings: PingMatcher::for_row_highlights(session.read(cx).config()),
            selection: SelectionController::new(ChatSelection::default(), cx),
            menu: Dismissible::default(),
        }
    }

    pub(super) fn close_menu(&mut self, cx: &App) -> bool {
        self.menu.close(cx)
    }

    fn sync_entries(&mut self, items: &[TimelineItem], login: &str) {
        let authored: Vec<TimelineItem> = items
            .iter()
            .filter(|item| is_authored_by(item, login))
            .cloned()
            .collect();
        match sync_entries_with_items(
            &mut self.entries,
            &authored,
            &self.pings,
            &mut self.cached_bodies,
        ) {
            TimelineSync::Reset => {
                self.list.reset(self.entries.len());
                self.list.set_follow_mode(FollowMode::Tail);
            }
            TimelineSync::Splices(splices) => {
                for (range, count) in splices {
                    self.list.splice(range, count);
                }
            }
        }
        self.row_ids = self.entries.iter().map(|entry| entry.id.clone()).collect();
        self.selection.state.set_order(self.row_ids.iter().cloned());
    }

    fn sync_bodies(&mut self, key: (u64, bool)) {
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
}

impl UserCard {
    fn sync_environment(&mut self, window: &Window, cx: &mut Context<Self>) {
        let config = self.session.read(cx).config();
        let config_changed = self
            .messages
            .environment
            .as_ref()
            .is_none_or(|current| !config_matches_snapshot(config, &current.config));
        if !config_changed
            && self
                .messages
                .environment
                .as_ref()
                .is_some_and(|current| current.key.matches(&self.session, &self.room, window, cx))
        {
            return;
        }
        if config_changed {
            self.messages.pings = PingMatcher::for_row_highlights(config);
            for entry in &mut self.messages.entries {
                entry.match_ping(&self.messages.pings);
            }
        }
        let mut env = ChatPane::build_env(
            config,
            &self.session,
            &self.room,
            self.messages.callbacks.clone(),
            self.messages.selection.state.clone(),
            window,
            cx,
        );
        env.quick_actions = card_quick_actions();
        let weak = cx.weak_entity();
        env.jump = Some(Rc::new(move |id, window, cx| {
            let _ = weak.update(cx, |card, cx| card.jump_to_message(id, window, cx));
        }));
        self.messages.environment = Some(Environment {
            env: Rc::new(env),
            key: EnvKey::new(&self.session, &self.room, window, cx),
            config: config_snapshot(config),
        });
        self.messages.list.remeasure();
    }

    fn sync_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_environment(window, cx);
        let zero_width = self
            .session
            .read(cx)
            .config()
            .chat
            .emotes
            .zero_width_emotes_enabled;
        let room = self.room.read(cx);
        let messages = &mut self.messages;
        prune_offscreen_bodies(
            &mut messages.entries,
            &mut messages.cached_bodies,
            messages.rendered_range.take(),
        );
        let revision = room.timeline.revision();
        if messages.seen_revision != Some(revision) {
            messages.seen_revision = Some(revision);
            messages.sync_entries(room.timeline.items(), &self.target.login);
        }
        messages.sync_bodies((room.catalog.version(), zero_width));
        messages.selection.begin_frame(&messages.list, window, cx);
    }

    fn jump_to_message(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let jumped = self
            .owner
            .update(cx, |_, cx| cx.emit(PaneEvent::JumpToMessage(id.to_owned())))
            .is_ok();
        if jumped && !self.pinned {
            window.remove_window();
        }
    }

    fn copy_selected_messages(&self, cx: &mut Context<Self>) {
        let messages = &self.messages;
        if !messages.selection.state.has_selection() {
            cx.propagate();
            return;
        }
        let text = messages
            .selection
            .state
            .copy_text(&messages.row_ids, |index| {
                messages
                    .entries
                    .get(index)
                    .map_or_else(String::new, Entry::copy_text)
            });
        if !text.is_empty() {
            copy_text(text, cx);
        }
    }

    fn render_message(&mut self, index: usize, cx: &App) -> AnyElement {
        let messages = &mut self.messages;
        messages.rendered_range = Some(match messages.rendered_range {
            Some((min, max)) => (min.min(index), max.max(index)),
            None => (index, index),
        });
        let (Some(entry), Some(environment)) =
            (messages.entries.get_mut(index), &messages.environment)
        else {
            return div().into_any_element();
        };
        let state = entry.row_state();
        let body = entry.body(
            &self.room.read(cx).catalog,
            messages.body_key.1,
            &mut messages.cached_bodies,
        );
        div()
            .id(SharedString::from(format!("card-message-{}", entry.id)))
            .test_support()
            .w_full()
            .when(index == 0, |row| row.pt(ACTION_STRIP_CLEARANCE))
            .child(
                environment
                    .env
                    .render_item(&entry.item, body.as_deref(), &state),
            )
            .into_any_element()
    }

    pub(super) fn render_messages(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_messages(window, cx);
        let palette = *cx.palette();
        let messages = &self.messages;
        let count = messages.entries.len();
        let content = if count == 0 {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .tw_text_xs()
                .text_color(palette.muted_foreground)
                .child("No recent messages in this channel.")
                .into_any_element()
        } else {
            list(
                messages.list.clone(),
                cx.processor(|card, index, _, cx| card.render_message(index, cx)),
            )
            .size_full()
            .into_any_element()
        };
        div()
            .flex_1()
            .min_h(MIN_HEIGHT)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("RECENT MESSAGES"),
                    )
                    .when(count > 0, |heading| {
                        heading.child(format_viewer_count(count as u64))
                    }),
            )
            .child(
                div()
                    .id("card-messages")
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .track_focus(&messages.selection.focus_handle)
                    .key_context(SELECTION_KEY_CONTEXT)
                    .on_action(
                        cx.listener(|card, _: &CopySelection, _, cx| {
                            card.copy_selected_messages(cx)
                        }),
                    )
                    .on_action(
                        cx.listener(|card, _: &gpui_kit::component::input::Copy, _, cx| {
                            card.copy_selected_messages(cx)
                        }),
                    )
                    .on_action(cx.listener(|card, _: &ClearSelection, _, cx| {
                        if card.messages.selection.state.clear() {
                            cx.notify();
                        } else {
                            cx.propagate();
                        }
                    }))
                    .child(
                        messages
                            .selection
                            .listener(|card: &mut Self| &mut card.messages.selection, cx),
                    )
                    .child(content)
                    .child(vertical_scrollbar(
                        "card-messages-scrollbar",
                        &messages.list,
                    )),
            )
            .into_any_element()
    }

    pub(super) fn render_message_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, phase) = self.messages.menu.visible(window, cx)?;
        let weak = cx.weak_entity();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |card, cx| {
                card.messages.menu.close(cx);
                cx.notify();
            });
        };
        Some(match menu {
            MessageMenu::Emote(menu) => {
                menu.render(self.owner.clone(), &self.session, phase, dismiss, cx)
            }
            MessageMenu::Link(menu) => menu.render(&self.session, phase, dismiss, cx),
        })
    }
}
