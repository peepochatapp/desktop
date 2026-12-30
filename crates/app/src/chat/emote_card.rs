use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
    size, svg,
};
use peepochat_emotes::providers::{emote_page_url, fetch_seventv_details};
use peepochat_model::{CatalogEmote, Emote, EmoteProvider};
use peepochat_twitch::{ivr::fetch_emote, user_card::twitch_channel_url};

use super::emote_tooltip::{owner_name, provider_icon};
use super::pane::copy_text;
use super::row::lucide;
use super::user_card::{action_button, action_footer, action_group, card_pin};
use crate::images::{copy_image, remote_image};
use crate::session::{NoticeLevel, Session};
use crate::theme::ActivePalette;
use crate::ui::menu::{Dismissible, Menu, MenuItem, Phase, popup_at};
use crate::ui::slider::Slider;
use crate::ui::text::{ShadcnRadius, TailwindText, radius_lg_inner};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::{
    runtime,
    windows::{self, WindowFrame},
};

const TITLE_BAR_HEIGHT: f32 = 36.;
const FOOTER_HEIGHT: f32 = 47.;
const PREVIEW_HEIGHT: f32 = 176.;
const CONTROL_STRIP_HEIGHT: f32 = 41.;
const NAME_HEIGHT: f32 = 24.;
const BODY_SPACING: f32 = 12.;
const FIELD_HEIGHT: f32 = 32.;

#[derive(Clone)]
pub struct Target {
    id: String,
    code: String,
    provider: EmoteProvider,
    url: String,
    bits: Option<u64>,
    zero_width: bool,
    details: Details,
}

#[derive(Clone, Default)]
struct Details {
    name: Option<String>,
    owner: Option<Credit>,
    artist: Option<Credit>,
    channel: Option<String>,
}

#[derive(Clone)]
struct Credit {
    name: String,
    login: Option<String>,
}

struct Field {
    label: &'static str,
    value: String,
    login: Option<String>,
}

impl Field {
    fn text(label: &'static str, value: String) -> Self {
        Self {
            label,
            value,
            login: None,
        }
    }

    fn credit(label: &'static str, credit: &Credit) -> Self {
        Self {
            label,
            value: credit.name.clone(),
            login: credit.login.clone(),
        }
    }
}

