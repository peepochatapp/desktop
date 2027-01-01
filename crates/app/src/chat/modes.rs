use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, point, prelude::FluentBuilder, px,
};
use peepochat_config::ChatModesVisibility as ConfigVisibility;
use peepochat_irc::modes::{
    ChatModesVisibility, DEFAULT_FOLLOWERS_ONLY_MINUTES, DEFAULT_SLOW_MODE_SECONDS,
    FOLLOWERS_ONLY_DURATION_OPTIONS, SLOW_MODE_DURATION_OPTIONS, duration_options_with_current,
    format_followers_only_duration, format_slow_mode_duration, should_show_chat_modes_menu,
};
use peepochat_model::ChatModes;
use peepochat_twitch::helix::ChatSettingsUpdate;

use crate::chat::row::lucide;
use crate::session::{Room, Session};
use crate::shell::hints::HintKeys;
use crate::theme::{ActivePalette, Palette, radius};
use crate::ui::button::surface;
use crate::ui::menu::{
    self, Dismissible, Menu, MenuEntry, MenuItem, TriggerBounds, capture_bounds,
    capture_select_bounds, popover_at, select_at,
};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

const PANEL_WIDTH: f32 = 176.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeKey {
    EmoteOnly,
    SubscribersOnly,
    FollowersOnly,
    SlowMode,
    UniqueMode,
}

