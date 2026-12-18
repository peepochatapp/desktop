use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, SharedString, Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::active_split;
use peepochat_irc::threads::reply_for_message;
use peepochat_model::{ChatMessage, TimelineEntry};

use super::super::{hotkeys, sidebar::channel_label};
use super::{CachedBody, CachedEnv, Search};
use crate::chat::pane::ChatPane;
use crate::chat::row::{
    RowEnv, RowMenus, RowState, SearchPresentation, build_chat_body, build_system_details,
};
use peepochat_model::TimelineItem;

const MAX_SEARCH_BODIES: usize = 256;

fn item_ptr(item: &TimelineItem) -> usize {
    match &item.entry {
        TimelineEntry::Chat(message) => Arc::as_ptr(message) as usize,
        TimelineEntry::System(message) => Arc::as_ptr(message) as usize,
        TimelineEntry::Automod(held) => Arc::as_ptr(held) as usize,
        TimelineEntry::Suspicious(suspicious) => Arc::as_ptr(suspicious) as usize,
    }
}

pub(super) struct Timeout {
    channel: String,
    message: Arc<ChatMessage>,
    position: Point<Pixels>,
    trigger: Option<Bounds<Pixels>>,
}

impl Search {
    pub(super) fn result_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(menu) = &self.emote_menu {
            let weak = cx.weak_entity();
            return Some(menu.render(
                &self.session,
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.emote_menu = None;
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        if let Some(menu) = &self.link_menu {
            let weak = cx.weak_entity();
            return Some(menu.render(
                &self.session,
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.link_menu = None;
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        let timeout = self.timeout.as_ref()?;
        let weak = cx.weak_entity();
        Some(ChatPane::timeout_menu(
            &self.session,
            &timeout.channel,
            &timeout.message,
            timeout.position,
            timeout.trigger,
            move |_, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.timeout = None;
                    cx.notify();
                });
            },
            cx,
        ))
    }

    fn cached_environment(&self, channel: &str, window: &Window, cx: &Context<Self>) -> CachedEnv {
        let room = &self.sources[channel].room;
        let room_ref = room.read(cx);
        let badges = Arc::as_ptr(&room_ref.badges) as usize;
        let catalog = Arc::as_ptr(&room_ref.catalog) as usize;
        let room_id = room_ref.room_id.clone();
        let self_state = room_ref.self_state.clone();
        let channel_label = (self.scope.len() > 1).then(|| {
            self.session
                .read(cx)
                .config()
                .twitch
                .channels
                .iter()
                .find(|c| c.login == channel)
                .map(channel_label)
                .unwrap_or_else(|| channel.to_owned())
        });
        let env = self.environment(channel, channel_label.clone(), window, cx);
        CachedEnv {
            badges,
            catalog,
            room_id,
            self_state,
            channel_label,
            env: Rc::new(env),
        }
    }

    fn environment(
        &self,
        channel: &str,
        channel_label: Option<String>,
        window: &Window,
        cx: &Context<Self>,
    ) -> RowEnv {
        let room = &self.sources[channel].room;
        let config = self.session.read(cx).config();
        let main = self.main;
        let owner = self.owner.clone();
        let login = channel.to_owned();
        let open_user = Box::new(move |target, position, window: &mut Window, cx: &mut App| {
            let pane = main.update(cx, |_, main, cx| {
                owner
                    .update(cx, |workspace, cx| {
                        let removable = active_split(workspace.config(cx))
                            .is_some_and(|split| split.channels.contains(&login));
                        workspace.pane(&login, removable, main, cx)
                    })
                    .ok()
                    .flatten()
            });
            if let Ok(Some(pane)) = pane {
                pane.update(cx, |pane, cx| {
                    pane.open_user_card(target, Some(position), window, cx)
                });
            }
        });
        let owner = self.owner.clone();
        let login = channel.to_owned();
        let reply = Box::new(
            move |message: Arc<ChatMessage>, _: &mut Window, cx: &mut App| {
                let _ = main.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |workspace, cx| {
                        if !hotkeys::visible_logins(workspace.config(cx)).contains(&login) {
                            workspace.show_channel(&login, cx);
                        }
                        let removable = active_split(workspace.config(cx)).is_some();
                        if let Some(pane) = workspace.pane(&login, removable, window, cx) {
                            let composer = pane.read(cx).composer().clone();
                            composer.update(cx, |composer, cx| {
                                composer.set_reply(Some(reply_for_message(&message)), window, cx)
                            });
                            workspace.pending_composer_focus = Some(login.clone());
                            window.activate_window();
                            cx.notify();
                        }
                    });
                });
            },
        );
        let weak = cx.weak_entity();
        let login = channel.to_owned();
        let timeout = Box::new(
            move |message: Arc<ChatMessage>, position, trigger, _: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| {
                    view.emote_menu = None;
                    view.link_menu = None;
                    let open = view
                        .timeout
                        .as_ref()
                        .is_some_and(|menu| menu.channel == login && menu.message.id == message.id);
                    view.timeout = (!open).then(|| Timeout {
                        channel: login.clone(),
                        message,
                        position,
                        trigger,
                    });
                    cx.notify();
                });
            },
        );
        let weak = cx.weak_entity();
        let emote: crate::chat::emote_card::EmoteHandler =
            Box::new(move |menu, button, window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.timeout = None;
                    view.link_menu = None;
                    if button == gpui_kit::MouseButton::Right {
                        view.emote_menu = Some(menu);
                    } else {
                        view.emote_menu = None;
                        menu.open(&view.session, window, cx);
                    }
                    cx.notify();
                });
            });
        let weak = cx.weak_entity();
        let link_menu: crate::chat::link_menu::LinkHandler = Box::new(move |menu, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.timeout = None;
                view.emote_menu = None;
                view.link_menu = Some(menu);
                cx.notify();
            });
        });
        let callbacks = ChatPane::row_callbacks(
            channel,
            &self.session,
            open_user,
            reply,
            RowMenus {
                emote,
                link: link_menu,
                timeout,
            },
            cx,
        );
        let mut env = ChatPane::build_env(
            config,
            &self.session,
            room,
            callbacks,
            self.selection.state.clone(),
            window,
            cx,
        );
        let owner = self.owner.clone();
        let login = channel.to_owned();
        let query = self.query.clone();
        env.search = Some(SearchPresentation {
            channel_label,
            highlights: Box::new(move |text| query.highlights(text)),
            jump: Rc::new(move |id, window, cx| {
                if main
                    .update(cx, |_, main, cx| {
                        owner.update(cx, |workspace, cx| {
                            workspace.jump_to_message(&login, id, main, cx)
                        })
                    })
                    .is_ok_and(|r| r.is_ok())
                {
                    window.remove_window();
                }
            }),
        });
        env
    }

    pub(super) fn row(&mut self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let (channel, item) = &self.rows[index];
        let env_valid = self
            .environments
            .get(channel.as_str())
            .is_some_and(|cached| {
                let room = self.sources[channel.as_str()].room.read(cx);
                let label_matches = if self.scope.len() > 1 {
                    let expected = self
                        .session
                        .read(cx)
                        .config()
                        .twitch
                        .channels
                        .iter()
                        .find(|c| c.login == channel.as_str())
                        .map(channel_label);
                    match (&cached.channel_label, expected) {
                        (Some(current), Some(expected)) => *current == expected,
                        (Some(current), None) => current == channel.as_str(),
                        _ => false,
                    }
                } else {
                    cached.channel_label.is_none()
                };
                cached.badges == Arc::as_ptr(&room.badges) as usize
                    && cached.catalog == Arc::as_ptr(&room.catalog) as usize
                    && cached.room_id.as_deref() == room.room_id.as_deref()
                    && cached.self_state == room.self_state
                    && label_matches
            });
        if !env_valid {
            let cached = self.cached_environment(channel, window, cx);
            self.environments.insert(channel.to_string(), cached);
        }
        let env = &self.environments[channel.as_str()].env;
        let zero_width = self
            .session
            .read(cx)
            .config()
            .chat
            .emotes
            .zero_width_emotes_enabled;
        let ptr = item_ptr(item);
        let version = env.catalog.version();
        let row_id = &self.row_ids[index];
        let body = match self.bodies.get(row_id) {
            Some(cached)
                if item_ptr(&cached.item) == ptr
                    && cached.catalog_version == version
                    && cached.zero_width == zero_width =>
            {
                cached.body.clone()
            }
            _ => {
                let built = match &item.entry {
                    TimelineEntry::Chat(message) => {
                        Some(Rc::new(build_chat_body(message, &env.catalog, zero_width)))
                    }
                    TimelineEntry::System(message) => {
                        build_system_details(message, &env.catalog, zero_width).map(Rc::new)
                    }
                    _ => unreachable!(),
                };
                if self.bodies.len() >= MAX_SEARCH_BODIES {
                    self.bodies.clear();
                }
                self.bodies.insert(
                    row_id.clone(),
                    CachedBody {
                        item: item.clone(),
                        catalog_version: version,
                        zero_width,
                        body: built.clone(),
                    },
                );
                built
            }
        };
        let state = RowState {
            is_alternate: index % 2 == 1,
            ping_range: None,
        };
        div()
            .id(SharedString::from(format!(
                "search-result-{channel}-{}",
                item.id()
            )))
            .test_support()
            .w_full()
            .when(index == 0, |el| el.pt(px(16.)))
            .child(env.render_item(item, body.as_deref(), &state))
            .into_any_element()
    }
}
