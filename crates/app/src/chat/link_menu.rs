use gpui_kit::{Anchor, AnyElement, App, Entity, Pixels, Point, Window};

use super::pane::copy_text;
use crate::link_previews;
use crate::session::{NoticeLevel, Session};
use crate::ui::menu::{Menu, MenuItem, Phase, popup_at};

pub type LinkHandler = Box<dyn Fn(LinkMenu, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct LinkMenu {
    pub url: String,
    pub position: Point<Pixels>,
}

impl LinkMenu {
    pub fn render(
        &self,
        session: &Entity<Session>,
        phase: Phase,
        dismiss: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let open = self.url.clone();
        let copy = self.url.clone();
        let mut menu = Menu::new("link-menu", dismiss)
            .phase(phase)
            .entry(
                MenuItem::new("Open link", move |_, cx| cx.open_url(&open)).icon("external-link"),
            )
            .entry(
                MenuItem::new("Copy link", move |_, cx| copy_text(copy.clone(), cx)).icon("copy"),
            );
        if link_previews::untrusted_domain(&self.url, cx).is_some() {
            let url = self.url.clone();
            let session = session.downgrade();
            menu = menu.separator().entry(
                MenuItem::new("Trust domain", move |_, cx| {
                    let Some(domain) = link_previews::trust(&url, cx) else {
                        return;
                    };
                    let _ = session.update(cx, |session, cx| {
                        session.notice(
                            NoticeLevel::Success,
                            format!("Link previews are on for {domain}."),
                            cx,
                        )
                    });
                })
                .icon("shield-check"),
            );
        }
        popup_at(self.position, Anchor::TopLeft, menu.render(cx))
    }
}
