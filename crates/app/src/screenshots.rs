use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    AnyWindowHandle, AppContext, Entity, ExternalPaths, FileDropEvent, HeadlessAppContext,
    Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, point, px, size,
};
use peepochat_config::{AppConfig, TwitchChannel, create_chat_split, normalize_config};
use peepochat_irc::recent::parse_recent_chat_messages;
use peepochat_model::ChatEvent;

use crate::assets::AppAssets;
use crate::chat::composer::ComposerEvent;
use crate::chat::emote_card::{EmoteMenu, Target};
use crate::chat::row::UserTarget;
use crate::chat::user_card::UserCard;
use crate::session::Session;
use crate::settings::{Settings, SettingsPage};
use crate::shell::Workspace;
use crate::theme::{ColorScheme, ThemeChoice, ThemeLibrary, ThemeMode, apply_theme, sync_theme};
use crate::tray::Tray;
use crate::ui_state::{UiPrefs, UiStateStore};
use crate::uploads::UploaderSettings;
use crate::{images, runtime};

fn fixture_config() -> AppConfig {
    let mut config = AppConfig::default();
    for login in ["forsen", "lirik", "xqc", "pokimane"] {
        config.twitch.channels.push(TwitchChannel {
            login: login.to_owned(),
            display_name: None,
            profile_image_url: None,
            unread_indicator_enabled: None,
            live_notifications_enabled: None,
        });
    }
    let split = create_chat_split(&["forsen", "lirik", "xqc"], None);
    config.layout.active_split_id = Some(split.id.clone());
    config.layout.splits.push(split);
    config.twitch.active_channel_login = "pokimane".to_owned();
    config.chat.chat_modes_visibility = peepochat_config::ChatModesVisibility::Always;
    normalize_config(config)
}

fn fixture_lines(channel: &str) -> Vec<String> {
    let now = chrono::Utc::now().timestamp_millis();
    let chatters = [
        (
            "alice",
            "Alice",
            "#FF4500",
            "moderator/1",
            "hello everyone, how's the stream going today?",
            "",
        ),
        (
            "bob_the_builder",
            "bob_the_builder",
            "#1E90FF",
            "subscriber/12",
            "LUL that was amazing",
            "",
        ),
        (
            "carol",
            "Carol",
            "#9ACD32",
            "",
            "can someone link the schedule? I missed the announcement earlier",
            "",
        ),
        (
            "dave",
            "Dave",
            "#DAA520",
            "vip/1",
            "@Alice it's going great so far",
            "reply-parent-display-name=Alice;reply-parent-msg-body=hello\\severyone,\\show's\\sthe\\sstream\\sgoing\\stoday?;reply-parent-msg-id=fixture-{channel}-0;reply-parent-user-id=100;reply-parent-user-login=alice;reply-thread-parent-msg-id=fixture-{channel}-0;reply-thread-parent-user-login=alice;",
        ),
        (
            "eve",
            "Eve",
            "#8A2BE2",
            "subscriber/3",
            "this chat is moving fast today",
            "",
        ),
        (
            "frank",
            "Frank",
            "#2E8B57",
            "",
            "first time catching this live, hi chat",
            "",
        ),
    ];
    chatters
        .iter()
        .enumerate()
        .map(|(index, (login, display, color, badges, text, reply))| {
            let reply = reply.replace("{channel}", channel);
            let role = match *badges {
                "moderator/1" => "mod=1;",
                "vip/1" => "vip=1;",
                _ => "",
            };
            format!(
                "@badge-info=;badges={badges};{role}color={color};display-name={display};emotes={emotes};id=fixture-{channel}-{index};{reply}room-id=1;tmi-sent-ts={ts};user-id={uid} :{login}!{login}@{login}.tmi.twitch.tv PRIVMSG #{channel} :{text}",
                ts = now - (chatters.len() - index) as i64 * 4000,
                uid = 100 + index,
                emotes = if text.starts_with("LUL ") {
                    "425618:0-2"
                } else {
                    ""
                },
            )
        })
        .collect()
}

fn user_card_lines() -> Vec<String> {
    let texts = [
        ("", "first message of the day"),
        ("emotes=425618:0-2;", "LUL that was amazing"),
        ("", "schedule is at https://www.twitch.tv/lirik/schedule"),
        (
            "reply-parent-display-name=Alice;reply-parent-msg-body=hello\\severyone;reply-parent-msg-id=fixture-lirik-0;reply-parent-user-id=100;reply-parent-user-login=alice;",
            "@Alice hey, it's going great so far. This one is long enough to wrap onto a second line in the card.",
        ),
        ("", "@Dave are you playing later?"),
        ("emotes=425618:0-2,4-6;", "LUL LUL"),
    ];
    let now = chrono::Utc::now().timestamp_millis();
    texts
        .iter()
        .enumerate()
        .map(|(index, (tags, text))| {
            format!(
                "@badges=moderator/1,subscriber/12;mod=1;color=#FF69B4;display-name=rcwlol;id=card-{index};{tags}room-id=1;tmi-sent-ts={now};user-id=194814599 :rcwlol!rcwlol@rcwlol.tmi.twitch.tv PRIVMSG #lirik :{text}"
            )
        })
        .collect()
}

