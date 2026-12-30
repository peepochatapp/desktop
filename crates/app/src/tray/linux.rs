use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_channel::Sender;
use gpui_kit::SvgRenderer;
use ksni::menu::StandardItem;
use ksni::{Category, MenuItem, ToolTip, TrayMethods};
use tokio::sync::watch;

use super::{Event, State, render};
use crate::runtime;

const SIDES: [u32; 6] = [16, 22, 24, 32, 48, 64];
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct Shown {
    pixmaps: Vec<ksni::Icon>,
    description: String,
}

impl Shown {
    fn new(state: State, renderer: &SvgRenderer) -> anyhow::Result<Self> {
        let pixmaps = SIDES
            .into_iter()
            .map(|side| {
                let mut data = render(state, side, renderer)?;
                for pixel in data.as_chunks_mut::<4>().0 {
                    pixel.rotate_right(1);
                }
                Ok(ksni::Icon {
                    width: side as i32,
                    height: side as i32,
                    data,
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            pixmaps,
            description: state.unread_label().unwrap_or_default(),
        })
    }
}

pub struct Icon {
    shown: watch::Sender<Shown>,
}

impl Icon {
    pub fn new(
        state: State,
        renderer: &SvgRenderer,
        events: Sender<Event>,
    ) -> anyhow::Result<Self> {
        let (shown, changes) = watch::channel(Shown::new(state, renderer)?);
        runtime::spawn(run(changes, events));
        Ok(Self { shown })
    }

    pub fn update(&self, state: State, renderer: &SvgRenderer) {
        match Shown::new(state, renderer) {
            Ok(shown) => {
                self.shown.send_replace(shown);
            }
            Err(error) => tracing::warn!(%error, "could not draw the tray icon"),
        }
    }
}

async fn run(mut changes: watch::Receiver<Shown>, events: Sender<Event>) {
    let handle = loop {
        let item = Item {
            shown: changes.borrow_and_update().clone(),
            events: events.clone(),
            online: AtomicBool::new(true),
        };
        match item.assume_sni_available(true).spawn().await {
            Ok(handle) => break handle,
            Err(error) => {
                tracing::warn!(%error, "could not reach the system tray");
                let _ = events.try_send(Event::Available(false));
                let removed = async { while changes.changed().await.is_ok() {} };
                if tokio::time::timeout(RETRY, removed).await.is_ok() {
                    return;
                }
            }
        }
    };
    handle
        .update(|item| {
            let online = item.online.load(Ordering::Relaxed);
            item.send(Event::Available(online));
        })
        .await;
    while changes.changed().await.is_ok() {
        let shown = changes.borrow_and_update().clone();
        handle.update(|item| item.shown = shown).await;
    }
    handle.shutdown().await;
}

struct Item {
    shown: Shown,
    events: Sender<Event>,
    online: AtomicBool,
}

impl Item {
    fn send(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    fn set_online(&self, online: bool) {
        self.online.store(online, Ordering::Relaxed);
        self.send(Event::Available(online));
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "lol.rcw.peepochat".into()
    }

    fn title(&self) -> String {
        "Peepochat".into()
    }

    fn category(&self) -> Category {
        Category::Communications
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.shown.pixmaps.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Peepochat".into(),
            description: self.shown.description.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        self.send(Event::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Open Peepochat".into(),
                activate: Box::new(|item: &mut Self, _| item.send(Event::Open)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Exit Peepochat".into(),
                activate: Box::new(|item: &mut Self, _| item.send(Event::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }

    fn tray_available(&self) {
        self.set_online(true);
    }

    fn tray_unavailable(&self, reason: ksni::Error) -> bool {
        tracing::debug!(?reason, "the system tray went away");
        self.set_online(false);
        true
    }
}
