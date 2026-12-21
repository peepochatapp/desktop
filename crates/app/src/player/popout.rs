use gpui_kit::{Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div};

use crate::shell::Workspace;
use crate::windows::WindowFrame;

use super::tile::PlayerTile;

pub struct PopoutPlayerWindow {
    frame: WindowFrame,
    tile: Entity<PlayerTile>,
}

impl PopoutPlayerWindow {
    pub fn new(
        owner: &Entity<Workspace>,
        title: String,
        tile: Entity<PlayerTile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        tile.update(cx, |t, cx| {
            t.set_popout(true, cx);
            t.set_show_header(false, cx);
            t.set_visible(true, cx);
        });
        Self {
            frame: WindowFrame::new(owner, title, window, cx),
            tile,
        }
    }
}

impl Render for PopoutPlayerWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame.render(None, cx).child(
            div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(self.tile.clone()),
        )
    }
}
