use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Bounds, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, ImageSource, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement, Pixels, Point, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription, Task,
    Window, canvas, deferred, div, img, point, prelude::FluentBuilder, px, white,
};
use image::{Frame, RgbaImage};
use peepochat_media::{
    ByteStreamBridge, MpvPlayer, PlayerConfig as MpvConfig, PlayerStats, VideoSurface,
};
use peepochat_stream::{StreamConfig, StreamHandle, StreamSink, StreamState, StreamTelemetry};

use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::session::{NoticeLevel, Session};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::surface;
use crate::ui::layers;
use crate::ui::menu::{
    Dismissible, Menu, MenuEntry, MenuItem, TriggerBounds, capture_bounds, popup_at,
};
use crate::ui::slider::Slider;
use crate::ui::spinner::spinner;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

use super::prefs::load_web_auth_token;

const CONTROLS_HIDE_DELAY: Duration = Duration::from_millis(2500);
const TELEMETRY_POLL_INTERVAL: Duration = Duration::from_millis(250);
const CLIP_SECONDS: f64 = 30.0;

struct BridgeSink(ByteStreamBridge);

impl StreamSink for BridgeSink {
    fn push_bytes(&self, bytes: &[u8]) -> bool {
        self.0.push_bytes(bytes)
    }

    fn finish(&self) {
        self.0.finish();
    }
}

pub enum PlayerTileEvent {
    Close(String),
    Focus(String),
    Popout(String),
    MutedChanged(String, bool),
    Toast(NoticeLevel, String),
    HeaderPressed(String, Point<Pixels>),
    ToggleTheater,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileMenu {
    Settings,
    Quality,
}

pub struct PlayerTile {
    login: String,
    session: Entity<Session>,
    focus: FocusHandle,
    mpv: Option<MpvPlayer>,
    mpv_error: Option<String>,
    stream: Option<StreamHandle>,
    telemetry: StreamTelemetry,
    stats: PlayerStats,
    current_frame: Option<Arc<RenderImage>>,
    pending_frame: Option<Arc<RenderImage>>,
    last_frame_seq: u64,
    last_target_size: Rc<Cell<(u32, u32)>>,
    volume_slider: Entity<SliderState>,
    controls_visible: bool,
    last_pointer_activity: Instant,
    controls_hide_task: Option<Task<()>>,
    stats_visible: bool,
    show_header: bool,
    is_popout: bool,
    theater_mode: bool,
    visible: bool,
    auto_paused_hidden: bool,
    focused_tile: bool,
    muted: bool,
    quality_override: Option<String>,
    menu: Dismissible<TileMenu>,
    settings_trigger: TriggerBounds,
    _frame_task: Option<Task<()>>,
    _telemetry_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PlayerTileEvent> for PlayerTile {}

impl Focusable for PlayerTile {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for PlayerTile {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        if let Some(mpv) = self.mpv.take() {
            mpv.stop();
        }
    }
}

impl PlayerTile {
    pub fn new(
        login: String,
        session: Entity<Session>,
        initial_muted: bool,
        show_header: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = UiPrefs::state(cx).player.clone();
        let initial_volume = prefs.volume_for(&login);
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(initial_volume as f32)
        });

        let vol_sub = cx.subscribe(&volume_slider, |tile, _, event: &SliderEvent, cx| {
            let SliderEvent::Change(SliderValue::Single(value)) = event else {
                return;
            };
            tile.set_volume(f64::from(*value), cx);
        });

        let mut tile = Self {
            login,
            session,
            focus: cx.focus_handle(),
            mpv: None,
            mpv_error: None,
            stream: None,
            telemetry: StreamTelemetry::default(),
            stats: PlayerStats {
                muted: initial_muted,
                volume: initial_volume,
                speed: 1.0,
                core_idle: true,
                ..Default::default()
            },
            current_frame: None,
            pending_frame: None,
            last_frame_seq: 0,
            last_target_size: Rc::new(Cell::new((0, 0))),
            volume_slider,
            controls_visible: true,
            last_pointer_activity: Instant::now(),
            controls_hide_task: None,
            stats_visible: prefs.show_stats_overlay,
            show_header,
            is_popout: false,
            theater_mode: false,
            visible: true,
            auto_paused_hidden: false,
            focused_tile: true,
            muted: initial_muted,
            quality_override: None,
            menu: Dismissible::default(),
            settings_trigger: TriggerBounds::default(),
            _frame_task: None,
            _telemetry_task: None,
            _subscriptions: vec![vol_sub],
        };

