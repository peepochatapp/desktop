mod accounts;
mod appearance;
mod chat;
mod data;
mod file_uploader;
mod keybindings;
mod link_previews;
mod notifications;
mod player;
mod system;
mod theme_preview;
mod themes;
mod users;
mod watch_preview;
pub(crate) mod widgets;

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder, px,
};
use peepochat_config::{
    AppConfig, CHAT_EMOTE_SCALE_MAX, CHAT_EMOTE_SCALE_MIN, CHAT_FONT_SIZE_MAX, CHAT_FONT_SIZE_MIN,
    LIVE_MESSAGES_PER_CHANNEL_MAX, LIVE_MESSAGES_PER_CHANNEL_MIN,
};

use crate::autostart::Autostart;
use crate::chat::row::lucide;
use crate::dialogs::login::LoginDialog;
use crate::session::{NoticeLevel, Session};
use crate::shell::{Workspace, hotkeys::ToggleSettings};
use crate::spellcheck::Spellcheck;
use crate::theme::{ActivePalette, ThemeChoice, ThemeLibrary};
use crate::tray::Tray;
use crate::ui::button::surface;
use crate::ui::menu::TriggerBounds;
use crate::ui::motion;
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::toast::ToastLayer;
use crate::ui_state::UiPrefs;
use crate::windows::WindowFrame;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsPage {
    Accounts,
    #[default]
    Appearance,
    Chat,
    Player,
    Users,
    Notifications,
    LinkPreviews,
    FileUploader,
    System,
    Keybindings,
    Data,
}

impl SettingsPage {
    const ALL: [SettingsPage; 11] = [
        SettingsPage::Accounts,
        SettingsPage::Appearance,
        SettingsPage::Chat,
        SettingsPage::Player,
        SettingsPage::Users,
        SettingsPage::Notifications,
        SettingsPage::System,
        SettingsPage::Keybindings,
        SettingsPage::Data,
        SettingsPage::LinkPreviews,
        SettingsPage::FileUploader,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsPage::Accounts => "Accounts",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::Chat => "Chat",
            SettingsPage::Player => "Player",
            SettingsPage::Users => "Users",
            SettingsPage::Notifications => "Notifications",
            SettingsPage::LinkPreviews => "Link Previews",
            SettingsPage::FileUploader => "File Uploader",
            SettingsPage::System => "System",
            SettingsPage::Keybindings => "Keybindings",
            SettingsPage::Data => "Data Management",
        }
    }

    fn group(self) -> &'static str {
        match self {
            SettingsPage::Accounts
            | SettingsPage::Appearance
            | SettingsPage::Chat
            | SettingsPage::Player
            | SettingsPage::Users
            | SettingsPage::Notifications => "Preferences",
            SettingsPage::LinkPreviews | SettingsPage::FileUploader => "Tools",
            SettingsPage::System | SettingsPage::Keybindings | SettingsPage::Data => "System",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            SettingsPage::Accounts => "user-cog",
            SettingsPage::Appearance => "paintbrush",
            SettingsPage::Chat => "message-square",
            SettingsPage::Player => "play",
            SettingsPage::Users => "users",
            SettingsPage::Notifications => "bell",
            SettingsPage::LinkPreviews => "link-2",
            SettingsPage::FileUploader => "upload",
            SettingsPage::System => "monitor",
            SettingsPage::Keybindings => "keyboard",
            SettingsPage::Data => "database",
        }
    }

    fn description(self) -> &'static str {
        match self {
            SettingsPage::Accounts => {
                "The Twitch accounts you've signed in with. The active account is used for chatting and moderation."
            }
            SettingsPage::Appearance => "Theme, colors, and the overall look of the client.",
            SettingsPage::Chat => "How chat panes behave and what appears in them.",
            SettingsPage::Player => {
                "Native video playback, low-latency tuning, ad filtering, and stream proxy options."
            }
            SettingsPage::Users => {
                "Nicknames for specific chatters. Nicknames only change what you see; mentions appear normally for everyone else."
            }
            SettingsPage::Notifications => "How indicators, pings, and notifications behave.",
            SettingsPage::LinkPreviews => "See what a link is before you open it.",
            SettingsPage::FileUploader => "Attach files to your messages and send them as links.",
            SettingsPage::System => "How Peepochat behaves on this device.",
            SettingsPage::Keybindings => "Customize keyboard shortcuts on this device.",
            SettingsPage::Data => "Back up, restore, reset, or delete your Peepochat data.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SelectKind {
    DeletedMessages,
    GifMessages,
    ChatModesVisibility,
    PlayerMultiAudio,
    PlayerPreferredQuality,
    PlayerUnfocusedQuality,
    PlayerProxyMode,
}

