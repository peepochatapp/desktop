use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use peepochat_config::{HIGHLIGHT_PING_PATTERN_MAX_LENGTH, HighlightPingRule, truncate_utf16};

use super::widgets::{SwitchRow, group, row_text, section, tab};
use super::{PingInput, Settings, patch_config, toggle};
use crate::alerts::{self, Kind};
use crate::backup_extras::{load_extras, save_extras};
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, icon_button};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

fn create_ping_rule_id() -> String {
    format!("ping-{}", uuid::Uuid::new_v4())
}

fn clamp_pattern(pattern: &str) -> String {
    truncate_utf16(pattern, HIGHLIGHT_PING_PATTERN_MAX_LENGTH).to_owned()
}

pub(super) fn sound_names(
    extras: &peepochat_config::BackupExtras,
) -> std::collections::HashMap<String, String> {
    extras
        .embedded_sounds
        .iter()
        .filter_map(|item| {
            Some((
                item["id"].as_str()?.to_owned(),
                item["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

impl Settings {
    fn change_sound(&mut self, kind: Kind, reset: bool, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        let prompt = (!reset).then(|| {
            cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose an alert sound".into()),
            })
        });
        let highlights = &self.config(cx).highlights;
        let other = match kind {
            Kind::Ping => Kind::Live,
            Kind::Live => Kind::Ping,
        };
        let remove = kind
            .id(highlights)
            .filter(|id| Some(*id) != other.id(highlights))
            .map(str::to_owned);
        self.data_busy = true;
        cx.notify();
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let path = if let Some(prompt) = prompt {
                let Some(path) = prompt
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|paths| paths.into_iter().next())
                else {
                    let _ = this.update(cx, |dialog, cx| {
                        dialog.data_busy = false;
                        cx.notify();
                    });
                    return;
                };
                Some(path)
            } else {
                None
            };
            let result = cx
                .background_spawn(async move {
                    let dir = crate::runtime::config_dir();
                    let mut extras = load_extras(&dir)?;
                    let sound = path.as_deref().map(alerts::import_sound).transpose()?;
                    if let Some(id) = remove {
                        extras.embedded_sounds.retain(|s| s["id"] != id);
                    }
                    let id = sound
                        .as_ref()
                        .and_then(|s| s["id"].as_str())
                        .map(str::to_owned);
                    extras.embedded_sounds.extend(sound);
                    save_extras(&dir, &extras)?;
                    anyhow::Ok((id, sound_names(&extras)))
                })
                .await;
            let _ = this.update(cx, |dialog, cx| {
                dialog.data_busy = false;
                match result {
                    Ok((id, names)) => {
                        dialog.sound_names = names;
                        dialog.patch(cx, |config| kind.set(&mut config.highlights, id));
                    }
                    Err(error) => dialog.notice(
                        NoticeLevel::Error,
                        format!("Could not update sound: {error}"),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
    }

    fn sound_row(&self, kind: Kind, cx: &Context<Self>) -> AnyElement {
        let config = &self.config(cx).highlights;
        let title = match kind {
            Kind::Ping => "Ping sound",
            Kind::Live => "Live notification sound",
        };
        let palette = *cx.palette();
        let id = kind.id(config);
        let label = id
            .map(|key| {
                self.sound_names
                    .get(key)
                    .map(String::as_str)
                    .unwrap_or("Custom sound")
            })
            .unwrap_or("Default sound");
        let picker = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_2()
            .tw_rounded_md()
            .border_1()
            .border_color(palette.border)
            .bg(palette.muted.opacity(0.25))
            .child(
                div()
                    .size(px(28.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tw_rounded_md()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.background)
                    .child(
                        lucide("music-2")
                            .size(px(14.))
                            .text_color(palette.muted_foreground),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tw_text_xs()
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(
                        button(
                            "preview-sound",
                            ButtonVariant::GhostMuted,
                            ButtonSize::IconXs,
                            cx,
                        )
                        .child(lucide("play").size(px(14.)))
                        .app_tooltip(Tooltip::text("Preview sound"))
                        .on_click(cx.listener(move |dialog, _, _, cx| {
                            let result = alerts::play(kind, &dialog.config(cx).highlights);
                            cx.spawn(async move |this, cx| {
                                if let Err(error) = result
                                    .await
                                    .unwrap_or_else(|_| Err("Audio unavailable".to_owned()))
                                {
                                    let _ = this.update(cx, |dialog, cx| {
                                        dialog.notice(NoticeLevel::Error, error, cx)
                                    });
                                }
                            })
                            .detach();
                        })),
                    )
                    .child({
                        let reset = id.is_some();
                        button(
                            if reset { "reset-sound" } else { "choose-sound" },
                            ButtonVariant::GhostMuted,
                            ButtonSize::IconXs,
                            cx,
                        )
                        .child(lucide(if reset { "rotate-ccw" } else { "upload" }).size(px(14.)))
                        .app_tooltip(Tooltip::text(if reset {
                            "Reset to default"
                        } else {
                            "Upload sound (up to 1 MB)"
                        }))
                        .disabled(self.data_busy)
                        .on_click(
                            cx.listener(move |dialog, _, _, cx| {
                                dialog.change_sound(kind, reset, cx)
                            }),
                        )
                    }),
            );
        div()
            .id(title)
            .px_3()
            .py_2p5()
            .child(row_text(title, None, cx).mb_2())
            .child(picker)
            .into_any_element()
    }

    pub(super) fn add_ping_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pattern = clamp_pattern(self.new_ping.read(cx).value().trim());
        if pattern.is_empty() {
            return;
        }
        self.patch(cx, move |config| {
            config.highlights.pings.push(HighlightPingRule {
                id: create_ping_rule_id(),
                pattern,
                enabled: true,
                notify: true,
            })
        });
        self.new_ping
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn commit_ping_pattern(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.ping_inputs.get(id) else {
            return;
        };
        let Some(rule) = self
            .config(cx)
            .highlights
            .pings
            .iter()
            .find(|rule| rule.id == id)
            .cloned()
        else {
            return;
        };
        let pattern = clamp_pattern(entry.input.read(cx).value().trim());
        if pattern.is_empty() {
            self.notice(NoticeLevel::Error, "Ping pattern cannot be empty", cx);
            self.pending_ping_reset = Some(id.to_owned());
            cx.notify();
            return;
        }
        if pattern == rule.pattern {
            return;
        }
        let id = id.to_owned();
        self.patch(cx, move |config| {
            if let Some(rule) = config
                .highlights
                .pings
                .iter_mut()
                .find(|rule| rule.id == id)
            {
                rule.pattern = pattern;
            }
        });
    }

    fn ping_input(
        &mut self,
        rule: &HighlightPingRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(entry) = self.ping_inputs.get(&rule.id) {
            return entry.input.clone();
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(rule.pattern.clone(), window, cx);
            state
        });
        let id = rule.id.clone();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |dialog, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    dialog.commit_ping_pattern(&id, cx);
                    window.focus(&dialog.focus, cx);
                }
                InputEvent::Blur => dialog.commit_ping_pattern(&id, cx),
                _ => {}
            },
        );
        self.ping_inputs.insert(
            rule.id.clone(),
            PingInput {
                input: input.clone(),
                _subscription: subscription,
            },
        );
        input
    }

    pub(super) fn render_notifications(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let config = self.config(cx).clone();
        let session = self.session.clone();
        let highlights = &config.highlights;

        if let Some(id) = self.pending_ping_reset.take()
            && let Some(rule) = highlights.pings.iter().find(|rule| rule.id == id)
            && let Some(entry) = self.ping_inputs.get(&id)
        {
            let pattern = rule.pattern.clone();
            entry
                .input
                .update(cx, |input, cx| input.set_value(pattern, window, cx));
        }

        let test = div()
            .absolute()
            .top_0()
            .right_0()
            .child(
                button(
                    "test-notification",
                    ButtonVariant::Outline,
                    ButtonSize::Sm,
                    cx,
                )
                .child("Send test")
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.spawn(async move |this, cx| {
                        if let Err(error) = alerts::desktop::authorize().await {
                            tracing::warn!(%error, "desktop notifications are unavailable");
                            let _ = this.update(cx, |dialog, cx| {
                                dialog.notice(NoticeLevel::Error, error.to_string(), cx)
                            });
                            return;
                        }
                        cx.update(|cx| {
                            cx.show_system_notification(gpui_kit::SystemNotification {
                                tag: "test".into(),
                                title: "Peepochat".into(),
                                body: "Desktop notifications are working.".into(),
                                actions: Vec::new(),
                            })
                        });
                    })
                    .detach();
                })),
            )
            .into_any_element();
        let mut rows = vec![
            SwitchRow::new(
                "settings-dnd",
                "Do not disturb",
                highlights.do_not_disturb_enabled,
            )
            .description(
                "Silence notification sounds and desktop alerts, without affecting indicators.",
            )
            .icon("bell-off")
            .render(
                toggle(&session, |config, value| {
                    config.highlights.do_not_disturb_enabled = value
                }),
                cx,
            ),
            SwitchRow::new(
                "settings-push-pings",
                "Ping notifications",
                highlights.ping_push_notifications_enabled,
            )
            .icon("bell")
            .render(
                toggle(&session, |config, value| {
                    config.highlights.ping_push_notifications_enabled = value
                }),
                cx,
            ),
            SwitchRow::new(
                "settings-push-live",
                "Live notifications",
                highlights.live_indicators_enabled && highlights.live_push_notifications_enabled,
            )
            .icon("bell-ring")
            .disabled(!highlights.live_indicators_enabled)
            .render(
                toggle(&session, |config, value| {
                    config.highlights.live_push_notifications_enabled = value
                }),
                cx,
            ),
            SwitchRow::new(
                "settings-default-audio",
                "Use default sounds",
                highlights.use_default_sounds,
            )
            .icon("volume-2")
            .render(
                toggle(&session, |config, value| {
                    config.highlights.use_default_sounds = value
                }),
                cx,
            ),
        ];
        if !highlights.use_default_sounds {
            rows.extend([
                self.sound_row(Kind::Ping, cx),
                self.sound_row(Kind::Live, cx),
            ]);
        }
        let alerts = group(rows, cx);
        let indicators = group(
            vec![
                SwitchRow::new(
                    "settings-unread-indicators",
                    "Unread indicators",
                    highlights.unread_indicators_enabled,
                )
                .description("Dots on channels and splits with new messages.")
                .icon("circle-dot")
                .render(
                    toggle(&session, |config, checked| {
                        config.highlights.unread_indicators_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-live-indicators",
                    "Live indicators",
                    highlights.live_indicators_enabled,
                )
                .description("Badge on channel icons when a stream is live.")
                .icon("radio")
                .render(
                    toggle(&session, |config, checked| {
                        config.highlights.live_indicators_enabled = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let account_login = config
            .twitch
            .account
            .as_ref()
            .map(|account| account.login.clone());
        let mention_description = match &account_login {
            Some(login) => format!("Highlight when a message mentions @{login} or {login}."),
            None => "Sign in to enable username mention pings.".to_owned(),
        };
        let pings = group(
            vec![
                SwitchRow::new(
                    "settings-ping-mention",
                    "Ping on username mention",
                    highlights.ping_on_username_mention,
                )
                .description(&mention_description)
                .icon("at-sign")
                .disabled(account_login.is_none())
                .render(
                    toggle(&session, |config, checked| {
                        if config.twitch.account.is_some() {
                            config.highlights.ping_on_username_mention = checked
                        }
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-ping-highlight",
                    "Highlight pinged messages",
                    highlights.highlight_pinged_messages,
                )
                .icon("highlighter")
                .render(
                    toggle(&session, |config, checked| {
                        config.highlights.highlight_pinged_messages = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let can_add = !self.new_ping.read(cx).value().trim().is_empty();
        let mut rules: Vec<AnyElement> = vec![
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .child(row_text(
                    "Add custom ping",
                    Some("Keywords or RegEx that will trigger a ping."),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font(cx))
                                .tw_text_xs()
                                .child(Input::new(&self.new_ping).h(px(32.))),
                        )
                        .child(
                            disabled_when(
                                button(
                                    "settings-add-ping",
                                    ButtonVariant::Default,
                                    ButtonSize::Default,
                                    cx,
                                ),
                                !can_add,
                            )
                            .when(can_add, |this| {
                                this.on_click(cx.listener(|dialog, _, window, cx| {
                                    dialog.add_ping_rule(window, cx)
                                }))
                            })
                            .child("Add"),
                        ),
                )
                .into_any_element(),
        ];
        if highlights.pings.is_empty() {
            rules.push(
                div()
                    .px_3()
                    .py_3()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child("No custom ping rules yet.")
                    .into_any_element(),
            );
        } else {
            rules.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted_foreground)
                    .child(div().w(px(24.)).child("On"))
                    .child(div().flex_1().child("Pattern"))
                    .child(div().w(px(44.)).child("Notify"))
                    .child(div().w(px(24.)))
                    .into_any_element(),
            );
            for rule in &highlights.pings {
                let input = self.ping_input(rule, window, cx);
                let toggle_session = session.clone();
                let notify_session = session.clone();
                let notify_id = rule.id.clone();
                let remove_session = session.clone();
                let toggle_id = rule.id.clone();
                let remove_id = rule.id.clone();
                rules.push(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2p5()
                        .child(
                            div().w(px(24.)).child(
                                Checkbox::new(SharedString::from(format!(
                                    "settings-ping-on-{}",
                                    rule.id
                                )))
                                .checked(rule.enabled)
                                .on_click(
                                    move |checked, _, cx| {
                                        let checked = *checked;
                                        let id = toggle_id.clone();
                                        patch_config(&toggle_session, cx, move |config| {
                                            if let Some(rule) = config
                                                .highlights
                                                .pings
                                                .iter_mut()
                                                .find(|rule| rule.id == id)
                                            {
                                                rule.enabled = checked;
                                            }
                                        })
                                    },
                                ),
                            ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font(cx))
                                .tw_text_xs()
                                .child(Input::new(&input).h(px(32.))),
                        )
                        .child(
                            div().w(px(44.)).flex().justify_center().child(
                                Checkbox::new(SharedString::from(format!(
                                    "settings-ping-notify-{}",
                                    rule.id
                                )))
                                .checked(rule.notify)
                                .on_click(
                                    move |checked, _, cx| {
                                        patch_config(&notify_session, cx, |config| {
                                            if let Some(rule) = config
                                                .highlights
                                                .pings
                                                .iter_mut()
                                                .find(|rule| rule.id == notify_id)
                                            {
                                                rule.notify = *checked;
                                            }
                                        });
                                    },
                                ),
                            ),
                        )
                        .child(
                            icon_button(
                                SharedString::from(format!("settings-ping-remove-{}", rule.id)),
                                "trash",
                                ButtonVariant::GhostMuted,
                                ButtonSize::IconXs,
                                cx,
                            )
                            .on_click(move |_, _, cx| {
                                let id = remove_id.clone();
                                patch_config(&remove_session, cx, move |config| {
                                    config.highlights.pings.retain(|rule| rule.id != id)
                                })
                            }),
                        )
                        .into_any_element(),
                );
            }
        }

        tab(vec![
            div()
                .relative()
                .child(section(
                    "Notifications",
                    Some("Desktop alerts when the window is in the background."),
                    alerts,
                    cx,
                ))
                .child(test)
                .into_any_element(),
            section(
                "Indicators",
                Some("Visual badges for unread messages and live streams."),
                indicators,
                cx,
            ),
            section(
                "Pings",
                Some("Highlights messages that match your set keywords."),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(pings)
                    .child(group(rules, cx)),
                cx,
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_rule_ids_match_web_format() {
        let id = create_ping_rule_id();
        assert!(id.starts_with("ping-"));
        assert_eq!(id.len(), "ping-".len() + 36);
    }

    #[test]
    fn clamps_long_patterns() {
        let long = "a".repeat(HIGHLIGHT_PING_PATTERN_MAX_LENGTH + 10);
        assert_eq!(
            clamp_pattern(&long).len(),
            HIGHLIGHT_PING_PATTERN_MAX_LENGTH
        );
    }
}
