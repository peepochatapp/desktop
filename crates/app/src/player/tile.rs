use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Bounds, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, ImageSource, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement, Pixels, Point, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription, Task,
    Window, canvas, deferred, div, img, point, prelude::FluentBuilder, px, white,
};
use image::{Frame, RgbaImage};
use parking_lot::Mutex;
use peepochat_media::{
    ByteStreamBridge, MpvPlayer, PlayerConfig as MpvConfig, PlayerStats, StreamLoader, VideoSurface,
};
use peepochat_model::TwitchUser;
use peepochat_stream::{StreamConfig, StreamHandle, StreamSink, StreamState, StreamTelemetry};

use crate::chat::pane::channel_avatar;
use crate::chat::row::lucide;
use crate::images::{ImageStatus, ImageStore};
use crate::session::{Session, SessionEvent};
use crate::theme::{ActivePalette, mono_font};
use crate::ui::button::surface;
use crate::ui::layers;
use crate::ui::menu::{
    Dismissible, Menu, MenuEntry, MenuItem, TriggerBounds, capture_bounds, popup_at,
};
use crate::ui::motion;
use crate::ui::slider::Slider;
use crate::ui::spinner::spinner;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

use super::prefs::{CaptionBackground, CaptionColor, CaptionPosition, CaptionPrefs, CaptionSize};

const CONTROLS_HIDE_DELAY: Duration = Duration::from_millis(2500);
const TELEMETRY_POLL_INTERVAL: Duration = Duration::from_millis(250);
const DISPLAY_FPS_WINDOW: Duration = Duration::from_secs(1);
const PAUSED_FEED_GRACE: Duration = Duration::from_secs(5);
const CONTROLS_BAR_HEIGHT: f32 = 44.;
const VOLUME_REVEAL_WIDTH: f32 = 116.;

struct BridgeSink {
    loader: StreamLoader,
    bridge: Mutex<Option<ByteStreamBridge>>,
}

impl BridgeSink {
    fn new(loader: StreamLoader) -> Self {
        let bridge = ByteStreamBridge::new();
        loader.load_stream(bridge.clone());
        Self {
            loader,
            bridge: Mutex::new(Some(bridge)),
        }
    }

    fn close(&self) {
        if let Some(bridge) = self.bridge.lock().take() {
            bridge.cancel();
        }
    }
}

impl StreamSink for BridgeSink {
    fn push_bytes(&self, bytes: &[u8]) -> bool {
        self.bridge
            .lock()
            .as_ref()
            .is_some_and(|bridge| bridge.push_bytes(bytes))
    }

    fn restart(&self) -> bool {
        let mut current = self.bridge.lock();
        let Some(previous) = current.as_ref() else {
            return false;
        };
        previous.finish();
        let next = ByteStreamBridge::new();
        self.loader.load_stream(next.clone());
        *current = Some(next);
        true
    }

    fn finish(&self) {
        if let Some(bridge) = self.bridge.lock().as_ref() {
            bridge.finish();
        }
    }
}

