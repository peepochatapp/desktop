use chrono::{DateTime, Local, Utc};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Anchor, AnyElement, App, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, StyledText, Window, div, point,
    prelude::FluentBuilder, px,
};

use super::{Workspace, WorkspaceMenu};
use crate::alerts::{self, Alert};
use crate::chat::{pane::channel_avatar, row::lucide};
use crate::session::pings::{Action, History, Ping, Selection};
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button, icon_button, surface};
use crate::ui::menu::named_popup_at;
use crate::ui::motion;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

fn relative_time(at: DateTime<Utc>) -> String {
    match (Utc::now() - at).num_minutes() {
        ..=0 => "Just now".into(),
        minutes @ 1..60 => format!("{minutes}m ago"),
        minutes @ 60..1440 => format!("{}h ago", minutes / 60),
        _ => at.with_timezone(&Local).format("%b %-d, %H:%M").to_string(),
    }
}

impl Workspace {
    pub(super) fn register_desktop_notifications(window: &Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let handle = window.window_handle();
        cx.on_system_notification_response(move |response, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.activate_alert(&response.tag, window, cx)
                });
            });
        });
    }

    fn activate_alert(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((owner, login)) = tag.split_once(':') else {
            return;
        };
        let (login, message) = login
            .split_once(':')
            .map_or((login, None), |(login, id)| (login, Some(id)));
        let session = self.session.read(cx);
        if session.active_account_id().unwrap_or_default() != owner || session.room(login).is_none()
        {
            return;
        }
        cx.activate(true);
        window.activate_window();
        self.open_notification(login, message, window, cx);
    }

    pub(super) fn deliver_alert(&self, alert: &Alert, window: &Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let config = &session.config().highlights;
        let (desktop, sound) = alert.delivery(config, window.is_window_active());
        if sound {
            drop(alerts::play(alert.kind, config));
        }
        if !desktop {
            return;
        }
        let owner = session.active_account_id().unwrap_or_default().to_owned();
        let notification = alert.notification(&owner);
        let cached = session.ping_avatar(&alert.sender).map(str::to_owned);
        let lookup = cached.is_none().then(|| {
            self.session
                .update(cx, |session, cx| session.fetch_user(&alert.sender, cx))
        });
        let deadline = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1500));
        cx.spawn_in(window, async move |this, cx| {
            let load = async move {
                let url = match cached {
                    Some(url) => url,
                    None => lookup?.await?.profile_image_url.clone(),
                };
                if url.is_empty() {
                    return None;
                }
                crate::runtime::spawn(async move { crate::images::notification_icon(&url).await })
                    .await
                    .ok()?
                    .ok()
            };
            let icon = match futures::future::select(Box::pin(load), deadline).await {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right(_) => None,
            };
            let deliver = |workspace: &Self, cx: &App| {
                let session = workspace.session.read(cx);
                session.active_account_id().unwrap_or_default() == owner
                    && !session.config().highlights.do_not_disturb_enabled
            };
            let allowed = this
                .update(cx, |workspace, cx| deliver(workspace, cx))
                .unwrap_or(false);
            if !allowed {
                return;
            }
            if let Some(path) = icon {
                let (clicked, response) = async_channel::bounded(1);
                let native = notification.clone();
                let result = crate::runtime::spawn(async move {
                    alerts::desktop::show(&native, &path, clicked).await
                })
                .await;
                if matches!(result, Ok(Ok(()))) {
                    if response.recv().await.is_ok() {
                        let _ = this.update_in(cx, |workspace, window, cx| {
                            workspace.activate_alert(&notification.tag, window, cx)
                        });
                    }
                    return;
                }
                tracing::debug!(?result, "Could not show notification with profile image");
            }
            let _ = this.update(cx, |workspace, cx| {
                if deliver(workspace, cx) {
                    cx.show_system_notification(notification);
                }
            });
        })
        .detach();
    }

    fn open_notification(
        &mut self,
        channel: &str,
        message: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_history(Action::Read(channel.to_owned()), cx);
        if let Some(id) = message {
            self.jump_to_message(channel, id, window, cx);
        } else {
            self.show_channel(channel, cx);
        }
    }

    pub(super) fn toggle_notifications(&mut self, cx: &mut Context<Self>) {
        if matches!(self.menu.get(), Some(WorkspaceMenu::Notifications)) {
            self.close_menu(cx);
        } else {
            self.live_tab = false;
            self.set_menu(Some(WorkspaceMenu::Notifications), cx);
        }
    }

    fn edit_history(&self, action: Action, cx: &App) {
        self.session.read(cx).pings.edit(action);
    }

    pub(super) fn notifications_fill_window(&self, window: &Window) -> bool {
        matches!(self.menu.get(), Some(WorkspaceMenu::Notifications))
            && window.viewport_size().width < px(640.)
    }

    pub(super) fn render_notifications(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = *cx.palette();
        let dnd = self.config(cx).highlights.do_not_disturb_enabled;
        let bell_offset = motion::value(
            "notification-dnd-offset",
            f32::from(dnd),
            motion::colors(),
            window,
            cx,
        );
        let mode = motion::value(
            "notification-selection",
            f32::from(self.selection.is_some()),
            motion::colors(),
            window,
            cx,
        );
        let tab = motion::value(
            "notification-tab",
            f32::from(self.live_tab),
            motion::colors(),
            window,
            cx,
        );
        let center = &self.session.read(cx).pings;
        let config = self.config(cx);
        let show_tabs = !center.live.rows.is_empty()
            || (config.highlights.live_indicators_enabled
                && (config.highlights.live_push_notifications_enabled
                    || config.twitch.channels.iter().any(|c| {
                        peepochat_config::is_live_notifications_enabled_for_channel(
                            config, &c.login,
                        )
                    })));
        let live = show_tabs && self.live_tab;
        let history = center.entries(live);
        let size = window.viewport_size();
        let header = div()
            .h(px(44.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_4()
            .gap_2()
            .bg(palette.sidebar)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_1()
                    .tw_text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Notifications"),
            )
            .child(
                surface("notification-dnd")
                    .relative()
                    .children(self.shortcut_hint(&super::hotkeys::ToggleDoNotDisturb, cx))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(28.))
                    .cursor_pointer()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .foreground(palette.muted_foreground, palette.foreground)
                    .child(if size.width < px(380.) {
                        "DnD"
                    } else {
                        "Do not disturb"
                    })
                    .child(
                        div()
                            .w(px(40.))
                            .h(px(22.))
                            .flex_shrink_0()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .pl(px(1. + 18. * bell_offset))
                            .bg(motion::mix(palette.input, palette.destructive, bell_offset))
                            .child(
                                div()
                                    .size(px(20.))
                                    .rounded_full()
                                    .bg(palette.foreground)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        lucide(if dnd { "bell-off" } else { "bell" })
                                            .size(px(14.))
                                            .text_color(if dnd {
                                                palette.destructive
                                            } else {
                                                palette.background
                                            }),
                                    ),
                            ),
                    )
                    .app_tooltip(Tooltip::text(if dnd {
                        "Turn off do not disturb"
                    } else {
                        "Turn on do not disturb"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_do_not_disturb(cx))),
            )
            .child(
                icon_button(
                    "close-notifications",
                    "x",
                    ButtonVariant::Ghost,
                    ButtonSize::IconSm,
                    cx,
                )
                .app_tooltip(Tooltip::text("Close"))
                .on_click(cx.listener(|this, _, _, cx| this.close_menu(cx))),
            );
        let mut panel = div()
            .id("notification-center")
            .test_support()
            .occlude()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .child(header);
        if show_tabs {
            let mut tabs = div()
                .flex()
                .flex_shrink_0()
                .h(px(32.))
                .items_center()
                .p(px(3.))
                .tw_rounded_lg()
                .bg(palette.muted)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .mx(px(3.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .relative()
                                .left(gpui_kit::relative(tab * 0.5))
                                .w_1_2()
                                .h(px(25.))
                                .tw_rounded_md()
                                .shadow_sm()
                                .map(|el| {
                                    if palette.is_dark {
                                        el.border_1()
                                            .border_color(palette.input)
                                            .bg(palette.input.opacity(0.3))
                                    } else {
                                        el.bg(palette.background)
                                    }
                                }),
                        ),
                );
            for (is_live, label, icon, entries) in [
                (false, "Pings", "bell-ring", &center.history),
                (true, "Live", "radio", &center.live),
            ] {
                let count: usize = entries.unread.values().sum();
                tabs = tabs.child(
                    surface(label)
                        .flex_1()
                        .h(px(25.))
                        .flex()
                        .justify_center()
                        .items_center()
                        .gap_1p5()
                        .tw_text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .tw_rounded_md()
                        .cursor_pointer()
                        .map(|el| {
                            if is_live == live {
                                el.foreground(palette.foreground, palette.foreground)
                            } else {
                                el.foreground(
                                    if palette.is_dark {
                                        palette.muted_foreground
                                    } else {
                                        palette.foreground.opacity(0.6)
                                    },
                                    palette.foreground,
                                )
                            }
                        })
                        .child(lucide(icon).size(px(14.)))
                        .child(label)
                        .when(count > 0, |el| {
                            el.child(
                                div()
                                    .tw_text_xs()
                                    .text_color(palette.muted_foreground)
                                    .child(if count > 99 {
                                        "(99+)".to_owned()
                                    } else {
                                        format!("({count})")
                                    }),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.live_tab != is_live {
                                this.selection = None;
                                this.live_tab = is_live;
                            }
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(tabs),
            );
        }
        if history.rows.is_empty() {
            panel = panel.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .tw_text_sm()
                    .text_color(palette.muted_foreground)
                    .child(
                        div()
                            .size(px(40.))
                            .rounded_full()
                            .bg(palette.muted)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(lucide("bell").size(px(16.))),
                    )
                    .child(if live {
                        "No live notifications yet."
                    } else {
                        "No ping notifications yet."
                    }),
            );
        } else {
            let controls = self.history_controls(history, live, cx);
            let entries = history.rows.clone();
            let more = history.more;
            let scroll = crate::ui::scroll::scroll_handle(
                if live {
                    "live-list-scroll"
                } else {
                    "ping-list-scroll"
                },
                window,
                cx,
            );
            let rows = div()
                .id(if live { "live-list" } else { "ping-list" })
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .children(
                    entries
                        .iter()
                        .map(|ping| self.ping_row(ping, live, mode, window, cx)),
                )
                .when(more, |el| {
                    el.child(
                        div().flex().justify_center().py_3().child(
                            button("older-pings", ButtonVariant::Outline, ButtonSize::Sm, cx)
                                .child("Show older notifications")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.edit_history(Action::More(live), cx)
                                })),
                        ),
                    )
                });
            panel = panel.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(rows.child(div().h(px(60.)).flex_shrink_0()).child(
                        crate::ui::scroll::vertical_scrollbar("notification-scrollbar", &scroll),
                    ))
                    .children(controls),
            );
        }
        let entrance = motion::Entrance::new(
            motion::presence_progress(motion::presence(
                "notification-center-fill",
                true,
                motion::animate(motion::POPOVER_DURATION),
                window,
                cx,
            )),
            Some(motion::SlideFrom::Top),
            motion::SLIDE_DISTANCE,
        );
        if self.notifications_fill_window(window) {
            return Some(
                panel
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .top(entrance.offset_y)
                    .opacity(entrance.opacity)
                    .into_any_element(),
            );
        }
        let mut anchor = self.bell_bounds.get()?;
        anchor.origin.x += size.width;
        let panel = panel
            .w(px(448.).min(size.width - px(16.)))
            .h(px(596.).min(size.height - anchor.bottom() - px(12.)))
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.foreground.opacity(0.1))
            .shadow_md()
            .on_mouse_down_out(cx.listener(
                move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    if !anchor.contains(&event.position) {
                        this.close_menu(cx);
                    }
                },
            ));
        Some(named_popup_at(
            "notification-popup",
            point(anchor.right(), anchor.bottom() + px(2.)),
            Anchor::TopRight,
            panel.into_any_element(),
        ))
    }

    fn history_controls(
        &self,
        history: &History,
        live: bool,
        cx: &Context<Self>,
    ) -> [AnyElement; 2] {
        let palette = *cx.palette();
        let floating = || {
            div()
                .absolute()
                .bottom_3()
                .occlude()
                .bg(palette.popover)
                .tw_rounded_md()
                .shadow_md()
        };
        let left = floating().left_4().flex().items_center();
        let right = floating().right_4();
        if let Some(selection) = &self.selection {
            let count = selection.count();
            let all = count == history.total;
            let left = left
                .gap_1p5()
                .child(
                    icon_button(
                        "cancel-selection",
                        "x",
                        ButtonVariant::Outline,
                        ButtonSize::IconSm,
                        cx,
                    )
                    .app_tooltip(Tooltip::text("Cancel selection"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selection = None;
                        cx.notify();
                    })),
                )
                .child(
                    button("select-pings", ButtonVariant::Outline, ButtonSize::Sm, cx)
                        .child(if all { "Deselect all" } else { "Select all" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let center = &this.session.read(cx).pings;
                            this.selection = Some(if all {
                                Selection::default()
                            } else {
                                Selection::all(center.entries(live))
                            });
                            cx.notify();
                        })),
                );
            let right = right.when(count > 0, |el| {
                el.child(
                    button(
                        "delete-selected",
                        ButtonVariant::Destructive,
                        ButtonSize::Sm,
                        cx,
                    )
                    .child(lucide("trash").size(px(14.)))
                    .child(format!("Delete ({count})"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(selection) = this.selection.take() {
                            this.edit_history(Action::Delete(live, selection), cx);
                            cx.notify();
                        }
                    })),
                )
            });
            [left.into_any_element(), right.into_any_element()]
        } else {
            let left = left.child(
                icon_button(
                    "select-delete",
                    "trash",
                    ButtonVariant::Outline,
                    ButtonSize::IconSm,
                    cx,
                )
                .app_tooltip(Tooltip::text("Select notifications to delete"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selection = Some(Selection::default());
                    cx.notify();
                })),
            );
            let right = right.child(
                button("read-pings", ButtonVariant::Outline, ButtonSize::Sm, cx)
                    .child(lucide("check-check").size(px(14.)))
                    .child("Mark all as read")
                    .disabled(history.unread.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_history(Action::ReadAll(live), cx)
                    })),
            );
            [left.into_any_element(), right.into_any_element()]
        }
    }

    fn ping_row(
        &self,
        ping: &Ping,
        live: bool,
        mode: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let channel = ping.channel.clone();
        let message = (!live).then(|| ping.message_id.clone());
        let name = if ping.name.is_empty() {
            &ping.login
        } else {
            &ping.name
        };
        let id = ping.id;
        let hover = motion::hover(("ping-hover", id as u64), motion::colors(), window, cx);
        let actions = hover.progress * (1. - mode);
        let config = self.config(cx);
        let selecting = self.selection.is_some();
        let selected = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.contains(id));
        let avatar = if live {
            config
                .twitch
                .channels
                .iter()
                .find(|c| c.login == channel)
                .and_then(|c| c.profile_image_url.as_deref())
        } else {
            self.session.read(cx).ping_avatar(&ping.login)
        };
        let highlight = HighlightStyle {
            background_color: Some(palette.primary.opacity(0.25)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let body = StyledText::new(ping.text.clone())
            .with_highlights(ping.range.clone().map(|range| (range, highlight)));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .min_w(px(68.))
                            .text_right()
                            .opacity((1. - 2. * actions).max(0.))
                            .child(relative_time(ping.at)),
                    ),
            )
            .child(
                div()
                    .mt_0p5()
                    .truncate()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(if live {
                        "Went live".to_owned()
                    } else {
                        format!(
                            "Pinged you in #{}{}",
                            channel,
                            if ping.missed { " · While away" } else { "" }
                        )
                    }),
            )
            .child(div().mt_1p5().line_clamp(3).child(body));
        div()
            .id(("ping", id as u64))
            .on_hover(hover.listener())
            .relative()
            .flex()
            .items_start()
            .px_4()
            .py_3()
            .gap_3()
            .tw_text_sm()
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.muted.opacity(0.4 * hover.progress))
            .when(selected, |el| el.bg(palette.primary.opacity(0.1)))
            .child(
                div()
                    .id("navigate")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_3()
                    .cursor_pointer()
                    .when(!ping.unread && !selecting, |el| el.opacity(0.7))
                    .child(
                        div()
                            .size(px(36.))
                            .flex_shrink_0()
                            .relative()
                            .when(mode < 1., |el| {
                                el.child(div().opacity(1. - mode).child(channel_avatar(
                                    name,
                                    avatar,
                                    px(36.),
                                    cx,
                                )))
                            })
                            .when(mode > 0., |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .opacity(mode)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .size(px(20.))
                                                .border_1()
                                                .border_color(palette.muted_foreground)
                                                .tw_rounded_sm()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(selected, |el| {
                                                    el.bg(palette.primary)
                                                        .border_color(palette.primary)
                                                        .child(
                                                            lucide("check")
                                                                .size(px(16.))
                                                                .text_color(
                                                                    palette.primary_foreground,
                                                                ),
                                                        )
                                                }),
                                        ),
                                )
                            }),
                    )
                    .child(text)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(selection) = &mut this.selection {
                            selection.toggle(id);
                            cx.notify();
                        } else {
                            this.open_notification(&channel, message.as_deref(), window, cx);
                        }
                    })),
            )
            .when(!selecting, |el| {
                el.child(
                    div()
                        .absolute()
                        .right_4()
                        .top_2()
                        .flex()
                        .gap_1()
                        .opacity((actions * 2. - 1.).max(0.))
                        .when(!hover.hovered(cx) && actions == 0., |el| el.invisible())
                        .child(
                            button(
                                "toggle-read",
                                ButtonVariant::Outline,
                                ButtonSize::IconSm,
                                cx,
                            )
                            .child(
                                lucide(if ping.unread { "check" } else { "undo-2" }).size(px(16.)),
                            )
                            .app_tooltip(Tooltip::text(if ping.unread {
                                "Mark as read"
                            } else {
                                "Mark as unread"
                            }))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.edit_history(Action::Toggle(id), cx)
                                },
                            )),
                        )
                        .child(
                            button(
                                "remove-ping",
                                ButtonVariant::Destructive,
                                ButtonSize::IconSm,
                                cx,
                            )
                            .child(lucide("trash").size(px(16.)))
                            .app_tooltip(Tooltip::text("Remove from history"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.edit_history(Action::Remove(id), cx)
                                },
                            )),
                        ),
                )
            })
            .into_any_element()
    }
}