fn clean(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl Target {
    pub fn new(emote: &Emote, entry: Option<&CatalogEmote>) -> Self {
        let owner = entry.and_then(|e| e.owner.as_ref());
        let login = owner.and_then(|o| clean(o.login.as_deref()));
        Self {
            id: emote.id.clone(),
            code: emote.code.clone(),
            provider: emote.provider,
            url: emote.image.best_for_scale(4.).to_owned(),
            bits: emote.cheermote.as_ref().map(|cheer| cheer.amount),
            zero_width: entry.is_some_and(|e| e.zero_width),
            details: Details {
                name: entry.map(|e| e.code.clone()),
                owner: owner_name(owner).map(|name| Credit {
                    name,
                    login: login.clone(),
                }),
                channel: if emote.provider == EmoteProvider::Twitch {
                    login
                } else {
                    None
                },
                ..Details::default()
            },
        }
    }

    fn image_url(&self, dark: bool) -> String {
        if self.provider == EmoteProvider::Twitch && !dark {
            self.url.replace("/dark/", "/light/")
        } else {
            self.url.clone()
        }
    }

    fn link(&self) -> Option<(String, String)> {
        if let Some(url) = emote_page_url(self.provider, &self.id) {
            return Some((format!("Open on {}", self.provider.label()), url));
        }
        self.details
            .channel
            .as_ref()
            .map(|login| (format!("Open @{login}"), twitch_channel_url(login)))
    }

    fn fields(&self) -> Vec<Field> {
        let details = &self.details;
        let mut fields = Vec::new();
        if let Some(name) = &details.name
            && name != &self.code
        {
            fields.push(Field::text("Original name", name.clone()));
        }
        if let Some(artist) = &details.artist {
            fields.push(Field::credit("Artist", artist));
        }
        if self.provider == EmoteProvider::Twitch {
            if let Some(channel) = &details.channel {
                fields.push(Field::text("Channel", channel.clone()));
            } else if let Some(owner) = &details.owner {
                fields.push(Field::credit("Channel", owner));
            }
        } else if let Some(owner) = &details.owner {
            fields.push(Field::credit("Uploader", owner));
        }
        if let Some(bits) = self.bits {
            fields.push(Field::text("Cheer", format!("{bits} bits")));
        }
        if self.zero_width {
            fields.push(Field::text("Type", "Zero-width".into()));
        }
        fields
    }

    fn initial_height(&self) -> Pixels {
        px(TITLE_BAR_HEIGHT
            + FOOTER_HEIGHT
            + NAME_HEIGHT
            + PREVIEW_HEIGHT
            + CONTROL_STRIP_HEIGHT
            + 2.
            + BODY_SPACING * 3.
            + (FIELD_HEIGHT + BODY_SPACING) * self.fields().len() as f32)
    }
}

pub type EmoteHandler = Box<dyn Fn(EmoteMenu, MouseButton, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct EmoteMenu {
    pub target: Rc<Target>,
    pub position: Point<Pixels>,
}

impl EmoteMenu {
    pub fn open<T: 'static>(
        &self,
        session: &Entity<Session>,
        window: &Window,
        cx: &mut Context<T>,
    ) {
        let options = windows::floating_options(
            window,
            Some(self.position),
            size(px(360.), self.target.initial_height()),
            size(px(300.), px(320.)),
            cx,
        );
        let owner = cx.entity();
        let target = self.target.as_ref().clone();
        let session = session.downgrade();
        let card_session = session.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| EmoteCard::new(&owner, card_session, target, window, cx))
        });
        cx.spawn(async move |_, cx| {
            if let Err(error) = opening.await {
                tracing::error!(%error,"failed to open emote card");
                let _ = session.update(cx, |s, cx| {
                    s.notice(NoticeLevel::Error, "Could not open emote card.", cx)
                });
            }
        })
        .detach();
    }

    pub fn render<T: 'static>(
        &self,
        session: &Entity<Session>,
        phase: Phase,
        dismiss: impl Fn(&mut Window, &mut App) + 'static,
        cx: &Context<T>,
    ) -> AnyElement {
        let menu_target = self.clone();
        let position = self.position;
        let weak = cx.weak_entity();
        let owner_session = session.clone();
        let menu = Menu::new("emote-menu", dismiss)
            .phase(phase)
            .width(px(212.))
            .entry(
                MenuItem::new("View emote card", move |window, cx| {
                    let _ = weak.update(cx, |_, cx| menu_target.open(&owner_session, window, cx));
                })
                .icon("id-card"),
            );
        self.target.actions(
            menu,
            position,
            self.target.url.clone(),
            session.downgrade(),
            cx,
        )
    }
}

impl Target {
    fn actions(
        &self,
        mut menu: Menu,
        position: Point<Pixels>,
        url: String,
        session: gpui_kit::WeakEntity<Session>,
        cx: &App,
    ) -> AnyElement {
        if let Some((label, url)) = self.link() {
            menu = menu
                .entry(MenuItem::new(label, move |_, cx| cx.open_url(&url)).icon("external-link"))
                .separator();
        }
        let code = self.code.clone();
        let image = url.clone();
        let menu = menu
            .entry(
                MenuItem::new("Copy emote name", move |_, cx| copy_text(code.clone(), cx))
                    .icon("copy"),
            )
            .entry(
                MenuItem::new("Copy image", move |_, cx| {
                    let image = image.clone();
                    let session = session.clone();
                    let task = runtime::spawn(async move { copy_image(&image).await });
                    cx.spawn(async move |cx| {
                        if let Err(error) = task
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(|result| result)
                        {
                            tracing::warn!(%error, "failed to copy emote image");
                            let _ = session.update(cx, |s, cx| {
                                s.notice(NoticeLevel::Error, "Could not copy emote image.", cx)
                            });
                        }
                    })
                    .detach();
                })
                .icon("image"),
            )
            .entry(
                MenuItem::new("Copy image URL", move |_, cx| copy_text(url.clone(), cx))
                    .icon("link-2"),
            )
            .render(cx);
        popup_at(position, Anchor::TopLeft, menu)
    }
}

struct EmoteCard {
    frame: WindowFrame,
    session: gpui_kit::WeakEntity<Session>,
    menu: Dismissible<Point<Pixels>>,
    focus: FocusHandle,
    pinned: bool,
    dark: bool,
    scale: Entity<SliderState>,
    content_height: Rc<Cell<Option<Pixels>>>,
    target: Target,
    _subscriptions: Vec<Subscription>,
}