        tile.start_playback(cx);
        tile
    }

    pub fn set_show_header(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_header != show {
            self.show_header = show;
            cx.notify();
        }
    }

    pub fn set_theater_mode(&mut self, theater: bool, cx: &mut Context<Self>) {
        if self.theater_mode != theater {
            self.theater_mode = theater;
            cx.notify();
        }
    }

    pub fn set_popout(&mut self, popout: bool, cx: &mut Context<Self>) {
        if self.is_popout != popout {
            self.is_popout = popout;
            cx.notify();
        }
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(ref mpv) = self.mpv {
            mpv.set_visible(visible);
        }
        cx.notify();
    }

    pub fn set_focused_tile(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.focused_tile == focused {
            return;
        }
        self.focused_tile = focused;
        if let Some(ref mpv) = self.mpv {
            mpv.set_max_fps(if focused { 60 } else { 30 });
        }
        if self.quality_override.is_none()
            && let Some(ref stream) = self.stream
        {
            let prefs = &UiPrefs::state(cx).player;
            let desired = if focused {
                prefs.preferred_quality.clone()
            } else {
                prefs
                    .unfocused_quality
                    .clone()
                    .filter(|q| !q.is_empty())
                    .unwrap_or_else(|| prefs.preferred_quality.clone())
            };
            stream.set_quality(desired);
        }
        cx.notify();
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.muted == muted {
            return;
        }
        self.muted = muted;
        self.stats.muted = muted;
        if let Some(ref mpv) = self.mpv {
            mpv.set_muted(muted);
        }
        cx.emit(PlayerTileEvent::MutedChanged(self.login.clone(), muted));
        cx.notify();
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_muted(&mut self, cx: &mut Context<Self>) {
        self.set_muted(!self.muted, cx);
    }

    pub fn set_hidden_pause(&mut self, should_pause: bool, cx: &mut Context<Self>) {
        if should_pause {
            if !self.stats.paused {
                self.auto_paused_hidden = true;
                self.stats.paused = true;
                if let Some(ref mpv) = self.mpv {
                    mpv.set_paused(true);
                }
                cx.notify();
            }
        } else if self.auto_paused_hidden {
            self.auto_paused_hidden = false;
            self.stats.paused = false;
            if let Some(ref mpv) = self.mpv {
                mpv.set_paused(false);
            }
            cx.notify();
        }
    }

    pub fn toggle_paused(&mut self, cx: &mut Context<Self>) {
        self.auto_paused_hidden = false;
        let next = !self.stats.paused;
        self.stats.paused = next;
        if let Some(ref mpv) = self.mpv {
            mpv.set_paused(next);
        }
        self.bump_controls(cx);
        cx.notify();
    }

    pub fn set_volume(&mut self, volume: f64, cx: &mut Context<Self>) {
        let clamped = volume.clamp(0.0, 100.0).round();
        self.stats.volume = clamped;
        if let Some(ref mpv) = self.mpv {
            mpv.set_volume(clamped);
            if clamped > 0.0 && self.muted {
                self.muted = false;
                self.stats.muted = false;
                mpv.set_muted(false);
                cx.emit(PlayerTileEvent::MutedChanged(self.login.clone(), false));
            }
        }
        let login = self.login.clone();
        UiPrefs::update(cx, |state| state.player.set_volume_for(&login, clamped));
        cx.notify();
    }

    pub fn adjust_volume(&mut self, delta: f64, window: &mut Window, cx: &mut Context<Self>) {
        let next = (self.stats.volume + delta).clamp(0.0, 100.0).round();
        self.volume_slider.update(cx, |slider, cx| {
            slider.set_value(SliderValue::Single(next as f32), window, cx);
        });
        self.set_volume(next, cx);
    }

    pub fn toggle_stats(&mut self, cx: &mut Context<Self>) {
        self.stats_visible = !self.stats_visible;
        let visible = self.stats_visible;
        UiPrefs::update(cx, |state| state.player.show_stats_overlay = visible);
        cx.notify();
    }

    pub fn toggle_low_latency(&mut self, cx: &mut Context<Self>) {
        let next = !UiPrefs::state(cx).player.low_latency;
        UiPrefs::update(cx, |state| state.player.low_latency = next);
        if let Some(ref mpv) = self.mpv {
            mpv.set_low_latency_catchup(next);
        }
        self.reload_stream(cx);
    }

    pub fn reload_stream(&mut self, cx: &mut Context<Self>) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        if let Some(ref mpv) = self.mpv {
            mpv.stop();
        }
        self.start_stream_feed(cx);
        cx.notify();
    }

