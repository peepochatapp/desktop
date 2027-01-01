use gpui_kit::component::TitleBar;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, ClickEvent, Context, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px, svg,
};
use peepochat_config::TwitchChannel;

use super::hotkeys;
use super::{AboutWindow, Workspace, WorkspaceMenu, sidebar::channel_label};
use crate::about::{About, Page};
use crate::chat::row::lucide;
use crate::theme::ActivePalette;
use crate::ui::button::surface;
use crate::ui::menu::{Menu, MenuItem, Phase, capture_bounds, popup_at};
use crate::ui::text::ShadcnRadius;
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::updates::Status;

const TITLE_BAR_HEIGHT: Pixels = px(36.);
const LOGO_BUTTON: Pixels = px(30.);
const LOGO_INSET: Pixels = px(8.);
const ICON_BUTTON: Pixels = px(28.);
const END_CONTROLS_GAP: Pixels = px(12.);

pub(super) fn icon_button(
    id: &'static str,
    icon: &'static str,
    active: bool,
    cx: &App,
) -> crate::ui::button::Button {
    let palette = *cx.palette();
    let foreground = if active {
        palette.primary
    } else {
        palette.muted_foreground
    };
    surface(id)
        .colors(gpui_kit::transparent_black(), palette.accent)
        .foreground(
            foreground,
            if active {
                foreground
            } else {
                palette.foreground
            },
        )
        .size(ICON_BUTTON)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .tw_rounded_md()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(lucide(icon).size(px(16.)))
}

fn window_title<'a>(
    channel: impl Fn(&str) -> Option<&'a TwitchChannel>,
    logins: &[String],
) -> String {
    let label = |login: &String| {
        channel(login)
            .map(channel_label)
            .unwrap_or_else(|| login.clone())
    };
    match logins {
        [] => "Peepochat".to_owned(),
        [one] => format!("{} - Peepochat", label(one)),
        [one, two] => format!("{} and {} - Peepochat", label(one), label(two)),
        [first, rest @ ..] => format!("{} and {} more... - Peepochat", label(first), rest.len()),
    }
}