pub enum PlayerTileEvent {
    Close(String),
    Focus(String),
    Popout(String),
    MutedChanged(String, bool),
    HeaderPressed(String, Point<Pixels>),
    ToggleTheater,
    ToggleChat(String),
    ToggleFullscreen(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileMenu {
    Settings,
    Quality,
    Captions,
    CaptionSize,
    CaptionColor,
    CaptionBackground,
    CaptionPosition,
}

#[derive(Clone, Copy, PartialEq)]
struct LivePrefs {
    low_latency: bool,
    captions: CaptionPrefs,
}

impl LivePrefs {
    fn read(cx: &App) -> Self {
        let prefs = &UiPrefs::state(cx).player;
        Self {
            low_latency: prefs.low_latency,
            captions: prefs.captions,
        }
    }
}

pub struct PlayerTile {
    login: String,
    session: Entity<Session>,
    focus: FocusHandle,
    mpv: Option<MpvPlayer>,
    mpv_error: Option<String>,
    stream: Option<StreamHandle>,
    sink: Option<Arc<BridgeSink>>,
    suspend_task: Option<Task<()>>,
    feed_suspended: bool,
    telemetry: StreamTelemetry,
    offline: bool,
    profile: Option<Arc<TwitchUser>>,
    profile_task: Option<Task<()>>,
    stats: PlayerStats,
    current_frame: Option<Arc<RenderImage>>,
    pending_frame: Option<Arc<RenderImage>>,
    last_frame_seq: u64,
    last_target_size: Rc<Cell<(u32, u32)>>,
    volume_slider: Entity<SliderState>,
    volume_dragging: bool,
    volume_open: bool,
    loudness_normalization: bool,
    live_prefs: LivePrefs,
    caption: Option<Arc<str>>,
    presented_frames: u32,
    presented_since: Instant,
    display_fps: f64,
    controls_visible: bool,
    last_pointer_activity: Instant,
    controls_hide_task: Option<Task<()>>,
    stats_visible: bool,
    show_header: bool,
    is_popout: bool,
    theater_mode: bool,
    chat_hidden: bool,
    fullscreen: bool,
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
        self.stop_stream_feed();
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

        let vol_sub = cx.subscribe(
            &volume_slider,
            |tile, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(SliderValue::Single(value)) => {
                    tile.volume_dragging = true;
                    tile.set_volume(f64::from(*value), cx);
                }
                SliderEvent::Change(SliderValue::Range(..)) => {}
                SliderEvent::Release(_) => {
                    tile.volume_dragging = false;
                    tile.bump_controls(cx);
                    cx.notify();
                }
            },
        );

        let auth_sub = cx.subscribe(&session, |tile, _, event: &SessionEvent, cx| {
            if matches!(event, SessionEvent::AuthChanged) && tile.offline {
                tile.load_profile(cx);
            }
        });

        let mut tile = Self {
            login,
            session,
            focus: cx.focus_handle(),
            mpv: None,
            mpv_error: None,
            stream: None,
            sink: None,
            suspend_task: None,
            feed_suspended: false,
            telemetry: StreamTelemetry::default(),
            offline: false,
            profile: None,
            profile_task: None,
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
            volume_dragging: false,
            volume_open: false,
            loudness_normalization: prefs.loudness_normalization,
            live_prefs: LivePrefs::read(cx),
            caption: None,
            presented_frames: 0,
            presented_since: Instant::now(),
            display_fps: 0.0,
            controls_visible: true,
            last_pointer_activity: Instant::now(),
            controls_hide_task: None,
            stats_visible: prefs.show_stats_overlay,
            show_header,
            is_popout: false,
            theater_mode: false,
            chat_hidden: false,
            fullscreen: false,
            visible: true,
            auto_paused_hidden: false,
            focused_tile: true,
            muted: initial_muted,
            quality_override: None,
            menu: Dismissible::default(),
            settings_trigger: TriggerBounds::default(),
            _frame_task: None,
            _telemetry_task: None,
            _subscriptions: vec![
                vol_sub,
                auth_sub,
                cx.observe_global::<UiPrefs>(Self::apply_prefs),
            ],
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

    pub fn set_chat_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.chat_hidden != hidden {
            self.chat_hidden = hidden;
            cx.notify();
        }
    }

    pub fn toggle_captions(&mut self, cx: &mut Context<Self>) {
        UiPrefs::update(cx, |state| {
            state.player.captions.enabled = !state.player.captions.enabled;
        });
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool, cx: &mut Context<Self>) {
        if self.fullscreen != fullscreen {
            self.fullscreen = fullscreen;
            self.bump_controls(cx);
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn preview_frame(&mut self, frame: RgbaImage, cx: &mut Context<Self>) {
        self.pending_frame = Some(Arc::new(RenderImage::new(vec![Frame::new(frame)])));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn preview_caption(&mut self, caption: Option<&str>, cx: &mut Context<Self>) {
        self.stats.captions_available = true;
        self.caption = caption.map(Into::into);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn preview_state(&mut self, state: StreamState, cx: &mut Context<Self>) {
        self.telemetry.state = state;
        self.sync_offline(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn preview_drained(&mut self, drained: bool) {
        self.stats.core_idle = drained;
    }

    #[cfg(test)]
    pub(crate) fn is_offline(&self) -> bool {
        self.offline
    }

    #[cfg(test)]
    pub(crate) fn has_frame(&self) -> bool {
        self.current_frame.is_some() || self.pending_frame.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_paused(&self) -> bool {
        self.stats.paused
    }

    #[cfg(test)]
    pub(crate) fn is_feed_suspended(&self) -> bool {
        self.feed_suspended
    }

    #[cfg(test)]
    pub(crate) fn open_caption_menu(&mut self, cx: &mut Context<Self>) {
        self.menu.open(TileMenu::Captions);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn is_loudness_normalized(&self) -> bool {
        self.loudness_normalization
    }

    #[cfg(test)]
    pub(crate) fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn is_popout(&self) -> bool {
        self.is_popout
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
        self.volume_dragging = false;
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
            stream.set_quality(self.desired_quality(cx));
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
                self.set_paused(true, cx);
            }
        } else if self.auto_paused_hidden {
            self.auto_paused_hidden = false;
            self.set_paused(false, cx);
        }
    }

    pub fn toggle_paused(&mut self, cx: &mut Context<Self>) {
        self.auto_paused_hidden = false;
        self.set_paused(!self.stats.paused, cx);
        self.bump_controls(cx);
    }

    fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.stats.paused = paused;
        if let Some(ref mpv) = self.mpv {
            mpv.set_paused(paused);
        }
        if paused {
            self.schedule_feed_suspension(cx);
        } else {
            self.suspend_task = None;
            if std::mem::take(&mut self.feed_suspended) {
                self.reload_stream(cx);
            }
        }
        cx.notify();
    }

    fn schedule_feed_suspension(&mut self, cx: &mut Context<Self>) {
        self.suspend_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSED_FEED_GRACE).await;
            let _ = this.update(cx, |tile, _| {
                tile.stop_stream_feed();
                tile.feed_suspended = true;
            });
        }));
    }

    fn stop_stream_feed(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.close();
        }
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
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

    pub fn toggle_loudness_normalization(&mut self, cx: &mut Context<Self>) {
        self.loudness_normalization = !self.loudness_normalization;
        if let Some(ref mpv) = self.mpv {
            mpv.set_loudness_normalization(self.loudness_normalization);
        }
        cx.notify();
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
        self.stop_stream_feed();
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

    pub fn apply_prefs(&mut self, cx: &mut Context<Self>) {
        let next = LivePrefs::read(cx);
        let previous = std::mem::replace(&mut self.live_prefs, next);
        if next == previous {
            return;
        }
        if !next.captions.enabled {
            self.caption = None;
        }
        if let Some(ref mpv) = self.mpv {
            if next.low_latency != previous.low_latency {
                mpv.set_low_latency_catchup(next.low_latency);
            }
            if next.captions.enabled != previous.captions.enabled {
                mpv.set_captions_enabled(next.captions.enabled);
            }
        }
        cx.notify();
    }

    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.stop_stream_feed();
        self.suspend_task = None;
        self.mpv = None;
        self.drop_frames(cx);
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
            loudness_normalization: self.loudness_normalization,
            hardware_decoding: prefs.hardware_decoding,
            audio_enabled: true,
            captions_enabled: prefs.captions.enabled,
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
                            tile.sync_caption();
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

    fn desired_quality(&self, cx: &App) -> String {
        if let Some(quality) = &self.quality_override {
            return quality.clone();
        }
        let prefs = &UiPrefs::state(cx).player;
        prefs
            .unfocused_quality
            .as_ref()
            .filter(|quality| !self.focused_tile && !quality.is_empty())
            .unwrap_or(&prefs.preferred_quality)
            .clone()
    }

    fn start_stream_feed(&mut self, cx: &mut Context<Self>) {
        let Some(ref mpv) = self.mpv else {
            return;
        };
        let prefs = UiPrefs::state(cx).player.clone();
        let sink = Arc::new(BridgeSink::new(mpv.stream_loader()));
        self.sink = Some(sink.clone());
        self.feed_suspended = false;
        if self.stats.paused {
            self.schedule_feed_suspension(cx);
        }

        let mut stream_cfg = StreamConfig::new(self.login.clone());
        stream_cfg.low_latency = prefs.low_latency;
        stream_cfg.ad_filtering_enabled = prefs.ad_filtering_enabled;
        stream_cfg.proxy = prefs.proxy_config();
        self.telemetry = StreamTelemetry {
            low_latency: stream_cfg.low_latency,
            using_proxy: stream_cfg.proxy.is_proxied(),
            ..Default::default()
        };

        stream_cfg.preferred_quality = self.desired_quality(cx);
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
                            || next.qualities.len() != tile.telemetry.qualities.len()
                            || (tile.stats_visible
                                && (next.bitrate_kbps != tile.telemetry.bitrate_kbps
                                    || next.ad_segments_skipped
                                        != tile.telemetry.ad_segments_skipped
                                    || next.using_backup_stream
                                        != tile.telemetry.using_backup_stream
                                    || next.estimated_latency_ms
                                        != tile.telemetry.estimated_latency_ms))
                        {
                            changed = true;
                        }
                        tile.telemetry = next;
                    }
                    if let Some(ref mpv) = tile.mpv {
                        let next = mpv.stats();
                        if next.paused != tile.stats.paused
                            || next.buffering != tile.stats.buffering
                            || next.captions_available != tile.stats.captions_available
                            || tile.stats_visible
                        {
                            changed = true;
                        }
                        tile.stats = next;
                        changed |= tile.sync_caption();
                    }
                    changed |= tile.sync_offline(cx);
                    let elapsed = tile.presented_since.elapsed();
                    if elapsed >= DISPLAY_FPS_WINDOW {
                        tile.display_fps = f64::from(tile.presented_frames) / elapsed.as_secs_f64();
                        tile.presented_frames = 0;
                        tile.presented_since = Instant::now();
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

    fn sync_offline(&mut self, cx: &mut Context<Self>) -> bool {
        let drained = !self.stats.paused && (self.stats.buffering || self.stats.core_idle);
        let has_frame = self.current_frame.is_some() || self.pending_frame.is_some();
        let offline =
            self.telemetry.state == StreamState::Offline && (self.offline || !has_frame || drained);
        if offline == self.offline {
            return false;
        }
        self.offline = offline;
        if offline {
            self.load_profile(cx);
        } else {
            self.drop_frames(cx);
        }
        true
    }

    fn drop_frames(&mut self, cx: &mut Context<Self>) {
        for frame in [self.current_frame.take(), self.pending_frame.take()]
            .into_iter()
            .flatten()
        {
            cx.drop_image(frame, None);
        }
    }

    fn load_profile(&mut self, cx: &mut Context<Self>) {
        if self.profile.is_some() {
            return;
        }
        let lookup = self
            .session
            .update(cx, |session, cx| session.fetch_user(&self.login, cx));
        self.profile_task = Some(cx.spawn(async move |this, cx| {
            let Some(profile) = lookup.await else {
                return;
            };
            let _ = this.update(cx, |tile, cx| {
                tile.profile = Some(profile);
                cx.notify();
            });
        }));
    }

    fn sync_caption(&mut self) -> bool {
        let next = self
            .mpv
            .as_ref()
            .filter(|_| self.live_prefs.captions.enabled)
            .and_then(MpvPlayer::caption);
        if next == self.caption {
            return false;
        }
        self.caption = next;
        true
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
                    && !tile.volume_dragging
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
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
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
            "c" if self.stats.captions_available && !modifiers.modified() => {
                self.toggle_captions(cx);
                cx.stop_propagation();
            }
            "f" if !modifiers.modified() => {
                cx.emit(PlayerTileEvent::ToggleFullscreen(self.login.clone()));
                cx.stop_propagation();
            }
            "escape" if self.menu.get().is_some() => {
                self.menu.close(cx);
                cx.notify();
                cx.stop_propagation();
            }
            "escape" if self.fullscreen => {
                cx.emit(PlayerTileEvent::ToggleFullscreen(self.login.clone()));
                cx.stop_propagation();
            }
            "t" if !self.is_popout => {
                cx.emit(PlayerTileEvent::ToggleTheater);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn chat_toggle(&self) -> (&'static str, &'static str) {
        if self.chat_hidden {
            ("panel-right-open", "Show chat")
        } else {
            ("panel-right-close", "Hide chat")
        }
    }

    fn header_visible(&self) -> bool {
        self.show_header && !self.fullscreen
    }

    fn channel_display_info(&self, cx: &App) -> (String, Option<String>, Option<u64>) {
        let session = self.session.read(cx);
        let channel = session.channel(&self.login);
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
            StreamState::Live => (palette.live, "LIVE"),
            StreamState::AdSkipped => (palette.warning, "AD SKIPPED"),
            StreamState::Connecting => (palette.muted_foreground, "CONNECTING"),
            StreamState::Reconnecting => (palette.warning, "RECONNECTING"),
            StreamState::Offline => (palette.muted_foreground, "OFFLINE"),
            StreamState::Error(_) => (palette.destructive, "ERROR"),
            StreamState::Stopped => (palette.muted_foreground, "STOPPED"),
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
            format!(
                "{}×{} @ {:.1} fps",
                st.render_width, st.render_height, self.display_fps
            )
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
        let (chat_icon, chat_label) = self.chat_toggle();
        let header_btn = |action: &str, icon: &'static str| {
            surface(ElementId::Name(
                format!("player-hdr-{action}-{}", self.login).into(),
            ))
            .colors(gpui_kit::transparent_black(), palette.accent)
            .foreground(palette.muted_foreground, palette.foreground)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .cursor_pointer()
            .child(lucide(icon).size(px(14.)))
        };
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
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                header_btn("reload", "refresh-ccw")
                                    .app_tooltip(Tooltip::text("Jump to live / Reload (R)"))
                                    .on_click(cx.listener(|tile, _, _, cx| tile.reload_stream(cx))),
                            )
                            .child(
                                header_btn("chat", chat_icon)
                                    .app_tooltip(Tooltip::text(chat_label))
                                    .on_click(cx.listener(|tile, _, _, cx| {
                                        cx.emit(PlayerTileEvent::ToggleChat(tile.login.clone()));
                                    })),
                            )
                            .child(
                                header_btn("close", "x")
                                    .app_tooltip(Tooltip::text("Close stream"))
                                    .on_click(cx.listener(|tile, _, _, cx| {
                                        cx.emit(PlayerTileEvent::Close(tile.login.clone()));
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn open_tile_menu(
        &self,
        target: TileMenu,
        cx: &Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let weak = cx.weak_entity();
        move |_, cx| {
            let _ = weak.update(cx, |tile, cx| {
                tile.menu.open(target);
                cx.notify();
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn caption_options<T: Copy + PartialEq + 'static>(
        &self,
        title: &'static str,
        kind: TileMenu,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut CaptionPrefs, T),
        dismiss: impl Fn(&mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> Menu {
        let mut menu = Menu::new(
            SharedString::from(format!("player-caption-{title}-{}", self.login)),
            dismiss,
        )
        .width(px(228.))
        .entry(
            MenuItem::new(title, self.open_tile_menu(TileMenu::Captions, cx)).icon("chevron-left"),
        )
        .separator();
        for &(value, label) in options {
            let reopen = self.open_tile_menu(kind, cx);
            menu = menu.entry(MenuEntry::Radio(
                MenuItem::new(label, move |window: &mut Window, cx: &mut App| {
                    UiPrefs::update(cx, |state| set(&mut state.player.captions, value));
                    reopen(window, cx);
                }),
                value == current,
            ));
        }
        menu
    }

    fn render_caption(&self, controls_visible: bool, window: &Window) -> Option<AnyElement> {
        let text = self.caption.clone()?;
        let style = self.live_prefs.captions;
        let scale = window.scale_factor();
        let (width, height) = self.last_target_size.get();
        let video_height = (height as f32).min(width as f32 * 9. / 16.) / scale;
        let font_size = (video_height * style.size.height_ratio()).max(12.);
        let margin = (video_height * 0.04).max(if controls_visible {
            CONTROLS_BAR_HEIGHT + 8.
        } else {
            8.
        });
        let color = gpui_kit::rgb(style.color.rgb());
        let outline = (font_size * 0.05).max(1.);
        let lines = text.lines().map(|line| {
            let line = SharedString::from(line.to_owned());
            div()
                .relative()
                .max_w_full()
                .px(px(font_size * 0.35))
                .bg(gpui_kit::black().opacity(style.background.opacity()))
                .when(style.background == CaptionBackground::Outline, |this| {
                    this.children([(-1., -1.), (1., -1.), (-1., 1.), (1., 1.), (0., 1.5)].map(
                        |(x, y)| {
                            div()
                                .absolute()
                                .top(px(y * outline))
                                .left(px(x * outline))
                                .w_full()
                                .px(px(font_size * 0.35))
                                .text_color(gpui_kit::black())
                                .child(line.clone())
                        },
                    ))
                })
                .child(div().relative().child(line.clone()))
        });
        Some(
            div()
                .debug_selector(|| "player-caption".into())
                .absolute()
                .left_0()
                .right_0()
                .px_4()
                .map(|this| match style.position {
                    CaptionPosition::Bottom => this.bottom(px(margin)),
                    CaptionPosition::Top => this.top(px(margin)),
                })
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .text_size(px(font_size))
                .line_height(px(font_size * 1.35))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .children(lines)
                .into_any_element(),
        )
    }

    fn render_settings_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (&kind, phase) = self.menu.visible(window, cx)?;
        let anchor = self.settings_trigger.get()?;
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
                    MenuItem::new("Quality", self.open_tile_menu(TileMenu::Quality, cx))
                        .icon("sliders-horizontal")
                        .trailing(menu_value(quality_label, cx)),
                )
                .entry(
                    MenuItem::new("Captions", self.open_tile_menu(TileMenu::Captions, cx))
                        .icon("captions")
                        .trailing(menu_value(
                            if self.live_prefs.captions.enabled {
                                "On"
                            } else {
                                "Off"
                            },
                            cx,
                        )),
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
                let mut menu = Menu::new(
                    SharedString::from(format!("player-quality-menu-{}", self.login)),
                    dismiss,
                )
                .phase(phase)
                .width(px(210.))
                .trigger(anchor)
                .entry(
                    MenuItem::new("Quality", self.open_tile_menu(TileMenu::Settings, cx))
                        .icon("chevron-left"),
                )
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
            TileMenu::Captions => {
                let captions = self.live_prefs.captions;
                let toggle = move |_: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |tile, cx| {
                        tile.toggle_captions(cx);
                        tile.menu.open(TileMenu::Captions);
                        cx.notify();
                    });
                };
                let row = |label: &'static str, value: &'static str, target: TileMenu| {
                    MenuItem::new(label, self.open_tile_menu(target, cx))
                        .trailing(menu_value(value, cx))
                };
                Menu::new(
                    SharedString::from(format!("player-captions-menu-{}", self.login)),
                    dismiss,
                )
                .phase(phase)
                .width(px(228.))
                .trigger(anchor)
                .entry(
                    MenuItem::new("Captions", self.open_tile_menu(TileMenu::Settings, cx))
                        .icon("chevron-left"),
                )
                .separator()
                .entry(MenuEntry::Checkbox(
                    MenuItem::new("Show captions", toggle),
                    captions.enabled,
                ))
                .separator()
                .entry(row(
                    "Text size",
                    option_label(&CaptionSize::OPTIONS, captions.size),
                    TileMenu::CaptionSize,
                ))
                .entry(row(
                    "Text color",
                    option_label(&CaptionColor::OPTIONS, captions.color),
                    TileMenu::CaptionColor,
                ))
                .entry(row(
                    "Background",
                    option_label(&CaptionBackground::OPTIONS, captions.background),
                    TileMenu::CaptionBackground,
                ))
                .entry(row(
                    "Position",
                    option_label(&CaptionPosition::OPTIONS, captions.position),
                    TileMenu::CaptionPosition,
                ))
                .render(cx)
            }
            TileMenu::CaptionSize => self
                .caption_options(
                    "Text size",
                    kind,
                    &CaptionSize::OPTIONS,
                    self.live_prefs.captions.size,
                    |captions, value| captions.size = value,
                    dismiss,
                    cx,
                )
                .phase(phase)
                .trigger(anchor)
                .render(cx),
            TileMenu::CaptionColor => self
                .caption_options(
                    "Text color",
                    kind,
                    &CaptionColor::OPTIONS,
                    self.live_prefs.captions.color,
                    |captions, value| captions.color = value,
                    dismiss,
                    cx,
                )
                .phase(phase)
                .trigger(anchor)
                .render(cx),
            TileMenu::CaptionBackground => self
                .caption_options(
                    "Background",
                    kind,
                    &CaptionBackground::OPTIONS,
                    self.live_prefs.captions.background,
                    |captions, value| captions.background = value,
                    dismiss,
                    cx,
                )
                .phase(phase)
                .trigger(anchor)
                .render(cx),
            TileMenu::CaptionPosition => self
                .caption_options(
                    "Position",
                    kind,
                    &CaptionPosition::OPTIONS,
                    self.live_prefs.captions.position,
                    |captions, value| captions.position = value,
                    dismiss,
                    cx,
                )
                .phase(phase)
                .trigger(anchor)
                .render(cx),
        };

        Some(popup_at(
            point(anchor.right(), anchor.top() - px(4.)),
            Anchor::BottomRight,
            menu,
        ))
    }

    fn render_controls_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

        let volume_hover = motion::hover(
            ElementId::Name(format!("player-volume-hover-{}", self.login).into()),
            motion::colors(),
            window,
            cx,
        );
        let audio_hover = motion::hover(
            ElementId::Name(format!("player-audio-hover-{}", self.login).into()),
            motion::colors(),
            window,
            cx,
        );
        self.volume_open = self.volume_dragging
            || volume_hover.hovered(cx)
            || (self.volume_open && audio_hover.hovered(cx));
        let reveal = motion::value(
            ElementId::Name(format!("player-volume-reveal-{}", self.login).into()),
            if self.volume_open { 1. } else { 0. },
            motion::tailwind(motion::POPOVER_DURATION),
            window,
            cx,
        );
        let volume = div()
            .id(SharedString::from(format!("player-volume-{}", self.login)))
            .debug_selector(|| "player-volume".into())
            .flex()
            .items_center()
            .on_hover(volume_hover.listener())
            .child(
                ctrl_btn(format!("player-mute-{}", self.login), vol_icon, false)
                    .app_tooltip(Tooltip::text(if self.muted {
                        "Unmute (M)"
                    } else {
                        "Mute (M)"
                    }))
                    .on_click(cx.listener(|tile, _, _, cx| tile.toggle_muted(cx))),
            )
            .when(reveal > 0., |this| {
                this.child(
                    div()
                        .debug_selector(|| "player-volume-slider".into())
                        .w(px(VOLUME_REVEAL_WIDTH * reveal))
                        .h(px(28.))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .opacity(reveal)
                        .child(
                            div()
                                .w(px(VOLUME_REVEAL_WIDTH))
                                .h_full()
                                .pl_1p5()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(68.))
                                        .flex_shrink_0()
                                        .child(Slider::new(&self.volume_slider)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .text_color(white().opacity(0.8))
                                        .child(if self.muted {
                                            "0%".to_owned()
                                        } else {
                                            format!("{}%", self.stats.volume.round() as u32)
                                        }),
                                ),
                        ),
                )
            });

        let loudness = ctrl_btn(
            format!("player-loudness-{}", self.login),
            if self.loudness_normalization {
                "audio-lines-filled"
            } else {
                "audio-lines"
            },
            false,
        )
        .debug_selector(|| "player-loudness".into())
        .app_tooltip(Tooltip::text(if self.loudness_normalization {
            "Turn off loudness normalization"
        } else {
            "Turn on loudness normalization"
        }))
        .on_click(cx.listener(|tile, _, _, cx| tile.toggle_loudness_normalization(cx)));

        let audio = div()
            .id(SharedString::from(format!("player-audio-{}", self.login)))
            .flex()
            .items_center()
            .gap_1p5()
            .on_hover(audio_hover.listener())
            .child(volume)
            .child(loudness);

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
                    .when(!self.header_visible(), |this| {
                        this.child(
                            ctrl_btn(
                                format!("player-reload-{}", self.login),
                                "refresh-ccw",
                                false,
                            )
                            .app_tooltip(Tooltip::text("Jump to live / Reload (R)"))
                            .on_click(cx.listener(|tile, _, _, cx| tile.reload_stream(cx))),
                        )
                    })
                    .when(
                        !self.header_visible() && !self.is_popout && !self.fullscreen,
                        |this| {
                            let (icon, label) = self.chat_toggle();
                            this.child(
                                ctrl_btn(format!("player-chat-{}", self.login), icon, false)
                                    .debug_selector(|| "player-chat-toggle".into())
                                    .app_tooltip(Tooltip::text(label))
                                    .on_click(cx.listener(|tile, _, _, cx| {
                                        cx.emit(PlayerTileEvent::ToggleChat(tile.login.clone()));
                                    })),
                            )
                        },
                    )
                    .when(!self.header_visible() && !self.is_popout, |this| {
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
                    .child(audio),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(self.stats.captions_available, |this| {
                        let enabled = self.live_prefs.captions.enabled;
                        this.child(
                            ctrl_btn(
                                format!("player-captions-{}", self.login),
                                if enabled {
                                    "captions-filled"
                                } else {
                                    "captions"
                                },
                                false,
                            )
                            .app_tooltip(Tooltip::text(if enabled {
                                "Hide captions (C)"
                            } else {
                                "Show captions (C)"
                            }))
                            .on_click(cx.listener(|tile, _, _, cx| tile.toggle_captions(cx))),
                        )
                    })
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
                                format!("player-popout-{}", self.login),
                                "picture-in-picture-2",
                                false,
                            )
                            .app_tooltip(Tooltip::text("Pop out player"))
                            .on_click(cx.listener(|tile, _, _, cx| {
                                cx.emit(PlayerTileEvent::Popout(tile.login.clone()));
                            })),
                        )
                        .child(
                            ctrl_btn(
                                format!("player-theater-{}", self.login),
                                if self.theater_mode {
                                    "rectangle-horizontal-filled"
                                } else {
                                    "rectangle-horizontal"
                                },
                                false,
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
                    })
                    .child(
                        ctrl_btn(
                            format!("player-fullscreen-{}", self.login),
                            if self.fullscreen {
                                "minimize"
                            } else {
                                "maximize"
                            },
                            false,
                        )
                        .app_tooltip(Tooltip::text(if self.fullscreen {
                            "Exit fullscreen (F)"
                        } else {
                            "Fullscreen (F)"
                        }))
                        .on_click(cx.listener(|tile, _, _, cx| {
                            cx.emit(PlayerTileEvent::ToggleFullscreen(tile.login.clone()));
                        })),
                    ),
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

    fn render_offline(&self, cx: &mut App) -> AnyElement {
        let banner = self
            .profile
            .as_ref()
            .map(|profile| SharedString::from(profile.offline_image_url.clone()))
            .filter(|url| !url.is_empty());
        if let Some(url) = banner
            && let ImageStatus::Ready(loaded) = ImageStore::get_banner(&url, cx)
        {
            return img(ImageSource::Render(loaded.image))
                .id("player-offline-banner")
                .debug_selector(|| "player-offline-banner".into())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element();
        }

        let present = |value: &String| !value.is_empty();
        let channel = self.session.read(cx).channel(&self.login);
        let name = channel
            .and_then(|channel| channel.display_name.clone())
            .filter(present)
            .or_else(|| {
                self.profile
                    .as_ref()
                    .map(|profile| profile.display_name.clone())
                    .filter(present)
            })
            .unwrap_or_else(|| self.login.clone());
        let avatar = channel
            .and_then(|channel| channel.profile_image_url.clone())
            .filter(present)
            .or_else(|| {
                self.profile
                    .as_ref()
                    .map(|profile| profile.profile_image_url.clone())
                    .filter(present)
            });
        div()
            .debug_selector(|| "player-offline".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_center()
            .child(channel_avatar(&self.login, avatar.as_deref(), px(64.), cx))
            .child(
                div()
                    .tw_text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(white())
                    .child(format!("{name} is offline")),
            )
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
        if let Some(next_frame) = self.pending_frame.take() {
            self.presented_frames += 1;
            if let Some(prev) = self.current_frame.replace(next_frame) {
                cx.drop_image(prev, Some(window));
            }
        }

        let mpv_surface = self.mpv.as_ref().map(MpvPlayer::surface);
        let last_size = self.last_target_size.clone();
        let size_tracker = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _| {
                let scale = window.scale_factor();
                let w = (f32::from(bounds.size.width) * scale).round().max(64.0) as u32;
                let h = (f32::from(bounds.size.height) * scale).round().max(36.0) as u32;
                if last_size.replace((w, h)) != (w, h)
                    && let Some(ref surface) = mpv_surface
                {
                    surface.set_target_size(w, h);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let show_controls =
            self.controls_visible || self.offline || self.stats.paused || self.menu.get().is_some();
        let settings_menu = self.render_settings_menu(window, cx);

        let video_area = div()
            .id(SharedString::from(format!("player-video-{}", self.login)))
            .debug_selector(|| "player-video".into())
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
                    if event.click_count == 2 {
                        cx.emit(PlayerTileEvent::ToggleFullscreen(tile.login.clone()));
                    }
                }),
            )
            .child(size_tracker)
            .map(|this| match &self.current_frame {
                _ if self.offline => this.child(self.render_offline(cx)),
                Some(frame) => this.child(
                    img(ImageSource::Render(frame.clone()))
                        .debug_selector(|| "player-frame".into())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
                None => this.child(self.render_placeholder(cx)),
            })
            .when(
                self.stats.buffering && self.current_frame.is_some() && !self.offline,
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
            .when(!self.offline, |this| {
                this.children(self.render_caption(show_controls, window))
            })
            .when(self.stats_visible, |this| {
                this.child(self.render_stats_hud(cx))
            })
            .when(show_controls, |this| {
                this.child(self.render_controls_overlay(window, cx))
            })
            .children(settings_menu.map(|m| deferred(m).with_priority(layers::POPUP)));

        div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(self.header_visible(), |this| {
                this.child(self.render_pane_header(cx))
            })
            .child(video_area)
    }
}

fn option_label<T: PartialEq>(options: &[(T, &'static str)], current: T) -> &'static str {
    options
        .iter()
        .find_map(|(value, label)| (*value == current).then_some(*label))
        .unwrap_or_default()
}

fn menu_value(value: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .tw_text_xs()
        .text_color(cx.palette().muted_foreground)
        .child(value.into())
        .child(lucide("chevron-right").size(px(12.)))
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