const PLAYER_MUTE: Point<Pixels> = point(px(130.), px(606.));

fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
    let _ = cx.update_window(window, |_, window, _| window.refresh());
    cx.run_until_parked();
}

fn dispatch(cx: &mut HeadlessAppContext, window: AnyWindowHandle, input: PlatformInput) {
    let _ = cx.update_window(window, |_, window, cx| {
        window.dispatch_event(input, cx);
    });
    cx.run_until_parked();
}

fn hover(cx: &mut HeadlessAppContext, window: AnyWindowHandle, position: Point<Pixels>) {
    dispatch(
        cx,
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
    );
}

fn unhover(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    dispatch(
        cx,
        window,
        PlatformInput::MouseExited(MouseExitEvent {
            position: point(px(0.), px(0.)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
    );
}

fn tooltip_shown(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| {
        crate::ui::tooltip::is_tooltip_shown(window, cx)
    })
    .unwrap_or(false)
}

fn hover_first_tooltip(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    xs: std::ops::Range<i32>,
    ys: std::ops::Range<i32>,
) -> bool {
    for y in ys.step_by(4) {
        for x in xs.clone().step_by(4) {
            hover(cx, window, point(px(x as f32), px(y as f32)));
            if tooltip_shown(cx, window) {
                return true;
            }
        }
    }
    false
}

fn capture(cx: &mut HeadlessAppContext, window: AnyWindowHandle, dir: &Path, name: &str) {
    settle(cx, window);
    let image = cx.capture_screenshot(window).expect("capture screenshot");
    image
        .save(dir.join(format!("{name}.png")))
        .expect("save screenshot");
}

struct Fixture {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    session: Entity<Session>,
    output: PathBuf,
    _state_dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let output =
        PathBuf::from(std::env::var("PEEPOCHAT_SCREENSHOT_DIR").expect("PEEPOCHAT_SCREENSHOT_DIR"));
    std::fs::create_dir_all(&output).expect("output dir");
    let state_dir = tempfile::tempdir().expect("state dir");
    runtime::init().expect("runtime");

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(AppAssets), || {
        gpui_kit::platform::current_headless_renderer()
    });
    cx.allow_parking();

    let state_path = state_dir.path().to_path_buf();
    let session: Entity<Session> = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.text_system()
            .add_fonts(AppAssets::fonts())
            .expect("fonts");
        UiPrefs::init(UiStateStore::new(state_path.clone()), cx);
        UiPrefs::update(cx, |state| state.theme_mode = ThemeMode::Dark);
        apply_theme(
            ThemeMode::Dark,
            ColorScheme::Gray,
            cx.window_appearance(),
            cx,
        );
        images::ImageStore::init(cx);
        let session = Session::init_in(state_path, cx);
        session.update(cx, |session, cx| {
            session.replace_config(fixture_config(), cx)
        });
        session
    });

    let mut workspace = None;
    let handle = cx
        .open_window(
            size(gpui_kit::px(1280.), gpui_kit::px(800.)),
            |window, cx| {
                let view = cx.new(|cx| Workspace::new(session.clone(), true, window, cx));
                workspace = Some(view.clone());
                cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
            },
        )
        .expect("open window");
    let window: AnyWindowHandle = handle.into();
    let workspace = workspace.expect("workspace");

    cx.update(|cx| {
        session.update(cx, |session, cx| {
            let now = chrono::Utc::now();
            let mut events = Vec::new();
            for channel in ["forsen", "lirik", "xqc"] {
                for message in parse_recent_chat_messages(&fixture_lines(channel), now) {
                    events.push(ChatEvent::Message(Box::new(message)));
                }
            }
            session.handle_read_events(events, cx);
        })
    });
    Fixture {
        cx,
        window,
        workspace,
        session,
        output,
        _state_dir: state_dir,
    }
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_upload_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session,
        output,
        _state_dir,
    } = fixture();
    let files = tempfile::tempdir().expect("attachment dir");
    let photo = files.path().join("stream highlight.png");
    image::RgbImage::from_fn(640, 360, |x, y| {
        image::Rgb([(x / 3) as u8, (y / 2) as u8, 180])
    })
    .save(&photo)
    .expect("save attachment");
    let video = files
        .path()
        .join("a-very-long-file-name-for-a-clip-from-last-night.mp4");
    std::fs::write(&video, vec![0; 24 * 1024 * 1024]).expect("save attachment");
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("upload server");
    let request_url = format!("http://{}/", server.local_addr().expect("server address"));

    let _ = cx.update_window(window, |_, window, cx| {
        UiPrefs::update(cx, |state| {
            state.theme_mode = ThemeMode::Dark;
            state.file_uploader = UploaderSettings {
                enabled: true,
                request_url,
                form_field: "file".into(),
                ..Default::default()
            };
        });
        apply_theme(ThemeMode::Dark, ColorScheme::Gray, window.appearance(), cx);
        session.update(cx, |session, cx| session.mock_connection(cx));
    });
    let composer = cx.update(|cx| {
        let pane = workspace.read(cx).pane_for("forsen").expect("chat pane");
        pane.read(cx).composer().clone()
    });
    let _ = cx.update_window(window, |_, window, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_draft("look at this", window, cx);
            composer.attach_paths(&[video, photo], window, cx);
        });
    });
    std::thread::sleep(Duration::from_millis(500));
    capture(&mut cx, window, &output, "attachments-dark");
    if hover_first_tooltip(&mut cx, window, 120..200, 768..784) {
        capture(&mut cx, window, &output, "attachment-tooltip-dark");
    }
    unhover(&mut cx, window);
    let position = point(px(250.), px(300.));
    dispatch(
        &mut cx,
        window,
        PlatformInput::FileDrop(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(vec![files.path().join("stream highlight.png")].into()),
        }),
    );
    dispatch(
        &mut cx,
        window,
        PlatformInput::FileDrop(FileDropEvent::Pending { position }),
    );
    capture(&mut cx, window, &output, "attachment-drop-dark");
    dispatch(
        &mut cx,
        window,
        PlatformInput::FileDrop(FileDropEvent::Exited),
    );

    let _ = cx.update_window(window, |_, window, cx| {
        composer.update(cx, |composer, cx| composer.upload_draft(window, cx));
    });
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    capture(&mut cx, window, &output, "upload-dark");
    let cancel = cx
        .update_window(window, |_, window, _| {
            gpui_kit::base::test_support::find(window, &[], &"composer-upload-cancel".into())
                .expect("cancel button")
                .bounds()
                .center()
        })
        .expect("find cancel button");
    hover(&mut cx, window, cancel);
    capture(&mut cx, window, &output, "upload-cancel-hover-dark");
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_spellcheck_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session,
        output,
        _state_dir,
    } = fixture();
    let composer = cx.update(|cx| {
        UiPrefs::update(cx, |state| {
            state.spellcheck.enabled = true;
            state.spellcheck.words = ["zorp", "blarfo", "Kebabington"].map(str::to_owned).into();
        });
        let root = _state_dir.path().join("dictionaries");
        crate::spellcheck::fixtures::install(&root, "en", crate::spellcheck::fixtures::ENGLISH);
        crate::spellcheck::init(root, cx);
        session.update(cx, |session, cx| session.mock_connection(cx));
        let pane = workspace.read(cx).pane_for("lirik").expect("chat pane");
        pane.read(cx).composer().clone()
    });
    cx.run_until_parked();
    let _ = cx.update_window(window, |_, window, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_draft("definately a zorp @Alice idk", window, cx)
        });
    });
    settle(&mut cx, window);
    capture(&mut cx, window, &output, "spellcheck-underline-dark");
    let position = cx.update(|cx| composer.read(cx).input_position(cx));
    dispatch(
        &mut cx,
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Right,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
    );
    dispatch(
        &mut cx,
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Right,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
    );
    capture(&mut cx, window, &output, "spellcheck-menu-dark");

    let _ = cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_settings_page(crate::settings::SettingsPage::System, window, cx)
        });
    });
    cx.run_until_parked();
    let settings = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("settings window");
    capture(&mut cx, settings, &output, "spellcheck-settings-dark");
}

