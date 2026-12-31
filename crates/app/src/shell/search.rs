mod query;
mod result;

use std::{collections::HashMap, ops::Range, rc::Rc, sync::Arc};

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{
    InlineToken, InlineTokenContext, Input, InputContent, InputEvent, InputState,
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Context, Entity, Focusable, FontWeight,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity,
    Window, div, list, prelude::FluentBuilder, px, size,
};
use peepochat_config::{AppConfig, DeletedMessagesBehavior, GifMessageAppearance, NicknamesConfig};
use peepochat_model::{BlockedUsers, TimelineItem};

use super::Workspace;
use crate::chat::{
    pane::{
        ClearSelection, CopySelection, SELECTION_KEY_CONTEXT, channel_avatar, format_viewer_count,
        same_entry,
    },
    row::{BodyModel, RowEnv, lucide},
    selection::{ChatSelection, SelectionController},
};
use crate::session::{NoticeLevel, Room, Session};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::surface;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::windows::{self, WindowFrame};
use query::Query;

pub(super) enum SearchWindow {
    Opening(Option<String>),
    Open(AnyWindowHandle, WeakEntity<Search>),
}

impl Workspace {
    pub(crate) fn open_search(
        &mut self,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        let defaults = self.search_logins(cx);
        match &mut self.search {
            Some(SearchWindow::Opening(pending)) => {
                if initial.is_some() {
                    *pending = initial;
                }
                return;
            }
            Some(SearchWindow::Open(handle, view))
                if handle
                    .update(cx, |_, window, cx| {
                        view.update(cx, |search, cx| {
                            search.focus(initial.clone(), defaults, window, cx)
                        })
                    })
                    .is_ok_and(|result| result.is_ok()) =>
            {
                return;
            }
            _ => {}
        }
        let options = windows::floating_options(
            window,
            None,
            size(px(620.), px(660.)),
            size(px(380.), px(340.)),
            cx,
        );
        let owner = cx.entity();
        let main = window.window_handle();
        let session = self.session.clone();
        self.search = Some(SearchWindow::Opening(initial));
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Search::new(&owner, main, session, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            let _ = this.update(cx, |workspace, cx| {
                let Some(SearchWindow::Opening(initial)) = workspace.search.take() else {
                    return;
                };
                let defaults = workspace.search_logins(cx);
                match opened {
                    Ok((handle, view)) => {
                        workspace.search = Some(SearchWindow::Open(handle, view.downgrade()));
                        let _ = handle.update(cx, |_, window, cx| {
                            view.update(cx, |search, cx| {
                                search.focus(initial, defaults, window, cx)
                            })
                        });
                    }
                    Err(error) => {
                        tracing::error!(%error, "failed to open search");
                        workspace.push_toast(
                            NoticeLevel::Error,
                            "Could not open Search.".into(),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }
}

struct Source {
    room: Entity<Room>,
    _subscription: Subscription,
    revision: Option<(u64, u64)>,
    cache: Vec<(TimelineItem, bool)>,
}

impl Source {
    fn update(
        &mut self,
        query: &Query,
        config: &AppConfig,
        hidden: Option<&BlockedUsers>,
        cx: &App,
    ) -> bool {
        let room = self.room.read(cx);
        let timeline = &room.timeline;
        let version = room.catalog.version();
        let revision = (timeline.revision(), version);
        if self.revision == Some(revision) {
            return false;
        }
        let catalog_changed = self.revision.is_some_and(|(_, old)| old != version);
        self.revision = Some(revision);
        let items = timeline.items();
        let offset = items
            .first()
            .and_then(|item| self.cache.iter().position(|(old, _)| same_entry(item, old)))
            .unwrap_or_default();
        let next: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let matched = self
                    .cache
                    .get(index + offset)
                    .filter(|(old, _)| !catalog_changed && same_entry(item, old))
                    .map(|(_, matched)| *matched)
                    .unwrap_or_else(|| query.matches(item, config, hidden, &room.catalog));
                (item.clone(), matched)
            })
            .collect();
        let mut previous = self.cache.iter().filter(|(_, matched)| *matched);
        let changed = next
            .iter()
            .filter(|(_, matched)| *matched)
            .any(|(item, _)| {
                previous
                    .next()
                    .is_none_or(|(old, _)| !same_entry(old, item))
            })
            || previous.next().is_some();
        self.cache = next;
        changed || catalog_changed
    }
}

#[derive(PartialEq)]
struct Preferences {
    nicknames: NicknamesConfig,
    hidden: Option<Arc<BlockedUsers>>,
    deleted: DeletedMessagesBehavior,
    gifs: GifMessageAppearance,
}

struct GlobalEnvKey {
    look: crate::theme::Look,
    system_clock: peepochat_config::ClockFormat,
    scale_factor: u32,
    chat: peepochat_config::ChatConfig,
    nicknames: NicknamesConfig,
    account: Option<peepochat_config::TwitchAccount>,
    member_badges: usize,
    hidden_users: Option<usize>,
    query_ptr: usize,
    multi_scope: bool,
}

pub(super) struct CachedEnv {
    pub(super) badges: usize,
    pub(super) catalog: usize,
    pub(super) room_id: Option<String>,
    pub(super) self_state: Option<peepochat_model::SelfChatState>,
    pub(super) channel_label: Option<String>,
    pub(super) env: Rc<RowEnv>,
}

pub(super) struct CachedBody {
    pub(super) item: peepochat_model::TimelineItem,
    pub(super) catalog_version: u64,
    pub(super) zero_width: bool,
    pub(super) body: Option<Rc<BodyModel>>,
}

struct Suggestion {
    label: String,
    description: String,
}

pub(super) struct Search {
    frame: WindowFrame,
    owner: WeakEntity<Workspace>,
    main: AnyWindowHandle,
    session: Entity<Session>,
    input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    raw: String,
    query: Rc<Query>,
    oldest_first: bool,
    menu: crate::ui::menu::Dismissible<result::ResultMenu>,
    env_key: Option<GlobalEnvKey>,
    environments: HashMap<String, CachedEnv>,
    bodies: HashMap<SharedString, CachedBody>,
    prefs: Option<Preferences>,
    defaults: Vec<String>,
    scope: Vec<String>,
    sources: HashMap<String, Source>,
    rows: Vec<(SharedString, TimelineItem)>,
    list: ListState,
    selection: SelectionController,
    row_ids: Vec<SharedString>,
    suggestions: Vec<Suggestion>,
    suggestion_scroll: ScrollHandle,
    cursor: usize,
    token: Range<usize>,
    selected: usize,
    dismissed: bool,
}

fn filter_badge(context: &InlineTokenContext, _: &mut Window, cx: &mut App) -> gpui_kit::Div {
    let palette = *cx.palette();
    let text = context.token().text().clone();
    let (background, foreground) = if text.starts_with('!') {
        (
            palette
                .destructive
                .opacity(if palette.is_dark { 0.2 } else { 0.1 }),
            palette.destructive,
        )
    } else {
        (palette.primary, palette.primary_foreground)
    };
    div()
        .h(px(20.))
        .max_w(context.available_width())
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_md()
        .px_2()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .when(context.is_selected(), |el| el.border_color(palette.ring))
        .cursor_pointer()
        .bg(background)
        .text_color(foreground)
        .tw_text_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(div().min_w_0().truncate().child(text))
}

impl Search {
    fn copy_selection(&self, cx: &mut Context<Self>) {
        if !self.selection.state.has_selection() {
            cx.propagate();
            return;
        }
        let text = self.selection.state.copy_text(&self.row_ids, |index| {
            let item = &self.rows[index].1;
            if let Some(message) = item.as_chat() {
                format!("{}: {}", message.display_name, message.text)
            } else {
                query::body(item).to_owned()
            }
        });
        if !text.is_empty() {
            crate::chat::pane::copy_text(text, cx);
        }
    }

    fn new(
        owner: &Entity<Workspace>,
        main: AnyWindowHandle,
        session: Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Start typing or use filters..."));
        let focus = input.read(cx).focus_handle(cx);
        let weak = cx.weak_entity();
        let subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                if !focus.is_focused(window) || event.keystroke.modifiers.modified() {
                    return;
                }
                let _ = weak.update(cx, |view, cx| {
                    let count = view.suggestions.len();
                    match event.keystroke.key.as_str() {
                        "escape" if count > 0 => view.dismissed = true,
                        "escape" => window.remove_window(),
                        "down" if view.dismissed => {
                            view.dismissed = false;
                            view.selected = 0;
                        }
                        "down" if count > 0 => view.selected = (view.selected + 1) % count,
                        "up" if count > 0 => view.selected = (view.selected + count - 1) % count,
                        "tab" | "enter" if count > 0 => view.complete(view.selected, window, cx),
                        _ => return,
                    }
                    view.suggestion_scroll.scroll_to_item(view.selected);
                    cx.stop_propagation();
                    cx.notify();
                });
            }),
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.observe(owner, |search, owner, cx| {
                let defaults = owner.read(cx).search_logins(cx);
                if search.defaults != defaults {
                    search.defaults = defaults;
                    cx.notify();
                }
            }),
            cx.observe(&input, |search, input, cx| {
                if search.cursor != input.read(cx).cursor() {
                    cx.notify();
                }
            }),
            cx.subscribe(&input, |search, _, event: &InputEvent, cx| {
                if matches!(
                    event,
                    InputEvent::Change | InputEvent::Focus | InputEvent::Blur
                ) {
                    search.dismissed = matches!(event, InputEvent::Blur);
                    search.selected = 0;
                    search.suggestion_scroll.scroll_to_item(0);
                    cx.notify();
                }
            }),
        ];
        Self {
            frame: WindowFrame::new(owner, "Search", window, cx),
            owner: owner.downgrade(),
            main,
            session,
            input,
            _subscriptions: subscriptions,
            raw: String::new(),
            query: Rc::default(),
            oldest_first: false,
            menu: Default::default(),
            env_key: None,
            environments: HashMap::new(),
            bodies: HashMap::new(),
            prefs: None,
            defaults: Vec::new(),
            scope: Vec::new(),
            sources: HashMap::new(),
            rows: Vec::new(),
            row_ids: Vec::new(),
            selection: SelectionController::new(ChatSelection::default(), cx),
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            suggestions: Vec::new(),
            suggestion_scroll: ScrollHandle::new(),
            cursor: 0,
            token: 0..0,
            selected: 0,
            dismissed: false,
        }
    }

    fn focus(
        &mut self,
        initial: Option<String>,
        defaults: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        self.defaults = defaults;
        self.input.update(cx, |input, cx| {
            if let Some(text) = initial {
                input.set_value(text, window, cx);
            } else {
                input.select_all(window, cx);
            }
            input.focus(window, cx);
        });
        self.dismissed = false;
        self.selected = 0;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value();
        let changed = raw.as_ref() != self.raw;
        if changed {
            self.raw = raw.to_string();
            self.query = Rc::new(Query::parse(&self.raw));
            let content =
                self.query
                    .committed
                    .iter()
                    .try_fold(InputContent::new(raw), |content, range| {
                        let text = self.raw[range.clone()].to_owned();
                        content.with_token(
                            range.clone(),
                            InlineToken::new(range.start.to_string(), text),
                        )
                    });
            if let Ok(content) = content {
                self.input.update(cx, |input, cx| {
                    let _ = input.set_tokens(content, cx);
                });
            }
        }
        let session = self.session.clone();
        let (prefs_changed, scope, hidden) = {
            let session_ref = session.read(cx);
            let config = session_ref.config();
            let hidden = session_ref.hidden_users();
            let prefs_changed = self.prefs.as_ref().is_none_or(|prefs| {
                prefs.nicknames != config.nicknames
                    || prefs.hidden != hidden
                    || prefs.deleted != config.chat.deleted_messages_behavior
                    || prefs.gifs != config.chat.gif_message_appearance
            });
            (
                prefs_changed,
                self.query.scope(session_ref.channels(), &self.defaults),
                hidden,
            )
        };
        let reset = changed || prefs_changed || self.scope != scope;
        if reset {
            self.menu.clear();
            self.bodies.clear();
            self.scope = scope;
            if prefs_changed {
                let config = session.read(cx).config();
                self.prefs = Some(Preferences {
                    nicknames: config.nicknames.clone(),
                    hidden,
                    deleted: config.chat.deleted_messages_behavior,
                    gifs: config.chat.gif_message_appearance,
                });
            }
            self.sources
                .retain(|login, _| self.scope.iter().any(|item| item == login));
            for source in self.sources.values_mut() {
                source.revision = None;
                source.cache.clear();
            }
            self.environments
                .retain(|login, _| self.scope.iter().any(|item| item == login));
        }
        let mut dirty = reset;
        if self.query.active {
            for login in &self.scope {
                let Some(room) = session.read(cx).room(login) else {
                    dirty |= self.sources.remove(login).is_some();
                    continue;
                };
                if self
                    .sources
                    .get(login)
                    .is_none_or(|source| source.room != room)
                {
                    dirty = true;
                    self.sources.insert(
                        login.clone(),
                        Source {
                            _subscription: cx.observe(&room, |_, _, cx| cx.notify()),
                            room,
                            revision: None,
                            cache: Vec::new(),
                        },
                    );
                }
                let source = self.sources.get_mut(login).unwrap();
                let session = session.read(cx);
                dirty |= source.update(
                    &self.query,
                    session.config(),
                    session.hidden_users().as_deref(),
                    cx,
                );
            }
        }
        if dirty {
            let mut rows = Vec::new();
            for (login, source) in &self.sources {
                let login = SharedString::from(login.clone());
                rows.extend(
                    source
                        .cache
                        .iter()
                        .filter(|(_, matched)| *matched)
                        .map(|(item, _)| (login.clone(), item.clone())),
                );
            }
            rows.sort_unstable_by(|(a, x), (b, y)| {
                y.received_at()
                    .cmp(&x.received_at())
                    .then_with(|| y.id().cmp(x.id()))
                    .then_with(|| a.cmp(b))
            });
            if self.oldest_first {
                rows.reverse();
            }
            let mut offset = self.list.logical_scroll_top();
            let anchor = self
                .rows
                .get(offset.item_ix)
                .filter(|_| !reset && (offset.item_ix > 0 || offset.offset_in_item > px(0.)));
            self.list.reset(rows.len());
            if let Some((login, item)) = anchor
                && let Some(index) = rows
                    .iter()
                    .position(|(channel, row)| channel == login && row.id() == item.id())
            {
                offset.item_ix = index;
                self.list.scroll_to(offset);
            }
            self.rows = rows;
            self.row_ids = self
                .rows
                .iter()
                .map(|(login, item)| SharedString::from(format!("{login}:{}", item.id())))
                .collect();
            self.selection.state.set_order(self.row_ids.iter().cloned());
        }
        self.cursor = self.input.read(cx).cursor();
        self.suggest(cx);
    }

    fn suggest(&mut self, cx: &App) {
        self.suggestions.clear();
        if self.dismissed {
            return;
        }
        let cursor = self.cursor;
        let Some(range) =
            query::tokens(&self.raw).find(|range| (range.start..=range.end).contains(&cursor))
        else {
            return;
        };
        if self.query.committed.contains(&range) {
            return;
        }
        self.token = range;
        let token = &self.raw[self.token.clone()];
        let prefix = if token.starts_with('!') { "!" } else { "" };
        let token = token[prefix.len()..].to_lowercase();
        let session = self.session.read(cx);
        let config = session.config();
        if let Some((key, value)) = token.split_once(':') {
            let value = value.trim_start_matches(['@', '#', '"']);
            let all_channels = key == "in" && prefix.is_empty() && "*".starts_with(value);
            if all_channels {
                self.suggestions.push(Suggestion {
                    label: "in:*".into(),
                    description: "All channels".into(),
                });
            }
            let mut add = |login: &str, description: &str| {
                if login.to_lowercase().starts_with(value)
                    || (matches!(key, "from" | "in")
                        && description.to_lowercase().starts_with(value))
                {
                    let label = format!("{prefix}{key}:{login}");
                    if !self.suggestions.iter().any(|entry| entry.label == label) {
                        self.suggestions.push(Suggestion {
                            label,
                            description: if description.is_empty() {
                                login
                            } else {
                                description
                            }
                            .to_owned(),
                        });
                    }
                }
                self.suggestions.len() >= 8 + usize::from(all_channels)
            };
            match key {
                "in" => {
                    for channel in session.channels() {
                        if add(
                            &channel.login,
                            channel.display_name.as_deref().unwrap_or_default(),
                        ) {
                            break;
                        }
                    }
                }
                "from" => {
                    let hidden = session.hidden_users();
                    'rooms: for login in &self.scope {
                        if let Some(room) = session.room(login) {
                            for item in room.read(cx).timeline.items().iter().rev() {
                                if let Some(m) = item.as_chat()
                                    && query::visible(item, config, hidden.as_deref())
                                    && add(&m.user_name, &m.display_name)
                                {
                                    break 'rooms;
                                }
                            }
                        }
                    }
                }
                "role" => {
                    for (aliases, description) in query::ROLES {
                        add(aliases[0], description);
                    }
                }
                "has" => {
                    for (aliases, description) in query::CONTENT.iter().chain(query::TYPES) {
                        add(aliases[0], description);
                    }
                }
                _ => {}
            }
        } else {
            let keys = [
                ("in:", "Search a channel", "Exclude a channel"),
                (
                    "from:",
                    "Messages from a user",
                    "Exclude messages from a user",
                ),
                ("role:", "Filter by badge role", "Exclude a badge role"),
                (
                    "has:",
                    "Messages containing something",
                    "Exclude messages containing something",
                ),
            ];
            self.suggestions.extend(
                keys.into_iter()
                    .filter(|(key, _, _)| key.starts_with(&token))
                    .map(|(key, include, exclude)| Suggestion {
                        label: format!("{prefix}{key}"),
                        description: if prefix.is_empty() { include } else { exclude }.to_owned(),
                    }),
            );
        }
        self.selected = self.selected.min(self.suggestions.len().saturating_sub(1));
    }

