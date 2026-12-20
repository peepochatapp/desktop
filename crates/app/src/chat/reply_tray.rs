use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_irc::threads::{ReplyThread, ReplyThreadRoot, build_reply_thread, reply_in_thread};
use peepochat_model::{BlockedUsers, ChatReply, TimelineItem};

use super::composer::Composer;
use super::pane::visible_items;
use super::row::{BodyModel, RowEnv, ThreadLine, build_chat_body, lucide};
use crate::ui::button::surface;
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::text::ShadcnRadius;

const TRAY_MAX_HEIGHT: f32 = 296.;

#[derive(Clone, PartialEq, Eq)]
struct TrayKey {
    revision: u64,
    hidden: Option<usize>,
    reply: ChatReply,
    bodies: (u64, bool),
}

pub struct ReplyTray {
    key: TrayKey,
    thread: ReplyThread,
    bodies: HashMap<String, Rc<BodyModel>>,
}

impl ReplyTray {
    pub fn sync(
        cached: Option<Self>,
        items: &[TimelineItem],
        revision: u64,
        hidden: Option<&Arc<BlockedUsers>>,
        reply: &ChatReply,
        catalog: &EmoteCatalog,
        body_key: (u64, bool),
    ) -> Self {
        let key = TrayKey {
            revision,
            hidden: hidden.map(|hidden| Arc::as_ptr(hidden) as usize),
            reply: reply.clone(),
            bodies: body_key,
        };
        if let Some(cached) = cached
            && cached.key == key
        {
            return cached;
        }
        let thread = match hidden {
            Some(hidden) => build_reply_thread(&visible_items(items, hidden), reply),
            None => build_reply_thread(items, reply),
        };
        let root = match &thread.root {
            ReplyThreadRoot::Message(message) => Some(message),
            ReplyThreadRoot::Snapshot(_) => None,
        };
        let bodies = root
            .into_iter()
            .chain(&thread.replies)
            .map(|message| {
                (
                    message.id.clone(),
                    Rc::new(build_chat_body(message, catalog, body_key.1)),
                )
            })
            .collect();
        Self {
            key,
            thread,
            bodies,
        }
    }

    pub fn selected_deleted(&self) -> bool {
        self.thread
            .find_message(&self.thread.selected_id)
            .is_some_and(|message| message.deleted_at.is_some())
    }

    pub fn render(
        &self,
        env: &RowEnv,
        composer: &Entity<Composer>,
        scroll: &ScrollHandle,
    ) -> AnyElement {
        let palette = env.palette;
        let thread = &self.thread;
        let target = thread.reply_target();
        let (target_name, target_color) = env.username(
            &target.user_name,
            &target.display_name,
            target.color.as_deref(),
        );

        let line = |id: String, selected: bool, reply: ChatReply, content: AnyElement| {
            let composer = composer.clone();
            div()
                .id(SharedString::from(id))
                .w_full()
                .min_w_0()
                .px_1p5()
                .py_1()
                .tw_rounded_sm()
                .when(selected, |this| this.bg(palette.muted.opacity(0.45)))
                .when(!selected, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(palette.muted.opacity(0.25)))
                        .on_click(move |_, window: &mut Window, cx: &mut App| {
                            let reply = reply.clone();
                            composer.update(cx, |composer, cx| {
                                composer.set_reply(Some(reply), window, cx)
                            });
                        })
                })
                .child(content)
        };

        let root = match &thread.root {
            ReplyThreadRoot::Message(message) => env.thread_line(
                SharedString::from(format!("thread-line-{}", message.id)),
                ThreadLine {
                    login: &message.user_name,
                    display_name: &message.display_name,
                    color: message.color.as_deref(),
                    message: Some(message),
                    body: self.bodies.get(&message.id).map(Rc::as_ref),
                    text: &message.text,
                },
            ),
            ReplyThreadRoot::Snapshot(snapshot) => env.thread_line(
                SharedString::from(format!("thread-line-{}", snapshot.id)),
                ThreadLine {
                    login: &snapshot.user_name,
                    display_name: &snapshot.display_name,
                    color: snapshot.color.as_deref(),
                    message: None,
                    body: None,
                    text: &snapshot.body,
                },
            ),
        };
        let root_id = thread.root.id().to_owned();
        let root = line(
            format!("thread-root-{root_id}"),
            root_id == thread.selected_id,
            thread.root_reply(),
            root,
        );
        let replies = thread.replies.iter().map(|message| {
            let content = env.thread_line(
                SharedString::from(format!("thread-line-{}", message.id)),
                ThreadLine {
                    login: &message.user_name,
                    display_name: &message.display_name,
                    color: message.color.as_deref(),
                    message: Some(message),
                    body: self.bodies.get(&message.id).map(Rc::as_ref),
                    text: &message.text,
                },
            );
            line(
                format!("thread-reply-{}", message.id),
                message.id == thread.selected_id,
                reply_in_thread(message, &thread.thread_id),
                content,
            )
        });

        let close = {
            let composer = composer.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                composer.update(cx, |composer, cx| composer.replace_reply(None, cx));
            }
        };

        div()
            .flex_shrink_0()
            .px_2()
            .pt_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .tw_rounded_md()
                    .border_1()
                    .border_color(palette.border.opacity(0.6))
                    .bg(palette.muted.opacity(0.2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2()
                            .py_1p5()
                            .border_b_1()
                            .border_color(palette.border.opacity(0.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .gap_1()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.muted_foreground)
                                    .child("Replying to")
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(target_color)
                                            .child(format!("@{target_name}")),
                                    ),
                            )
                            .child(
                                surface("cancel-reply")
                                    .colors(gpui_kit::transparent_black(), palette.accent)
                                    .foreground(palette.muted_foreground, palette.foreground)
                                    .size(px(24.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tw_rounded_md()
                                    .cursor_pointer()
                                    .on_click(close)
                                    .child(lucide("x").size(px(14.))),
                            ),
                    )
                    .child(
                        div()
                            .id("reply-thread-lines")
                            .max_h(px(TRAY_MAX_HEIGHT))
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .px_1p5()
                            .py_1p5()
                            .child(root)
                            .children(replies)
                            .child(vertical_scrollbar("reply-thread-scrollbar", scroll)),
                    ),
            )
            .into_any_element()
    }
}
