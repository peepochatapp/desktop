use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Task, Window, deferred, div, prelude::FluentBuilder, px,
};
use semver::Version;

use super::button::{ButtonSize, ButtonVariant, button};
use super::text::{ShadcnRadius, TailwindText};
use super::{layers, motion};
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, Palette};
use crate::updates::{self, Status};

const TOAST_DURATION: Duration = Duration::from_secs(4);
const UPDATE_TOAST_DURATION: Duration = Duration::from_secs(10);
const MAX_TOASTS: usize = 4;
const TOAST_ENTER: Duration = Duration::from_millis(400);
const TOAST_EXIT: Duration = Duration::from_millis(200);
const TOAST_SLIDE: f32 = 48.;

enum Content {
    Notice(NoticeLevel, String),
    Update(Version),
    Updated(Version),
    Installing,
}

struct Toast {
    id: u64,
    content: Content,
    leaving: bool,
}

#[derive(Default)]
pub struct ToastLayer {
    toasts: Vec<Toast>,
    next_toast_id: u64,
    announced: Option<Version>,
    toast_tasks: HashMap<u64, Task<()>>,
}

impl ToastLayer {
    pub fn workspace(cx: &mut Context<Self>) -> Self {
        let mut layer = Self::default();
        if let Some(version) = updates::take_updated(cx) {
            layer.enqueue(Content::Updated(version), UPDATE_TOAST_DURATION, cx);
        }
        layer.sync_update(cx);
        cx.observe_global::<Status>(Self::sync_update).detach();
        layer
    }

    fn sync_update(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.toasts.iter().find_map(|toast| {
            matches!(toast.content, Content::Update(_) | Content::Installing).then_some(toast.id)
        }) {
            self.remove_toast(id, cx);
        }
        match cx.try_global::<Status>() {
            Some(Status::Available(update)) if self.announced.as_ref() != Some(&update.version) => {
                self.announced = Some(update.version.clone());
                self.enqueue(
                    Content::Update(update.version.clone()),
                    UPDATE_TOAST_DURATION,
                    cx,
                );
            }
            Some(Status::Installing) => self.enqueue(Content::Installing, TOAST_DURATION, cx),
            Some(Status::InstallFailed) => self.push(
                NoticeLevel::Error,
                "Update failed. Open About to try again.".into(),
                cx,
            ),
            _ => {}
        }
    }

    pub fn push(&mut self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        self.enqueue(Content::Notice(level, message), TOAST_DURATION, cx);
    }

    fn enqueue(&mut self, content: Content, duration: Duration, cx: &mut Context<Self>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            content,
            leaving: false,
        });
        while self.toasts.len() > MAX_TOASTS {
            let removed = self.toasts.remove(0);
            self.toast_tasks.remove(&removed.id);
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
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

fn version_row(
    row: Div,
    icon: &'static str,
    title: &'static str,
    version: &Version,
    palette: &Palette,
) -> Div {
    row.child(
        lucide(icon)
            .size(px(16.))
            .flex_shrink_0()
            .text_color(palette.primary),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(
                div()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(format!("v{version}")),
            ),
    )
}

impl Toast {
    fn render_content(&self, cx: &gpui_kit::App) -> impl IntoElement + use<> {
        let palette = *cx.palette();
        let row = div().flex().items_center().gap_2().flex_1().min_w_0();
        let (icon, color, message) = match &self.content {
            Content::Notice(NoticeLevel::Success, message) => {
                ("circle-check", palette.foreground, message.as_str())
            }
            Content::Notice(NoticeLevel::Error, message) => {
                ("circle-alert", palette.destructive, message.as_str())
            }
            Content::Installing => (
                "download",
                palette.primary,
                "Downloading update. Peepochat will restart when ready.",
            ),
            Content::Update(version) => {
                let expected = version.clone();
                let action = button("toast-update", ButtonVariant::Default, ButtonSize::Sm, cx)
                    .disabled(self.leaving)
                    .when(!self.leaving, |this| {
                        this.on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            updates::install(&expected, cx);
                        })
                    })
                    .child("Update and restart");
                return version_row(row, "download", "Update available", version, &palette)
                    .child(action);
            }
            Content::Updated(version) => {
                let url = updates::release_url(version);
                let action = button(
                    "toast-whats-new",
                    ButtonVariant::Default,
                    ButtonSize::Sm,
                    cx,
                )
                .disabled(self.leaving)
                .when(!self.leaving, |this| {
                    this.on_click(move |_, _, cx| cx.open_url(&url))
                })
                .child("What's new");
                return version_row(row, "circle-check", "Peepochat updated", version, &palette)
                    .child(action);
            }
        };
        row.child(lucide(icon).size(px(16.)).flex_shrink_0().text_color(color))
            .child(div().flex_1().min_w_0().child(message.to_owned()))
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
            .w(px(
                if self
                    .toasts
                    .iter()
                    .any(|toast| matches!(toast.content, Content::Update(_)))
                {
                    404.
                } else {
                    356.
                },
            ))
            .flex()
            .flex_col()
            .gap_2();
        for toast in &self.toasts {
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
                    .child(toast.render_content(cx)),
            );
        }
        deferred(stack)
            .with_priority(layers::TOAST)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorScheme, ThemeMode, apply_theme};
    use crate::windows::tests::click;
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn update_prompt_is_transient_and_only_announced_once(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(updates::available_fixture()));
        let layer = cx.new(ToastLayer::workspace);
        cx.run_until_parked();
        assert_eq!(layer.read_with(cx, |layer, _| layer.toasts.len()), 1);
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        cx.executor().advance_clock(TOAST_EXIT);
        cx.run_until_parked();
        assert!(layer.read_with(cx, |layer, _| layer.toasts.is_empty()));
        cx.update(|cx| assert!(matches!(cx.global::<Status>(), Status::Available(_))));
        cx.update(|cx| cx.set_global(Status::Checking));
        cx.update(|cx| cx.set_global(updates::available_fixture()));
        assert!(layer.read_with(cx, |layer, _| layer.toasts.is_empty()));
    }

    #[gpui_kit::test]
    fn checking_another_channel_removes_the_previous_action(cx: &mut TestAppContext) {
        let layer = cx.new(ToastLayer::workspace);
        cx.update(|cx| cx.set_global(updates::available_fixture()));
        assert_eq!(layer.read_with(cx, |layer, _| layer.toasts.len()), 1);
        cx.update(|cx| cx.set_global(Status::Checking));
        assert!(layer.read_with(cx, |layer, _| layer.toasts.is_empty()));
    }

    #[gpui_kit::test]
    fn whats_new_opens_the_release_page_and_dismisses_the_toast(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            apply_theme(
                ThemeMode::Dark,
                ColorScheme::Gray,
                cx.window_appearance(),
                cx,
            );
        });
        let version = Version::new(1, 2, 0);
        let (layer, cx) = cx.add_window_view(|_, cx| {
            let mut layer = ToastLayer::default();
            layer.enqueue(Content::Updated(version.clone()), UPDATE_TOAST_DURATION, cx);
            layer
        });
        cx.run_until_parked();
        click(cx, "toast-whats-new");
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), Some(updates::release_url(&version)));
        cx.executor().advance_clock(TOAST_EXIT);
        cx.run_until_parked();
        assert!(layer.read_with(cx, |layer, _| layer.toasts.is_empty()));
    }
}