struct OpenSelect {
    kind: SelectKind,
    trigger: Bounds<Pixels>,
}

struct NicknameEdit {
    login: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct LinkSiteEdit {
    id: String,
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

pub struct Settings {
    frame: WindowFrame,
    toasts: Entity<ToastLayer>,
    session: Entity<Session>,
    focus: FocusHandle,
    category: SettingsPage,
    recording: Option<keybindings::Recording>,
    scroll: ScrollHandle,
    nav_scroll: ScrollHandle,
    select: crate::ui::menu::Dismissible<OpenSelect>,
    select_triggers: HashMap<SelectKind, TriggerBounds>,
    font_family: Entity<InputState>,
    hovered_theme: Option<(bool, ThemeChoice)>,
    max_messages: Entity<SliderState>,
    max_messages_preview: Option<u32>,
    font_size: Entity<SliderState>,
    emote_scale: Entity<SliderState>,
    new_login: Entity<InputState>,
    new_nickname: Entity<InputState>,
    user_search: Entity<InputState>,
    user_page: usize,
    language_search: Entity<InputState>,
    language_page: usize,
    nickname_edit: Option<NicknameEdit>,
    new_link_site: Entity<InputState>,
    link_site_edit: Option<LinkSiteEdit>,
    player_proxy_url: Entity<InputState>,
    uploader: file_uploader::UploaderForm,
    new_ping: Entity<InputState>,
    ping_inputs: HashMap<String, PingInput>,
    pending_ping_reset: Option<String>,
    pending_import: Option<PendingImport>,
    sound_names: HashMap<String, String>,
    data_busy: bool,
    confirming_danger: Option<data::DangerAction>,
    data_task: Option<Task<()>>,
    confirming_remove: Option<String>,
    login: Option<Entity<LoginDialog>>,
    closing_login: Option<Entity<LoginDialog>>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn slider_value(value: SliderValue) -> u32 {
    value.start().round().max(0.0) as u32
}

impl Settings {
    pub fn new(
        owner: &Entity<Workspace>,
        session: Entity<Session>,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = session.read(cx).config().clone();
        if config.highlights.ping_sound_custom_id.is_some()
            || config.highlights.live_sound_custom_id.is_some()
        {
            cx.spawn(async move |this, cx| {
                let names = cx
                    .background_spawn(async {
                        notifications::sound_names(
                            &crate::backup_extras::load_extras(&crate::runtime::config_dir())
                                .unwrap_or_default(),
                        )
                    })
                    .await;
                let _ = this.update(cx, |dialog, cx| {
                    dialog.sound_names.extend(names);
                    cx.notify();
                });
            })
            .detach();
        }
        ThemeLibrary::refresh(cx);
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
        let language_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search languages…"));
        let new_ping = cx.new(|cx| InputState::new(window, cx).placeholder("Keyword or RegEx"));

        let new_link_site = cx.new(|cx| InputState::new(window, cx).placeholder("example.com"));
        let initial_proxy_url = UiPrefs::state(cx).player.proxy_url.clone();
        let player_proxy_url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(
                    "socks5h://127.0.0.1:1080 or https://worker.dev/playlist/{channel}.m3u8",
                )
                .default_value(initial_proxy_url)
        });
        let uploader = file_uploader::UploaderForm::new(window, cx);

        let subscriptions = vec![
            cx.observe_global_in::<UiPrefs>(window, |dialog, window, cx| {
                dialog.sync_uploader(window, cx)
            }),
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
                &language_search,
                window,
                |dialog, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        dialog.language_page = 0;
                        cx.notify();
                    }
                },
            ),
            cx.observe_global::<Spellcheck>(|_, cx| cx.notify()),
            cx.observe_global::<ThemeLibrary>(|_, cx| cx.notify()),
            cx.observe_global::<Tray>(|_, cx| cx.notify()),
            cx.observe_global::<Autostart>(|_, cx| cx.notify()),
            cx.subscribe_in(
                &new_ping,
                window,
                |dialog, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialog.add_ping_rule(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &new_link_site,
                window,
                |dialog, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialog.add_link_site(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &player_proxy_url,
                window,
                |dialog, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        dialog.commit_player_proxy_url(cx)
                    }
                    _ => {}
                },
            ),
        ];

        Self {
            frame: WindowFrame::new(owner, "Settings", window, cx),
            toasts: cx.new(|_| ToastLayer::default()),
            session,
            focus,
            category: page,
            recording: None,
            scroll: ScrollHandle::new(),
            nav_scroll: ScrollHandle::new(),
            select: Default::default(),
            select_triggers: HashMap::new(),
            font_family,
            hovered_theme: None,
            max_messages,
            max_messages_preview: None,
            font_size,
            emote_scale,
            new_login,
            new_nickname,
            user_search,
            user_page: 0,
            language_search,
            language_page: 0,
            nickname_edit: None,
            new_link_site,
            link_site_edit: None,
            player_proxy_url,
            uploader,
            new_ping,
            ping_inputs: HashMap::new(),
            pending_ping_reset: None,
            pending_import: None,
            sound_names: HashMap::new(),
            data_busy: false,
            confirming_danger: None,
            data_task: None,
            confirming_remove: None,
            login: None,
            closing_login: None,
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
        self.toasts
            .update(cx, |layer, cx| layer.push(level, message, cx));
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

    fn select_category(&mut self, category: SettingsPage, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        self.category = category;
        self.recording = None;
        self.hovered_theme = None;
        self.select.clear();
        self.nickname_edit = None;
        self.link_site_edit = None;
        self.confirming_danger = None;
        self.confirming_remove = None;
        self.uploader.confirming_import = false;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    pub fn show_page(&mut self, page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        if self.category != page {
            window.focus(&self.focus, cx);
        }
        self.select_category(page, cx);
    }

    #[cfg(test)]
    pub fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(category) = SettingsPage::ALL.get(index) {
            self.select_category(*category, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" {
            return;
        }
        cx.stop_propagation();
        if self.login.is_some() {
            self.close_login(cx);
            return;
        }
        if self.select.close(cx) {
            cx.notify();
            return;
        }
        if self.nickname_edit.take().is_some() || self.link_site_edit.take().is_some() {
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
        window.remove_window();
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mut rows = div().flex().flex_col().gap(px(2.));
        let mut group = None;
        for category in SettingsPage::ALL {
            if group != Some(category.group()) {
                let first = group.replace(category.group()).is_none();
                rows = rows.child(
                    div()
                        .px_2p5()
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.muted_foreground.opacity(0.6))
                        .when(!first, |this| this.mt_4())
                        .child(category.group()),
                );
            }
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
            .bg(palette.sidebar)
            .child(
                div()
                    .id("settings-nav-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.nav_scroll)
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .child(rows)
                    .child(vertical_scrollbar(
                        "settings-nav-scrollbar",
                        &self.nav_scroll,
                    )),
            )
            .into_any_element()
    }

    fn render_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.category {
            SettingsPage::Accounts => self.render_accounts(cx),
            SettingsPage::Appearance => self.render_appearance(cx),
            SettingsPage::Chat => self.render_chat(cx),
            SettingsPage::Player => self.render_player(window, cx),
            SettingsPage::Users => self.render_users(cx),
            SettingsPage::Notifications => self.render_notifications(window, cx),
            SettingsPage::LinkPreviews => self.render_link_previews(cx),
            SettingsPage::FileUploader => self.render_file_uploader(cx),
            SettingsPage::System => self.render_system(cx),
            SettingsPage::Keybindings => self.render_keybindings(cx),
            SettingsPage::Data => self.render_data(cx),
        }
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let category = self.category;
        let tab = self.render_tab(window, cx);
        let select = self.render_select(window, cx);
        let login = self.render_login(window, cx);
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
        self.frame
            .render(None, window, cx)
            .id("settings-window")
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(|_: &ToggleSettings, window, _| window.remove_window())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .size_full()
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
                                div()
                                    .flex_shrink_0()
                                    .border_b_1()
                                    .border_color(palette.border)
                                    .py_4()
                                    .px_6()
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
                                    )
                                    .children(self.reset_keybindings_button(cx)),
                            )
                            .child(
                                div()
                                    .id("settings-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .on_scroll(cx.listener(|dialog, _, _, cx| {
                                        if dialog.select.close(cx) {
                                            cx.notify();
                                        }
                                    }))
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
                                    )
                                    .child(vertical_scrollbar("settings-scrollbar", &self.scroll)),
                            ),
                    ),
            )
            .children(select)
            .children(login)
            .child(self.toasts.clone())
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
