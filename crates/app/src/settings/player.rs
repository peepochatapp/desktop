use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::{PlayerMode, PlayerMultiAudio};

use super::widgets::{SwitchRow, group, row_text, section, select_row, tab};
use super::{SelectKind, Settings, toggle};
use crate::chat::row::lucide;
use crate::player::{PlayerProxyMode, clear_web_auth_token, save_web_auth_token};
use crate::session::NoticeLevel;
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui_state::UiPrefs;

pub(super) const PLAYER_MODE_OPTIONS: [(Option<PlayerMode>, &str); 4] = [
    (None, "Popout: each stream in its own window"),
    (
        Some(PlayerMode::Multi),
        "Multi-stream view: streams side by side",
    ),
    (
        Some(PlayerMode::Sidebar),
        "Sidebar players: one stream at a time",
    ),
    (
        Some(PlayerMode::Classic),
        "Classic: only one channel at a time",
    ),
];

pub(super) const MULTI_AUDIO_OPTIONS: [(PlayerMultiAudio, &str); 3] = [
    (PlayerMultiAudio::First, "Only the first stream has sound"),
    (PlayerMultiAudio::All, "Every stream starts with sound"),
    (PlayerMultiAudio::Muted, "Every stream starts muted"),
];

pub(super) const QUALITY_OPTIONS: [(&str, &str); 7] = [
    ("auto", "Auto (Source)"),
    ("1080p60", "1080p60"),
    ("720p60", "720p60"),
    ("480p", "480p"),
    ("360p", "360p"),
    ("160p", "160p"),
    ("audio_only", "Audio Only"),
];

pub(super) const UNFOCUSED_QUALITY_OPTIONS: [(Option<&str>, &str); 4] = [
    (None, "Same as focused stream"),
    (Some("480p"), "480p"),
    (Some("360p"), "360p (Recommended)"),
    (Some("160p"), "160p"),
];

pub(super) const PROXY_MODE_OPTIONS: [(PlayerProxyMode, &str); 3] = [
    (PlayerProxyMode::Direct, "Direct (no proxy)"),
    (
        PlayerProxyMode::HttpProxy,
        "HTTP / SOCKS5 proxy (playlist only)",
    ),
    (PlayerProxyMode::PlaylistRelay, "Custom playlist relay URL"),
];

fn player_mode_label(mode: Option<PlayerMode>) -> &'static str {
    PLAYER_MODE_OPTIONS
        .iter()
        .find_map(|(m, label)| (*m == mode).then_some(*label))
        .unwrap_or("Multi-stream view")
}

fn multi_audio_label(audio: PlayerMultiAudio) -> &'static str {
    MULTI_AUDIO_OPTIONS
        .iter()
        .find_map(|(a, label)| (*a == audio).then_some(*label))
        .unwrap_or("Only the first stream has sound")
}

fn quality_label(pref: &str) -> &str {
    QUALITY_OPTIONS
        .iter()
        .find_map(|(v, label)| v.eq_ignore_ascii_case(pref).then_some(*label))
        .unwrap_or(pref)
}

fn unfocused_quality_label(pref: Option<&str>) -> &str {
    UNFOCUSED_QUALITY_OPTIONS
        .iter()
        .find_map(|(v, label)| (*v == pref).then_some(*label))
        .unwrap_or("360p")
}

fn set_token_configured(configured: bool, cx: &mut App) {
    UiPrefs::update(cx, |state| {
        state.player.web_auth_token_configured = configured
    });
}

impl Settings {
    pub(super) fn commit_player_proxy_url(&mut self, cx: &mut Context<Self>) {
        let value = self.player_proxy_url.read(cx).value().trim().to_owned();
        if value == UiPrefs::state(cx).player.proxy_url {
            return;
        }
        UiPrefs::update(cx, |state| state.player.proxy_url = value);
        cx.notify();
    }

