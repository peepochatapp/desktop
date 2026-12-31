use std::collections::BTreeMap;

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, Entity, Focusable, Global, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, WindowOptions, div, point, px,
};

use crate::session::Session;
use crate::windows::{self, WindowFrame};

use super::fullscreen::Fullscreen;
use super::tile::{PlayerTile, PlayerTileEvent};

const CASCADE_STEP: f32 = 32.;

#[derive(Default)]
pub struct StreamPopouts(BTreeMap<String, Option<AnyWindowHandle>>);

impl Global for StreamPopouts {}

impl StreamPopouts {
    pub fn contains(login: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|popouts| popouts.0.contains_key(login))
    }

    pub fn count(cx: &App) -> usize {
        cx.try_global::<Self>().map_or(0, |popouts| popouts.0.len())
    }

    pub fn activate(login: &str, cx: &mut App) {
        let handle = cx
            .try_global::<Self>()
            .and_then(|popouts| popouts.0.get(login).copied().flatten());
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    pub fn open(
        login: String,
        session: Entity<Session>,
        muted: bool,
        parent: &Window,
        cx: &mut App,
    ) {
        let options = popout_options(parent, Self::count(cx), cx);
        cx.default_global::<Self>().0.insert(login.clone(), None);
        let key = login.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let tile = cx.new(|cx| PlayerTile::new(login.clone(), session, muted, false, cx));
                cx.on_release({
                    let login = login.clone();
                    move |_, cx| Self::remove(&login, cx)
                })
                .detach();
                PopoutPlayerWindow::new(popout_title(&login), tile, window, cx)
            })
        });
        cx.spawn(async move |cx| {
            let opened = opening.await;
            cx.update(|cx| match opened {
                Ok((handle, _)) => {
                    if let Some(entry) = cx.default_global::<Self>().0.get_mut(&key) {
                        *entry = Some(handle);
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "failed to open a player popout");
                    Self::remove(&key, cx);
                }
            });
        })
        .detach();
    }

    fn remove(login: &str, cx: &mut App) {
        cx.default_global::<Self>().0.remove(login);
    }
}

pub fn popout_title(login: &str) -> String {
    format!("{login} - Peepochat Player")
}

pub fn popout_options(parent: &Window, index: usize, cx: &App) -> WindowOptions {
    let size = gpui_kit::size(px(854.), px(516.));
    let bounds = parent.bounds();
    let cascade = px(CASCADE_STEP * index as f32);
    let position = point(
        (bounds.size.width - size.width) / 2. + cascade,
        (bounds.size.height - size.height) / 2. + cascade,
    );
    windows::floating_options(
        parent,
        Some(position),
        size,
        gpui_kit::size(px(360.), px(240.)),
        cx,
    )
}

pub struct PopoutPlayerWindow {
    frame: WindowFrame,
    tile: Entity<PlayerTile>,
    fullscreen: Fullscreen,
    _tile_events: Subscription,
}

impl PopoutPlayerWindow {
    pub fn new(
        title: String,
        tile: Entity<PlayerTile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        tile.update(cx, |t, cx| {
            t.set_popout(true, cx);
            t.set_show_header(false, cx);
            t.set_fullscreen(false, cx);
            t.set_visible(true, cx);
        });
        let tile_events = cx.subscribe_in(
            &tile,
            window,
            |popout, tile, event: &PlayerTileEvent, window, cx| {
                if !matches!(event, PlayerTileEvent::ToggleFullscreen(_)) {
                    return;
                }
                if popout.fullscreen.is_active() {
                    popout.fullscreen.leave(window, cx);
                } else {
                    let focus = tile.focus_handle(cx);
                    popout.fullscreen.enter(&focus, window, cx);
                }
                cx.notify();
            },
        );
        let focus = tile.focus_handle(cx);
        window.focus(&focus, cx);
        Self {
            frame: WindowFrame::standalone(title, window, cx),
            tile,
            fullscreen: Fullscreen::default(),
            _tile_events: tile_events,
        }
    }
}

impl Render for PopoutPlayerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fullscreen.sync(window, cx);
        let fullscreen = self.fullscreen.is_active();
        self.tile
            .update(cx, |tile, cx| tile.set_fullscreen(fullscreen, cx));
        let frame = if fullscreen {
            self.frame.render_fullscreen(cx)
        } else {
            self.frame.render(None, window, cx)
        };
        frame.child(
            div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(self.tile.clone()),
        )
    }
}