impl Workspace {
    pub(super) fn update_title(&mut self, logins: &[String], window: &mut Window, cx: &App) {
        let session = self.session.read(cx);
        let title = window_title(|login| session.channel(login), logins);
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    fn render_logo_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let bounds = self.logo_bounds.clone();
        let open = matches!(self.menu.get(), Some(WorkspaceMenu::App));
        surface("app-menu-button")
            .colors(
                if open {
                    palette.accent
                } else {
                    gpui_kit::transparent_black()
                },
                palette.accent,
            )
            .relative()
            .size(LOGO_BUTTON)
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|workspace, _: &ClickEvent, _, cx| {
                if matches!(workspace.menu.get(), Some(WorkspaceMenu::App)) {
                    workspace.close_menu(cx);
                } else {
                    workspace.set_menu(Some(WorkspaceMenu::App), cx);
                }
            }))
            .when(
                matches!(cx.try_global::<Status>(), Some(Status::Available(_))),
                |this| {
                    this.child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .size(px(8.))
                            .rounded_full()
                            .bg(palette.primary),
                    )
                },
            )
            .child(capture_bounds(bounds))
            .child(
                svg()
                    .path("brand/icon.svg")
                    .size(px(20.))
                    .text_color(palette.foreground),
            )
            .into_any_element()
    }

    pub(super) fn render_title_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let dnd = self.config(cx).highlights.do_not_disturb_enabled;
        let traffic_lights = cfg!(target_os = "macos") && !window.is_fullscreen();

        let logo = div()
            .h_full()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .map(|this| {
                if traffic_lights {
                    this.px_1()
                } else {
                    this.px(LOGO_INSET)
                }
            })
            .child(self.render_logo_button(cx));

        let count = self.session.read(cx).pings.unread();
        let bell_bounds = self.bell_bounds.clone();
        let bell = icon_button(
            "notifications",
            if dnd { "bell-off" } else { "bell" },
            matches!(self.menu.get(), Some(WorkspaceMenu::Notifications)),
            cx,
        )
        .relative()
        .when(dnd, |this| {
            this.foreground(palette.destructive, palette.destructive)
        })
        .child(
            gpui_kit::canvas(
                move |mut bounds, window, _| {
                    bounds.origin.x -= window.viewport_size().width;
                    bell_bounds.set(Some(bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .when(count > 0, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(-3.))
                    .min_w(px(16.))
                    .h(px(16.))
                    .px_1()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(palette.primary)
                    .text_color(palette.primary_foreground)
                    .text_size(px(10.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    }),
            )
        })
        .children(
            self.shortcut_hint(&hotkeys::ToggleNotifications, cx)
                .or_else(|| self.shortcut_hint(&hotkeys::ToggleDoNotDisturb, cx)),
        )
        .app_tooltip(Tooltip::text(if dnd {
            "Notifications · Do not disturb is on"
        } else {
            "Notification Center"
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|workspace, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                workspace.toggle_do_not_disturb(cx);
            }),
        )
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_notifications(cx)));

        let end_controls = draws_end_window_controls(window, cx);
        TitleBar::new()
            .h(TITLE_BAR_HEIGHT)
            .when(!traffic_lights, |this| this.pl_0())
            .bg(palette.sidebar)
            .border_color(palette.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(logo)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .map(|this| {
                                if end_controls {
                                    this.pr(END_CONTROLS_GAP)
                                } else {
                                    this.pr_1()
                                }
                            })
                            .child(
                                icon_button("search-messages", "search", false, cx)
                                    .relative()
                                    .children(self.shortcut_hint(&hotkeys::SearchMessages, cx))
                                    .app_tooltip(Tooltip::text("Search messages"))
                                    .on_click(cx.listener(|workspace, _, window, cx| {
                                        workspace.open_search(None, window, cx)
                                    })),
                            )
                            .child(bell)
                            .child(self.render_account_button(window, cx)),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn open_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_about_window(None, window, cx);
    }

    pub(crate) fn open_about_page(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_about_window(Some(page), window, cx);
    }

    fn open_about_window(
        &mut self,
        page: Option<Page>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        match &mut self.about {
            Some(AboutWindow::Opening(pending)) => {
                *pending = page.or(*pending);
                return;
            }
            Some(AboutWindow::Open(handle, about)) => {
                let about = about.clone();
                if handle
                    .update(cx, |_, window, cx| {
                        if let Some(page) = page {
                            let _ = about.update(cx, |about, cx| about.open(page, window, cx));
                        }
                        window.activate_window();
                    })
                    .is_ok()
                {
                    return;
                }
            }
            None => {}
        }
        let options = crate::windows::floating_options(
            window,
            None,
            gpui_kit::size(px(540.), px(790.)),
            gpui_kit::size(px(400.), px(360.)),
            cx,
        );
        self.about = Some(AboutWindow::Opening(page));
        let owner = cx.entity();
        let session = self.session.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| About::new(&owner, session, window, cx))
        });
        cx.spawn(async move |this, cx| match opening.await {
            Ok((handle, about)) => {
                let page = this
                    .update(cx, |workspace, _| {
                        let opened = AboutWindow::Open(handle, about.downgrade());
                        match workspace.about.replace(opened) {
                            Some(AboutWindow::Opening(page)) => page,
                            _ => None,
                        }
                    })
                    .ok()
                    .flatten();
                if let Some(page) = page {
                    let _ = handle.update(cx, |_, window, cx| {
                        about.update(cx, |about, cx| about.open(page, window, cx))
                    });
                }
            }
            Err(error) => {
                tracing::error!(%error, "failed to open About");
                let _ = this.update(cx, |workspace, _| workspace.about = None);
            }
        })
        .detach();
    }

    pub(super) fn render_app_menu(
        &self,
        phase: Phase,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor = self.logo_bounds.get()?;
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.close_menu(cx));
            }
        };
        let settings = {
            let weak = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.open_settings(window, cx));
            }
        };
        let about = {
            let weak = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.open_about(window, cx));
            }
        };
        let toggle_sidebar = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |workspace, cx| workspace.toggle_sidebar(cx));
            }
        };
        let mut about = MenuItem::new("About", about).icon("info");
        if matches!(cx.try_global::<Status>(), Some(Status::Available(_))) {
            about = about.trailing(
                div()
                    .text_size(px(11.))
                    .text_color(cx.palette().primary)
                    .child("Update available"),
            );
        }
        let with_hint =
            |item, action: &dyn gpui_kit::Action| self.hint_keys().menu_item(item, action, cx);
        let menu = Menu::new("app-menu", dismiss)
            .phase(phase)
            .width(px(208.))
            .trigger(anchor)
            .entry(about)
            .entry(with_hint(
                MenuItem::new("Settings", settings).icon("settings"),
                &hotkeys::ToggleSettings,
            ))
            .separator()
            .entry(with_hint(
                MenuItem::new(
                    if self.sidebar_visible {
                        "Hide sidebar"
                    } else {
                        "Show sidebar"
                    },
                    toggle_sidebar,
                )
                .icon("panel-left"),
                &hotkeys::ToggleSidebar,
            ))
            .separator()
            .entry(
                MenuItem::new("Exit Peepochat", |_, cx| cx.quit())
                    .icon("x")
                    .destructive(),
            )
            .render(cx);
        Some(popup_at(
            point(anchor.left(), anchor.bottom() + px(2.)),
            Anchor::TopLeft,
            menu,
        ))
    }
}

fn draws_end_window_controls(window: &Window, cx: &App) -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(
            window.window_decorations(),
            gpui_kit::Decorations::Client { .. }
        ) && cx
            .button_layout()
            .unwrap_or_else(gpui_kit::WindowButtonLayout::linux_default)
            .right
            .iter()
            .flatten()
            .any(|button| match button {
                gpui_kit::WindowButton::Minimize => window.window_controls().minimize,
                gpui_kit::WindowButton::Maximize => window.window_controls().maximize,
                gpui_kit::WindowButton::Close => true,
            })
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (window, cx);
        false
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (window, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use peepochat_config::{AppConfig, ops};

    #[test]
    fn title_uses_visible_channels_in_split_order() {
        let mut config = AppConfig::default();
        let logins = ["one", "two", "three", "four"].map(String::from);
        for login in &logins {
            config = ops::set_active_channel(&config, login);
        }
        config.twitch.channels[0].display_name = Some("One".into());
        let window_title = |logins: &[String]| {
            super::window_title(
                |login| config.twitch.channels.iter().find(|c| c.login == login),
                logins,
            )
        };
        assert_eq!(window_title(&[]), "Peepochat");
        assert_eq!(window_title(&logins[..1]), "One - Peepochat");
        assert_eq!(window_title(&logins[..2]), "One and two - Peepochat");
        assert_eq!(window_title(&logins), "One and 3 more... - Peepochat");
    }
}
