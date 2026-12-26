use gpui_kit::{
    Anchor, AnyElement, AppContext, ClickEvent, Context, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder, px, svg,
};
use peepochat_config::quick_actions::move_message_quick_action;
use peepochat_config::{
    AppConfig, ChatModesVisibility, DeletedMessagesBehavior, GifMessageAppearance,
    MessageQuickActionId, MessageQuickActionsConfig,
};
use peepochat_twitch::moderation::{
    AccountContext, can_ban_or_timeout_users, can_delete_chat_messages,
};

use super::widgets::{
    SWITCH_LINE_BOX, SwitchRow, group, row_text, section, select_row, select_trigger, slider_row,
    tab,
};
use super::{OpenSelect, SelectKind, Settings, patch_config, toggle};
use crate::chat::row::lucide;
use crate::theme::ActivePalette;
use crate::ui::button::Button;
use crate::ui::menu::{Menu, MenuEntry, MenuItem, capture_bounds, popup_at};
use crate::ui::slider::Slider;
use crate::ui::switch::Switch;
use crate::ui::text::{ShadcnRadius, TailwindText, radius_lg_inner};
use crate::ui_state::UiPrefs;

const DELETED_OPTIONS: [(DeletedMessagesBehavior, &str); 3] = [
    (DeletedMessagesBehavior::Remove, "Remove from list"),
    (DeletedMessagesBehavior::Strikethrough, "Strikethrough"),
    (DeletedMessagesBehavior::ShowOnHover, "Show on hover"),
];

const CHAT_MODES_OPTIONS: [(ChatModesVisibility, &str); 3] = [
    (ChatModesVisibility::Always, "Always visible"),
    (
        ChatModesVisibility::WhenPermitted,
        "When permissions allow changes",
    ),
    (ChatModesVisibility::Hidden, "Hidden"),
];