impl EmoteCard {
    fn new<T: 'static>(
        owner: &Entity<T>,
        session: gpui_kit::WeakEntity<Session>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let scale = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(4.)
                .step(1.)
                .default_value(3.)
        });
        let subscriptions = vec![
            cx.observe_window_activation(window, |card, window, cx| {
                if !window.is_window_active() {
                    card.menu.close(cx);
                    if !card.pinned {
                        window.remove_window();
                    }
                    cx.notify();
                }
            }),
            cx.subscribe(&scale, |_, _, _: &SliderEvent, cx| cx.notify()),
        ];
        if target.bits.is_none()
            && !target.id.is_empty()
            && matches!(
                target.provider,
                EmoteProvider::Twitch | EmoteProvider::SevenTv
            )
        {
            let id = target.id.clone();
            let provider = target.provider;
            let mut details = target.details.clone();
            let lookup = runtime::spawn(async move {
                let http = runtime::http();
                match provider {
                    EmoteProvider::Twitch => {
                        if let Some(data) = fetch_emote(&http, &id).await? {
                            details.name = clean(data.emote_code.as_deref()).or(details.name);
                            details.channel =
                                clean(data.channel_login.as_deref()).or(details.channel);
                            details.artist = data.artist.and_then(|a| {
                                let login = clean(Some(&a.login));
                                let name =
                                    clean(Some(&a.display_name)).or_else(|| login.clone())?;
                                Some(Credit { name, login })
                            });
                        }
                    }
                    EmoteProvider::SevenTv => {
                        let data = fetch_seventv_details(&http, &id).await?;
                        details.name = clean(data.name.as_deref()).or(details.name);
                        if let Some(owner) = data.owner {
                            let login = owner.twitch_login();
                            if let Some(credit) = &mut details.owner {
                                credit.login = login.or(credit.login.take());
                            } else if let Some(name) = clean(owner.display_name.as_deref())
                                .or_else(|| clean(owner.username.as_deref()))
                                .or_else(|| login.clone())
                            {
                                details.owner = Some(Credit { name, login });
                            }
                        }
                    }
                    _ => {}
                }
                anyhow::Ok(details)
            });
            cx.spawn(async move |this, cx| match lookup.await {
                Ok(Ok(details)) => {
                    let _ = this.update(cx, |card, cx| {
                        card.target.details = details;
                        cx.notify();
                    });
                }
                Ok(Err(error)) => tracing::debug!(%error,"emote details unavailable"),
                Err(error) => tracing::warn!(%error,"emote lookup failed"),
            })
            .detach();
        }
        let frame = WindowFrame::new(
            owner,
            format!("{} emote", target.provider.label()),
            window,
            cx,
        )
        .without_zoom(window);
        window.set_window_title(&target.code);
        Self {
            session,
            menu: Dismissible::default(),
            frame,
            focus,
            pinned: false,
            content_height: Rc::default(),
            dark: cx.palette().is_dark,
            scale,
            target,
            _subscriptions: subscriptions,
        }
    }

    fn footer(&self, cx: &Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let link = self.target.link();
        let count = if link.is_some() { 2 } else { 1 };
        let action = |index, id: &'static str, icon: &'static str, label: String| {
            action_button(id.into(), index, count, cx)
                .text_color(palette.muted_foreground)
                .cursor_pointer()
                .hover(move |style| {
                    style
                        .bg(palette.foreground.opacity(0.1))
                        .text_color(palette.foreground)
                })
                .child(lucide(icon).size(px(12.)))
                .child(div().min_w_0().truncate().child(label))
        };
        let code = self.target.code.clone();
        let group = action_group(cx)
            .child(
                action(0, "emote-copy", "copy", "Copy name".into())
                    .on_click(move |_, _, cx| copy_text(code.clone(), cx)),
            )
            .when_some(link, |el, (label, url)| {
                el.child(
                    action(1, "emote-open", "external-link", label)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            });
        action_footer(cx).child(group).into_any_element()
    }

    fn preview(&self, cx: &Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let scale = self.scale.read(cx).value().start();
        let url = self.target.image_url(self.dark);
        let toggle = div()
            .id("emote-theme")
            .test_support()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .cursor_pointer()
            .text_color(palette.foreground)
            .hover(move |s| s.bg(palette.accent))
            .app_tooltip(Tooltip::text(if self.dark {
                "Switch to light preview"
            } else {
                "Switch to dark preview"
            }))
            .on_click(cx.listener(|card, _, _, cx| {
                card.dark = !card.dark;
                cx.notify();
            }))
            .child(lucide(if self.dark { "moon" } else { "sun" }).size(px(16.)));
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .child(
                div()
                    .id("emote-preview")
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|card, event: &gpui_kit::MouseDownEvent, _, cx| {
                            card.menu.open(event.position);
                            cx.notify();
                        }),
                    )
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(PREVIEW_HEIGHT))
                    .rounded_t(radius_lg_inner())
                    .bg(palette.emote_backdrop(self.dark))
                    .child(remote_image(url).w_full().h(px(28. * scale))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .h(px(CONTROL_STRIP_HEIGHT))
                    .rounded_b(radius_lg_inner())
                    .border_t_1()
                    .border_color(palette.border)
                    .bg(palette.popover)
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(
                        div().flex_1().flex().items_center().pl_1().child(
                            svg()
                                .path(provider_icon(self.target.provider))
                                .size(px(18.))
                                .text_color(palette.foreground),
                        ),
                    )
                    .child(
                        div()
                            .id("emote-scale")
                            .test_support()
                            .w(px(88.))
                            .child(Slider::new(&self.scale))
                            .app_tooltip(Tooltip::text(format!("Scale {scale}×"))),
                    )
                    .child(toggle),
            )
            .into_any_element()
    }
}

