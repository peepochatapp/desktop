use gpui_kit::component::input::Input;
use gpui_kit::{AnyElement, App, Context, IntoElement, ParentElement, Window, div, px};
use peepochat_config::{CHAT_EMOTE_SCALE_DEFAULT, MessageTimestampFormat};

use super::widgets::{
    SwitchRow, field_row, group, link_divider, section, segmented, slider_row, tab,
};
use super::{Settings, toggle};
use crate::theme::sync_theme;
use crate::ui::slider::Slider;
use crate::ui_state::UiPrefs;

pub(super) fn update_theme(
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut crate::ui_state::UiState),
) {
    UiPrefs::update(cx, update);
    sync_theme(window.appearance(), cx);
}

fn format_emote_scale(value: u32) -> String {
    format!(
        "{}%",
        (value as f64 / CHAT_EMOTE_SCALE_DEFAULT as f64 * 100.0).round() as u32
    )
}

impl Settings {
    pub(super) fn render_appearance(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let config = self.config(cx).clone();
        let prefs = UiPrefs::state(cx).clone();
        let session = &self.session;

        let timestamps = segmented(
            "settings-timestamps",
            config.chat.message_timestamp_format,
            vec![
                (MessageTimestampFormat::System, None, "System".to_owned()),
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
        let link_divider = link_divider(
            "settings-scale-link",
            linked,
            if linked {
                "Disconnect font size and emote scale"
            } else {
                "Connect font size and emote scale"
            },
            Some({
                let session = session.clone();
                move |_: &mut Window, cx: &mut App| {
                    super::patch_config(&session, cx, |config| {
                        let next = !config.chat.link_emote_scale_to_font_size;
                        config.chat.link_emote_scale_to_font_size = next;
                        if next {
                            config.chat.emote_scale = config.chat.font_size_px;
                        }
                    })
                }
            }),
            cx,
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
            self.render_themes(cx),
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