    pub fn select_quality(&mut self, preference: String, cx: &mut Context<Self>) {
        if preference == "auto" {
            self.quality_override = None;
        } else {
            self.quality_override = Some(preference);
        }
        self.menu.close(cx);
        self.reload_stream(cx);
    }

    pub fn save_instant_clip(&mut self, cx: &mut Context<Self>) {
        let Some(ref stream) = self.stream else {
            cx.emit(PlayerTileEvent::Toast(
                NoticeLevel::Error,
                "Stream is not running.".into(),
            ));
            return;
        };
        let (bytes, is_fmp4) = stream.export_clip_bytes(CLIP_SECONDS);
        if bytes.is_empty() {
            cx.emit(PlayerTileEvent::Toast(
                NoticeLevel::Error,
                "Still buffering — try again in a few seconds.".into(),
            ));
            return;
        }
        let dir = dirs::video_dir()
            .or_else(dirs::download_dir)
            .unwrap_or_else(std::env::temp_dir)
            .join("Peepochat");
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let ext = if is_fmp4 { "mp4" } else { "ts" };
        let path: PathBuf = dir.join(format!("{}-{stamp}.{ext}", self.login));
        let path_display = path.display().to_string();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(&path, &bytes)?;
                    Ok::<usize, std::io::Error>(bytes.len())
                })
                .await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(written) => {
                    let mb = written as f64 / (1024.0 * 1024.0);
                    cx.emit(PlayerTileEvent::Toast(
                        NoticeLevel::Success,
                        format!("Saved {mb:.1} MB clip to {path_display}"),
                    ));
                }
                Err(err) => {
                    cx.emit(PlayerTileEvent::Toast(
                        NoticeLevel::Error,
                        format!("Could not save clip: {err}"),
                    ));
                }
            });
        })
        .detach();
    }

    pub fn apply_prefs(&mut self, cx: &mut Context<Self>) {
        let prefs = UiPrefs::state(cx).player.clone();
        if let Some(ref mpv) = self.mpv {
            mpv.set_low_latency_catchup(prefs.low_latency);
            mpv.set_loudness_normalization(prefs.loudness_normalization);
        }
        cx.notify();
    }

    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        if let Some(mpv) = self.mpv.take() {
            mpv.stop();
        }
        if let Some(img) = self.current_frame.take() {
            cx.drop_image(img, None);
        }
        if let Some(img) = self.pending_frame.take() {
            cx.drop_image(img, None);
        }
        self._frame_task = None;
        self._telemetry_task = None;
    }

    fn start_playback(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) {
            return;
        }
        let prefs = UiPrefs::state(cx).player.clone();
        let (frame_tx, frame_rx) = async_channel::bounded::<()>(1);
        let mpv_cfg = MpvConfig {
            initial_muted: self.muted,
            initial_volume: self.stats.volume,
            low_latency_catchup: prefs.low_latency,
            loudness_normalization: prefs.loudness_normalization,
            hardware_decoding: prefs.hardware_decoding,
            audio_enabled: true,
        };

        let on_frame = Arc::new(move || {
            let _ = frame_tx.try_send(());
        });

        match MpvPlayer::spawn(&self.login, mpv_cfg, Some(on_frame)) {
            Ok(mpv) => {
                mpv.set_visible(self.visible);
                let surface = mpv.surface();
                self.mpv = Some(mpv);
                self.mpv_error = None;

                self._frame_task = Some(cx.spawn(async move |this, cx| {
                    while frame_rx.recv().await.is_ok() {
                        let Some(frame) = surface.take_latest_frame() else {
                            continue;
                        };
                        let seq = frame.sequence;
                        let rendered = cx
                            .background_spawn(async move {
                                let rgba =
                                    RgbaImage::from_raw(frame.width, frame.height, frame.bgra)?;
                                Some(Arc::new(RenderImage::new(vec![Frame::new(rgba)])))
                            })
                            .await;
                        let Some(image) = rendered else {
                            continue;
                        };
                        let updated = this.update(cx, |tile, cx| {
                            if seq <= tile.last_frame_seq {
                                cx.drop_image(image, None);
                                return;
                            }
                            tile.last_frame_seq = seq;
                            if let Some(old) = tile.pending_frame.replace(image) {
                                cx.drop_image(old, None);
                            }
                            cx.notify();
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                }));

                self.start_stream_feed(cx);
                self.start_telemetry_poll(cx);
            }
            Err(err) => {
                self.mpv_error = Some(err.to_string());
                self.telemetry.state = StreamState::Error(err.to_string());
            }
        }
    }

    fn start_stream_feed(&mut self, cx: &mut Context<Self>) {
        let Some(ref mpv) = self.mpv else {
            return;
        };
        let prefs = UiPrefs::state(cx).player.clone();
        let preferred_quality = self.quality_override.clone().unwrap_or_else(|| {
            if self.focused_tile {
                prefs.preferred_quality.clone()
            } else {
                prefs
                    .unfocused_quality
                    .clone()
                    .filter(|q| !q.is_empty())
                    .unwrap_or_else(|| prefs.preferred_quality.clone())
            }
        });

        let bridge = ByteStreamBridge::new();
        mpv.load_stream(bridge.clone());

        let mut stream_cfg = StreamConfig::new(self.login.clone());
        stream_cfg.preferred_quality = preferred_quality;
        stream_cfg.low_latency = prefs.low_latency;
        stream_cfg.ad_filtering_enabled = prefs.ad_filtering_enabled;
        stream_cfg.proxy = prefs.proxy_config();
        stream_cfg.web_auth_token = load_web_auth_token();

        let sink = Arc::new(BridgeSink(bridge));
        match StreamHandle::spawn(&crate::runtime::handle(), stream_cfg, sink) {
            Ok(handle) => {
                self.telemetry = handle.telemetry();
                self.stream = Some(handle);
            }
            Err(err) => {
                self.telemetry.state = StreamState::Error(err.to_string());
            }
        }
    }

    fn start_telemetry_poll(&mut self, cx: &mut Context<Self>) {
        self._telemetry_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(TELEMETRY_POLL_INTERVAL)
                    .await;
                let keep_going = this.update(cx, |tile, cx| {
                    let mut changed = false;
                    if let Some(ref stream) = tile.stream {
                        let next = stream.telemetry();
                        if next.state != tile.telemetry.state
                            || next.active_quality != tile.telemetry.active_quality
                            || next.ad_segments_skipped != tile.telemetry.ad_segments_skipped
                            || next.using_backup_stream != tile.telemetry.using_backup_stream
                            || next.estimated_latency_ms != tile.telemetry.estimated_latency_ms
                            || next.qualities.len() != tile.telemetry.qualities.len()
                            || (tile.stats_visible
                                && next.bitrate_kbps != tile.telemetry.bitrate_kbps)
                        {
                            changed = true;
                        }
                        tile.telemetry = next;
                    }
                    if let Some(ref mpv) = tile.mpv {
                        let next = mpv.stats();
                        if next.paused != tile.stats.paused
                            || next.buffering != tile.stats.buffering
                            || next.catching_up != tile.stats.catching_up
                            || tile.stats_visible
                        {
                            changed = true;
                        }
                        tile.stats = next;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            }
        }));
    }

    fn bump_controls(&mut self, cx: &mut Context<Self>) {
        self.last_pointer_activity = Instant::now();
        if !self.controls_visible {
            self.controls_visible = true;
            cx.notify();
        }
        self.controls_hide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONTROLS_HIDE_DELAY).await;
            let _ = this.update(cx, |tile, cx| {
                if tile.last_pointer_activity.elapsed() >= CONTROLS_HIDE_DELAY
                    && !tile.stats.paused
                    && tile.menu.get().is_none()
                    && tile.current_frame.is_some()
                {
                    tile.controls_visible = false;
                    cx.notify();
                }
            });
        }));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "space" | "k" => {
                self.toggle_paused(cx);
                cx.stop_propagation();
            }
            "m" => {
                self.toggle_muted(cx);
                cx.stop_propagation();
            }
            "up" => {
                self.adjust_volume(5.0, window, cx);
                cx.stop_propagation();
            }
            "down" => {
                self.adjust_volume(-5.0, window, cx);
                cx.stop_propagation();
            }
            "s" => {
                self.toggle_stats(cx);
                cx.stop_propagation();
            }
            "r" => {
                self.reload_stream(cx);
                cx.stop_propagation();
            }
            "c" => {
                self.save_instant_clip(cx);
                cx.stop_propagation();
            }
            "t" if !self.is_popout => {
                cx.emit(PlayerTileEvent::ToggleTheater);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn channel_display_info(&self, cx: &App) -> (String, Option<String>, Option<u64>) {
        let session = self.session.read(cx);
        let channel = session
            .config()
            .twitch
            .channels
            .iter()
            .find(|c| c.login == self.login);
        let label = channel
            .and_then(|c| c.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.login.clone());
        let avatar = channel.and_then(|c| c.profile_image_url.clone());
        let viewers = session
            .room(&self.login)
            .and_then(|r| r.read(cx).stream.as_ref().map(|s| s.viewer_count));
        (label, avatar, viewers)
    }

    fn render_status_pill(&self, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        let (dot_color, text) = match &self.telemetry.state {
            StreamState::Live => {
                let mut label = if self.telemetry.using_backup_stream {
                    "LIVE · BACKUP".to_owned()
                } else {
                    "LIVE".to_owned()
                };
                if let Some(ms) = self.telemetry.estimated_latency_ms {
                    label.push_str(&format!(" · {:.1}s", ms as f64 / 1000.0));
                }
                if self.stats.catching_up {
                    label.push_str(" · 1.04×");
                }
                (palette.live, label)
            }
            StreamState::AdSkipped => (
                gpui_kit::rgb(0xf59e0b).into(),
                format!("AD SKIPPED ({})", self.telemetry.ad_segments_skipped),
            ),
            StreamState::Connecting => (palette.muted_foreground, "CONNECTING".to_owned()),
            StreamState::Reconnecting => {
                (gpui_kit::rgb(0xf59e0b).into(), "RECONNECTING".to_owned())
            }
            StreamState::Offline => (palette.muted_foreground, "OFFLINE".to_owned()),
            StreamState::Error(_) => (palette.destructive, "ERROR".to_owned()),
            StreamState::Stopped => (palette.muted_foreground, "STOPPED".to_owned()),
        };

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded_full()
            .bg(gpui_kit::black().opacity(0.65))
            .px_2()
            .py_0p5()
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(white())
            .child(div().size(px(6.)).rounded_full().bg(dot_color))
            .child(text)
            .into_any_element()
    }

    fn render_stats_hud(&self, cx: &App) -> AnyElement {
        let st = &self.stats;
        let t = &self.telemetry;
        let res = if st.video_width > 0 {
            format!("{}×{} @ {:.1} fps", st.video_width, st.video_height, st.fps)
        } else {
            "—".to_owned()
        };
        let render_sz = if st.render_width > 0 {
            format!("{}×{}", st.render_width, st.render_height)
        } else {
            "—".to_owned()
        };
        let latency = t
            .estimated_latency_ms
            .map(|ms| format!("{:.2}s", ms as f64 / 1000.0))
            .unwrap_or_else(|| "—".to_owned());
        let hwdec = if st.hwdec.is_empty() {
            "sw".to_owned()
        } else {
            st.hwdec.clone()
        };
        let quality = t.active_quality.as_deref().unwrap_or("—").to_owned();

        let rows: [(&str, String); 8] = [
            ("Quality", quality),
            ("Video", res),
            ("Surface", render_sz),
            ("Decoder", hwdec),
            ("Bitrate", format!("{} kbps", t.bitrate_kbps)),
            (
                "Buffer",
                format!("{:.2}s (speed {:.2}×)", st.cache_duration_secs, st.speed),
            ),
            (
                "Latency",
                format!(
                    "{latency} ({})",
                    if t.low_latency {
                        "low-latency"
                    } else {
                        "normal"
                    }
                ),
            ),
            (
                "Ads / Route",
                format!(
                    "{} skipped · {}{}",
                    t.ad_segments_skipped,
                    if t.using_proxy { "proxy" } else { "direct" },
                    if t.using_backup_stream {
                        " + backup"
                    } else {
                        ""
                    }
                ),
            ),
        ];

        div()
            .absolute()
            .top(px(44.))
            .left_3()
            .w(px(270.))
            .tw_rounded_lg()
            .bg(gpui_kit::black().opacity(0.82))
            .border_1()
            .border_color(white().opacity(0.14))
            .px_3()
            .py_2()
            .font_family(mono_font(cx))
            .text_size(px(11.))
            .text_color(white().opacity(0.92))
            .flex()
            .flex_col()
            .gap_0p5()
            .children(rows.into_iter().map(|(k, v)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_color(white().opacity(0.6)).child(k))
                    .child(div().truncate().child(v))
            }))
            .into_any_element()
    }

    fn render_pane_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let (label, avatar, viewers) = self.channel_display_info(cx);
        let login = self.login.clone();
        div()
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.sidebar)
            .px_2()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.emit(PlayerTileEvent::HeaderPressed(
                        login.clone(),
                        event.position,
                    ));
                }),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .child(channel_avatar(&self.login, avatar.as_deref(), px(20.), cx))
                    .child(
                        div()
                            .truncate()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .cursor_default()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when_some(viewers, |this, count| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .tw_text_xs()
                                .text_color(palette.live)
                                .child(lucide("eye").size(px(12.)).text_color(palette.live))
                                .child(format_viewers(count)),
                        )
                    })
                    .child(
                        surface(ElementId::Name(
                            format!("player-hdr-close-{}", self.login).into(),
                        ))
                        .colors(gpui_kit::transparent_black(), palette.accent)
                        .foreground(palette.muted_foreground, palette.foreground)
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tw_rounded_md()
                        .cursor_pointer()
                        .app_tooltip(Tooltip::text("Close stream"))
                        .on_click(cx.listener(|tile, _, _, cx| {
                            cx.emit(PlayerTileEvent::Close(tile.login.clone()));
                        }))
                        .child(lucide("x").size(px(14.))),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (kind, phase) = self.menu.visible(window, cx)?;
        let anchor = self.settings_trigger.get()?;
        let palette = *cx.palette();
        let weak = cx.weak_entity();
        let dismiss = {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |tile, cx| {
                    tile.menu.close(cx);
                    cx.notify();
                });
            }
        };

        let menu = match kind {
            TileMenu::Settings => {
                let quality_label = self
                    .telemetry
                    .active_quality
                    .clone()
                    .unwrap_or_else(|| "Auto".to_owned());
                let low_latency = UiPrefs::state(cx).player.low_latency;
                let open_quality = {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |tile, cx| {
                            tile.menu.open(TileMenu::Quality);
                            cx.notify();
                        });
                    }
                };
                let toggle_ll = {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |tile, cx| tile.toggle_low_latency(cx));
                    }
                };
                let toggle_stats = {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |tile, cx| tile.toggle_stats(cx));
                    }
                };
                Menu::new(
                    SharedString::from(format!("player-settings-menu-{}", self.login)),
                    dismiss,
                )
                .phase(phase)
                .width(px(228.))
                .trigger(anchor)
                .entry(
                    MenuItem::new("Quality", open_quality)
                        .icon("sliders-horizontal")
                        .trailing(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .tw_text_xs()
                                .text_color(palette.muted_foreground)
                                .child(quality_label)
                                .child(lucide("chevron-right").size(px(12.))),
                        ),
                )
                .separator()
                .entry(MenuEntry::Checkbox(
                    MenuItem::new("Low latency", toggle_ll),
                    low_latency,
                ))
                .entry(MenuEntry::Checkbox(
                    MenuItem::new("Stats for nerds", toggle_stats),
                    self.stats_visible,
                ))
                .render(cx)
            }
            TileMenu::Quality => {
                let is_auto = self.quality_override.is_none();
                let active_label = self.telemetry.active_quality.as_deref();
                let back = {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |tile, cx| {
                            tile.menu.open(TileMenu::Settings);
                            cx.notify();
                        });
                    }
                };
                let mut menu = Menu::new(
                    SharedString::from(format!("player-quality-menu-{}", self.login)),
                    dismiss,
                )
                .phase(phase)
                .width(px(210.))
                .trigger(anchor)
                .entry(MenuItem::new("Quality", back).icon("chevron-left"))
                .separator();

                let auto_weak = weak.clone();
                menu = menu.entry(MenuEntry::Radio(
                    MenuItem::new("Auto (Source)", move |_, cx| {
                        let _ =
                            auto_weak.update(cx, |tile, cx| tile.select_quality("auto".into(), cx));
                    }),
                    is_auto,
                ));

                for q in &self.telemetry.qualities {
                    let label = q.display_label();
                    let pref = q.group_id.clone();
                    let selected = !is_auto && active_label == Some(label.as_str());
                    let q_weak = weak.clone();
                    menu = menu.entry(MenuEntry::Radio(
                        MenuItem::new(label, move |_, cx| {
                            let _ =
                                q_weak.update(cx, |tile, cx| tile.select_quality(pref.clone(), cx));
                        }),
                        selected,
                    ));
                }
                menu.render(cx)
            }
        };

        Some(popup_at(
            point(anchor.right(), anchor.top() - px(4.)),
            Anchor::BottomRight,
            menu,
        ))
    }

    fn render_controls_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let ctrl_btn = |id: String, icon: &'static str, active: bool| {
            surface(ElementId::Name(id.into()))
                .colors(
                    if active {
                        white().opacity(0.22)
                    } else {
                        gpui_kit::transparent_black()
                    },
                    white().opacity(0.18),
                )
                .foreground(white().opacity(0.9), white())
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .tw_rounded_md()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(lucide(icon).size(px(15.)))
        };

        let vol_icon = if self.muted || self.stats.volume <= 0.5 {
            "volume-x"
        } else if self.stats.volume < 50.0 {
            "volume-1"
        } else {
            "volume-2"
        };

        let top_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_2()
            .bg(gpui_kit::black().opacity(0.45))
            .child(self.render_status_pill(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(!self.is_popout, |this| {
                        this.child(
                            ctrl_btn(
                                format!("player-popout-{}", self.login),
                                "picture-in-picture-2",
                                false,
                            )
                            .app_tooltip(Tooltip::text("Pop out player"))
                            .on_click(cx.listener(|tile, _, _, cx| {
                                cx.emit(PlayerTileEvent::Popout(tile.login.clone()));
                            })),
                        )
                    })
                    .when(!self.show_header && !self.is_popout, |this| {
                        this.child(
                            ctrl_btn(format!("player-close-{}", self.login), "x", false)
                                .app_tooltip(Tooltip::text("Close player"))
                                .on_click(cx.listener(|tile, _, _, cx| {
                                    cx.emit(PlayerTileEvent::Close(tile.login.clone()));
                                })),
                        )
                    }),
            );

        let bottom_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
            .bg(gpui_kit::black().opacity(0.72))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        ctrl_btn(
                            format!("player-play-{}", self.login),
                            if self.stats.paused { "play" } else { "pause" },
                            false,
                        )
                        .app_tooltip(Tooltip::text(if self.stats.paused {
                            "Resume (Space)"
                        } else {
                            "Pause (Space)"
                        }))
                        .on_click(cx.listener(|tile, _, _, cx| tile.toggle_paused(cx))),
                    )
                    .child(
                        ctrl_btn(format!("player-mute-{}", self.login), vol_icon, false)
                            .app_tooltip(Tooltip::text(if self.muted {
                                "Unmute (M)"
                            } else {
                                "Mute (M)"
                            }))
                            .on_click(cx.listener(|tile, _, _, cx| tile.toggle_muted(cx))),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .px_1()
                            .flex()
                            .items_center()
                            .child(Slider::new(&self.volume_slider)),
                    )
                    .child(
                        div()
                            .w(px(34.))
                            .text_size(px(11.))
                            .text_color(white().opacity(0.8))
                            .child(if self.muted {
                                "0%".to_owned()
                            } else {
                                format!("{}%", self.stats.volume.round() as u32)
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        ctrl_btn(format!("player-clip-{}", self.login), "scissors", false)
                            .app_tooltip(Tooltip::text("Save last 30s clip (C)"))
                            .on_click(cx.listener(|tile, _, _, cx| tile.save_instant_clip(cx))),
                    )
                    .child(
                        ctrl_btn(
                            format!("player-reload-{}", self.login),
                            "refresh-ccw",
                            false,
                        )
                        .app_tooltip(Tooltip::text("Jump to live / Reload (R)"))
                        .on_click(cx.listener(|tile, _, _, cx| tile.reload_stream(cx))),
                    )
                    .child(
                        ctrl_btn(
                            format!("player-settings-{}", self.login),
                            "settings",
                            self.menu.get().is_some(),
                        )
                        .relative()
                        .child(capture_bounds(self.settings_trigger.clone()))
                        .app_tooltip(Tooltip::text("Player settings"))
                        .on_click(cx.listener(|tile, _, _, cx| {
                            if tile.menu.get().is_some() {
                                tile.menu.close(cx);
                            } else {
                                tile.menu.open(TileMenu::Settings);
                            }
                            cx.notify();
                        })),
                    )
                    .when(!self.is_popout, |this| {
                        this.child(
                            ctrl_btn(
                                format!("player-theater-{}", self.login),
                                if self.theater_mode {
                                    "minimize-2"
                                } else {
                                    "maximize-2"
                                },
                                self.theater_mode,
                            )
                            .app_tooltip(Tooltip::text(if self.theater_mode {
                                "Exit theater mode (T)"
                            } else {
                                "Theater mode (T)"
                            }))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(PlayerTileEvent::ToggleTheater);
                            })),
                        )
                    }),
            );

        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_between()
            .child(top_bar)
            .child(bottom_bar)
            .into_any_element()
    }

    fn render_placeholder(&self, cx: &App) -> AnyElement {
        let palette = *cx.palette();
        if let Some(ref err) = self.mpv_error {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .p_6()
                .text_center()
                .child(lucide("tv").size(px(28.)).text_color(palette.muted_foreground))
                .child(
                    div()
                        .tw_text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white())
                        .child("libmpv is required for video playback"),
                )
                .child(
                    div()
                        .max_w(px(360.))
                        .tw_text_xs()
                        .text_color(white().opacity(0.65))
                        .child(format!(
                            "Install libmpv (or set PEEPOCHAT_LIBMPV_PATH) to watch streams natively. ({err})"
                        )),
                )
                .into_any_element();
        }

        let (title, subtitle, show_spinner) = match &self.telemetry.state {
            StreamState::Offline => (
                format!("{} is offline", self.login),
                "Checking automatically in case they go live…".to_owned(),
                false,
            ),
            StreamState::Error(msg) => ("Stream playback error".to_owned(), msg.clone(), false),
            StreamState::AdSkipped => (
                "Skipping ad break…".to_owned(),
                "Switching to an ad-free backup feed".to_owned(),
                true,
            ),
            StreamState::Reconnecting => (
                "Reconnecting…".to_owned(),
                format!("Restoring {} stream", self.login),
                true,
            ),
            _ => (
                format!("Loading {}…", self.login),
                if self.telemetry.using_proxy {
                    "Fetching low-latency playlist via proxy".to_owned()
                } else {
                    "Connecting to low-latency live edge".to_owned()
                },
                true,
            ),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .text_center()
            .when(show_spinner, |this| {
                this.child(spinner(px(22.), white().opacity(0.85)))
            })
            .child(
                div()
                    .tw_text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(white())
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(340.))
                    .tw_text_xs()
                    .text_color(white().opacity(0.65))
                    .child(subtitle),
            )
            .into_any_element()
    }
}

