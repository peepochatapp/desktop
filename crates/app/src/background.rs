use std::time::Duration;

use gpui_kit::{
    ActivationPolicy, AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global, QuitMode,
    WeakEntity, Window, WindowBounds, WindowId, point, px, size,
};

use crate::alerts::{self, Alert};
use crate::menus;
use crate::session::{Session, SessionEvent};
use crate::shell::Workspace;
use crate::theme::sync_theme;
use crate::tray::Tray;
use crate::ui_state::UiPrefs;
use crate::windows;

const AVATAR_TIMEOUT: Duration = Duration::from_millis(1500);

type WorkspaceAction = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

enum MainWindow {
    Closed,
    Opening(Vec<WorkspaceAction>),
    Open(AnyWindowHandle, WeakEntity<Workspace>),
}

struct Background {
    session: Entity<Session>,
    main: MainWindow,
}

impl Global for Background {}

pub fn init(session: Entity<Session>, cx: &mut App) {
    cx.set_quit_mode(QuitMode::Explicit);
    cx.set_global(Background {
        session: session.clone(),
        main: MainWindow::Closed,
    });
    Tray::init(session.clone(), cx);
    cx.on_window_closed(window_closed).detach();
    cx.on_system_notification_response(|response, cx| activate_alert(&response.tag, cx));
    cx.subscribe(&session, |session, event: &SessionEvent, cx| {
        if let SessionEvent::Alert(alert) = event {
            deliver_alert(&session, alert, cx);
        }
    })
    .detach();
}

pub fn show(cx: &mut App) {
    with_workspace(|_, window, _| window.activate_window(), cx);
}

pub fn session(cx: &App) -> Entity<Session> {
    cx.global::<Background>().session.clone()
}

pub fn main_workspace(cx: &App) -> Option<Entity<Workspace>> {
    match &cx.global::<Background>().main {
        MainWindow::Open(_, workspace) => workspace.upgrade(),
        MainWindow::Closed | MainWindow::Opening(_) => None,
    }
}

pub fn defer(
    action: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    cx: &mut App,
) {
    cx.defer(|cx| with_workspace(action, cx));
}

fn with_workspace(
    action: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    cx: &mut App,
) {
    cx.set_activation_policy(ActivationPolicy::Regular);
    cx.activate(true);
    match &mut cx.global_mut::<Background>().main {
        MainWindow::Closed => open(Box::new(action), cx),
        MainWindow::Opening(pending) => pending.push(Box::new(action)),
        MainWindow::Open(handle, workspace) => {
            let (handle, workspace) = (*handle, workspace.clone());
            let _ = handle.update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| action(workspace, window, cx))
            });
        }
    }
}

fn open(action: WorkspaceAction, cx: &mut App) {
    let background = cx.global_mut::<Background>();
    background.main = MainWindow::Opening(vec![action]);
    let session = background.session.clone();
    let state = UiPrefs::state(cx).clone();
    sync_theme(cx.window_appearance(), cx);
    let bounds = match state.window {
        Some(geometry)
            if px(geometry.width) >= windows::MAIN_MIN_SIZE.width
                && px(geometry.height) >= windows::MAIN_MIN_SIZE.height =>
        {
            let bounds = Bounds::new(
                point(px(geometry.x), px(geometry.y)),
                size(px(geometry.width), px(geometry.height)),
            );
            if geometry.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }
        }
        _ => WindowBounds::centered(None, size(px(1280.), px(800.)), cx),
    };
    let options = windows::options(bounds, windows::MAIN_MIN_SIZE);
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(session, state.sidebar_visible, window, cx));
        attach(&workspace, window, cx);
        workspace
    });
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            tracing::error!(%error, "failed to open the main window");
            cx.update(closed);
        }
    })
    .detach();
}

