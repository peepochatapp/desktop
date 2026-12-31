use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, ListState, MouseButton, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px, rgb,
};
use peepochat_config::ClockFormat;

use crate::chat::row::lucide;
use crate::runtime;
use crate::session::Session;
use crate::settings::widgets::{SwitchRow, group, row_text, section, segmented};
use crate::shell::Workspace;
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::{Button, ButtonSize, ButtonVariant, button, icon_button, surface};
use crate::ui::motion::mix;
use crate::ui::scroll::{scroll_handle, vertical_scrollbar};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;
use crate::updates::{self, Channel, Status};
use crate::windows::WindowFrame;

mod licenses;

const TITLE: &str = "About Peepochat";

#[derive(Clone, Copy)]
pub enum Page {
    Overview,
    Licenses,
    License(&'static licenses::Component),
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Overview => TITLE,
            Page::Licenses | Page::License(_) => "Open source licenses",
        }
    }

    fn parent(self) -> Option<Self> {
        match self {
            Page::Overview => None,
            Page::Licenses => Some(Page::Overview),
            Page::License(_) => Some(Page::Licenses),
        }
    }
}

pub struct About {
    frame: WindowFrame,
    session: Entity<Session>,
    focus: FocusHandle,
    page: Page,
    licenses: Option<ListState>,
}

impl About {
    pub fn new(
        owner: &Entity<Workspace>,
        session: Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<UiPrefs>(|_, cx| cx.notify()).detach();
        cx.observe_global::<Status>(|_, cx| cx.notify()).detach();
        if UiPrefs::state(cx).automatic_update_checks
            && matches!(cx.try_global::<Status>(), None | Some(Status::Idle))
        {
            updates::refresh(cx);
        }
        Self {
            frame: WindowFrame::new(owner, TITLE, window, cx).without_zoom(window),
            session,
            focus,
            page: Page::Overview,
            licenses: None,
        }
    }

    pub fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.frame.set_title(page.title(), window);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page.parent() {
            Some(page) => self.open(page, window, cx),
            None => window.remove_window(),
        }
    }

    fn render_overview(&self, scroll: &ScrollHandle, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let clock = self
            .session
            .read(cx)
            .config()
            .chat
            .message_timestamp_format
            .or_system(crate::clock::system(cx));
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
        div()
            .id("about-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .tw_text_sm()
            .child(header)
            .child(
                div()
                    .px_5()
                    .pb_5()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(updates(clock, cx))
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
                            ))
                            .child(
                                footer_link("Open source licenses", p.muted_foreground).on_click(
                                    cx.listener(|about, _, window, cx| {
                                        about.open(Page::Licenses, window, cx)
                                    }),
                                ),
                            ),
                    ),
            )
            .child(vertical_scrollbar("about-scrollbar", scroll))
            .into_any_element()
    }
}

fn updates(clock: ClockFormat, cx: &App) -> AnyElement {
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
                format!(
                    "Last checked {} at {}",
                    at.format("%b %-d"),
                    clock.format(at.time())
                ),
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

fn footer_link(label: &'static str, color: Hsla) -> Button {
    surface(label)
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .tw_text_xs()
        .font_weight(FontWeight::MEDIUM)
        .foreground(color, color.opacity(0.75))
        .child(label)
}

fn external_link(label: &'static str, url: &'static str, color: Hsla) -> impl IntoElement {
    footer_link(label, color)
        .on_click(move |_, _, cx| cx.open_url(url))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let back = self.page.parent().map(|_| {
            icon_button(
                "about-back",
                "chevron-left",
                ButtonVariant::GhostMuted,
                ButtonSize::IconSm,
                cx,
            )
            .app_tooltip(Tooltip::text("Back"))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|about, _, window, cx| about.back(window, cx)))
            .into_any_element()
        });
        let scroll_id: ElementId = match self.page {
            Page::License(component) => (
                "about-license-scroll",
                std::ptr::from_ref(component) as usize,
            )
                .into(),
            Page::Overview | Page::Licenses => "about-overview-scroll".into(),
        };
        let scroll = scroll_handle(scroll_id, window, cx);
        let page = match self.page {
            Page::Overview => self.render_overview(&scroll, cx),
            Page::Licenses => {
                let state = self.licenses.get_or_insert_with(licenses::list_state);
                licenses::render_list(state, cx)
            }
            Page::License(component) => licenses::render_license(component, &scroll, cx),
        };
        self.frame
            .render(back, window, cx)
            .id("about-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|about, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    about.back(window, cx);
                }
            }))
            .child(page)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::windows::tests::{click, workspace};

    #[gpui_kit::test]
    fn licenses_open_from_the_footer_and_escape_goes_back(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        cx.update(|cx| cx.set_global(Status::Current(chrono::Local::now())));
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open_about(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        let handle = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let mut view = VisualTestContext::from_window(handle, cx);
        view.simulate_resize(gpui_kit::size(px(540.), px(1600.)));
        view.run_until_parked();
        let shown = |view: &mut VisualTestContext, id: &'static str| {
            view.run_until_parked();
            view.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into()).is_some()
            })
        };

        assert!(!shown(&mut view, "about-back"));
        click(&mut view, "Open source licenses");
        assert!(shown(&mut view, "about-back"));
        assert!(shown(&mut view, "license-1"));
        click(&mut view, "license-1");
        assert!(!shown(&mut view, "license-1"));
        assert!(shown(&mut view, "Website"));
        view.simulate_keystrokes("escape");
        assert!(shown(&mut view, "license-1"));
        click(&mut view, "about-back");
        assert!(!shown(&mut view, "about-back"));
        assert!(shown(&mut view, "Open source licenses"));
        view.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(cx.windows(), [main]);
    }
}