impl Render for PlayerTile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(next_frame) = self.pending_frame.take()
            && let Some(prev) = self.current_frame.replace(next_frame)
        {
            cx.drop_image(prev, Some(window));
        }

        let mpv_surface = self.mpv.as_ref().map(MpvPlayer::surface);
        let last_size = self.last_target_size.clone();
        let size_tracker = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _| {
                if let Some(ref surface) = mpv_surface {
                    let scale = window.scale_factor();
                    let w = (f32::from(bounds.size.width) * scale).round().max(64.0) as u32;
                    let h = (f32::from(bounds.size.height) * scale).round().max(36.0) as u32;
                    if last_size.get() != (w, h) {
                        last_size.set((w, h));
                        surface.set_target_size(w, h);
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let show_controls = self.controls_visible || self.stats.paused || self.menu.get().is_some();
        let settings_menu = self.render_settings_menu(window, cx);

        let video_area = div()
            .id(SharedString::from(format!("player-video-{}", self.login)))
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(gpui_kit::black())
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(|tile, _: &MouseMoveEvent, _, cx| {
                tile.bump_controls(cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|tile, event: &MouseDownEvent, window, cx| {
                    window.focus(&tile.focus, cx);
                    cx.emit(PlayerTileEvent::Focus(tile.login.clone()));
                    if event.click_count >= 2 && !tile.is_popout {
                        cx.emit(PlayerTileEvent::Popout(tile.login.clone()));
                    } else {
                        tile.toggle_paused(cx);
                    }
                }),
            )
            .child(size_tracker)
            .map(|this| match &self.current_frame {
                Some(frame) => this.child(
                    img(ImageSource::Render(frame.clone()))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
                None => this.child(self.render_placeholder(cx)),
            })
            .when(
                self.stats.buffering && self.current_frame.is_some(),
                |this| {
                    this.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(gpui_kit::black().opacity(0.35))
                            .child(spinner(px(28.), white())),
                    )
                },
            )
            .when(self.stats_visible, |this| {
                this.child(self.render_stats_hud(cx))
            })
            .when(show_controls, |this| {
                this.child(self.render_controls_overlay(cx))
            })
            .children(settings_menu.map(|m| deferred(m).with_priority(layers::POPUP)));

        div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(self.show_header, |this| {
                this.child(self.render_pane_header(cx))
            })
            .child(video_area)
    }
}

fn format_viewers(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}
