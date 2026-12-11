mod appearance;
mod chat;
mod data;
mod notifications;
mod users;
mod widgets;

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, img, prelude::FluentBuilder, px, size,
};
use peepochat_config::{
    AppConfig, CHAT_EMOTE_SCALE_MAX, CHAT_EMOTE_SCALE_MIN, CHAT_FONT_SIZE_MAX, CHAT_FONT_SIZE_MIN,
    LIVE_MESSAGES_PER_CHANNEL_MAX, LIVE_MESSAGES_PER_CHANNEL_MIN,
};

use crate::chat::row::lucide;
use crate::dialogs::RING_WIDTH;
use crate::runtime;
use crate::session::{NoticeLevel, Session};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, icon_button, surface};
use crate::ui::menu::TriggerBounds;
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};

pub enum SettingsEvent {
    Dismiss,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Appearance,
    Chat,
    Users,
    Notifications,
    Data,
}

impl Category {
    const ALL: [Category; 5] = [
        Category::Appearance,
        Category::Chat,
        Category::Users,
        Category::Notifications,
        Category::Data,
    ];

    fn label(self) -> &'static str {
        match self {
            Category::Appearance => "Appearance",
            Category::Chat => "Chat",
            Category::Users => "Users",
            Category::Notifications => "Notifications",
            Category::Data => "Data Management",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Category::Appearance => "paintbrush",
            Category::Chat => "message-square",
            Category::Users => "users",
            Category::Notifications => "bell",
            Category::Data => "database",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Category::Appearance => "Theme, colors, and the overall look of the client.",
            Category::Chat => "How chat panes behave and what appears in them.",
            Category::Users => {
                "Nicknames for specific chatters. Nicknames only change what you see; mentions appear normally for everyone else."
            }
            Category::Notifications => "How indicators and pings behave.",
            Category::Data => "Back up, restore, or delete your Peepochat data.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SelectKind {
    DeletedMessages,
    GifMessages,
    ChatModesVisibility,
}

struct OpenSelect {
    kind: SelectKind,
    position: Point<Pixels>,
}

struct NicknameEdit {
    login: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct PingInput {
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct PendingImport {
    file_name: String,
    payload: String,
    preview: peepochat_config::BackupPreview,
}

pub struct SettingsDialog {
    session: Entity<Session>,
    focus: FocusHandle,
    category: Category,
    scroll: ScrollHandle,
    select: Option<OpenSelect>,
    select_triggers: HashMap<SelectKind, TriggerBounds>,
    font_family: Entity<InputState>,
    max_messages: Entity<SliderState>,
    max_messages_preview: Option<u32>,
    font_size: Entity<SliderState>,
    emote_scale: Entity<SliderState>,
    new_login: Entity<InputState>,
    new_nickname: Entity<InputState>,
    user_search: Entity<InputState>,
    user_page: usize,
    nickname_edit: Option<NicknameEdit>,
    new_ping: Entity<InputState>,
    ping_inputs: HashMap<String, PingInput>,
    pending_ping_reset: Option<String>,
    pending_import: Option<PendingImport>,
    data_busy: bool,
    confirming_delete: bool,
    data_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsDialog {}

impl Focusable for SettingsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn slider_value(value: SliderValue) -> u32 {
    value.start().round().max(0.0) as u32
}

impl SettingsDialog {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = session.read(cx).config().clone();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        let font_family = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("Inter, sans-serif, monospace, etc.");
            state.set_value(config.chat.font_family.clone(), window, cx);
            state
        });
        let max_messages = cx.new(|_| {
            SliderState::new()
                .min(LIVE_MESSAGES_PER_CHANNEL_MIN as f32)
                .max(LIVE_MESSAGES_PER_CHANNEL_MAX as f32)
                .step(1.0)
                .default_value(config.chat.max_live_messages_per_channel as f32)
        });
        let font_size = cx.new(|_| {
            SliderState::new()
                .min(CHAT_FONT_SIZE_MIN as f32)
                .max(CHAT_FONT_SIZE_MAX as f32)
                .step(1.0)
                .default_value(config.chat.font_size_px as f32)
        });
        let emote_scale = cx.new(|_| {
            SliderState::new()
                .min(CHAT_EMOTE_SCALE_MIN as f32)
                .max(CHAT_EMOTE_SCALE_MAX as f32)
                .step(1.0)
                .default_value(config.chat.emote_scale as f32)
        });
        let new_login = cx.new(|cx| InputState::new(window, cx).placeholder("Username"));
        let new_nickname =
            cx.new(|cx| InputState::new(window, cx).placeholder("Nickname (optional)"));
        let user_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search users…"));
        let new_ping = cx.new(|cx| InputState::new(window, cx).placeholder("Keyword or RegEx"));

        let subscriptions = vec![
            cx.observe_in(&session, window, |dialog, _, window, cx| {
                dialog.sync_from_config(window, cx)
            }),
            cx.subscribe_in(
                &font_family,
                window,
                |dialog, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        dialog.commit_font_family(cx)
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &max_messages,
                window,
                |dialog, _, event: &SliderEvent, _, cx| match event {
                    SliderEvent::Change(value) => {
                        dialog.max_messages_preview = Some(slider_value(*value));
                        cx.notify();
                    }
                    SliderEvent::Release(value) => {
                        dialog.max_messages_preview = None;
                        let value = slider_value(*value);
                        dialog.patch(cx, move |config| {
                            config.chat.max_live_messages_per_channel = value
                        });
                    }
                },
            ),
            cx.subscribe_in(
                &font_size,
                window,
                |dialog, _, event: &SliderEvent, _, cx| {
                    let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                    let value = slider_value(*value);
                    dialog.patch(cx, move |config| {
                        config.chat.font_size_px = value;
                        if config.chat.link_emote_scale_to_font_size {
                            config.chat.emote_scale = value;
                        }
                    });
                },
            ),
            cx.subscribe_in(
                &emote_scale,
                window,
                |dialog, _, event: &SliderEvent, _, cx| {
                    let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                    let value = slider_value(*value);
                    dialog.patch(cx, move |config| {
                        config.chat.emote_scale = value;
                        if config.chat.link_emote_scale_to_font_size {
                            config.chat.font_size_px = value;
                        }
                    });
                },
            ),
            cx.subscribe_in(
                &new_login,
                window,
                |dialog, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialog.add_user(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &new_nickname,
                window,
                |dialog, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialog.add_user(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &user_search,
                window,
                |dialog, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        dialog.user_page = 0;
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &new_ping,
                window,
                |dialog, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialog.add_ping_rule(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];

        Self {
            session,
            focus,
            category: Category::Appearance,
            scroll: ScrollHandle::new(),
            select: None,
            select_triggers: HashMap::new(),
            font_family,
            max_messages,
            max_messages_preview: None,
            font_size,
            emote_scale,
            new_login,
            new_nickname,
            user_search,
            user_page: 0,
            nickname_edit: None,
            new_ping,
            ping_inputs: HashMap::new(),
            pending_ping_reset: None,
            pending_import: None,
            data_busy: false,
            confirming_delete: false,
            data_task: None,
            _subscriptions: subscriptions,
        }
    }

    fn config<'a>(&self, cx: &'a App) -> &'a AppConfig {
        self.session.read(cx).config()
    }

    fn patch(&self, cx: &mut App, update: impl FnOnce(&mut AppConfig)) {
        patch_config(&self.session, cx, update);
    }

    fn notice(&self, level: NoticeLevel, message: impl Into<String>, cx: &mut App) {
        let message = message.into();
        self.session
            .update(cx, |session, cx| session.notice(level, message, cx));
    }

    fn sync_from_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.config(cx).chat.clone();
        sync_slider(&self.font_size, chat.font_size_px, window, cx);
        sync_slider(&self.emote_scale, chat.emote_scale, window, cx);
        if self.max_messages_preview.is_none() {
            sync_slider(
                &self.max_messages,
                chat.max_live_messages_per_channel,
                window,
                cx,
            );
        }
        let focused = self
            .font_family
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if !focused && self.font_family.read(cx).value().as_ref() != chat.font_family {
            self.font_family.update(cx, |input, cx| {
                input.set_value(chat.font_family.clone(), window, cx)
            });
        }
        let ids: Vec<String> = self
            .config(cx)
            .highlights
            .pings
            .iter()
            .map(|rule| rule.id.clone())
            .collect();
        self.ping_inputs.retain(|id, _| ids.contains(id));
        for rule in self.config(cx).highlights.pings.clone() {
            if let Some(entry) = self.ping_inputs.get(&rule.id) {
                let input = entry.input.clone();
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && input.read(cx).value().as_ref() != rule.pattern {
                    input.update(cx, |input, cx| {
                        input.set_value(rule.pattern.clone(), window, cx)
                    });
                }
            }
        }
        cx.notify();
    }

    fn commit_font_family(&mut self, cx: &mut Context<Self>) {
        let value = peepochat_config::truncate_utf16(
            self.font_family.read(cx).value().trim(),
            peepochat_config::CHAT_FONT_FAMILY_MAX_LENGTH,
        )
        .to_owned();
        if value == self.config(cx).chat.font_family {
            return;
        }
        self.patch(cx, move |config| config.chat.font_family = value);
    }

    fn select_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        self.category = category;
        self.select = None;
        self.nickname_edit = None;
        self.confirming_delete = false;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    #[cfg(test)]
    pub fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(category) = Category::ALL.get(index) {
            self.select_category(*category, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" {
            return;
        }
        cx.stop_propagation();
        if self.select.take().is_some() {
            cx.notify();
            return;
        }
        if self.nickname_edit.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let ping_focused = self
            .ping_inputs
            .values()
            .any(|entry| entry.input.read(cx).focus_handle(cx).is_focused(window));
        if ping_focused {
            let pings = self.config(cx).highlights.pings.clone();
            for rule in pings {
                if let Some(entry) = self.ping_inputs.get(&rule.id) {
                    entry.input.update(cx, |input, cx| {
                        input.set_value(rule.pattern.clone(), window, cx)
                    });
                }
            }
            window.focus(&self.focus, cx);
            return;
        }
        cx.emit(SettingsEvent::Dismiss);
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mut rows = div().flex().flex_col().gap(px(2.));
        for category in Category::ALL {
            let selected = self.category == category;
            let selected_bg = palette
                .primary
                .opacity(if palette.is_dark { 0.2 } else { 0.1 });
            rows = rows.child(
                surface(SharedString::from(format!(
                    "settings-nav-{}",
                    category.label()
                )))
                .map(|this| {
                    if selected {
                        this.colors(selected_bg, selected_bg)
                            .foreground(palette.foreground, palette.foreground)
                    } else {
                        this.colors(
                            gpui_kit::transparent_black(),
                            palette.foreground.opacity(0.04),
                        )
                        .foreground(palette.muted_foreground, palette.foreground)
                    }
                })
                .h(px(32.))
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2p5()
                .px_2p5()
                .tw_rounded_md()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .on_click(cx.listener(move |dialog, _, _, cx| dialog.select_category(category, cx)))
                .child(lucide(category.icon()).size(px(16.)).flex_shrink_0())
                .child(div().truncate().child(category.label())),
            );
        }
        div()
            .w(px(192.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(palette.border)
            .rounded_l(px(14.))
            .bg(palette.sidebar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .child(
                        div()
                            .px_2p5()
                            .pb_1()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.muted_foreground.opacity(0.6))
                            .child("Preferences"),
                    )
                    .child(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2p5()
                    .border_t_1()
                    .border_color(palette.border.opacity(0.6))
                    .px_2p5()
                    .py_2()
                    .child(
                        img("brand/appicon.png")
                            .size(px(28.))
                            .flex_shrink_0()
                            .tw_rounded_md()
                            .border_1()
                            .border_color(palette.border.opacity(0.4)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.foreground)
                                    .child("Peepochat"),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .font_family(mono_font(cx))
                                    .text_size(px(10.))
                                    .text_color(palette.muted_foreground.opacity(0.8))
                                    .child(format!("v{}", runtime::APP_VERSION)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.category {
            Category::Appearance => self.render_appearance(cx),
            Category::Chat => self.render_chat(cx),
            Category::Users => self.render_users(cx),
            Category::Notifications => self.render_notifications(window, cx),
            Category::Data => self.render_data(cx),
        }
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let viewport = window.viewport_size();
        let dialog_size = size(
            (viewport.width - px(64.)).clamp(px(320.), px(1088.)),
            (viewport.height - px(64.)).clamp(px(320.), px(832.)),
        );
        let category = self.category;
        let tab = self.render_tab(window, cx);
        let select = self.render_select(cx);
        let entrance = motion::Entrance::new(
            motion::presence_progress(motion::presence(
                SharedString::from(format!("settings-tab-{}", category.label())),
                true,
                motion::animate(motion::POPOVER_DURATION),
                window,
                cx,
            )),
            Some(motion::SlideFrom::Bottom),
            px(4.),
        );
        div()
            .id("settings-dialog")
            .key_context("SettingsDialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .occlude()
            .w(dialog_size.width + px(RING_WIDTH * 2.))
            .h(dialog_size.height + px(RING_WIDTH * 2.))
            .flex()
            .overflow_hidden()
            .rounded(px(14. + RING_WIDTH))
            .border(px(RING_WIDTH))
            .border_color(palette.foreground.opacity(0.1))
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .shadow_2xl()
            .child(self.render_nav(cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        icon_button(
                            "settings-close",
                            "x",
                            ButtonVariant::Ghost,
                            ButtonSize::IconSm,
                            cx,
                        )
                        .absolute()
                        .top_3()
                        .right_3()
                        .colors(palette.background.opacity(0.7), palette.background)
                        .shadow_xs()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Dismiss))),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(palette.border)
                            .py_4()
                            .pr_12()
                            .pl_6()
                            .child(
                                div()
                                    .tw_text_lg()
                                    .line_height(px(22.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.foreground)
                                    .child(category.label()),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .max_w(px(672.))
                                    .text_size(px(13.))
                                    .line_height(px(17.9))
                                    .text_color(palette.muted_foreground)
                                    .child(category.description()),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px_6()
                            .py_5()
                            .child(
                                div()
                                    .mx_auto()
                                    .w_full()
                                    .max_w(px(896.))
                                    .relative()
                                    .top(entrance.offset_y)
                                    .opacity(entrance.opacity)
                                    .child(tab),
                            ),
                    ),
            )
            .children(select)
    }
}

pub(crate) fn patch_config(
    session: &Entity<Session>,
    cx: &mut App,
    update: impl FnOnce(&mut AppConfig),
) {
    session.update(cx, |session, cx| {
        session.update_config(cx, |config| {
            let mut next = config.clone();
            update(&mut next);
            next
        })
    });
}

fn sync_slider(slider: &Entity<SliderState>, value: u32, window: &mut Window, cx: &mut App) {
    if slider_value(slider.read(cx).value()) != value {
        slider.update(cx, |slider, cx| slider.set_value(value as f32, window, cx));
    }
}

fn toggle(
    session: &Entity<Session>,
    update: impl Fn(&mut AppConfig, bool) + 'static,
) -> impl Fn(bool, &mut Window, &mut App) + 'static {
    let session = session.clone();
    move |checked, _, cx| patch_config(&session, cx, |config| update(config, checked))
}
