use std::sync::Arc;

use anyhow::Result;
use async_channel::Sender;
use gpui_kit::SvgRenderer;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{Event, State, render};

const OPEN: &str = "open";
const QUIT: &str = "quit";

pub struct Icon(TrayIcon);

impl Icon {
    pub fn new(state: State, renderer: &SvgRenderer, events: Sender<Event>) -> Result<Self> {
        let menu = Menu::with_items(&[
            &MenuItem::with_id(OPEN, "Open Peepochat", true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(QUIT, "Exit Peepochat", true, None),
        ])?;
        let clicks = events.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = match event.id.as_ref() {
                OPEN => events.try_send(Event::Open),
                QUIT => events.try_send(Event::Quit),
                _ => Ok(()),
            };
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if cfg!(target_os = "windows")
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
                let _ = clicks.try_send(Event::Open);
            }
        }));
        let image = image(state, renderer)?;
        let builder = TrayIconBuilder::new();
        #[cfg(target_os = "macos")]
        let builder = if is_template(state) {
            builder.with_icon_templated(image)
        } else {
            builder.with_icon(image)
        };
        #[cfg(target_os = "windows")]
        let builder = builder.with_icon(image);
        let icon = builder
            .with_tooltip(tooltip(state))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()?;
        Ok(Self(icon))
    }

    pub fn update(&self, state: State, renderer: &SvgRenderer) {
        if let Err(error) = self.try_update(state, renderer) {
            tracing::warn!(%error, "could not update the tray icon");
        }
    }

    fn try_update(&self, state: State, renderer: &SvgRenderer) -> Result<()> {
        let image = image(state, renderer)?;
        #[cfg(target_os = "macos")]
        if is_template(state) {
            self.0.set_icon_templated(Some(image))?;
        } else {
            self.0.set_icon(Some(image))?;
        }
        #[cfg(target_os = "windows")]
        self.0.set_icon(Some(image))?;
        self.0.set_tooltip(Some(tooltip(state)))?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn is_template(state: State) -> bool {
    state.automatic && state.unread == 0
}

fn tooltip(state: State) -> String {
    match state.unread_label() {
        Some(label) => format!("Peepochat\n{label}"),
        None => "Peepochat".into(),
    }
}

fn image(state: State, renderer: &SvgRenderer) -> Result<tray_icon::Icon> {
    let side = side();
    Ok(tray_icon::Icon::from_rgba_with_scale(
        render(state, side, renderer)?,
        side,
        side,
        2.0,
    )?)
}

#[cfg(target_os = "macos")]
fn side() -> u32 {
    36
}

#[cfg(target_os = "windows")]
fn side() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let side = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(side).unwrap_or_default().max(16)
}