impl Render for EmoteCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let scroll = crate::ui::scroll::scroll_handle("emote-body-scroll", window, cx);
        let pin = card_pin(self.pinned, "emote", cx).on_click(cx.listener(|card, _, _, cx| {
            card.pinned = !card.pinned;
            cx.notify();
        }));
        let target = &self.target;
        let height = self.content_height.clone();
        let body = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(BODY_SPACING))
            .p(px(BODY_SPACING))
            .child(
                div()
                    .text_center()
                    .line_height(px(NAME_HEIGHT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(target.code.clone()),
            )
            .child(self.preview(cx))
            .children(target.fields().into_iter().map(|field| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .tw_rounded_md()
                    .bg(palette.muted.opacity(0.6))
                    .px_2p5()
                    .py_2()
                    .tw_text_xs()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(palette.muted_foreground)
                            .child(field.label),
                    )
                    .child(
                        div().flex_1().min_w_0().flex().justify_end().child(
                            div()
                                .id(field.label)
                                .test_support()
                                .min_w_0()
                                .text_right()
                                .font_weight(FontWeight::MEDIUM)
                                .when_some(field.login, |el, login| {
                                    let url = twitch_channel_url(&login);
                                    el.cursor_pointer()
                                        .hover(|style| style.underline())
                                        .app_tooltip(Tooltip::text(format!(
                                            "Open @{login} on Twitch"
                                        )))
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                })
                                .child(field.value),
                        ),
                    )
            }));
        self.frame
            .render(Some(pin.into_any_element()), window, cx)
            .id("emote-card")
            .bg(palette.background)
            .text_color(palette.foreground)
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|card, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if card.menu.close(cx) {
                            cx.notify();
                        } else {
                            window.remove_window();
                        }
                    }
                }),
            )
            .child(
                div()
                    .id("emote-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .on_children_prepainted(move |children, window, cx| {
                                let Some(content) = children.first() else {
                                    return;
                                };
                                let desired = (content.size.height
                                    + px(TITLE_BAR_HEIGHT + FOOTER_HEIGHT))
                                .ceil();
                                if height.replace(Some(desired)) == Some(desired)
                                    || window.is_maximized()
                                    || window.is_fullscreen()
                                {
                                    return;
                                }
                                window.defer(cx, move |window, cx| {
                                    let mut bounds = window.bounds();
                                    let limit = window.display(cx).map_or(desired, |d| {
                                        d.visible_bounds().bottom() - bounds.top()
                                    });
                                    let next = desired.min(limit.max(bounds.size.height));
                                    if bounds.size.height != next {
                                        bounds.size.height = next;
                                        window.resize(bounds.size);
                                    }
                                });
                            })
                            .child(body),
                    )
                    .child(crate::ui::scroll::vertical_scrollbar(
                        "emote-body-scrollbar",
                        &scroll,
                    )),
            )
            .child(self.footer(cx))
            .when_some(self.menu.visible(window, cx), |el, (position, phase)| {
                let weak = cx.weak_entity();
                let menu = Menu::new("preview-actions", move |_, cx| {
                    let _ = weak.update(cx, |card, cx| {
                        card.menu.close(cx);
                        cx.notify();
                    });
                })
                .phase(phase)
                .width(px(212.));
                el.child(target.actions(
                    menu,
                    *position,
                    target.image_url(self.dark),
                    self.session.clone(),
                    cx,
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_model::{EmoteImage, EmoteOwner};

    #[gpui_kit::test]
    fn card_fits_credits_and_opens_their_twitch_logins(cx: &mut gpui_kit::TestAppContext) {
        use crate::windows::tests::{click, counted_workspace};
        let workspace = counted_workspace(Default::default(), cx);
        let session = workspace.session;
        let target = Target {
            id: "abc".into(),
            provider: EmoteProvider::Bttv,
            code: "Local".into(),
            url: String::new(),
            bits: None,
            zero_width: false,
            details: Details {
                owner: Some(Credit {
                    name: "Uploader".into(),
                    login: Some("uploader_login".into()),
                }),
                artist: Some(Credit {
                    name: "Artist".into(),
                    login: Some("artist_login".into()),
                }),
                ..Default::default()
            },
        };
        let height = target.initial_height();
        let handle = cx.open_window(size(px(360.), height), |window, cx| {
            EmoteCard::new(&session, session.downgrade(), target, window, cx)
        });
        cx.run_until_parked();
        let card = handle.root(cx).unwrap();
        let mut view = gpui_kit::VisualTestContext::from_window(handle.into(), cx);
        assert_eq!(view.update(|w, _| w.bounds().size.height), height);
        click(&mut view, "Artist");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://www.twitch.tv/artist_login")
        );
        click(&mut view, "Uploader");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://www.twitch.tv/uploader_login")
        );
        let dark = card.read_with(cx, |card, cx| {
            let slider = card.scale.read(cx);
            assert_eq!(
                (
                    slider.min_value(),
                    slider.max_value(),
                    slider.step_value(),
                    slider.value().start()
                ),
                (1., 4., 1., 3.)
            );
            card.dark
        });
        let bounds = view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"emote-scale".into())
                .unwrap()
                .bounds()
        });
        for (fraction, expected) in [(0.02, 1.), (0.34, 2.), (0.67, 3.), (0.98, 4.)] {
            let point = gpui_kit::point(
                bounds.left() + bounds.size.width * fraction,
                bounds.center().y,
            );
            view.simulate_click(point, Default::default());
            view.run_until_parked();
            assert_eq!(
                card.read_with(cx, |card, cx| card.scale.read(cx).value().start()),
                expected
            );
        }
        click(&mut view, "emote-theme");
        assert_ne!(card.read_with(cx, |card, _| card.dark), dark);
        card.update(cx, |card, cx| {
            card.target.details.artist = None;
            cx.notify();
        });
        cx.run_until_parked();
        let smaller = view.update(|w, _| w.bounds().size.height);
        assert!(smaller < height);
        card.update(cx, |card, cx| {
            card.target.details.name = Some("Original".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(view.update(|w, _| w.bounds().size.height), height);
        card.update(cx, |card, cx| {
            card.target.code = "LongEmoteName".repeat(5);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(view.update(|w, _| w.bounds().size.height) > height);
    }

    #[test]
    fn twitch_preview_uses_the_selected_tone_and_largest_image() {
        let emote = Emote {
            id: "25".into(),
            code: "Kappa".into(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage {
                url_4x: Some("https://example.invalid/default/dark/3.0".into()),
                ..EmoteImage::single("small")
            },
            range: 0..5,
            cheermote: None,
            overlays: Vec::new(),
        };
        let target = Target::new(&emote, None);
        assert_eq!(
            target.image_url(false),
            "https://example.invalid/default/light/3.0"
        );
        assert_eq!(
            target.image_url(true),
            "https://example.invalid/default/dark/3.0"
        );
        assert!(target.link().is_none());
    }

    #[test]
    fn alias_card_keeps_the_clicked_name_and_catalog_credits() {
        let entry = CatalogEmote {
            id: "abc".into(),
            code: "Original".into(),
            provider: EmoteProvider::SevenTv,
            image: EmoteImage::single("image"),
            zero_width: false,
            listed: true,
            animated: None,
            owner: Some(EmoteOwner {
                id: None,
                login: Some("uploader".into()),
                display_name: Some(" ".into()),
            }),
            aliases: vec![
                "Original".into(),
                "  ".into(),
                "Local".into(),
                "Other".into(),
                "Other ".into(),
            ],
        };
        let mut emote = entry.to_emote(0..5);
        emote.code = "Local".into();
        let target = Target::new(&emote, Some(&entry));
        assert_eq!(target.code, "Local");
        assert_eq!(target.details.name.as_deref(), Some("Original"));
        let fields = target.fields();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].label, "Original name");
        assert_eq!(fields[0].value, "Original");
        assert_eq!(fields[1].label, "Uploader");
        assert_eq!(fields[1].value, "uploader");
        assert_eq!(fields[1].login.as_deref(), Some("uploader"));
    }
}