const GIF_OPTIONS: [(GifMessageAppearance, &str); 3] = [
    (GifMessageAppearance::Display, "Display GIFs in chat"),
    (GifMessageAppearance::Links, "Only display GIF links"),
    (GifMessageAppearance::Disabled, "Disabled"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Requirement {
    None,
    Delete,
    Moderate,
}

fn quick_action_meta(id: MessageQuickActionId) -> (&'static str, &'static str, Requirement) {
    match id {
        MessageQuickActionId::Copy => ("Copy message", "copy", Requirement::None),
        MessageQuickActionId::Reply => ("Reply", "corner-up-left", Requirement::None),
        MessageQuickActionId::Delete => ("Delete message", "trash", Requirement::Delete),
        MessageQuickActionId::Timeout => ("Timeout", "clock", Requirement::Moderate),
        MessageQuickActionId::Ban => ("Ban", "ban", Requirement::Moderate),
    }
}

fn quick_action_enabled(config: &MessageQuickActionsConfig, id: MessageQuickActionId) -> bool {
    match id {
        MessageQuickActionId::Copy => config.copy_enabled,
        MessageQuickActionId::Reply => config.reply_enabled,
        MessageQuickActionId::Delete => config.delete_enabled,
        MessageQuickActionId::Timeout => config.timeout_enabled,
        MessageQuickActionId::Ban => config.ban_enabled,
    }
}

fn set_quick_action_enabled(
    config: &mut MessageQuickActionsConfig,
    id: MessageQuickActionId,
    enabled: bool,
) {
    match id {
        MessageQuickActionId::Copy => config.copy_enabled = enabled,
        MessageQuickActionId::Reply => config.reply_enabled = enabled,
        MessageQuickActionId::Delete => config.delete_enabled = enabled,
        MessageQuickActionId::Timeout => config.timeout_enabled = enabled,
        MessageQuickActionId::Ban => config.ban_enabled = enabled,
    }
}

#[derive(Clone, Copy)]
struct QuickActionDrag(MessageQuickActionId);

struct QuickActionDragPreview(MessageQuickActionId);

impl Render for QuickActionDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let (title, icon, _) = quick_action_meta(self.0);
        div()
            .w(px(280.))
            .flex()
            .items_center()
            .gap_3()
            .py_2p5()
            .pr_3()
            .pl_1p5()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .bg(palette.background)
            .shadow_sm()
            .text_color(palette.foreground)
            .child(
                div()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(palette.muted_foreground)
                    .child(lucide("grip-vertical").size(px(16.))),
            )
            .child(
                lucide(icon)
                    .size(px(16.))
                    .text_color(palette.muted_foreground),
            )
            .child(
                div()
                    .tw_text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
    }
}

fn permissions(config: &AppConfig) -> (bool, bool) {
    let account = config
        .twitch
        .account
        .as_ref()
        .map(|account| AccountContext {
            id: account.id.clone(),
            login: account.login.clone(),
            scopes: account.scopes.clone(),
        });
    (
        can_delete_chat_messages(account.as_ref()),
        can_ban_or_timeout_users(account.as_ref()),
    )
}

fn is_visible(requirement: Requirement, can_delete: bool, can_moderate: bool) -> bool {
    match requirement {
        Requirement::None => true,
        Requirement::Delete => can_delete,
        Requirement::Moderate => can_moderate,
    }
}

impl Settings {
    fn open_select(&mut self, kind: SelectKind, event: &ClickEvent, cx: &mut Context<Self>) {
        if self.select.get().is_some_and(|open| open.kind == kind) {
            self.select.close(cx);
        } else {
            self.select.open(OpenSelect {
                kind,
                position: event.position(),
            });
        }
        cx.notify();
    }

    pub(super) fn select_button(
        &mut self,
        id: &'static str,
        kind: SelectKind,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Button {
        let bounds = self.select_triggers.entry(kind).or_default().clone();
        select_trigger(id, label.to_owned(), cx)
            .relative()
            .child(capture_bounds(bounds))
            .on_click(cx.listener(move |dialog, event, _, cx| dialog.open_select(kind, event, cx)))
    }

    pub(super) fn render_select(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (select, phase) = self.select.visible(window, cx)?;
        let config = self.config(cx);
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut gpui_kit::App| {
                let _ = weak.update(cx, |dialog, cx| {
                    dialog.select.close(cx);
                    cx.notify();
                });
            }
        };
        let trigger = self
            .select_triggers
            .get(&select.kind)
            .and_then(|bounds| bounds.get());
        let mut menu = Menu::new("settings-select", dismiss)
            .phase(phase)
            .width(px(240.))
            .trigger(trigger);
        match select.kind {
            SelectKind::DeletedMessages => {
                let current = config.chat.deleted_messages_behavior;
                for (value, label) in DELETED_OPTIONS {
                    let session = self.session.clone();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            patch_config(&session, cx, |config| {
                                config.chat.deleted_messages_behavior = value
                            })
                        }),
                        value == current,
                    ));
                }
            }
            SelectKind::ChatModesVisibility => {
                let current = config.chat.chat_modes_visibility;
                for (value, label) in CHAT_MODES_OPTIONS {
                    let session = self.session.clone();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            patch_config(&session, cx, |config| {
                                config.chat.chat_modes_visibility = value
                            })
                        }),
                        value == current,
                    ));
                }
            }
            SelectKind::GifMessages => {
                let current = config.chat.gif_message_appearance;
                for (value, label) in GIF_OPTIONS {
                    let session = self.session.clone();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            patch_config(&session, cx, |config| {
                                config.chat.gif_message_appearance = value
                            })
                        }),
                        value == current,
                    ));
                }
            }
            SelectKind::PlayerMode => {
                let current =
                    (!UiPrefs::state(cx).player.open_in_popout).then_some(config.player.mode);
                for (value, label) in super::player::PLAYER_MODE_OPTIONS {
                    let session = self.session.clone();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            UiPrefs::update(cx, |state| {
                                state.player.open_in_popout = value.is_none()
                            });
                            if let Some(mode) = value {
                                patch_config(&session, cx, |config| config.player.mode = mode);
                            }
                        }),
                        value == current,
                    ));
                }
            }
            SelectKind::PlayerMultiAudio => {
                let current = config.player.multi_audio;
                for (value, label) in super::player::MULTI_AUDIO_OPTIONS {
                    let session = self.session.clone();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            patch_config(&session, cx, |config| config.player.multi_audio = value)
                        }),
                        value == current,
                    ));
                }
            }
            SelectKind::PlayerPreferredQuality => {
                let current = UiPrefs::state(cx).player.preferred_quality.clone();
                for (value, label) in super::player::QUALITY_OPTIONS {
                    let selected = current.eq_ignore_ascii_case(value);
                    let next = value.to_owned();
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            UiPrefs::update(cx, |state| {
                                state.player.preferred_quality = next.clone()
                            });
                        }),
                        selected,
                    ));
                }
            }
            SelectKind::PlayerUnfocusedQuality => {
                let current = UiPrefs::state(cx).player.unfocused_quality.clone();
                for (value, label) in super::player::UNFOCUSED_QUALITY_OPTIONS {
                    let selected = current.as_deref() == value;
                    let next = value.map(str::to_owned);
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            UiPrefs::update(cx, |state| {
                                state.player.unfocused_quality = next.clone()
                            });
                        }),
                        selected,
                    ));
                }
            }
            SelectKind::PlayerProxyMode => {
                let current = UiPrefs::state(cx).player.proxy_mode;
                for (value, label) in super::player::PROXY_MODE_OPTIONS {
                    menu = menu.entry(MenuEntry::Checkbox(
                        MenuItem::new(label, move |_, cx| {
                            UiPrefs::update(cx, |state| state.player.proxy_mode = value);
                        }),
                        value == current,
                    ));
                }
            }
        }
        Some(popup_at(select.position, Anchor::TopLeft, menu.render(cx)))
    }

    fn render_quick_actions(&self, config: &AppConfig, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let (can_delete, can_moderate) = permissions(config);
        let actions = config.chat.message_quick_actions.clone();
        let visible: Vec<_> = actions
            .order
            .iter()
            .copied()
            .filter(|id| is_visible(quick_action_meta(*id).2, can_delete, can_moderate))
            .collect();
        let count = visible.len();
        let mut rows = Vec::new();
        for (index, id) in visible.into_iter().enumerate() {
            let (title, icon, _) = quick_action_meta(id);
            let session = self.session.clone();
            let drop_session = self.session.clone();
            rows.push(
                div()
                    .id(SharedString::from(format!(
                        "settings-quick-action-{}",
                        id.as_str()
                    )))
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2p5()
                    .pr_3()
                    .pl_1p5()
                    .when(index == 0, |this| this.rounded_t(radius_lg_inner()))
                    .when(index + 1 == count, |this| this.rounded_b(radius_lg_inner()))
                    .drag_over::<QuickActionDrag>(move |style, _, _, _| {
                        style.bg(palette.primary.opacity(0.06))
                    })
                    .on_drop(move |drag: &QuickActionDrag, _, cx| {
                        let active = drag.0;
                        if active == id {
                            return;
                        }
                        patch_config(&drop_session, cx, |config| {
                            let (can_delete, can_moderate) = permissions(config);
                            config.chat.message_quick_actions.order = move_message_quick_action(
                                &config.chat.message_quick_actions.order,
                                active,
                                id,
                                |candidate| {
                                    is_visible(
                                        quick_action_meta(candidate).2,
                                        can_delete,
                                        can_moderate,
                                    )
                                },
                            );
                        });
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "settings-quick-action-grip-{}",
                                id.as_str()
                            )))
                            .size(px(24.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .tw_rounded_sm()
                            .text_color(palette.muted_foreground)
                            .cursor_grab()
                            .hover(move |style| style.text_color(palette.foreground))
                            .on_drag(QuickActionDrag(id), |drag, _, _, cx| {
                                cx.new(|_| QuickActionDragPreview(drag.0))
                            })
                            .child(lucide("grip-vertical").size(px(16.))),
                    )
                    .child(
                        lucide(icon)
                            .size(px(16.))
                            .flex_shrink_0()
                            .text_color(palette.muted_foreground),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .tw_text_sm()
                            .line_height(px(17.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(title),
                    )
                    .child(
                        Switch::new(
                            SharedString::from(format!(
                                "settings-quick-action-switch-{}",
                                id.as_str()
                            )),
                            quick_action_enabled(&actions, id),
                        )
                        .on_change(move |checked, _, cx| {
                            patch_config(&session, cx, |config| {
                                set_quick_action_enabled(
                                    &mut config.chat.message_quick_actions,
                                    id,
                                    checked,
                                )
                            })
                        }),
                    )
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    pub(super) fn render_chat(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let config = self.config(cx).clone();
        let session = &self.session.clone();
        let chat = &config.chat;
        let (can_delete, can_moderate) = permissions(&config);

        let max_messages = self
            .max_messages_preview
            .unwrap_or(chat.max_live_messages_per_channel);
        let feed = group(
            vec![
                slider_row(
                    "Max messages",
                    Some("Older messages are dropped when the feed grows beyond this limit."),
                    max_messages.to_string(),
                    Slider::new(&self.max_messages).into_any_element(),
                    cx,
                ),
                SwitchRow::new(
                    "settings-recent-messages",
                    "Show recent messages",
                    chat.recent_messages_enabled,
                )
                .description("Fetch messages sent before you connected to the channel.")
                .icon("rotate-ccw-clock")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.recent_messages_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-clear-chat",
                    "Clear chat when instructed",
                    chat.clear_chat_when_instructed,
                )
                .description("Moderators are exempt from clear commands.")
                .icon("eraser")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.clear_chat_when_instructed = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-hide-blocked",
                    "Hide blocked users",
                    chat.hide_blocked_users,
                )
                .icon("user-x")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.hide_blocked_users = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-suspicious",
                    "Show suspicious activity",
                    chat.show_suspicious_activity,
                )
                .description("Show monitored or restricted messages in applicable channels.")
                .icon("shield-alert")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.show_suspicious_activity = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let deleted_label = DELETED_OPTIONS
            .iter()
            .find(|(value, _)| *value == chat.deleted_messages_behavior)
            .map(|(_, label)| *label)
            .unwrap_or_default();
        let gif_label = GIF_OPTIONS
            .iter()
            .find(|(value, _)| *value == chat.gif_message_appearance)
            .map(|(_, label)| *label)
            .unwrap_or_default();
        let content = group(
            vec![
                select_row(
                    "Deleted messages",
                    None,
                    self.select_button(
                        "settings-deleted-select",
                        SelectKind::DeletedMessages,
                        deleted_label,
                        cx,
                    ),
                    cx,
                ),
                select_row(
                    "GIF messages",
                    Some("How Tier 2 and Tier 3 subscriber GIFs appear in chat."),
                    self.select_button(
                        "settings-gif-select",
                        SelectKind::GifMessages,
                        gif_label,
                        cx,
                    ),
                    cx,
                ),
            ],
            cx,
        );

        let chat_modes_label = CHAT_MODES_OPTIONS
            .iter()
            .find(|(value, _)| *value == chat.chat_modes_visibility)
            .map(|(_, label)| *label)
            .unwrap_or_default();
        let composer = group(
            vec![select_row(
                "Chat modes button",
                None,
                self.select_button(
                    "settings-chat-modes-select",
                    SelectKind::ChatModesVisibility,
                    chat_modes_label,
                    cx,
                ),
                cx,
            )],
            cx,
        );

        let quick_actions_description = if can_delete || can_moderate {
            "Buttons shown when you hover a message. Drag to reorder them. Some actions only appear in chats you have permissions for."
        } else {
            "Buttons shown when you hover a message. Drag to reorder them."
        };

        let user_cards = group(
            vec![
                SwitchRow::new(
                    "settings-card-info",
                    "Profile details",
                    chat.user_card.info_cards_enabled,
                )
                .description("Bio, account creation date, subscription and user type.")
                .icon("id-card")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.user_card.info_cards_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-card-recent",
                    "Recent messages",
                    chat.user_card.recent_messages_enabled,
                )
                .description("The user's latest messages in the loaded chat history.")
                .icon("messages-square")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.user_card.recent_messages_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-card-moderation",
                    "Moderation actions",
                    chat.user_card.moderation_actions_enabled,
                )
                .description("Timeout, ban and role buttons in channels you moderate.")
                .icon("shield")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.user_card.moderation_actions_enabled = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let header = group(
            vec![
                SwitchRow::new(
                    "settings-header-viewers",
                    "View count",
                    chat.stream_info.viewer_count_enabled,
                )
                .icon("eye")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.stream_info.viewer_count_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-header-title",
                    "Title",
                    chat.stream_info.title_enabled,
                )
                .icon("type")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.stream_info.title_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-header-category",
                    "Category",
                    chat.stream_info.category_enabled,
                )
                .icon("gamepad-2")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.stream_info.category_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-header-uptime",
                    "Uptime",
                    chat.stream_info.uptime_enabled,
                )
                .icon("clock")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.stream_info.uptime_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-header-preview",
                    "Live stream preview",
                    UiPrefs::state(cx).stream_tooltip_preview,
                )
                .description("Show a thumbnail when hovering over the stream title or category.")
                .icon("image")
                .render(
                    |checked, window, cx| {
                        UiPrefs::update(cx, |state| state.stream_tooltip_preview = checked);
                        window.refresh();
                    },
                    cx,
                ),
            ],
            cx,
        );

        let providers = group(
            vec![
                provider_row(
                    "settings-bttv",
                    "BetterTTV",
                    "brand/bttv.svg",
                    chat.emotes.bttv_enabled,
                    toggle(session, |config, checked| {
                        config.chat.emotes.bttv_enabled = checked
                    }),
                    cx,
                ),
                provider_row(
                    "settings-ffz",
                    "FrankerFaceZ",
                    "brand/ffz.svg",
                    chat.emotes.ffz_enabled,
                    toggle(session, |config, checked| {
                        config.chat.emotes.ffz_enabled = checked
                    }),
                    cx,
                ),
                provider_row(
                    "settings-7tv",
                    "7TV",
                    "brand/7tv.svg",
                    chat.emotes.seventv_enabled,
                    toggle(session, |config, checked| {
                        config.chat.emotes.seventv_enabled = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let seventv = chat.emotes.seventv_enabled.then(|| {
            let rows = group(
                vec![
                    SwitchRow::new(
                        "settings-7tv-unlisted",
                        "Show unlisted emotes",
                        chat.emotes.show_unlisted_emotes,
                    )
                    .description(
                        "Render 7TV emotes that are not yet approved for listing on 7tv.app.",
                    )
                    .icon("eye")
                    .render(
                        toggle(session, |config, checked| {
                            config.chat.emotes.show_unlisted_emotes = checked
                        }),
                        cx,
                    ),
                    SwitchRow::new(
                        "settings-7tv-zero-width",
                        "Enable zero-width emotes",
                        chat.emotes.zero_width_emotes_enabled,
                    )
                    .description("Overlay 7TV zero-width emotes on the emote before them in chat.")
                    .icon("layers-2")
                    .render(
                        toggle(session, |config, checked| {
                            config.chat.emotes.zero_width_emotes_enabled = checked
                        }),
                        cx,
                    ),
                    SwitchRow::new(
                        "settings-7tv-live",
                        "Real-time emote updates",
                        chat.emotes.live_emote_updates_enabled,
                    )
                    .description(
                        "Apply 7TV channel emote changes as they happen, without refreshing.",
                    )
                    .icon("radio")
                    .render(
                        toggle(session, |config, checked| {
                            config.chat.emotes.live_emote_updates_enabled = checked
                        }),
                        cx,
                    ),
                ],
                cx,
            );
            section("7TV", None, rows, cx)
        });

        let mut sections = vec![
            section(
                "Feed",
                Some("Message flow and limits for every channel view."),
                feed,
                cx,
            ),
            section("Message content", None, content, cx),
            section("Composer", None, composer, cx),
            section(
                "Message quick actions",
                Some(quick_actions_description),
                self.render_quick_actions(&config, cx),
                cx,
            ),
            section(
                "User cards",
                Some("Sections shown when you open a user's card."),
                user_cards,
                cx,
            ),
            section(
                "Channel header",
                Some("Details shown when you expand a channel header in chat."),
                header,
                cx,
            ),
            section("Emote services", None, providers, cx),
        ];
        sections.extend(seventv);
        tab(sections)
    }
}

fn provider_row(
    id: &'static str,
    title: &str,
    image: &'static str,
    checked: bool,
    on_change: impl Fn(bool, &mut Window, &mut gpui_kit::App) + 'static,
    cx: &gpui_kit::App,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2p5()
        .child(
            div()
                .flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .gap_3()
                .child(
                    svg()
                        .path(image)
                        .size(px(16.))
                        .flex_shrink_0()
                        .text_color(cx.palette().foreground),
                )
                .child(row_text(title, None, cx)),
        )
        .child(
            div()
                .flex_shrink_0()
                .h(px(SWITCH_LINE_BOX))
                .child(Switch::new(id, checked).on_change(on_change)),
        )
        .into_any_element()
}
