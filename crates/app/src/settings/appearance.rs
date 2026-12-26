use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::{CHAT_EMOTE_SCALE_DEFAULT, MessageTimestampFormat};

use super::widgets::{SwitchRow, field_row, group, section, segmented, slider_row, tab};
use super::{Settings, toggle};
use crate::chat::row::lucide;
use crate::theme::{ActivePalette, ColorScheme, ThemeLibrary, ThemeMode, sync_theme};
use crate::ui::button::{Button, surface};
use crate::ui::slider::Slider;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

pub(super) fn update_theme(
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut crate::ui_state::UiState),
) {
    UiPrefs::update(cx, update);
    sync_theme(window.appearance(), cx);
}

pub(super) fn theme_tile(id: SharedString, selected: bool, cx: &App) -> Button {
    let palette = *cx.palette();
    surface(id)
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .tw_rounded_md()
        .border_1()
        .tw_text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .map(|this| {
            if selected {
                let fill = palette.primary.opacity(0.1);
                this.colors(fill, fill)
                    .border_colors(palette.primary, palette.primary)
                    .foreground(palette.foreground, palette.foreground)
            } else {
                this.colors(gpui_kit::transparent_black(), palette.muted)
                    .border_colors(palette.border, palette.border)
                    .foreground(palette.muted_foreground, palette.foreground)
            }
        })
}

fn format_emote_scale(value: u32) -> String {
    format!(
        "{}%",
        (value as f64 / CHAT_EMOTE_SCALE_DEFAULT as f64 * 100.0).round() as u32
    )
}