pub fn attach(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let main = MainWindow::Open(window.window_handle(), workspace.downgrade());
    let previous = std::mem::replace(&mut cx.global_mut::<Background>().main, main);
    let pending = match previous {
        MainWindow::Opening(pending) => pending,
        MainWindow::Closed | MainWindow::Open(..) => Vec::new(),
    };
    cx.observe(workspace, |_, cx| menus::sync(cx)).detach();
    cx.defer(menus::sync);
    workspace.update(cx, |workspace, cx| {
        for action in pending {
            action(workspace, window, cx);
        }
    });
}

fn window_closed(cx: &mut App, id: WindowId) {
    if matches!(&cx.global::<Background>().main, MainWindow::Open(handle, _) if handle.window_id() == id)
    {
        closed(cx);
    }
}

fn closed(cx: &mut App) {
    let background = cx.global_mut::<Background>();
    background.main = MainWindow::Closed;
    let session = background.session.clone();
    if !stays_open(cx) {
        cx.quit();
        return;
    }
    session.update(cx, |session, cx| {
        session.set_visible_rooms(Default::default(), cx);
        session.set_notifications_open(false, cx);
    });
    cx.set_activation_policy(ActivationPolicy::Accessory);
}

pub fn stays_open(cx: &App) -> bool {
    UiPrefs::state(cx).close_to_tray && Tray::available(cx)
}

fn is_active(cx: &mut App) -> bool {
    match cx.global::<Background>().main {
        MainWindow::Open(handle, _) => handle
            .update(cx, |_, window, _| window.is_window_active())
            .unwrap_or(false),
        MainWindow::Closed | MainWindow::Opening(_) => false,
    }
}

fn activate_alert(tag: &str, cx: &mut App) {
    let session = cx.global::<Background>().session.read(cx);
    let Some((login, message)) = alerts::target(tag, session.active_account_id()) else {
        return;
    };
    if session.room(login).is_none() {
        return;
    }
    let (login, message) = (login.to_owned(), message.map(str::to_owned));
    with_workspace(
        move |workspace, window, cx| {
            window.activate_window();
            workspace.open_notification(&login, message.as_deref(), window, cx);
        },
        cx,
    );
}