fn click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &'static str) {
    let position = cx
        .update_window(window, |_, window, _| {
            gpui_kit::base::test_support::find(window, &[], &id.into())
                .expect("click target")
                .bounds()
                .center()
        })
        .expect("window");
    dispatch(
        cx,
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
    );
    dispatch(
        cx,
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
    );
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_license_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session: _session,
        output,
        _state_dir,
    } = fixture();
    cx.update_window(window, |_, window, cx| {
        cx.set_global(crate::updates::Status::Current(chrono::Local::now()));
        workspace.update(cx, |workspace, cx| workspace.open_about(window, cx));
    })
    .expect("open About");
    cx.run_until_parked();
    let about = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("About window");
    dispatch(
        &mut cx,
        about,
        PlatformInput::Scroll(gpui_kit::ScrollEvent {
            position: point(px(100.), px(100.)),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-1200.))),
            ..Default::default()
        }),
    );
    capture(&mut cx, about, &output, "about-footer-dark");
    click(&mut cx, about, "Open source licenses");
    capture(&mut cx, about, &output, "licenses-dark");
    click(&mut cx, about, "license-6");
    capture(&mut cx, about, &output, "license-text-dark");
    click(&mut cx, about, "about-back");
    click(&mut cx, about, "license-2");
    capture(&mut cx, about, &output, "license-font-dark");
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session,
        output,
        _state_dir,
    } = fixture();
    capture(&mut cx, window, &output, "workspace-dark");
    cx.update_window(window, |_, window, cx| {
        cx.set_global(crate::updates::Status::Current(chrono::Local::now()));
        workspace.update(cx, |workspace, cx| workspace.open_about(window, cx));
    })
    .expect("open About");
    cx.run_until_parked();
    let about = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("About window");
    capture(&mut cx, about, &output, "about-dark");
    dispatch(
        &mut cx,
        about,
        PlatformInput::Scroll(gpui_kit::ScrollEvent {
            position: point(px(100.), px(100.)),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-1200.))),
            ..Default::default()
        }),
    );
    capture(&mut cx, about, &output, "about-credits-dark");
    cx.update_window(about, |_, window, _| window.remove_window())
        .expect("close About");
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_search(Some("in:* ".into()), window, cx)
        });
    })
    .expect("open search");
    cx.run_until_parked();
    let search = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("search window");
    hover(&mut cx, search, point(px(180.), px(158.)));
    capture(&mut cx, search, &output, "search-dark");
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_search(Some("in:* !from:rcwlol !in:".into()), window, cx)
        });
    })
    .expect("show search suggestions");
    cx.run_until_parked();
    hover(&mut cx, search, point(px(10.), px(16.)));
    capture(&mut cx, search, &output, "search-suggestions-dark");
    cx.update_window(search, |_, window, _| window.remove_window())
        .expect("close search");
    cx.update_window(window, |_, window, cx| {
        let pane = workspace.read(cx).pane_for("lirik").expect("chat pane");
        pane.update(cx, |pane, cx| pane.open_chatters(window, cx));
    })
    .expect("open chatters");
    cx.run_until_parked();
    let chatters = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("chatters window");
    capture(&mut cx, chatters, &output, "chatters-dark");
    cx.update_window(chatters, |_, window, _| window.remove_window())
        .expect("close chatters");
    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.update_config(cx, |current| {
                let mut config = current.clone();
                config
                    .highlights
                    .pings
                    .push(peepochat_config::HighlightPingRule {
                        id: "fixture".into(),
                        pattern: "chat|schedule|hello|amazing".into(),
                        enabled: true,
                        notify: true,
                    });
                config
            });
            let messages =
                parse_recent_chat_messages(&fixture_lines("pokimane"), chrono::Utc::now());
            session.record_pings("pokimane", messages.iter(), false, |_, _| {});
            let mut config = fixture_config();
            config.highlights.live_push_notifications_enabled = true;
            session.replace_config(config, cx);
        });
        workspace.update(cx, |workspace, cx| {
            workspace.set_menu(Some(crate::shell::WorkspaceMenu::Notifications), cx)
        });
    });
    capture(&mut cx, window, &output, "notifications-dark");
    hover(&mut cx, window, point(px(1020.), px(200.)));
    capture(&mut cx, window, &output, "notifications-hover-dark");
    for id in ["select-delete", "select-pings"] {
        let position = cx
            .update_window(window, |_, window, _| {
                gpui_kit::base::test_support::find(window, &[], &id.into())
                    .unwrap()
                    .bounds()
                    .center()
            })
            .unwrap();
        hover(&mut cx, window, position);
        dispatch(
            &mut cx,
            window,
            PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                position,
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        );
        dispatch(
            &mut cx,
            window,
            PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                position,
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        );
    }
    unhover(&mut cx, window);
    capture(&mut cx, window, &output, "notifications-selected-dark");
    unhover(&mut cx, window);
    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.replace_config(fixture_config(), cx)
        })
    });
    cx.update(|cx| {
        let center = &session.read(cx).pings;
        center.edit(crate::session::pings::Action::Delete(
            false,
            crate::session::pings::Selection::all(&center.history),
        ))
    });

    cx.update(|cx| {
        workspace.update(cx, |workspace, cx| {
            cx.set_global(crate::updates::available_fixture());
            workspace.set_menu(Some(crate::shell::WorkspaceMenu::App), cx)
        });
    });
    capture(&mut cx, window, &output, "app-menu-dark");
    cx.update(|cx| cx.set_global(crate::updates::Status::Idle));

    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.mock_saved_accounts(&["rcwlol", "mysuperdupercoolchatbotaccount", "modalt"], cx)
        });
        workspace.update(cx, |workspace, cx| {
            workspace.set_menu(Some(crate::shell::WorkspaceMenu::Account), cx)
        });
    });
    capture(&mut cx, window, &output, "account-menu-dark");
    cx.update(|cx| {
        workspace.update(cx, |workspace, cx| workspace.close_menu(cx));
    });

    cx.update(|cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.close_menu(cx);
            workspace.update_config(cx, |config| {
                peepochat_config::ops::set_active_channel(config, "pokimane")
            });
        });
        session.update(cx, |session, cx| {
            let now = chrono::Utc::now();
            let mut events: Vec<ChatEvent> =
                parse_recent_chat_messages(&fixture_lines("pokimane"), now)
                    .into_iter()
                    .map(|message| ChatEvent::Message(Box::new(message)))
                    .collect();
            events.push(ChatEvent::RoomState(peepochat_model::RoomStateUpdate {
                channel: "pokimane".to_owned(),
                room_id: Some("44445592".to_owned()),
                modes: peepochat_model::ChatModesPatch {
                    emote_only: Some(false),
                    subscribers_only: Some(false),
                    followers_only: Some(true),
                    followers_only_minutes: Some(0),
                    slow_mode: Some(false),
                    slow_mode_seconds: Some(0),
                    unique_mode: Some(false),
                },
                is_complete: true,
            }));
            session.handle_read_events(events, cx);
        });
    });
    cx.update(|cx| {
        let room = session.read(cx).room("pokimane").expect("pokimane room");
        room.update(cx, |room, cx| {
            let samples: Vec<peepochat_model::ChatMessage> = room
                .timeline
                .items()
                .iter()
                .rev()
                .filter_map(|item| item.as_chat().map(|message| (**message).clone()))
                .take(3)
                .collect();
            let now = chrono::Utc::now();
            for (index, status) in [
                peepochat_model::AutomodHeldStatus::Pending,
                peepochat_model::AutomodHeldStatus::Approved,
            ]
            .into_iter()
            .enumerate()
            {
                let mut message = samples[index].clone();
                message.id = format!("fixture-held-{index}");
                room.timeline
                    .upsert_automod(peepochat_model::AutomodHeldMessage {
                        id: peepochat_model::automod_held_timeline_id("pokimane", &message.id),
                        message,
                        held_at: now,
                        status,
                    });
            }
            let mut message = samples[2].clone();
            message.id = "fixture-suspicious".to_owned();
            room.timeline
                .upsert_suspicious(peepochat_model::SuspiciousUserMessage {
                    message,
                    status: peepochat_model::SuspiciousUserStatus::Restricted,
                });
            cx.notify();
        });
    });
    capture(&mut cx, window, &output, "single-channel-dark");
    settle(&mut cx, window);
    if hover_first_tooltip(&mut cx, window, 150..400, 60..700) {
        capture(&mut cx, window, &output, "emote-tooltip-dark");
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                state.emote_tooltip_preview = true;
                state.emote_tooltip_details = true;
            })
        });
        capture(&mut cx, window, &output, "emote-tooltip-expanded-dark");
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                state.emote_tooltip_preview = false;
                state.emote_tooltip_details = false;
            })
        });
    }
    unhover(&mut cx, window);
    for (name, y) in [
        ("sidebar-tooltip-1-dark", 70.),
        ("sidebar-tooltip-2-dark", 126.),
    ] {
        hover(&mut cx, window, point(px(35.), px(y)));
        capture(&mut cx, window, &output, name);
        unhover(&mut cx, window);
    }
    cx.update(|cx| {
        if let Some(pane) = workspace.read(cx).pane_for("pokimane") {
            let modes = pane.read(cx).modes().clone();
            modes.update(cx, |modes, cx| modes.toggle(cx));
        }
    });
    capture(&mut cx, window, &output, "chat-modes-dark");
    cx.update(|cx| {
        if let Some(pane) = workspace.read(cx).pane_for("pokimane") {
            let modes = pane.read(cx).modes().clone();
            modes.update(cx, |modes, cx| modes.toggle(cx));
        }
    });
    cx.update(|cx| {
        if let Some(pane) = workspace.read(cx).pane_for("pokimane") {
            let composer = pane.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.set_banner_hovered(true, cx));
        }
    });
    capture(&mut cx, window, &output, "banner-hover-dark");
    cx.update(|cx| {
        if let Some(pane) = workspace.read(cx).pane_for("pokimane") {
            let composer = pane.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.set_banner_hovered(false, cx));
        }
    });

    cx.update(|cx| {
        let split = session.read(cx).config().layout.splits[0].id.clone();
        workspace.update(cx, |workspace, cx| {
            workspace.update_config(cx, |config| {
                peepochat_config::ops::select_split(config, &split)
            });
        });
    });

    let _ = cx.update_window(window, |_, window, cx| {
        if let Some(pane) = workspace.read(cx).pane_for("lirik") {
            let composer = pane.read(cx).composer().clone();
            composer.update(cx, |composer, cx| {
                composer.set_reply(
                    Some(peepochat_model::ChatReply {
                        parent_message_id: "fixture-lirik-3".to_owned(),
                        thread_root_message_id: "fixture-lirik-0".to_owned(),
                        parent_display_name: "Dave".to_owned(),
                        parent_user_name: "dave".to_owned(),
                        parent_body: "@Alice it's going great so far".to_owned(),
                        parent_color: Some("#DAA520".to_owned()),
                    }),
                    window,
                    cx,
                )
            });
        }
        if let Some(pane) = workspace.read(cx).pane_for("xqc") {
            let composer = pane.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.set_draft("/ba", window, cx));
        }
        if let Some(pane) = workspace.read(cx).pane_for("forsen") {
            let composer = pane.read(cx).composer().clone();
            composer.update(cx, |composer, cx| {
                composer.set_draft("/timeout someone", window, cx)
            });
        }
    });
    capture(&mut cx, window, &output, "composer-dark");
    let _ = cx.update_window(window, |_, window, cx| {
        for (login, draft) in [("forsen", "hey @"), ("lirik", "@ca"), ("xqc", "nice :LU")] {
            if let Some(pane) = workspace.read(cx).pane_for(login) {
                let composer = pane.read(cx).composer().clone();
                composer.update(cx, |composer, cx| composer.set_draft(draft, window, cx));
            }
        }
    });
    capture(&mut cx, window, &output, "composer-suggestions-dark");
    let _ = cx.update_window(window, |_, window, cx| {
        for login in ["lirik", "xqc", "forsen"] {
            if let Some(pane) = workspace.read(cx).pane_for(login) {
                let composer = pane.read(cx).composer().clone();
                composer.update(cx, |composer, cx| {
                    composer.replace_reply(None, cx);
                    composer.set_draft("", window, cx);
                });
            }
        }
    });

    let _ = cx.update_window(window, |_, window, cx| {
        if let Some(pane) = workspace.read(cx).pane_for("lirik") {
            pane.update(cx, |pane, cx| pane.toggle_emote_picker(window, cx));
        }
    });
    capture(&mut cx, window, &output, "emote-picker-dark");
    let _ = cx.update_window(window, |_, window, cx| {
        if let Some(pane) = workspace.read(cx).pane_for("lirik") {
            pane.update(cx, |pane, cx| pane.toggle_emote_picker(window, cx));
        }
    });

    cx.update(|cx| {
        let events = parse_recent_chat_messages(&user_card_lines(), chrono::Utc::now())
            .into_iter()
            .map(|message| ChatEvent::Message(Box::new(message)))
            .collect();
        session.update(cx, |session, cx| session.handle_read_events(events, cx));
        let pane = workspace.read(cx).pane_for("lirik").expect("chat pane");
        let composer = pane.read(cx).composer().clone();
        composer.update(cx, |_, cx| {
            cx.emit(ComposerEvent::OpenUserCard(UserTarget {
                user_id: Some("194814599".into()),
                login: "rcwlol".into(),
                display_name: "rcwlol".into(),
            }));
        });
    });
    cx.run_until_parked();
    let card = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("user card window");
    capture(&mut cx, card, &output, "user-card-dark");
    cx.update_window(card, |_, window, cx| {
        let view = gpui_kit::base::Root::read(window, cx)
            .view()
            .clone()
            .downcast::<UserCard>()
            .expect("user card view");
        session.update(cx, |session, cx| session.mock_broadcaster("lirik", cx));
        view.update(cx, UserCard::toggle_pin);
    })
    .expect("pin user card");
    hover(&mut cx, card, point(px(68.), px(205.)));
    capture(&mut cx, card, &output, "user-card-pinned-dark");
    hover(&mut cx, card, point(px(210.), px(560.)));
    capture(&mut cx, card, &output, "user-card-message-hover-dark");
    hover(&mut cx, card, point(px(35.), px(601.)));
    capture(&mut cx, card, &output, "user-card-timeout-hover-dark");
    hover(&mut cx, card, point(px(224.), px(638.)));
    capture(&mut cx, card, &output, "user-card-pardon-hover-dark");
    unhover(&mut cx, card);
    cx.update_window(card, |_, window, cx| {
        let view = gpui_kit::base::Root::read(window, cx)
            .view()
            .clone()
            .downcast::<UserCard>()
            .expect("user card view");
        view.update(cx, UserCard::toggle_menu);
    })
    .expect("toggle user menu");
    capture(&mut cx, card, &output, "user-card-actions-dark");
    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.replace_config(fixture_config(), cx)
        })
    });
    cx.update_window(card, |_, window, _| window.remove_window())
        .expect("close user card");

    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.mock_saved_accounts(&["rcwlol", "mysuperdupercoolchatbotaccount", "modalt"], cx)
        })
    });
    let _ = cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_settings(window, cx));
    });
    cx.run_until_parked();
    let settings = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("settings window");
    for (index, name) in [
        "accounts",
        "appearance",
        "chat",
        "users",
        "notifications",
        "system",
        "keybindings",
        "data",
        "link-previews",
        "file-uploader",
    ]
    .iter()
    .enumerate()
    {
        cx.update_window(settings, |_, window, cx| {
            let view = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<Settings>()
                .expect("settings view");
            view.update(cx, |view, cx| view.select_tab(index, cx));
        })
        .expect("select settings tab");
        capture(&mut cx, settings, &output, &format!("settings-{name}"));
        if *name == "system" {
            cx.update(|cx| {
                Tray::init(session.clone(), cx);
                UiPrefs::update(cx, |state| state.close_to_tray = true);
            });
            cx.update(|cx| Tray::set_available(false, cx));
            capture(&mut cx, settings, &output, "settings-system-no-tray");
            cx.update(|cx| Tray::set_available(true, cx));
            capture(&mut cx, settings, &output, "settings-system-tray");
        }
        if *name == "notifications" {
            let set_defaults = |cx: &mut HeadlessAppContext, enabled| {
                cx.update(|cx| {
                    session.update(cx, |session, cx| {
                        session.update_config(cx, |current| {
                            let mut config = current.clone();
                            config.highlights.use_default_sounds = enabled;
                            config
                        })
                    })
                });
            };
            set_defaults(&mut cx, false);
            capture(&mut cx, settings, &output, "settings-custom-sounds");
            set_defaults(&mut cx, true);
        }
    }

    cx.update_window(settings, |_, window, _| window.remove_window())
        .expect("close settings");
    let _ = cx.update_window(window, |_, window, cx| {
        UiPrefs::update(cx, |state| state.theme_mode = ThemeMode::Light);
        apply_theme(ThemeMode::Light, ColorScheme::Gray, window.appearance(), cx);
    });
    capture(&mut cx, window, &output, "workspace-light");

    let _ = cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_add_channel(window, cx));
    });
    cx.run_until_parked();
    let add_channel = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("add channel window");
    capture(&mut cx, add_channel, &output, "add-channel-light");
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_settings_menu_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session: _session,
        output,
        _state_dir,
    } = fixture();
    let _ = cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_settings(window, cx));
    });
    cx.run_until_parked();
    let settings = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("settings window");
    for (page, target, name) in [
        (SettingsPage::Accounts, None, "settings-accounts-dark"),
        (
            SettingsPage::Appearance,
            Some("settings-scale-link"),
            "settings-scale-unlinked-dark",
        ),
        (
            SettingsPage::Chat,
            Some("settings-gif-select"),
            "settings-gif-select-dark",
        ),
        (
            SettingsPage::Player,
            Some("settings-watch-multi"),
            "settings-player-mode-dark",
        ),
        (
            SettingsPage::Data,
            Some("settings-reset"),
            "settings-reset-dark",
        ),
    ] {
        cx.update_window(settings, |_, window, cx| {
            let view = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<Settings>()
                .expect("settings view");
            view.update(cx, |view, cx| view.show_page(page, window, cx));
        })
        .expect("show settings page");
        settle(&mut cx, settings);
        if let Some(target) = target {
            for _ in 0..20 {
                dispatch(
                    &mut cx,
                    settings,
                    PlatformInput::Scroll(gpui_kit::ScrollEvent {
                        position: point(px(500.), px(400.)),
                        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-40.))),
                        ..Default::default()
                    }),
                );
                let visible = cx
                    .update_window(settings, |_, window, _| {
                        let bottom = window.viewport_size().height - px(60.);
                        gpui_kit::base::test_support::find(window, &[], &target.into())
                            .is_some_and(|target| target.bounds().bottom() < bottom)
                    })
                    .expect("window");
                if visible {
                    break;
                }
            }
            click(&mut cx, settings, target);
        }
        capture(&mut cx, settings, &output, name);
    }
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_player_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session,
        output,
        _state_dir,
    } = fixture();
    cx.update(|cx| {
        UiPrefs::update(cx, |state| state.player.open_in_popout = false);
        session.update(cx, |session, cx| {
            session.cache_user(peepochat_model::TwitchUser {
                id: "1".into(),
                login: "forsen".into(),
                display_name: "Forsen".into(),
                profile_image_url: String::new(),
                offline_image_url: String::new(),
                description: "follow if you eat crayons. Business email: forsen@example.com".into(),
                created_at: None,
                broadcaster_type: "partner".into(),
            });
            let room = session.room("forsen").expect("room");
            room.update(cx, |room, cx| {
                room.stream = Some(peepochat_model::LiveStream {
                    user_id: "1".into(),
                    user_login: "forsen".into(),
                    user_name: "Forsen".into(),
                    title: "🎄 35% OFF SUBS 🎄 SUB BADGES ENABLED 🎄 12 Days - LAST DAY 🎄".into(),
                    game_name: "Just Chatting".into(),
                    viewer_count: 1_274,
                    started_at: chrono::Utc::now() - chrono::Duration::hours(46),
                    thumbnail_url: String::new(),
                });
                cx.notify();
            });
        })
    });
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_player("forsen", window, cx)
        });
    })
    .expect("open player");
    capture(&mut cx, window, &output, "player-dark");
    hover(&mut cx, window, PLAYER_MUTE);
    capture(&mut cx, window, &output, "player-volume-dark");
    unhover(&mut cx, window);
    let tile = cx.update(|cx| {
        workspace
            .read(cx)
            .player_tile("forsen")
            .expect("player tile")
    });
    cx.update(|cx| {
        tile.update(cx, |tile, cx| {
            tile.preview_state(peepochat_stream::StreamState::Offline, cx)
        })
    });
    capture(&mut cx, window, &output, "player-offline-dark");
    cx.update(|cx| {
        tile.update(cx, |tile, cx| {
            tile.preview_state(peepochat_stream::StreamState::Connecting, cx)
        })
    });
    let frame = image::RgbaImage::from_fn(1920, 1080, |x, y| {
        let edge = x < 12 || y < 12 || x >= 1908 || y >= 1068;
        image::Rgba(if edge {
            [64, 64, 230, 255]
        } else if (x / 120 + y / 120) % 2 == 0 {
            [120, 96, 72, 255]
        } else {
            [96, 76, 56, 255]
        })
    });
    cx.update(|cx| tile.update(cx, |tile, cx| tile.preview_frame(frame, cx)));
    cx.update(|cx| {
        UiPrefs::update(cx, |state| state.player.captions.enabled = true);
        tile.update(cx, |tile, cx| {
            tile.toggle_loudness_normalization(cx);
            tile.preview_caption(
                Some("AND THAT IS HOW YOU SAVE THE RUN\nCHAT, DID YOU SEE THAT?"),
                cx,
            )
        });
    });
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_player_chat("forsen", window, cx)
        });
    })
    .expect("hide chat");
    capture(&mut cx, window, &output, "player-captions-dark");
    cx.update(|cx| {
        UiPrefs::update(cx, |state| {
            state.player.captions.background = crate::player::prefs::CaptionBackground::Outline;
            state.player.captions.color = crate::player::prefs::CaptionColor::Yellow;
        });
        tile.update(cx, |tile, cx| tile.open_caption_menu(cx));
    });
    capture(&mut cx, window, &output, "player-captions-menu-dark");
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_player_chat("forsen", window, cx)
        });
    })
    .expect("show chat");
    cx.update_window(window, |_, _, cx| {
        workspace.update(cx, |workspace, cx| workspace.toggle_theater_mode(cx));
    })
    .expect("enter theater mode");
    capture(&mut cx, window, &output, "player-theater-dark");
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_player_fullscreen("forsen", window, cx)
        });
    })
    .expect("enter fullscreen");
    capture(&mut cx, window, &output, "player-fullscreen-dark");
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_add_channel_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        output,
        ..
    } = fixture();
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_add_channel(window, cx));
    })
    .expect("open add channel");
    cx.run_until_parked();
    let picker = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("add channel window");
    let press = |cx: &mut HeadlessAppContext, key: &'static str| {
        let keystroke = gpui_kit::Keystroke::parse(key)
            .expect("keystroke")
            .with_simulated_ime();
        let _ = cx.update_window(picker, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx)
        });
        cx.run_until_parked();
    };
    for key in ["l", "i", "r", "i"] {
        press(&mut cx, key);
    }
    press(&mut cx, "left");
    capture(&mut cx, picker, &output, "add-channel-actions");
    for (name, modifiers) in [
        ("watch", Modifiers::shift()),
        ("add", Modifiers::control()),
        ("add-and-watch", Modifiers::control_shift()),
    ] {
        dispatch(
            &mut cx,
            picker,
            PlatformInput::ModifiersChanged(gpui_kit::ModifiersChangedEvent {
                modifiers,
                capslock: Default::default(),
            }),
        );
        capture(&mut cx, picker, &output, &format!("add-channel-{name}"));
    }
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_custom_theme_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        output,
        ..
    } = fixture();
    let themes = tempfile::tempdir().expect("themes dir");
    for (file, source) in [
        (
            "square.toml",
            r##"
name = "Rosé square"
author = "rcw"
radius = 0
[fonts]
size = 14
ui = "No Such Font"
[palette]
rose = "#ebbcba"
[dark]
background = "#191724"
foreground = "#e0def4"
primary = "$rose"
[light]
background = "#faf4ed"
foreground = "#575279"
primary = "#d7827e"
"##,
        ),
        (
            "round.toml",
            "name = \"Round and green\"\nradius = 20\n[light]\nbackground = \"#e8f5e9\"\nforeground = \"#1b3a1e\"\nprimary = \"#2e7d32\"",
        ),
        ("broken.toml", "[dark]\nprimary = \"reddish\""),
    ] {
        std::fs::write(themes.path().join(file), source).expect("write theme");
    }
    cx.update(|cx| ThemeLibrary::open(themes.path().into(), cx));
    let _ = cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_settings(window, cx));
    });
    cx.run_until_parked();
    let settings = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("settings window");
    for (id, mode) in [("square", ThemeMode::Dark), ("round", ThemeMode::Light)] {
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                state.link_themes = false;
                state.theme_mode = mode;
                state.set_theme(mode == ThemeMode::Dark, ThemeChoice::Custom(id.into()));
            });
            sync_theme(cx.window_appearance(), cx);
        });
        capture(&mut cx, window, &output, &format!("theme-{id}-workspace"));
        capture(&mut cx, settings, &output, &format!("theme-{id}-settings"));
    }
    cx.update(|cx| {
        UiPrefs::update(cx, |state| {
            state.theme_mode = ThemeMode::Dark;
            state.set_theme(true, ThemeChoice::Custom("round".into()));
            state.set_theme(false, ThemeChoice::Custom("square".into()));
        });
        sync_theme(cx.window_appearance(), cx);
    });
    capture(&mut cx, settings, &output, "theme-fallback-settings");
    let swatch = cx
        .update_window(settings, |_, window, _| {
            gpui_kit::base::test_support::find(window, &[], &"theme-dark-Purple".into())
                .expect("theme swatch")
                .bounds()
                .center()
        })
        .expect("settings window");
    hover(&mut cx, settings, swatch);
    capture(&mut cx, settings, &output, "theme-hover-settings");
    click(&mut cx, settings, "settings-theme-link");
    capture(&mut cx, settings, &output, "theme-linked-settings");
}

