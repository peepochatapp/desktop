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
use super::Search;
use crate::chat::pane::ChatPane;
use crate::chat::row::{
    RowEnv, RowState, SearchPresentation, build_chat_body, build_system_details,
};

pub(super) struct Timeout {
    channel: String,
    message: Arc<ChatMessage>,
    position: Point<Pixels>,
    trigger: Option<Bounds<Pixels>>,
}

impl Search {
    pub(super) fn timeout_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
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

    fn environment(&self, channel: &str, window: &Window, cx: &Context<Self>) -> RowEnv {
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
        let callbacks =
            ChatPane::row_callbacks(channel, &self.session, open_user, reply, timeout, cx);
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
            channel_label: (self.scope.len() > 1).then(|| {
                config
                    .twitch
                    .channels
                    .iter()
                    .find(|c| c.login == channel)
                    .map(channel_label)
                    .unwrap_or_else(|| login.clone())
            }),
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
        if !self.environments.contains_key(channel.as_str()) {
            let env = self.environment(channel, window, cx);
            self.environments.insert(channel.to_string(), env);
        }
        let env = &self.environments[channel.as_str()];
        let zero_width = self
            .session
            .read(cx)
            .config()
            .chat
            .emotes
            .zero_width_emotes_enabled;
        let body = match &item.entry {
            TimelineEntry::Chat(message) => {
                Some(build_chat_body(message, &env.catalog, zero_width))
            }
            TimelineEntry::System(message) => {
                build_system_details(message, &env.catalog, zero_width)
            }
            _ => unreachable!(),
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
            .child(env.render_item(item, body.as_ref(), &state))
            .into_any_element()
    }
}