fn deliver_alert(session: &Entity<Session>, alert: &Alert, cx: &mut App) {
    let active = is_active(cx);
    let state = session.read(cx);
    let config = &state.config().highlights;
    let (desktop, sound) = alert.delivery(config, active);
    if sound {
        drop(alerts::play(alert.kind, config));
    }
    if !desktop {
        return;
    }
    let owner = state.active_account_id().unwrap_or_default().to_owned();
    let notification = alert.notification(&owner);
    let cached = state.profile_image_url(&alert.sender).map(str::to_owned);
    let lookup = cached
        .is_none()
        .then(|| session.update(cx, |session, cx| session.fetch_user(&alert.sender, cx)));
    let deadline = cx.background_executor().timer(AVATAR_TIMEOUT);
    let session = session.clone();
    cx.spawn(async move |cx| {
        let load = async move {
            let url = match cached {
                Some(url) => url,
                None => lookup?.await?.profile_image_url.clone(),
            };
            if url.is_empty() {
                return None;
            }
            crate::runtime::spawn(async move { crate::images::notification_icon(&url).await })
                .await
                .ok()?
                .ok()
        };
        let icon = match futures::future::select(Box::pin(load), deadline).await {
            futures::future::Either::Left((result, _)) => result,
            futures::future::Either::Right(_) => None,
        };
        if let Err(error) = alerts::desktop::authorize().await {
            tracing::warn!(%error, "desktop notifications are unavailable");
            return;
        }
        let allowed = |cx: &App| {
            let session = session.read(cx);
            session.active_account_id().unwrap_or_default() == owner
                && !session.config().highlights.do_not_disturb_enabled
        };
        if !cx.update(|cx| allowed(cx)) {
            return;
        }
        if let Some(path) = icon {
            let (clicked, response) = async_channel::bounded(1);
            let native = notification.clone();
            let result = crate::runtime::spawn(async move {
                alerts::desktop::show(&native, &path, clicked).await
            })
            .await;
            if matches!(result, Ok(Ok(()))) {
                if response.recv().await.is_ok() {
                    cx.update(|cx| activate_alert(&notification.tag, cx));
                }
                return;
            }
            tracing::debug!(?result, "Could not show notification with profile image");
        }
        cx.update(|cx| {
            if allowed(cx) {
                cx.show_system_notification(notification);
            }
        });
    })
    .detach();
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::{SystemNotificationResponse, TestAppContext, VisualTestContext};
    use peepochat_config::HighlightPingRule;

    use super::*;
    use crate::windows::tests::{click, push_chat, workspace};

    pub(crate) fn close_to_tray(cx: &mut TestAppContext) {
        cx.update(|cx| UiPrefs::update(cx, |state| state.close_to_tray = true));
        cx.update(|cx| Tray::set_available(true, cx));
    }

    fn notify_on_hello(session: &Entity<Session>, cx: &mut TestAppContext) {
        cx.update(|cx| {
            session.update(cx, |session, cx| {
                session.update_config(cx, |config| {
                    let mut config = config.clone();
                    config.highlights.ping_push_notifications_enabled = true;
                    config.highlights.pings.push(HighlightPingRule {
                        id: "test".into(),
                        pattern: "hello".into(),
                        enabled: true,
                        notify: true,
                    });
                    config
                })
            });
        });
    }

    #[gpui_kit::test]
    fn closing_to_the_tray_keeps_pings_coming_until_the_window_returns(cx: &mut TestAppContext) {
        let (_dir, main, _, session) = workspace(cx);
        close_to_tray(cx);
        notify_on_hello(&session, cx);
        cx.run_until_parked();
        let mut view = VisualTestContext::from_window(main, cx);
        click(&mut view, "notifications");
        view.run_until_parked();
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        push_chat(&session, "channel", 0..2, cx);
        cx.executor().advance_clock(AVATAR_TIMEOUT);
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(Tray::unread(cx), Some(2)));
        let notifications = cx.shown_system_notifications();
        assert_eq!(notifications.len(), 2);

        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: notifications[1].tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            assert_eq!(Tray::unread(cx), Some(0));
            let MainWindow::Open(_, workspace) = &cx.global::<Background>().main else {
                panic!("the main window should be open")
            };
            let pane = workspace
                .upgrade()
                .and_then(|workspace| workspace.read(cx).pane_for("channel"))
                .unwrap();
            assert_eq!(
                pane.read(cx).jump_position().map(|(id, _)| id),
                Some("channel-1")
            );
        });

        cx.update(|cx| {
            show(cx);
            UiPrefs::update(cx, |state| state.close_to_tray = false);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!stays_open(cx));
            assert_eq!(Tray::unread(cx), None);
        });
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn opening_from_a_notification_leaves_other_channels_unread(cx: &mut TestAppContext) {
        let (_dir, main, view, session) = workspace(cx);
        close_to_tray(cx);
        notify_on_hello(&session, cx);
        cx.run_until_parked();
        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        push_chat(&session, "channel", 0..1, cx);
        push_chat(&session, "other", 0..1, cx);
        cx.executor().advance_clock(AVATAR_TIMEOUT);
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(Tray::unread(cx), Some(2)));
        let tag = cx
            .shown_system_notifications()
            .into_iter()
            .map(|notification| notification.tag)
            .find(|tag| tag.contains("other"))
            .unwrap();
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag,
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            assert_eq!(Tray::unread(cx), Some(1));
            let center = &session.read(cx).pings;
            assert_eq!(center.history.unread.get("channel"), Some(&1));
        });
    }

    #[gpui_kit::test]
    fn closing_takes_other_windows_along_and_showing_twice_opens_one(cx: &mut TestAppContext) {
        let (_dir, main, view, _) = workspace(cx);
        close_to_tray(cx);
        main.update(cx, |_, window, cx| {
            view.update(cx, |workspace, cx| workspace.open_settings(window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        drop(view);
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        cx.update(|cx| {
            show(cx);
            show(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }
}
