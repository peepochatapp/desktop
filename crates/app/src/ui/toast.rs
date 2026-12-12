use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Task, Window, deferred, div, prelude::FluentBuilder, px,
};

use super::text::{ShadcnRadius, TailwindText};
use super::{layers, motion};
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::ActivePalette;

const TOAST_DURATION: Duration = Duration::from_secs(4);
const MAX_TOASTS: usize = 4;
const TOAST_ENTER: Duration = Duration::from_millis(400);
const TOAST_EXIT: Duration = Duration::from_millis(200);
const TOAST_SLIDE: f32 = 48.;

struct Toast {
    id: u64,
    level: NoticeLevel,
    message: String,
    leaving: bool,
}

#[derive(Default)]
pub struct ToastLayer {
    toasts: Vec<Toast>,
    next_toast_id: u64,
    toast_tasks: HashMap<u64, Task<()>>,
}

impl ToastLayer {
    pub fn push(&mut self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            level,
            message,
            leaving: false,
        });
        while self.toasts.len() > MAX_TOASTS {
            let removed = self.toasts.remove(0);
            self.toast_tasks.remove(&removed.id);
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_DURATION).await;
            let _ = this.update(cx, |layer, cx| layer.dismiss_toast(id, cx));
        });
        self.toast_tasks.insert(id, task);
        cx.notify();
    }

    fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(toast) = self
            .toasts
            .iter_mut()
            .find(|toast| toast.id == id && !toast.leaving)
        else {
            return;
        };
        toast.leaving = true;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_EXIT).await;
            let _ = this.update(cx, |layer, cx| layer.remove_toast(id, cx));
        });
        self.toast_tasks.insert(id, task);
        cx.notify();
    }

    fn remove_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        self.toast_tasks.remove(&id);
        cx.notify();
    }
}

impl Render for ToastLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.toasts.is_empty() {
            return div().absolute().into_any_element();
        }
        let palette = *cx.palette();
        let mut stack = div()
            .absolute()
            .right(px(24.))
            .bottom(px(24.))
            .w(px(356.))
            .flex()
            .flex_col()
            .gap_2();
        for toast in &self.toasts {
            let (icon, color) = match toast.level {
                NoticeLevel::Success => ("circle-check", palette.foreground),
                NoticeLevel::Error => ("circle-alert", palette.destructive),
            };
            let id = toast.id;
            let leaving = toast.leaving;
            let sample = motion::presence(
                gpui_kit::SharedString::from(format!("toast-{id}")),
                !leaving,
                motion::animate(if leaving { TOAST_EXIT } else { TOAST_ENTER }),
                window,
                cx,
            );
            let entrance = motion::Entrance::new(
                motion::presence_progress(sample),
                Some(motion::SlideFrom::Bottom),
                px(TOAST_SLIDE),
            );
            stack = stack.child(
                div()
                    .id(("toast", id as usize))
                    .relative()
                    .top(entrance.offset_y)
                    .opacity(entrance.opacity)
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_4()
                    .tw_rounded_lg()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.popover)
                    .shadow_lg()
                    .tw_text_sm()
                    .text_color(palette.popover_foreground)
                    .when(!leaving, |this| {
                        this.cursor_pointer().on_click(
                            cx.listener(move |layer, _, _, cx| layer.dismiss_toast(id, cx)),
                        )
                    })
                    .child(lucide(icon).size(px(16.)).flex_shrink_0().text_color(color))
                    .child(div().flex_1().min_w_0().child(toast.message.clone())),
            );
        }
        deferred(stack)
            .with_priority(layers::TOAST)
            .into_any_element()
    }
}