impl Settings {
    pub(super) fn render_appearance(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let config = self.config(cx).clone();
        let prefs = UiPrefs::state(cx).clone();
        let session = &self.session;

        let theme = segmented(
            "settings-theme",
            prefs.theme_mode,
            ThemeMode::ALL
                .iter()
                .map(|mode| (*mode, Some(mode.icon()), mode.label().to_owned()))
                .collect(),
            true,
            false,
            move |mode, window, cx| {
                update_theme(window, cx, |state| state.theme_mode = mode);
            },
            cx,
        );

        let mut schemes = div().grid().grid_cols(2).gap_2();
        for scheme in ColorScheme::ALL {
            let selected = prefs.custom_theme.is_none() && prefs.color_scheme == scheme;
            schemes = schemes.child(
                theme_tile(
                    SharedString::from(format!("settings-scheme-{}", scheme.label())),
                    selected,
                    cx,
                )
                .on_click(move |_, window, cx| {
                    update_theme(window, cx, |state| {
                        state.color_scheme = scheme;
                        state.custom_theme = None;
                    });
                })
                .child(
                    div()
                        .size(px(20.))
                        .flex_shrink_0()
                        .rounded_full()
                        .border_1()
                        .border_color(gpui_kit::black().opacity(0.1))
                        .bg(scheme.swatch()),
                )
                .child(scheme.label()),
            );
        }

        let mode_note = ThemeLibrary::selected(cx).and_then(|theme| {
            let mode = theme.only_mode()?.label().to_lowercase();
            Some(format!(
                "{} is always {mode}. Your choice here applies to other themes.",
                theme.name
            ))
        });

        let timestamps = segmented(
            "settings-timestamps",
            config.chat.message_timestamp_format,
            vec![
                (
                    MessageTimestampFormat::TwentyFourHour,
                    None,
                    "17:38".to_owned(),
                ),
                (MessageTimestampFormat::TwelveHour, None, "5:38".to_owned()),
                (
                    MessageTimestampFormat::TwelveHourMeridiem,
                    None,
                    "5:38 PM".to_owned(),
                ),
                (MessageTimestampFormat::None, None, "None".to_owned()),
            ],
            true,
            true,
            {
                let session = session.clone();
                move |format, _, cx| {
                    super::patch_config(&session, cx, |config| {
                        config.chat.message_timestamp_format = format
                    })
                }
            },
            cx,
        );

        let message_list = group(
            vec![
                SwitchRow::new(
                    "settings-alternating",
                    "Alternating row backgrounds",
                    config.chat.alternating_row_backgrounds,
                )
                .render(
                    toggle(session, |config, checked| {
                        config.chat.alternating_row_backgrounds = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-separators",
                    "Separators between messages",
                    config.chat.message_separators,
                )
                .render(
                    toggle(session, |config, checked| {
                        config.chat.message_separators = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let linked = config.chat.link_emote_scale_to_font_size;
        let link_label = if linked {
            "Disconnect font size and emote scale"
        } else {
            "Connect font size and emote scale"
        };
        let link_divider = div()
            .relative()
            .h(px(0.))
            .border_t_1()
            .border_color(if linked {
                palette.primary.opacity(0.6)
            } else {
                palette.border
            })
            .when(!linked, |this| this.border_dashed())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-10.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("settings-scale-link")
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .bg(palette.background)
                            .shadow_xs()
                            .cursor_pointer()
                            .map(|this| {
                                if linked {
                                    this.border_color(palette.primary.opacity(0.45))
                                        .text_color(palette.primary)
                                } else {
                                    this.border_color(palette.border)
                                        .text_color(palette.muted_foreground)
                                }
                            })
                            .app_tooltip(Tooltip::text(link_label))
                            .on_click({
                                let session = session.clone();
                                move |_, _, cx| {
                                    super::patch_config(&session, cx, |config| {
                                        let next = !config.chat.link_emote_scale_to_font_size;
                                        config.chat.link_emote_scale_to_font_size = next;
                                        if next {
                                            config.chat.emote_scale = config.chat.font_size_px;
                                        }
                                    })
                                }
                            })
                            .child(
                                lucide(if linked { "link-2" } else { "unlink-2" }).size(px(12.)),
                            ),
                    ),
            );

        let typography = group(
            vec![
                field_row(
                    "Font family",
                    Some("Google or system font name. Leave empty for the app default."),
                    Input::new(&self.font_family).h(px(32.)).into_any_element(),
                    cx,
                ),
                div()
                    .child(slider_row(
                        "Font size",
                        None,
                        config.chat.font_size_px.to_string(),
                        Slider::new(&self.font_size).into_any_element(),
                        cx,
                    ))
                    .child(link_divider)
                    .child(slider_row(
                        "Emote scale",
                        None,
                        format_emote_scale(config.chat.emote_scale),
                        Slider::new(&self.emote_scale).into_any_element(),
                        cx,
                    ))
                    .into_any_element(),
            ],
            cx,
        );

        let badges = group(
            vec![
                SwitchRow::new(
                    "settings-twitch-badges",
                    "Twitch badges",
                    config.chat.badges.twitch_enabled,
                )
                .render(
                    toggle(session, |config, checked| {
                        config.chat.badges.twitch_enabled = checked
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-owo-badges",
                    "OwO+ badges",
                    config.chat.badges.owo_member_enabled,
                )
                .description("Awarded by subscribing to my Patreon.")
                .render(
                    toggle(session, |config, checked| {
                        config.chat.badges.owo_member_enabled = checked
                    }),
                    cx,
                ),
            ],
            cx,
        );

        let tooltips = group(
            vec![
                SwitchRow::new(
                    "settings-emote-tooltip-preview",
                    "Large emote preview",
                    prefs.emote_tooltip_preview,
                )
                .description("Show a bigger version of the hovered emote.")
                .render(
                    |checked, window, cx| {
                        UiPrefs::update(cx, |state| state.emote_tooltip_preview = checked);
                        window.refresh();
                    },
                    cx,
                ),
                SwitchRow::new(
                    "settings-emote-tooltip-details",
                    "Emote details",
                    prefs.emote_tooltip_details,
                )
                .description("Show the emote's provider, uploader and type.")
                .render(
                    |checked, window, cx| {
                        UiPrefs::update(cx, |state| state.emote_tooltip_details = checked);
                        window.refresh();
                    },
                    cx,
                ),
            ],
            cx,
        );

        tab(vec![
            section("Theme", mode_note.as_deref(), theme, cx),
            section("Color scheme", None, schemes, cx),
            self.render_custom_themes(cx),
            section("Timestamps", None, timestamps, cx),
            section("Message list", None, message_list, cx),
            section("Typography", None, typography, cx),
            section(
                "Badges",
                Some("Badge types that appear next to usernames in chat."),
                badges,
                cx,
            ),
            section(
                "Tooltips",
                Some("What appears when hovering an emote in chat or the emote picker."),
                tooltips,
                cx,
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::format_emote_scale;

    #[test]
    fn formats_emote_scale_relative_to_default() {
        assert_eq!(format_emote_scale(13), "100%");
        assert_eq!(format_emote_scale(10), "77%");
        assert_eq!(format_emote_scale(24), "185%");
    }
}
