use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::{HIGHLIGHT_PING_PATTERN_MAX_LENGTH, HighlightPingRule};

use super::widgets::{SwitchRow, group, row_text, section, tab};
use super::{PingInput, SettingsDialog, patch_config, toggle};
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, icon_button};
use crate::ui::text::TailwindText;

fn create_ping_rule_id() -> String {
    format!("ping-{}", uuid::Uuid::new_v4())
}

fn clamp_pattern(pattern: &str) -> String {
    pattern
        .chars()
        .take(HIGHLIGHT_PING_PATTERN_MAX_LENGTH)
        .collect()
}

impl SettingsDialog {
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
                    .child(div().w(px(24.)))
                    .into_any_element(),
            );
            for rule in &highlights.pings {
                let input = self.ping_input(rule, window, cx);
                let toggle_session = session.clone();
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