    fn complete(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut text) = self.suggestions.get(index).map(|entry| entry.label.clone()) else {
            return;
        };
        if !text.ends_with(':') {
            text.push(' ');
        }
        self.input.update(cx, |input, cx| {
            input.set_selected_range(self.token.clone(), cx);
            input.replace(text, window, cx);
            input.focus(window, cx);
        });
        self.selected = 0;
        cx.notify();
    }

    fn suggestion_menu(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mono = mono_font(cx);
        let height = (window.viewport_size().height - px(132.)).clamp(px(28.), px(256.));
        div()
            .id("search-suggestions")
            .test_support()
            .absolute()
            .top(px(-6.))
            .left_4()
            .right_4()
            .occlude()
            .overflow_hidden()
            .tw_rounded_lg()
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .border_1()
            .border_color(palette.foreground.opacity(0.1))
            .shadow_lg()
            .child(
                div()
                    .id("suggestion-list")
                    .max_h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.suggestion_scroll)
                    .p_1()
                    .children(self.suggestions.iter().enumerate().map(|(index, entry)| {
                        div()
                            .id(("suggestion", index))
                            .test_support()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .h(px(28.))
                            .px_2()
                            .tw_text_xs()
                            .tw_rounded_md()
                            .cursor_pointer()
                            .when(index == self.selected, |s| {
                                s.bg(palette.accent).text_color(palette.accent_foreground)
                            })
                            .when(index != self.selected, |s| {
                                s.hover(move |s| s.bg(palette.muted))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono.clone())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(entry.label.clone()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.muted_foreground)
                                    .child(entry.description.clone()),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, _, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    view.complete(index, window, cx);
                                }),
                            )
                    }))
                    .child(crate::ui::scroll::vertical_scrollbar(
                        "suggestion-scrollbar",
                        &self.suggestion_scroll,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(palette.border)
                    .text_size(px(11.))
                    .text_color(palette.muted_foreground)
                    .child("↑↓ to navigate")
                    .child("Tab or Enter to select")
                    .child("Esc to dismiss"),
            )
            .into_any_element()
    }

    fn header(&self, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        let session = self.session.read(cx);
        let no_channels = session.channels().next().is_none();
        let channels = self
            .scope
            .iter()
            .filter_map(|login| session.channel(login))
            .take(8)
            .collect::<Vec<_>>();
        let names = channels
            .iter()
            .map(|c| super::sidebar::channel_label(c))
            .collect::<Vec<_>>()
            .join(", ");
        let count = self.scope.len();
        let description = match count {
            0 if no_channels => "Add a channel to search chat".to_owned(),
            0 => "No channels match these in: filters".to_owned(),
            1..=8 => format!("Searching {names}"),
            _ => format!("Searching {names} and {} more", count - 8),
        };
        let avatar = |index: usize| {
            div()
                .size(px(28.))
                .rounded_full()
                .bg(palette.sidebar)
                .flex()
                .items_center()
                .justify_center()
                .when(index > 0, |el| el.ml(px(-10.)))
        };
        let scope = div()
            .id("search-scope")
            .test_support()
            .flex()
            .items_center()
            .px_1()
            .when(count == 0, |el| {
                el.child(if no_channels {
                    "No channels"
                } else {
                    "No matching channel"
                })
            })
            .children(channels.iter().take(4).enumerate().map(|(index, c)| {
                avatar(index).child(channel_avatar(
                    &c.login,
                    c.profile_image_url.as_deref(),
                    px(24.),
                    cx,
                ))
            }))
            .when(count > 4, |el| {
                el.child(
                    avatar(4).child(
                        div()
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(palette.muted)
                            .text_size(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("+{}", count - 4)),
                    ),
                )
            })
            .app_tooltip(Tooltip::text(description));
        div()
            .flex()
            .items_center()
            .gap_2()
            .pr_2()
            .tw_text_xs()
            .text_color(palette.muted_foreground)
            .when(self.query.active, |el| {
                let count = self.rows.len();
                let formatted = format_viewer_count(count as u64);
                el.child(div().id("search-count").test_support().child(format!(
                    "{formatted} {}",
                    if count == 1 { "result" } else { "results" }
                )))
            })
            .child(scope)
            .into_any_element()
    }
    fn sync_env_cache(&mut self, window: &Window, cx: &App) {
        let look = cx.look();
        let scale_factor = window.scale_factor().to_bits();
        let system_clock = crate::clock::system(cx);
        let session = self.session.read(cx);
        let config = session.config();
        let member_badges = Arc::as_ptr(&session.member_badges()) as usize;
        let hidden_users = session
            .hidden_users()
            .map(|hidden| Arc::as_ptr(&hidden) as usize);
        let query_ptr = Rc::as_ptr(&self.query) as usize;
        let multi_scope = self.scope.len() > 1;
        let matches = self.env_key.as_ref().is_some_and(|key| {
            key.look == *look
                && key.system_clock == system_clock
                && key.scale_factor == scale_factor
                && key.chat == config.chat
                && key.nicknames == config.nicknames
                && key.account == config.twitch.account
                && key.member_badges == member_badges
                && key.hidden_users == hidden_users
                && key.query_ptr == query_ptr
                && key.multi_scope == multi_scope
        });
        if matches {
            return;
        }
        self.env_key = Some(GlobalEnvKey {
            look: look.clone(),
            system_clock,
            scale_factor,
            chat: config.chat.clone(),
            nicknames: config.nicknames.clone(),
            account: config.twitch.account.clone(),
            member_badges,
            hidden_users,
            query_ptr,
            multi_scope,
        });
        self.environments.clear();
        self.list.remeasure();
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let palette = *cx.palette();
        self.sync_env_cache(window, cx);
        self.selection.begin_frame(&self.list, window, cx);
        let body = if self.rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .tw_text_sm()
                .text_color(palette.muted_foreground)
                .child(lucide("search").size(px(22.)))
                .child(if self.query.active {
                    "No matching messages"
                } else {
                    "Search loaded chat messages"
                })
                .child("Use in:* for all channels or ! to exclude a filter.")
                .when(self.raw.trim().is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap_1p5()
                            .px_4()
                            .pt_2()
                            .children(
                                ["in:*", "!in:", "from:", "role:mod", "has:link", "has:event"]
                                    .into_iter()
                                    .map(|tag| {
                                        div()
                                            .id(tag)
                                            .test_support()
                                            .tw_text_xs()
                                            .border_1()
                                            .border_color(palette.border)
                                            .tw_rounded_md()
                                            .px_2()
                                            .py_1()
                                            .cursor_pointer()
                                            .text_color(palette.foreground)
                                            .hover(move |s| s.bg(palette.accent))
                                            .child(tag)
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                let text = if tag.ends_with(':') {
                                                    tag.to_owned()
                                                } else {
                                                    format!("{tag} ")
                                                };
                                                view.focus(
                                                    Some(text),
                                                    view.defaults.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                    }),
                            ),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("search-results")
                .flex_1()
                .min_h_0()
                .w_full()
                .relative()
                .overflow_hidden()
                .track_focus(&self.selection.focus_handle)
                .key_context(SELECTION_KEY_CONTEXT)
                .on_action(cx.listener(|view, _: &CopySelection, _, cx| view.copy_selection(cx)))
                .on_action(
                    cx.listener(|view, _: &gpui_kit::component::input::Copy, _, cx| {
                        view.copy_selection(cx)
                    }),
                )
                .on_action(cx.listener(|view, _: &ClearSelection, window, cx| {
                    view.selection.state.clear();
                    view.input.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }))
                .child(self.selection.listener(|view| &mut view.selection, cx))
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|view, index, window, cx| view.row(index, window, cx)),
                    )
                    .size_full(),
                )
                .child(crate::ui::scroll::vertical_scrollbar(
                    "search-scrollbar",
                    &self.list,
                ))
                .into_any_element()
        };

        self.frame
            .render_with_trailing(None, Some(self.header(cx)), window, cx)
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .h(px(36.))
                                .tw_text_sm()
                                .token(filter_badge)
                                .cleanable(true)
                                .on_token_click(cx.listener(
                                    |view,
                                     event: &gpui_kit::component::input::InlineTokenClickEvent,
                                     window,
                                     cx| {
                                        let mut range = event.range();
                                        if view
                                            .raw
                                            .get(range.end..)
                                            .is_some_and(|rest| rest.starts_with(' '))
                                        {
                                            range.end += 1;
                                        }
                                        view.input.update(cx, |input, cx| {
                                            input.set_selected_range(range, cx);
                                            input.replace("", window, cx);
                                            input.focus(window, cx);
                                        });
                                        cx.notify();
                                    },
                                )),
                        ),
                    )
                    .child(
                        surface("search-sort")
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
                                lucide(if self.oldest_first {
                                    "arrow-up"
                                } else {
                                    "arrow-down"
                                })
                                .size(px(14.)),
                            )
                            .app_tooltip(Tooltip::text(if self.oldest_first {
                                "Show newest first"
                            } else {
                                "Show oldest first"
                            }))
                            .on_click(cx.listener(|search, _, _, cx| {
                                search.oldest_first = !search.oldest_first;
                                search.rows.reverse();
                                search.row_ids.reverse();
                                search.selection.state.clear();
                                search
                                    .selection
                                    .state
                                    .set_order(search.row_ids.iter().cloned());
                                search.list.reset(search.rows.len());
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(!self.suggestions.is_empty(), |el| {
                        el.child(self.suggestion_menu(window, cx))
                    }),
            )
            .children(self.result_menu(window, cx))
    }
}
