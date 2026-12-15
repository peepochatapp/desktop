use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Window,
    div, img, linear_color_stop, linear_gradient, prelude::FluentBuilder, px, rgb,
};

use crate::chat::row::lucide;
use crate::runtime;
use crate::settings::widgets::{SwitchRow, group, row_text, section, segmented};
use crate::shell::Workspace;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{ButtonSize, ButtonVariant, button, surface};
use crate::ui::motion::mix;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui_state::UiPrefs;
use crate::updates::{self, Channel, Status};
use crate::windows::WindowFrame;

pub struct About {
    frame: WindowFrame,
    focus: FocusHandle,
}

impl About {
    pub fn new(owner: &Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_global::<UiPrefs>(|_, cx| cx.notify()).detach();
        cx.observe_global::<Status>(|_, cx| cx.notify()).detach();
        if UiPrefs::state(cx).automatic_update_checks
            && matches!(cx.try_global::<Status>(), None | Some(Status::Idle))
        {
            updates::refresh(cx);
        }
        Self {
            frame: WindowFrame::new(owner, "About Peepochat", window, cx),
            focus,
        }
    }
}

fn updates(cx: &App) -> AnyElement {
    let prefs = UiPrefs::state(cx);
    let channel = prefs.update_channel;
    let status = cx.global::<Status>();
    let installing = matches!(status, Status::Installing);
    let version = match status {
        Status::Available(update) => Some(update.version.clone()),
        _ => None,
    };
    let available = version.is_some();
    let busy = installing || matches!(status, Status::Checking);
    let waiting = channel == Channel::Stable && Channel::installed() == Channel::Nightly;
    let (title, detail): (&str, String) = match status {
        Status::Idle => (
            "Automatic checks are off",
            "Check manually for new releases.".into(),
        ),
        Status::Checking => (
            "Checking for updates…",
            format!("{} releases", channel.label()),
        ),
        Status::Current(at) => {
            let title = if waiting {
                "Waiting for a newer stable release"
            } else if channel != Channel::installed() {
                "No newer nightly available"
            } else {
                "Up to date"
            };
            (
                title,
                format!("Last checked {}", at.format("%b %-d at %H:%M")),
            )
        }
        Status::Available(update) => ("Update available", format!("v{}", update.version)),
        Status::Installing => (
            "Installing update…",
            "Peepochat will restart when ready.".into(),
        ),
        Status::CheckFailed => ("Couldn’t check for updates", "Try again later.".into()),
        Status::InstallFailed => (
            "Update failed",
            "Try again or download from Releases.".into(),
        ),
    };
    let action = button(
        "check-update",
        if available {
            ButtonVariant::Default
        } else {
            ButtonVariant::Outline
        },
        ButtonSize::Sm,
        cx,
    )
    .disabled(busy)
    .when(!busy, |this| {
        this.on_click(move |_, _, cx| {
            if let Some(version) = &version {
                updates::install(version, cx);
            } else {
                updates::refresh(cx);
            }
        })
    })
    .child(lucide(if available { "download" } else { "refresh-ccw" }).size(px(14.)))
    .child(if available {
        "Install and restart"
    } else if installing {
        "Installing…"
    } else {
        "Check for updates"
    });
    let summary = div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_3()
        .child(row_text(title, Some(&detail), cx))
        .child(action)
        .into_any_element();
    let automatic = SwitchRow::new(
        "automatic-update-checks",
        "Check for updates automatically",
        prefs.automatic_update_checks,
    )
    .render(
        |enabled, _, cx| {
            UiPrefs::update(cx, |prefs| prefs.automatic_update_checks = enabled);
            if enabled {
                updates::refresh(cx);
            }
        },
        cx,
    );
    let channels = segmented(
        "release-channel",
        channel,
        [Channel::Stable, Channel::Nightly]
            .map(|c| (c, None, c.label().to_owned()))
            .to_vec(),
        false,
        false,
        |choice, _, cx| updates::select_channel(choice, cx),
        cx,
    );
    let release = div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2p5()
        .child(row_text("Release channel", None, cx))
        .child(
            div()
                .when(installing, |this| this.opacity(0.5))
                .child(channels),
        )
        .into_any_element();
    section(
        "Updates",
        None,
        group(vec![summary, automatic, release], cx),
        cx,
    )
}

fn external_link(label: &'static str, url: &'static str, color: Hsla) -> impl IntoElement {
    surface(label)
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .tw_text_xs()
        .font_weight(FontWeight::MEDIUM)
        .foreground(color, color.opacity(0.75))
        .on_click(move |_, _, cx| cx.open_url(url))
        .child(label)
        .child(lucide("external-link").size(px(12.)).opacity(0.7))
}