#[test]
#[ignore = "renders screenshots; run with PEEPOCHAT_SCREENSHOT_DIR set"]
fn render_emote_card_screenshots() {
    let Fixture {
        mut cx,
        window,
        workspace,
        session,
        output,
        ..
    } = fixture();
    let emote = peepochat_model::Emote {
        id: "25".into(),
        code: "Kappa".into(),
        provider: peepochat_model::EmoteProvider::Twitch,
        image: peepochat_model::EmoteImage::single(
            "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/3.0",
        ),
        range: 0..5,
        cheermote: None,
        overlays: Vec::new(),
    };
    let menu = EmoteMenu {
        target: std::rc::Rc::new(Target::new(&emote, None)),
        position: point(px(200.), px(200.)),
    };
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |_, cx| menu.open(&session, window, cx));
    })
    .expect("open emote card");
    cx.run_until_parked();
    let card = cx
        .update(|cx| cx.windows().into_iter().find(|handle| *handle != window))
        .expect("emote card window");
    for preview in ["dark", "light"] {
        for scheme in [ColorScheme::Gray, ColorScheme::Purple, ColorScheme::Green] {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                cx.update(|cx| apply_theme(mode, scheme, cx.window_appearance(), cx));
                let name = format!("emote-card-{scheme:?}-{mode:?}-{preview}").to_lowercase();
                capture(&mut cx, card, &output, &name);
            }
        }
        click(&mut cx, card, "emote-theme");
        unhover(&mut cx, card);
    }
}