const MODE_ROWS: [(ModeKey, &str); 5] = [
    (ModeKey::EmoteOnly, "Emote only"),
    (ModeKey::SubscribersOnly, "Subscribers only"),
    (ModeKey::FollowersOnly, "Followers only"),
    (ModeKey::SlowMode, "Slow mode"),
    (ModeKey::UniqueMode, "Unique mode"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurationKind {
    Followers,
    Slow,
}

struct OpenSelect {
    kind: DurationKind,
    trigger: Bounds<Pixels>,
}

pub(crate) struct ModesMenu {
    login: String,
    room: Entity<Room>,
    session: Entity<Session>,
    hint_keys: HintKeys,
    visible: bool,
    open: bool,
    pending: bool,
    preferred_followers: u64,
    preferred_slow: u64,
    select: Dismissible<OpenSelect>,
    trigger: TriggerBounds,
    followers_trigger: TriggerBounds,
    slow_trigger: TriggerBounds,
    task: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl ModesMenu {
    pub(super) fn new(
        login: String,
        room: Entity<Room>,
        session: Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&room, |this, _, cx| this.sync(cx)),
            cx.observe(&session, |this, _, cx| this.sync(cx)),
        ];
        Self {
            login,
            room,
            session,
            hint_keys: HintKeys::default(),
            visible: false,
            open: false,
            pending: false,
            preferred_followers: DEFAULT_FOLLOWERS_ONLY_MINUTES,
            preferred_slow: DEFAULT_SLOW_MODE_SECONDS,
            select: Dismissible::default(),
            trigger: TriggerBounds::default(),
            followers_trigger: TriggerBounds::default(),
            slow_trigger: TriggerBounds::default(),
            task: None,
            _subscriptions: subscriptions,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let visible = self.is_visible(cx);
        if !visible {
            self.close();
        }
        if self.open || self.visible != visible {
            self.visible = visible;
            cx.notify();
        }
    }

    pub(super) fn set_hint_keys(&mut self, keys: HintKeys, cx: &mut Context<Self>) {
        self.hint_keys = keys;
        cx.notify();
    }

    fn close(&mut self) {
        self.open = false;
        self.select.clear();
    }

    fn select_trigger(&self, kind: DurationKind) -> &TriggerBounds {
        match kind {
            DurationKind::Followers => &self.followers_trigger,
            DurationKind::Slow => &self.slow_trigger,
        }
    }
}

fn visibility(value: ConfigVisibility) -> ChatModesVisibility {
    match value {
        ConfigVisibility::Always => ChatModesVisibility::Always,
        ConfigVisibility::WhenPermitted => ChatModesVisibility::WhenPermitted,
        ConfigVisibility::Hidden => ChatModesVisibility::Hidden,
    }
}

fn mode_enabled(modes: &ChatModes, key: ModeKey) -> bool {
    match key {
        ModeKey::EmoteOnly => modes.emote_only,
        ModeKey::SubscribersOnly => modes.subscribers_only,
        ModeKey::FollowersOnly => modes.followers_only,
        ModeKey::SlowMode => modes.slow_mode,
        ModeKey::UniqueMode => modes.unique_mode,
    }
}

fn followers_duration(modes: &ChatModes, preferred: u64) -> u64 {
    if modes.followers_only {
        modes.followers_only_minutes
    } else {
        preferred
    }
}

fn slow_duration(modes: &ChatModes, preferred: u64) -> u64 {
    match modes.slow_mode {
        true if modes.slow_mode_seconds > 0 => modes.slow_mode_seconds,
        true => DEFAULT_SLOW_MODE_SECONDS,
        false => preferred,
    }
}

fn toggle_settings(
    key: ModeKey,
    enabled: bool,
    followers_minutes: u64,
    slow_seconds: u64,
) -> ChatSettingsUpdate {
    match key {
        ModeKey::EmoteOnly => ChatSettingsUpdate {
            emote_mode: Some(enabled),
            ..Default::default()
        },
        ModeKey::SubscribersOnly => ChatSettingsUpdate {
            subscriber_mode: Some(enabled),
            ..Default::default()
        },
        ModeKey::UniqueMode => ChatSettingsUpdate {
            unique_chat_mode: Some(enabled),
            ..Default::default()
        },
        ModeKey::FollowersOnly => ChatSettingsUpdate {
            follower_mode: Some(enabled),
            follower_mode_duration: enabled.then_some(followers_minutes),
            ..Default::default()
        },
        ModeKey::SlowMode => ChatSettingsUpdate {
            slow_mode: Some(enabled),
            slow_mode_wait_time: enabled.then_some(slow_seconds),
            ..Default::default()
        },
    }
}

fn duration_settings(kind: DurationKind, value: u64) -> ChatSettingsUpdate {
    match kind {
        DurationKind::Followers => ChatSettingsUpdate {
            follower_mode: Some(true),
            follower_mode_duration: Some(value),
            ..Default::default()
        },
        DurationKind::Slow => ChatSettingsUpdate {
            slow_mode: Some(true),
            slow_mode_wait_time: Some(value),
            ..Default::default()
        },
    }
}

impl ModesMenu {
    pub(super) fn is_visible(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        should_show_chat_modes_menu(
            visibility(session.config().chat.chat_modes_visibility),
            session.can_manage_chat_modes(&self.login, cx),
        )
    }

    fn read_only(&self, cx: &App) -> bool {
        !self.session.read(cx).can_manage_chat_modes(&self.login, cx)
            || self.room.read(cx).room_id.is_none()
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.close();
        } else if self.is_visible(cx) {
            self.open = true;
        }
        cx.notify();
    }

    fn apply_chat_settings(&mut self, settings: ChatSettingsUpdate, cx: &mut Context<Self>) {
        if self.pending || self.read_only(cx) {
            return;
        }
        let login = self.login.clone();
        let request = self.session.update(cx, |session, cx| {
            session.update_chat_settings(&login, settings, cx)
        });
        self.pending = true;
        self.task = Some(cx.spawn(async move |this, cx| {
            request.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                this.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_mode(&mut self, key: ModeKey, cx: &mut Context<Self>) {
        let modes = self.room.read(cx).modes;
        let settings = toggle_settings(
            key,
            !mode_enabled(&modes, key),
            followers_duration(&modes, self.preferred_followers),
            slow_duration(&modes, self.preferred_slow),
        );
        self.apply_chat_settings(settings, cx);
    }

    fn select_duration(&mut self, kind: DurationKind, value: u64, cx: &mut Context<Self>) {
        let modes = self.room.read(cx).modes;
        let active = match kind {
            DurationKind::Followers => {
                self.preferred_followers = value;
                modes.followers_only
            }
            DurationKind::Slow => {
                self.preferred_slow = value;
                modes.slow_mode
            }
        };
        if active {
            self.apply_chat_settings(duration_settings(kind, value), cx);
        }
        cx.notify();
    }

    fn render_button(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open;
        let trigger = self.trigger.clone();
        surface("chat-modes-button")
            .map(|this| {
                if open {
                    this.colors(palette.foreground.opacity(0.1), palette.accent)
                        .foreground(palette.foreground, palette.foreground)
                } else {
                    this.colors(gpui_kit::transparent_black(), palette.accent)
                        .foreground(palette.muted_foreground, palette.foreground)
                }
            })
            .relative()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .cursor_pointer()
            .app_tooltip(Tooltip::text("Chat modes"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx)))
            .child(capture_bounds(trigger))
            .child(lucide("sword").size(px(14.)))
            .children(
                self.hint_keys
                    .badge(&crate::shell::hotkeys::ToggleChatModes, cx),
            )
            .into_any_element()
    }

    fn render_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let anchor = self.trigger.get()?;
        let palette = *cx.palette();
        let modes = self.room.read(cx).modes;
        let disabled = self.read_only(cx) || self.pending;
        let followers = followers_duration(&modes, self.preferred_followers);
        let slow = slow_duration(&modes, self.preferred_slow);
        let trigger = self.trigger.clone();

        let rows = MODE_ROWS.iter().map(|&(key, label)| {
            let checked = mode_enabled(&modes, key);
            div()
                .id(SharedString::from(format!("chat-mode-{key:?}")))
                .flex()
                .items_center()
                .gap_1p5()
                .px_1p5()
                .py_1()
                .tw_rounded_md()
                .map(|this| {
                    if disabled {
                        this.opacity(0.6).cursor_not_allowed()
                    } else {
                        this.cursor_pointer()
                            .hover(|style| style.bg(palette.foreground.opacity(0.1)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.toggle_mode(key, cx)
                            }))
                    }
                })
                .child(checkbox(checked, &palette))
                .child(
                    div()
                        .tw_text_sm()
                        .line_height(px(14.))
                        .text_color(palette.popover_foreground)
                        .child(label),
                )
        });

        let panel = div()
            .id("chat-modes-panel")
            .occlude()
            .w(px(PANEL_WIDTH))
            .p_1()
            .flex()
            .flex_col()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.foreground.opacity(0.1))
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .shadow_md()
            .on_mouse_down_out(
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    if this.select.is_open() || menu::contains(&trigger, event.position) {
                        return;
                    }
                    this.close();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .px_1p5()
                    .py_1()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted_foreground)
                    .child("Chat modes"),
            )
            .children(rows)
            .child(div().mx_neg_1().my_1().h_px().bg(palette.border))
            .child(
                div()
                    .px_1p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(self.render_duration_field(
                        DurationKind::Followers,
                        "Followers only duration",
                        format_followers_only_duration(followers),
                        disabled,
                        &palette,
                        cx,
                    ))
                    .child(self.render_duration_field(
                        DurationKind::Slow,
                        "Slow mode duration",
                        format_slow_mode_duration(slow),
                        disabled,
                        &palette,
                        cx,
                    )),
            );

        Some(popover_at(
            point(anchor.right(), anchor.bottom() - px(2.)),
            Anchor::TopRight,
            panel.into_any_element(),
        ))
    }

    fn render_duration_field(
        &self,
        kind: DurationKind,
        title: &'static str,
        label: String,
        disabled: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.select.get().is_some_and(|select| select.kind == kind);
        let trigger = surface(SharedString::from(format!("chat-modes-duration-{kind:?}")))
            .map(|this| {
                let rest = if palette.is_dark {
                    palette.input.opacity(0.3)
                } else {
                    palette.muted.opacity(0.3)
                };
                let hover = if palette.is_dark && !disabled {
                    palette.input.opacity(0.5)
                } else {
                    rest
                };
                this.colors(rest, hover)
            })
            .disabled(disabled)
            .w_full()
            .h(px(28.))
            .pl_2p5()
            .pr_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .tw_rounded_md()
            .border_1()
            .border_color(if open { palette.ring } else { palette.input })
            .tw_text_sm()
            .text_color(palette.foreground)
            .relative()
            .child(capture_select_bounds(self.select_trigger(kind).clone()))
            .when(!disabled, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.select.get().is_some_and(|select| select.kind == kind) {
                            this.select.close(cx);
                        } else if let Some(trigger) = this.select_trigger(kind).get() {
                            this.select.open(OpenSelect { kind, trigger });
                        }
                        cx.notify();
                    }))
            })
            .child(div().truncate().child(label))
            .child(
                lucide("chevron-down")
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(palette.muted_foreground),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(title),
            )
            .child(trigger)
            .into_any_element()
    }

    fn render_select(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let (select, phase) = self.select.visible(window, cx)?;
        let kind = select.kind;
        let modes = self.room.read(cx).modes;
        let (current, options) = match kind {
            DurationKind::Followers => {
                let current = followers_duration(&modes, self.preferred_followers);
                (
                    current,
                    duration_options_with_current(
                        &FOLLOWERS_ONLY_DURATION_OPTIONS,
                        current,
                        format_followers_only_duration,
                    ),
                )
            }
            DurationKind::Slow => {
                let current = slow_duration(&modes, self.preferred_slow);
                (
                    current,
                    duration_options_with_current(
                        &SLOW_MODE_DURATION_OPTIONS,
                        current,
                        format_slow_mode_duration,
                    ),
                )
            }
        };
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |this, cx| {
                    this.select.close(cx);
                    cx.notify();
                });
            }
        };
        let mut menu = Menu::new("chat-modes-select", dismiss).phase(phase);
        for option in options {
            let Ok(value) = option.value.parse::<u64>() else {
                continue;
            };
            let weak = weak.clone();
            menu = menu.entry(MenuEntry::Choice(
                MenuItem::new(option.label, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.select_duration(kind, value, cx));
                }),
                value == current,
            ));
        }
        Some(select_at(select.trigger, menu, cx))
    }
}