fn developer(cx: &App) -> AnyElement {
    const SUPPORT: &str = "Help keep the project free for everyone and earn an exclusive badge that appears next to your username for all Peepochat users!";
    const BIO: &str = "Peepochat is built by myself, rcwOwO. I love to build tools for both Twitch streamers and viewers.";
    let p = *cx.palette();
    let pink = rgb(if p.is_dark { 0xed5ea6 } else { 0xbf2874 }).into();
    let profile = div()
        .flex()
        .items_start()
        .gap_3()
        .p_3p5()
        .tw_rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(linear_gradient(
            135.,
            linear_color_stop(mix(p.background, p.muted, 0.35), 0.),
            linear_color_stop(p.background, 1.),
        ))
        .child(
            div()
                .mt_0p5()
                .flex_shrink_0()
                .when(!p.is_dark, |this| {
                    this.bg(rgb(0x27272a)).tw_rounded_md().p_1p5()
                })
                .child(img("brand/owo-logo.png").w(px(46.)).h(px(20.)).opacity(0.9)),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("rcwOwO"))
                .child(
                    div()
                        .mt_1()
                        .tw_text_xs()
                        .line_height(px(19.5))
                        .text_color(p.muted_foreground)
                        .child(BIO),
                )
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .gap_3()
                        .child(external_link("rcw.lol", "https://rcw.lol", pink))
                        .child(external_link(
                            "Bluesky",
                            "https://bsky.app/profile/rcw.lol",
                            pink,
                        )),
                ),
        );
    let membership = surface("owo-membership")
        .flex()
        .items_center()
        .gap_4()
        .p_3p5()
        .tw_rounded_lg()
        .border_1()
        .border_colors(
            mix(p.border, p.foreground, 0.16),
            mix(p.border, p.foreground, 0.35),
        )
        .bg(linear_gradient(
            120.,
            linear_color_stop(mix(p.background, p.foreground, 0.15), 0.),
            linear_color_stop(mix(p.background, p.foreground, 0.045), 0.62),
        ))
        .cursor_pointer()
        .on_click(|_, _, cx| cx.open_url("https://www.patreon.com/rcwowo"))
        .child(
            div()
                .px_1()
                .flex_shrink_0()
                .child(img("brand/owo-supporter.png").size(px(44.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Become an OwO+ member!"),
                        )
                        .child(
                            lucide("external-link")
                                .size(px(14.))
                                .text_color(p.muted_foreground),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .tw_text_xs()
                        .line_height(px(19.5))
                        .text_color(p.muted_foreground)
                        .child(SUPPORT),
                ),
        );
    section(
        "Developed by",
        None,
        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(profile)
            .child(membership),
        cx,
    )
}

fn services(cx: &App) -> AnyElement {
    let p = *cx.palette();
    let credits = [
        (
            "Twitch",
            "https://www.twitch.tv",
            Some("The very platform you're chatting on."),
        ),
        ("BetterTTV", "https://betterttv.com", None),
        ("FrankerFaceZ", "https://www.frankerfacez.com", None),
        ("7TV", "https://7tv.app", None),
        (
            "recent-messages",
            "https://recent-messages.robotty.de/",
            Some("Provides chat history when you join a channel."),
        ),
        (
            "api.ivr.fi",
            "https://api.ivr.fi/v2/docs",
            Some("Provides some extra info in user cards."),
        ),
    ];
    let rows = credits
        .into_iter()
        .map(|(name, url, description)| {
            surface(name)
                .flex()
                .items_start()
                .gap_3()
                .p_2p5()
                .cursor_pointer()
                .colors(gpui_kit::transparent_black(), p.muted.opacity(0.35))
                .on_click(move |_, _, cx| cx.open_url(url))
                .child(row_text(name, description, cx))
                .child(
                    lucide("external-link")
                        .mt_0p5()
                        .size(px(14.))
                        .text_color(p.muted_foreground.opacity(0.7)),
                )
                .into_any_element()
        })
        .collect();
    section(
        "Services we rely on",
        Some("Peepochat wouldn't work without these projects and services."),
        group(rows, cx),
        cx,
    )
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .py_6()
            .gap_1()
            .bg(linear_gradient(
                180.,
                linear_color_stop(p.primary.opacity(0.2), 0.),
                linear_color_stop(p.primary.opacity(0.), 1.),
            ))
            .child(img("brand/appicon.png").size(px(64.)).mb_2())
            .child(
                div()
                    .tw_text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Peepochat"),
            )
            .child(
                div()
                    .font_family(mono_font(cx))
                    .tw_text_xs()
                    .text_color(p.muted_foreground)
                    .child(format!(
                        "v{} · {}",
                        runtime::APP_VERSION,
                        Channel::installed().label()
                    )),
            );
        self.frame
            .render(None, cx)
            .id("about-window")
            .track_focus(&self.focus)
            .on_key_down(|event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .id("about-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .tw_text_sm()
                    .child(header)
                    .child(
                        div()
                            .px_5()
                            .pb_5()
                            .flex()
                            .flex_col()
                            .gap_6()
                            .child(updates(cx))
                            .child(developer(cx))
                            .child(services(cx))
                            .child(
                                div()
                                    .flex()
                                    .justify_center()
                                    .gap_4()
                                    .child(external_link(
                                        "Releases",
                                        updates::RELEASES,
                                        p.muted_foreground,
                                    ))
                                    .child(external_link(
                                        "GitHub",
                                        env!("CARGO_PKG_REPOSITORY"),
                                        p.muted_foreground,
                                    )),
                            ),
                    ),
            )
    }
}