    pub(super) fn save_player_web_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.player_web_token.read(cx).value().trim().to_owned();
        if token.is_empty() {
            return;
        }
        let secrets = self.session.read(cx).secrets();
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let saved = save_web_auth_token(&secrets, token).await;
            if saved.is_ok() {
                cx.update(|cx| set_token_configured(true, cx));
            }
            let _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |dialog, cx| match saved {
                    Ok(()) => {
                        dialog.player_web_token.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                        });
                        dialog.notice(NoticeLevel::Success, "Saved Twitch web auth token.", cx);
                        cx.notify();
                    }
                    Err(err) => dialog.notice(
                        NoticeLevel::Error,
                        format!("Could not save token: {err}"),
                        cx,
                    ),
                })
            });
        })
        .detach();
    }

    pub(super) fn remove_player_web_token(&mut self, cx: &mut Context<Self>) {
        let secrets = self.session.read(cx).secrets();
        cx.spawn(async move |this, cx| {
            let removed = clear_web_auth_token(&secrets).await;
            if removed.is_ok() {
                cx.update(|cx| set_token_configured(false, cx));
            }
            let _ = this.update(cx, |dialog, cx| match removed {
                Ok(()) => {
                    dialog.notice(NoticeLevel::Success, "Removed Twitch web auth token.", cx);
                    cx.notify();
                }
                Err(err) => dialog.notice(
                    NoticeLevel::Error,
                    format!("Could not remove token: {err}"),
                    cx,
                ),
            });
        })
        .detach();
    }

    pub(super) fn render_player(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let player_cfg = self.config(cx).player.clone();
        let prefs = UiPrefs::state(cx).player.clone();
        let mpv = peepochat_media::availability();

        let engine_banner = div()
            .flex()
            .items_center()
            .gap_3()
            .tw_rounded_lg()
            .border_1()
            .border_color(if mpv.available {
                palette.border
            } else {
                palette.destructive.opacity(0.45)
            })
            .bg(if mpv.available {
                palette.sidebar
            } else {
                palette.destructive.opacity(0.08)
            })
            .px_4()
            .py_3()
            .child(
                lucide(if mpv.available { "play" } else { "shield-alert" })
                    .size(px(18.))
                    .text_color(if mpv.available {
                        palette.primary
                    } else {
                        palette.destructive
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(if mpv.available {
                                let ver = mpv
                                    .api_version
                                    .map(|(maj, min)| format!(" (API {maj}.{min})"))
                                    .unwrap_or_default();
                                let kind = if mpv.bundled { "Bundled" } else { "System" };
                                format!("{kind} libmpv engine ready{ver}")
                            } else {
                                "libmpv library not found".to_owned()
                            }),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child(if mpv.available {
                                format!(
                                    "Loaded from {}. Hardware decoding and low-latency HLS prefetch are supported.",
                                    mpv.source.as_deref().unwrap_or("system library")
                                )
                            } else {
                                "Install libmpv (or set PEEPOCHAT_LIBMPV_PATH) to enable native video playback."
                                    .to_owned()
                            }),
                    ),
            )
            .into_any_element();

        let watch_mode = (!prefs.open_in_popout).then_some(player_cfg.mode);
        let mode_btn = self.select_button(
            "settings-player-mode",
            SelectKind::PlayerMode,
            player_mode_label(watch_mode),
            cx,
        );
        let mut watching_rows = vec![select_row(
            "Watch mode",
            Some("Where streams open when you start watching."),
            mode_btn,
            cx,
        )];
        if matches!(watch_mode, None | Some(PlayerMode::Multi)) {
            let audio_btn = self.select_button(
                "settings-player-multi-audio",
                SelectKind::PlayerMultiAudio,
                multi_audio_label(player_cfg.multi_audio),
                cx,
            );
            watching_rows.push(select_row(
                "Stream audio",
                Some("Whether streams start with sound when you watch several at once."),
                audio_btn,
                cx,
            ));
        }

        let quality_btn = self.select_button(
            "settings-player-quality",
            SelectKind::PlayerPreferredQuality,
            quality_label(&prefs.preferred_quality),
            cx,
        );
        let unfocused_btn = self.select_button(
            "settings-player-unfocused-quality",
            SelectKind::PlayerUnfocusedQuality,
            unfocused_quality_label(prefs.unfocused_quality.as_deref()),
            cx,
        );
        let quality_group = group(
            vec![
                select_row(
                    "Preferred quality",
                    Some("Target resolution when opening a live stream."),
                    quality_btn,
                    cx,
                ),
                select_row(
                    "Unfocused multi-watch quality",
                    Some(
                        "Automatically step down background tiles in multi-stream view to save CPU and bandwidth.",
                    ),
                    unfocused_btn,
                    cx,
                ),
            ],
            cx,
        );

        let playback_group = group(
            vec![
                SwitchRow::new(
                    "settings-player-low-latency",
                    "Low-latency live mode",
                    prefs.low_latency,
                )
                .description(
                    "Use Twitch prefetch segments and subtle 1.04× catch-up to stay close to the live edge.",
                )
                .icon("zap")
                .render(
                    |checked, _, cx| {
                        UiPrefs::update(cx, |state| state.player.low_latency = checked)
                    },
                    cx,
                ),
                SwitchRow::new(
                    "settings-player-bg",
                    "Continue playback in background",
                    player_cfg.background_playback_enabled,
                )
                .description(
                    "Keep stream audio playing when switching back to a channel or split (video rendering pauses automatically).",
                )
                .icon("play")
                .render(
                    toggle(&self.session, |config, v| {
                        config.player.background_playback_enabled = v
                    }),
                    cx,
                ),
                SwitchRow::new(
                    "settings-player-hwdec",
                    "Hardware video decoding",
                    prefs.hardware_decoding,
                )
                .description("Use GPU decoding (VA-API, NVDEC, VideoToolbox, D3D11VA) when available.")
                .icon("monitor")
                .render(
                    |checked, _, cx| {
                        UiPrefs::update(cx, |state| state.player.hardware_decoding = checked)
                    },
                    cx,
                ),
                SwitchRow::new(
                    "settings-player-loudnorm",
                    "Loudness normalization",
                    prefs.loudness_normalization,
                )
                .description("Even out quiet and loud audio by default when a stream opens. Each player has its own toggle.")
                .icon("volume-2")
                .render(
                    |checked, _, cx| {
                        UiPrefs::update(cx, |state| state.player.loudness_normalization = checked)
                    },
                    cx,
                ),
            ],
            cx,
        );

        let proxy_btn = self.select_button(
            "settings-player-proxy-mode",
            SelectKind::PlayerProxyMode,
            prefs.proxy_mode.label(),
            cx,
        );
        let proxy_validation = prefs.proxy_config().validate().err().map(|e| e.to_string());
        let mut proxy_rows = vec![
            SwitchRow::new(
                "settings-player-ad-filter",
                "Filter stitched ads & failover",
                prefs.ad_filtering_enabled,
            )
            .description(
                "Skip Twitch stitched ad segments and switch to a backup live playlist during ad breaks.",
            )
            .icon("shield")
            .render(
                |checked, _, cx| {
                    UiPrefs::update(cx, |state| state.player.ad_filtering_enabled = checked)
                },
                cx,
            ),
            select_row(
                "Playlist proxy mode",
                Some(
                    "Only playback token and master playlist requests use the proxy. Video segments always stream directly from Twitch CDN.",
                ),
                proxy_btn,
                cx,
            ),
        ];

        if prefs.proxy_mode != PlayerProxyMode::Direct {
            let placeholder_hint = match prefs.proxy_mode {
                PlayerProxyMode::HttpProxy => {
                    "HTTP or SOCKS5 proxy URL, e.g. socks5h://127.0.0.1:1080 or http://proxy:8080"
                }
                PlayerProxyMode::PlaylistRelay => {
                    "Relay URL or template using {channel}, e.g. https://my-worker.workers.dev/playlist/{channel}.m3u8"
                }
                PlayerProxyMode::Direct => "",
            };
            proxy_rows.push(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(row_text("Proxy / Relay URL", Some(placeholder_hint), cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.player_proxy_url).h(px(32.))),
                            )
                            .child(
                                button(
                                    "settings-player-proxy-save",
                                    ButtonVariant::Outline,
                                    ButtonSize::Sm,
                                    cx,
                                )
                                .child("Save")
                                .on_click(cx.listener(
                                    |dialog, _, _, cx| {
                                        dialog.commit_player_proxy_url(cx);
                                        dialog.notice(
                                            NoticeLevel::Success,
                                            "Saved stream proxy URL.",
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    )
                    .when_some(proxy_validation, |this, err| {
                        this.child(
                            div()
                                .tw_text_xs()
                                .text_color(palette.destructive)
                                .child(err),
                        )
                    })
                    .into_any_element(),
            );
        }

        let token_status = if prefs.web_auth_token_configured {
            "Stored securely in your system keychain. Used only for subscriber ad-free playback token requests."
        } else {
            "Optional. Paste your Twitch web auth-token cookie to receive subscriber ad-free streams. Stored in your system keychain, never exported in backups. Note: this cookie grants full access to your Twitch account."
        };
        let token_row = div()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(row_text(
                "Twitch web auth-token (subscriber no-ads)",
                Some(token_status),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.player_web_token).h(px(32.))),
                    )
                    .child(
                        button(
                            "settings-player-token-save",
                            ButtonVariant::Outline,
                            ButtonSize::Sm,
                            cx,
                        )
                        .child("Save token")
                        .on_click(cx.listener(|dialog, _, window, cx| {
                            dialog.save_player_web_token(window, cx);
                        })),
                    )
                    .when(prefs.web_auth_token_configured, |this| {
                        this.child(
                            button(
                                "settings-player-token-clear",
                                ButtonVariant::Destructive,
                                ButtonSize::Sm,
                                cx,
                            )
                            .child("Clear")
                            .on_click(cx.listener(
                                |dialog, _, _, cx| {
                                    dialog.remove_player_web_token(cx);
                                },
                            )),
                        )
                    }),
            )
            .into_any_element();

        tab(vec![
            engine_banner,
            section("Watching", None, group(watching_rows, cx), cx),
            section("Playback", None, playback_group, cx),
            section("Quality", None, quality_group, cx),
            section("Stream Proxy & Ads", None, group(proxy_rows, cx), cx),
            section("Subscriber Playback", None, group(vec![token_row], cx), cx),
        ])
    }
}