impl Render for ModesMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        div()
            .flex_shrink_0()
            .child(self.render_button(&palette, cx))
            .children(self.render_popover(cx))
            .children(self.render_select(window, cx))
    }
}

fn checkbox(checked: bool, palette: &Palette) -> impl IntoElement {
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius(4.))
        .border_1()
        .map(|this| {
            if checked {
                this.border_color(palette.primary)
                    .bg(palette.primary)
                    .child(
                        lucide("check")
                            .size(px(12.))
                            .text_color(palette.primary_foreground),
                    )
            } else {
                this.border_color(palette.input).bg(if palette.is_dark {
                    palette.input.opacity(0.3)
                } else {
                    gpui_kit::transparent_black()
                })
            }
        })
}

#[cfg(test)]
mod tests {
    use peepochat_model::ChatModes;
    use pretty_assertions::assert_eq;

    use super::{
        DurationKind, ModeKey, duration_settings, followers_duration, slow_duration,
        toggle_settings,
    };
    use peepochat_irc::modes::DEFAULT_SLOW_MODE_SECONDS;
    use peepochat_twitch::helix::ChatSettingsUpdate;

    #[test]
    fn durations_prefer_active_mode_values() {
        let modes = ChatModes {
            followers_only: true,
            followers_only_minutes: 0,
            slow_mode: true,
            slow_mode_seconds: 0,
            ..Default::default()
        };
        assert_eq!(followers_duration(&modes, 30), 0);
        assert_eq!(slow_duration(&modes, 5), DEFAULT_SLOW_MODE_SECONDS);

        let off = ChatModes::default();
        assert_eq!(followers_duration(&off, 30), 30);
        assert_eq!(slow_duration(&off, 5), 5);
    }

    #[test]
    fn toggles_include_durations_only_when_enabling() {
        assert_eq!(
            toggle_settings(ModeKey::FollowersOnly, true, 10, 30),
            ChatSettingsUpdate {
                follower_mode: Some(true),
                follower_mode_duration: Some(10),
                ..Default::default()
            }
        );
        assert_eq!(
            toggle_settings(ModeKey::SlowMode, false, 10, 30),
            ChatSettingsUpdate {
                slow_mode: Some(false),
                ..Default::default()
            }
        );
        assert_eq!(
            toggle_settings(ModeKey::EmoteOnly, true, 10, 30),
            ChatSettingsUpdate {
                emote_mode: Some(true),
                ..Default::default()
            }
        );
        assert_eq!(
            duration_settings(DurationKind::Slow, 60),
            ChatSettingsUpdate {
                slow_mode: Some(true),
                slow_mode_wait_time: Some(60),
                ..Default::default()
            }
        );
    }
}
