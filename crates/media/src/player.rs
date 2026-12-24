use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_double, c_int, c_void};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::MediaError;
use crate::ffi::{
    MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_NONE, MPV_EVENT_PROPERTY_CHANGE,
    MPV_EVENT_SHUTDOWN, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64, MPV_FORMAT_STRING,
    MPV_RENDER_API_TYPE_SW, MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
    MPV_RENDER_PARAM_INVALID, MPV_RENDER_PARAM_SKIP_RENDERING, MPV_RENDER_PARAM_SW_FORMAT,
    MPV_RENDER_PARAM_SW_POINTER, MPV_RENDER_PARAM_SW_SIZE, MPV_RENDER_PARAM_SW_STRIDE,
    MPV_RENDER_UPDATE_FRAME, MpvEventProperty, MpvHandle, MpvLibrary, MpvRenderContext,
    MpvRenderParam, cstring, load,
};
use crate::stream_bridge::{ByteStreamBridge, PROTOCOL_NAME, ProtocolHolder, stream_cb_open_ro};
use crate::surface::{SoftwareSurface, VideoFrame, VideoSurface};

const PROP_PAUSE: u64 = 1;
const PROP_MUTE: u64 = 2;
const PROP_VOLUME: u64 = 3;
const PROP_CACHE_DURATION: u64 = 4;
const PROP_PAUSED_FOR_CACHE: u64 = 5;
const PROP_VIDEO_WIDTH: u64 = 6;
const PROP_VIDEO_HEIGHT: u64 = 7;
const PROP_ESTIMATED_FPS: u64 = 8;
const PROP_VIDEO_BITRATE: u64 = 9;
const PROP_AUDIO_BITRATE: u64 = 10;
const PROP_HWDEC_CURRENT: u64 = 11;
const PROP_CORE_IDLE: u64 = 12;
const PROP_TRACK_COUNT: u64 = 13;
const PROP_SUB_TEXT: u64 = 14;

const CATCHUP_HIGH_WATER_SECS: f64 = 3.2;
const CATCHUP_LOW_WATER_SECS: f64 = 1.6;
const CATCHUP_SPEED: f64 = 1.04;
const CATCHUP_STARTUP_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct PlayerConfig {
    pub initial_muted: bool,
    pub initial_volume: f64,
    pub low_latency_catchup: bool,
    pub loudness_normalization: bool,
    pub hardware_decoding: bool,
    pub audio_enabled: bool,
    pub captions_enabled: bool,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            initial_muted: false,
            initial_volume: 100.0,
            low_latency_catchup: true,
            loudness_normalization: false,
            hardware_decoding: true,
            audio_enabled: true,
            captions_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlayerStats {
    pub paused: bool,
    pub muted: bool,
    pub volume: f64,
    pub speed: f64,
    pub buffering: bool,
    pub core_idle: bool,
    pub cache_duration_secs: f64,
    pub video_width: u32,
    pub video_height: u32,
    pub fps: f64,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_kbps: u32,
    pub hwdec: String,
    pub frames_rendered: u64,
    pub render_width: u32,
    pub render_height: u32,
    pub catching_up: bool,
    pub captions_available: bool,
    pub caption: Option<Arc<str>>,
}

enum Command {
    LoadStream(ByteStreamBridge),
    LoadUrl(String),
    Stop,
    SetPaused(bool),
    SetMuted(bool),
    SetVolume(f64),
    SetSpeed(f64),
    SetLoudnessNormalization(bool),
    SetLowLatencyCatchup(bool),
    SetCaptionsEnabled(bool),
    Shutdown,
}

struct WakeState {
    commands: Mutex<VecDeque<Command>>,
    render_dirty: AtomicBool,
    shutdown: AtomicBool,
    cv_lock: Mutex<()>,
    cv: Condvar,
}

impl WakeState {
    fn new() -> Self {
        Self {
            commands: Mutex::new(VecDeque::new()),
            render_dirty: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            cv_lock: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    fn push_command(&self, cmd: Command) {
        self.commands.lock().push_back(cmd);
        self.notify();
    }

    fn mark_render_dirty(&self) {
        self.render_dirty.store(true, Ordering::Release);
        self.notify();
    }

    fn notify(&self) {
        let _guard = self.cv_lock.lock();
        self.cv.notify_one();
    }
}

unsafe extern "C" fn on_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let wake = unsafe { &*(cb_ctx as *const WakeState) };
    wake.mark_render_dirty();
}

pub type FrameCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct StreamLoader(Arc<WakeState>);

impl StreamLoader {
    pub fn load_stream(&self, bridge: ByteStreamBridge) {
        self.0.push_command(Command::LoadStream(bridge));
    }
}

pub struct MpvPlayer {
    surface: Arc<SoftwareSurface>,
    stats: Arc<Mutex<PlayerStats>>,
    wake: Arc<WakeState>,
    protocol: Arc<ProtocolHolder>,
    thread: Option<JoinHandle<()>>,
}

impl MpvPlayer {
    pub fn spawn(
        label: &str,
        config: PlayerConfig,
        on_frame: Option<FrameCallback>,
    ) -> Result<Self, MediaError> {
        let lib = load()?;
        let surface = Arc::new(SoftwareSurface::default());
        let stats = Arc::new(Mutex::new(PlayerStats {
            muted: config.initial_muted,
            volume: config.initial_volume.clamp(0.0, 100.0),
            speed: 1.0,
            core_idle: true,
            ..Default::default()
        }));
        let wake = Arc::new(WakeState::new());
        let protocol = Arc::new(ProtocolHolder::new());

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), MediaError>>(1);

        let surface_clone = surface.clone();
        let stats_clone = stats.clone();
        let wake_clone = wake.clone();
        let protocol_clone = protocol.clone();

        let thread_name = format!("peepochat-mpv-{label}");
        let thread = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                run_player_thread(
                    lib,
                    config,
                    surface_clone,
                    stats_clone,
                    wake_clone,
                    protocol_clone,
                    on_frame,
                    ready_tx,
                );
            })
            .map_err(|err| MediaError::InitFailed(err.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                surface,
                stats,
                wake,
                protocol,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(MediaError::InitFailed(
                    "mpv worker exited during initialization".into(),
                ))
            }
        }
    }

    pub fn surface(&self) -> Arc<SoftwareSurface> {
        self.surface.clone()
    }

    pub fn stream_loader(&self) -> StreamLoader {
        StreamLoader(self.wake.clone())
    }

    pub fn load_stream(&self, bridge: ByteStreamBridge) {
        self.stream_loader().load_stream(bridge);
    }

    pub fn load_url(&self, url: impl Into<String>) {
        self.wake.push_command(Command::LoadUrl(url.into()));
    }

    pub fn close(mut self) {
        self.request_shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    fn request_shutdown(&self) {
        self.wake.shutdown.store(true, Ordering::Release);
        self.protocol.clear();
        self.wake.push_command(Command::Shutdown);
    }

    pub fn stop(&self) {
        self.protocol.clear();
        self.wake.push_command(Command::Stop);
    }

    pub fn set_paused(&self, paused: bool) {
        self.wake.push_command(Command::SetPaused(paused));
    }

    pub fn set_muted(&self, muted: bool) {
        self.wake.push_command(Command::SetMuted(muted));
    }

    pub fn set_volume(&self, volume: f64) {
        self.wake
            .push_command(Command::SetVolume(volume.clamp(0.0, 100.0)));
    }

    pub fn set_speed(&self, speed: f64) {
        self.wake
            .push_command(Command::SetSpeed(speed.clamp(0.25, 2.0)));
    }

    pub fn set_loudness_normalization(&self, enabled: bool) {
        self.wake
            .push_command(Command::SetLoudnessNormalization(enabled));
    }

    pub fn set_low_latency_catchup(&self, enabled: bool) {
        self.wake
            .push_command(Command::SetLowLatencyCatchup(enabled));
    }

    pub fn set_captions_enabled(&self, enabled: bool) {
        self.wake.push_command(Command::SetCaptionsEnabled(enabled));
    }

    pub fn caption(&self) -> Option<Arc<str>> {
        self.stats.lock().caption.clone()
    }

    pub fn stats(&self) -> PlayerStats {
        self.stats.lock().clone()
    }
}

impl VideoSurface for MpvPlayer {
    fn latest_frame(&self) -> Option<Arc<VideoFrame>> {
        self.surface.latest_frame()
    }

    fn set_target_size(&self, width: u32, height: u32) {
        self.surface.set_target_size(width, height);
        self.wake.mark_render_dirty();
    }

    fn set_visible(&self, visible: bool) {
        self.surface.set_visible(visible);
        self.wake.mark_render_dirty();
    }

    fn set_max_fps(&self, max_fps: u32) {
        self.surface.set_max_fps(max_fps);
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

struct MpvInstance {
    lib: Arc<MpvLibrary>,
    protocol: Arc<ProtocolHolder>,
    mpv: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
}

impl Drop for MpvInstance {
    fn drop(&mut self) {
        self.protocol.clear();
        unsafe {
            if !self.render_ctx.is_null() {
                (self.lib.mpv_render_context_set_update_callback)(
                    self.render_ctx,
                    None,
                    ptr::null_mut(),
                );
                (self.lib.mpv_render_context_free)(self.render_ctx);
            }
            (self.lib.mpv_terminate_destroy)(self.mpv);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_player_thread(
    lib: Arc<MpvLibrary>,
    config: PlayerConfig,
    surface: Arc<SoftwareSurface>,
    stats: Arc<Mutex<PlayerStats>>,
    wake: Arc<WakeState>,
    protocol: Arc<ProtocolHolder>,
    on_frame: Option<FrameCallback>,
    ready_tx: std::sync::mpsc::SyncSender<Result<(), MediaError>>,
) {
    let mpv = unsafe { (lib.mpv_create)() };
    if mpv.is_null() {
        let _ = ready_tx.send(Err(MediaError::InitFailed(
            "mpv_create returned null".into(),
        )));
        return;
    }
    let mut instance = MpvInstance {
        lib: lib.clone(),
        protocol: protocol.clone(),
        mpv,
        render_ctx: ptr::null_mut(),
    };

    if let Err(err) = configure_mpv(&lib, mpv, &config) {
        let _ = ready_tx.send(Err(err));
        return;
    }

    let init_rc = unsafe { (lib.mpv_initialize)(mpv) };
    if let Err(err) = lib.check(init_rc) {
        let _ = ready_tx.send(Err(MediaError::InitFailed(err.to_string())));
        return;
    }

    let proto_name = cstring(PROTOCOL_NAME).expect("static protocol name");
    let proto_rc = unsafe {
        (lib.mpv_stream_cb_add_ro)(
            mpv,
            proto_name.as_ptr(),
            Arc::as_ptr(&protocol) as *mut c_void,
            stream_cb_open_ro,
        )
    };
    if let Err(err) = lib.check(proto_rc) {
        let _ = ready_tx.send(Err(MediaError::InitFailed(err.to_string())));
        return;
    }

    observe_properties(&lib, mpv);

    let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_API_TYPE,
            data: MPV_RENDER_API_TYPE_SW.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];

    let render_rc =
        unsafe { (lib.mpv_render_context_create)(&mut render_ctx, mpv, params.as_mut_ptr()) };
    if let Err(err) = lib.check(render_rc) {
        let _ = ready_tx.send(Err(MediaError::RenderInitFailed(err.to_string())));
        return;
    }
    instance.render_ctx = render_ctx;

    unsafe {
        (lib.mpv_render_context_set_update_callback)(
            render_ctx,
            Some(on_render_update),
            Arc::as_ptr(&wake) as *mut c_void,
        );
    }

    let _ = ready_tx.send(Ok(()));

    let mut low_latency_catchup = config.low_latency_catchup;
    let mut manual_speed: f64 = 1.0;
    let mut captions_enabled = config.captions_enabled;
    let mut caption_track: Option<i64> = None;
    let mut catching_up = false;
    let mut use_bgra_format = true;
    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut stream_started_at = Instant::now();

    'main: loop {
        loop {
            let next_cmd = wake.commands.lock().pop_front();
            let Some(cmd) = next_cmd else {
                break;
            };
            match cmd {
                Command::Shutdown => break 'main,
                Command::LoadStream(bridge) => {
                    let uri = protocol.activate(bridge);
                    caption_track = None;
                    clear_captions(&stats);
                    stream_started_at = Instant::now();
                    catching_up = false;
                    let _ = set_property_double(&lib, mpv, "speed", manual_speed);
                    let _ = set_property_str(&lib, mpv, "demuxer-lavf-format", "");
                    let _ = run_command(&lib, mpv, &["loadfile", &uri, "replace"]);
                }
                Command::LoadUrl(url) => {
                    protocol.clear();
                    caption_track = None;
                    clear_captions(&stats);
                    stream_started_at = Instant::now();
                    catching_up = false;
                    let _ = set_property_double(&lib, mpv, "speed", manual_speed);
                    let _ = set_property_str(&lib, mpv, "demuxer-lavf-format", "");
                    let _ = run_command(&lib, mpv, &["loadfile", &url, "replace"]);
                }
                Command::Stop => {
                    protocol.clear();
                    caption_track = None;
                    clear_captions(&stats);
                    let _ = run_command(&lib, mpv, &["stop"]);
                    surface.clear_frame();
                }
                Command::SetPaused(paused) => {
                    let _ = set_property_flag(&lib, mpv, "pause", paused);
                    stats.lock().paused = paused;
                }
                Command::SetMuted(muted) => {
                    let _ = set_property_flag(&lib, mpv, "mute", muted);
                    stats.lock().muted = muted;
                }
                Command::SetVolume(volume) => {
                    let _ = set_property_double(&lib, mpv, "volume", volume);
                    stats.lock().volume = volume;
                }
                Command::SetSpeed(speed) => {
                    manual_speed = speed;
                    catching_up = false;
                    let _ = set_property_double(&lib, mpv, "speed", speed);
                    let mut st = stats.lock();
                    st.speed = speed;
                    st.catching_up = false;
                }
                Command::SetLoudnessNormalization(enabled) => {
                    let filter = if enabled {
                        "lavfi=[dynaudnorm=f=150:g=15]"
                    } else {
                        ""
                    };
                    let _ = set_property_str(&lib, mpv, "af", filter);
                }
                Command::SetLowLatencyCatchup(enabled) => {
                    low_latency_catchup = enabled;
                    if !enabled && catching_up {
                        catching_up = false;
                        let _ = set_property_double(&lib, mpv, "speed", manual_speed);
                        let mut st = stats.lock();
                        st.speed = manual_speed;
                        st.catching_up = false;
                    }
                }
                Command::SetCaptionsEnabled(enabled) => {
                    captions_enabled = enabled;
                    if let Some(track) = caption_track {
                        select_caption_track(&lib, mpv, enabled.then_some(track));
                    }
                    if !enabled {
                        stats.lock().caption = None;
                    }
                }
            }
        }

        let drained = drain_events(&lib, mpv, &stats);
        if drained.shutdown {
            break 'main;
        }
        if drained.tracks_changed {
            let track = find_caption_track(&lib, mpv);
            if track != caption_track {
                caption_track = track.filter(|track| {
                    select_caption_track(&lib, mpv, Some(*track));
                    let decodable = get_property_int(&lib, mpv, "sid") == Some(*track);
                    if !decodable || !captions_enabled {
                        select_caption_track(&lib, mpv, None);
                    }
                    decodable
                });
                let mut st = stats.lock();
                st.captions_available = caption_track.is_some();
                if caption_track.is_none() {
                    st.caption = None;
                }
            }
        }

        if low_latency_catchup
            && (manual_speed - 1.0).abs() < 0.01
            && stream_started_at.elapsed() >= CATCHUP_STARTUP_GRACE
        {
            let (paused, buffering, cache_secs) = {
                let st = stats.lock();
                (st.paused, st.buffering, st.cache_duration_secs)
            };
            if !paused && !buffering {
                if !catching_up && cache_secs > CATCHUP_HIGH_WATER_SECS {
                    catching_up = true;
                    let _ = set_property_double(&lib, mpv, "speed", CATCHUP_SPEED);
                    let mut st = stats.lock();
                    st.speed = CATCHUP_SPEED;
                    st.catching_up = true;
                } else if catching_up && cache_secs < CATCHUP_LOW_WATER_SECS {
                    catching_up = false;
                    let _ = set_property_double(&lib, mpv, "speed", 1.0);
                    let mut st = stats.lock();
                    st.speed = 1.0;
                    st.catching_up = false;
                }
            }
        }

        if wake.render_dirty.swap(false, Ordering::AcqRel) {
            let flags = unsafe { (lib.mpv_render_context_update)(render_ctx) };
            if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                let visible = surface.is_visible();
                let max_fps = surface.max_fps();
                let source_fps = stats.lock().fps;
                if !visible || !is_frame_due(last_render.elapsed(), source_fps, max_fps) {
                    skip_frame(&lib, render_ctx);
                } else {
                    let (w, h) = surface.target_size();
                    if let Some(bgra) =
                        render_sw_frame(&lib, render_ctx, w, h, &mut use_bgra_format)
                    {
                        last_render = Instant::now();
                        surface.publish_frame(w, h, bgra);
                        {
                            let mut st = stats.lock();
                            st.frames_rendered = st.frames_rendered.saturating_add(1);
                            st.render_width = w;
                            st.render_height = h;
                        }
                        if let Some(ref cb) = on_frame {
                            cb();
                        }
                    }
                }
            }
        }

        if wake.shutdown.load(Ordering::Acquire) {
            break 'main;
        }

        if !wake.render_dirty.load(Ordering::Acquire) && wake.commands.lock().is_empty() {
            let mut guard = wake.cv_lock.lock();
            if !wake.render_dirty.load(Ordering::Acquire)
                && wake.commands.lock().is_empty()
                && !wake.shutdown.load(Ordering::Acquire)
            {
                let _ = wake.cv.wait_for(&mut guard, Duration::from_millis(16));
            }
        }
    }

    drop(instance);
}

fn is_frame_due(since_last_shown: Duration, source_fps: f64, max_fps: u32) -> bool {
    if max_fps == 0 {
        return false;
    }
    if max_fps >= 60 || source_fps < 1.0 {
        return true;
    }
    // mpv hands over a frame once the previous one is on screen, so it is shown one source frame
    // from now. The extra half frame absorbs jitter.
    since_last_shown.as_secs_f64() + 1.5 / source_fps >= 1.0 / f64::from(max_fps)
}

fn clear_captions(stats: &Mutex<PlayerStats>) {
    let mut stats = stats.lock();
    stats.captions_available = false;
    stats.caption = None;
}

fn configure_mpv(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    config: &PlayerConfig,
) -> Result<(), MediaError> {
    let options: &[(&str, &str)] = &[
        ("vo", "libmpv"),
        ("config", "no"),
        ("terminal", "no"),
        ("osc", "no"),
        ("osd-level", "0"),
        ("input-default-bindings", "no"),
        ("input-vo-keyboard", "no"),
        ("idle", "yes"),
        ("keep-open", "no"),
        (
            "hwdec",
            if config.hardware_decoding {
                "auto-copy"
            } else {
                "no"
            },
        ),
        ("vd-lavc-threads", "0"),
        ("audio-buffer", "0.2"),
        ("stream-buffer-size", "128k"),
        ("cache", "yes"),
        ("demuxer-max-bytes", "16MiB"),
        ("demuxer-readahead-secs", "4.0"),
        ("cache-pause", "yes"),
        ("cache-pause-initial", "yes"),
        ("cache-pause-wait", "0.8"),
        ("video-sync", "audio"),
        ("video-timing-offset", "0.05"),
        ("audio-pitch-correction", "yes"),
        ("framedrop", "vo"),
        ("sws-scaler", "fast-bilinear"),
        ("sid", "no"),
        ("sub-auto", "no"),
        ("sub-visibility", "no"),
        ("mute", if config.initial_muted { "yes" } else { "no" }),
    ];

    for (key, value) in options {
        let _ = set_option_str(lib, mpv, key, value);
    }

    if cfg!(target_os = "linux") {
        // PulseAudio on a PipeWire server reports its delay in steps longer than a 60 fps frame.
        let _ = set_option_str(lib, mpv, "autosync", "30");
    }

    if !config.audio_enabled {
        let _ = set_option_str(lib, mpv, "ao", "null");
    }

    let vol = format!("{:.0}", config.initial_volume.clamp(0.0, 100.0));
    let _ = set_option_str(lib, mpv, "volume", &vol);

    if config.loudness_normalization {
        let _ = set_option_str(lib, mpv, "af", "lavfi=[dynaudnorm=f=150:g=15]");
    }

    Ok(())
}

fn observe_properties(lib: &MpvLibrary, mpv: *mut MpvHandle) {
    let props: &[(u64, &str, c_int)] = &[
        (PROP_PAUSE, "pause", MPV_FORMAT_FLAG),
        (PROP_MUTE, "mute", MPV_FORMAT_FLAG),
        (PROP_VOLUME, "volume", MPV_FORMAT_DOUBLE),
        (
            PROP_CACHE_DURATION,
            "demuxer-cache-duration",
            MPV_FORMAT_DOUBLE,
        ),
        (PROP_PAUSED_FOR_CACHE, "paused-for-cache", MPV_FORMAT_FLAG),
        (PROP_VIDEO_WIDTH, "video-params/w", MPV_FORMAT_INT64),
        (PROP_VIDEO_HEIGHT, "video-params/h", MPV_FORMAT_INT64),
        (PROP_ESTIMATED_FPS, "estimated-vf-fps", MPV_FORMAT_DOUBLE),
        (PROP_VIDEO_BITRATE, "video-bitrate", MPV_FORMAT_DOUBLE),
        (PROP_AUDIO_BITRATE, "audio-bitrate", MPV_FORMAT_DOUBLE),
        (PROP_HWDEC_CURRENT, "hwdec-current", MPV_FORMAT_STRING),
        (PROP_CORE_IDLE, "core-idle", MPV_FORMAT_FLAG),
        (PROP_TRACK_COUNT, "track-list/count", MPV_FORMAT_INT64),
        (PROP_SUB_TEXT, "sub-text", MPV_FORMAT_STRING),
    ];
    for &(id, name, fmt) in props {
        if let Ok(cname) = cstring(name) {
            unsafe {
                (lib.mpv_observe_property)(mpv, id, cname.as_ptr(), fmt);
            }
        }
    }
}

#[derive(Default)]
struct DrainedEvents {
    shutdown: bool,
    tracks_changed: bool,
}

fn drain_events(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    stats: &Mutex<PlayerStats>,
) -> DrainedEvents {
    let mut drained = DrainedEvents::default();
    loop {
        let ev_ptr = unsafe { (lib.mpv_wait_event)(mpv, 0.0) };
        if ev_ptr.is_null() {
            return drained;
        }
        let ev = unsafe { &*ev_ptr };
        match ev.event_id {
            MPV_EVENT_NONE => return drained,
            MPV_EVENT_SHUTDOWN => {
                drained.shutdown = true;
                return drained;
            }
            MPV_EVENT_FILE_LOADED => {
                drained.tracks_changed = true;
                stats.lock().core_idle = false;
            }
            MPV_EVENT_END_FILE => {
                stats.lock().core_idle = true;
            }
            MPV_EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
                let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                drained.tracks_changed |= ev.reply_userdata == PROP_TRACK_COUNT;
                apply_property_event(ev.reply_userdata, prop, stats);
            }
            _ => {}
        }
    }
}

fn apply_property_event(id: u64, prop: &MpvEventProperty, stats: &Mutex<PlayerStats>) {
    if prop.data.is_null() {
        if id == PROP_SUB_TEXT {
            stats.lock().caption = None;
        }
        return;
    }
    let mut st = stats.lock();
    match (id, prop.format) {
        (PROP_PAUSE, MPV_FORMAT_FLAG) => {
            st.paused = unsafe { *(prop.data as *const c_int) } != 0;
        }
        (PROP_MUTE, MPV_FORMAT_FLAG) => {
            st.muted = unsafe { *(prop.data as *const c_int) } != 0;
        }
        (PROP_VOLUME, MPV_FORMAT_DOUBLE) => {
            st.volume = unsafe { *(prop.data as *const c_double) };
        }
        (PROP_CACHE_DURATION, MPV_FORMAT_DOUBLE) => {
            st.cache_duration_secs = unsafe { *(prop.data as *const c_double) }.max(0.0);
        }
        (PROP_PAUSED_FOR_CACHE, MPV_FORMAT_FLAG) => {
            st.buffering = unsafe { *(prop.data as *const c_int) } != 0;
        }
        (PROP_VIDEO_WIDTH, MPV_FORMAT_INT64) => {
            st.video_width = unsafe { *(prop.data as *const i64) }.max(0) as u32;
        }
        (PROP_VIDEO_HEIGHT, MPV_FORMAT_INT64) => {
            st.video_height = unsafe { *(prop.data as *const i64) }.max(0) as u32;
        }
        (PROP_ESTIMATED_FPS, MPV_FORMAT_DOUBLE) => {
            st.fps = unsafe { *(prop.data as *const c_double) }.max(0.0);
        }
        (PROP_VIDEO_BITRATE, MPV_FORMAT_DOUBLE) => {
            st.video_bitrate_kbps =
                (unsafe { *(prop.data as *const c_double) }.max(0.0) / 1000.0).round() as u32;
        }
        (PROP_AUDIO_BITRATE, MPV_FORMAT_DOUBLE) => {
            st.audio_bitrate_kbps =
                (unsafe { *(prop.data as *const c_double) }.max(0.0) / 1000.0).round() as u32;
        }
        (PROP_HWDEC_CURRENT, MPV_FORMAT_STRING) => {
            let s_ptr = unsafe { *(prop.data as *const *const c_char) };
            if !s_ptr.is_null() {
                st.hwdec = unsafe { CStr::from_ptr(s_ptr) }
                    .to_string_lossy()
                    .into_owned();
            }
        }
        (PROP_CORE_IDLE, MPV_FORMAT_FLAG) => {
            st.core_idle = unsafe { *(prop.data as *const c_int) } != 0;
        }
        (PROP_SUB_TEXT, MPV_FORMAT_STRING) => {
            let text = unsafe { *(prop.data as *const *const c_char) };
            st.caption = (!text.is_null())
                .then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy())
                .and_then(|text| clean_caption(&text));
        }
        _ => {}
    }
}

fn clean_caption(text: &str) -> Option<Arc<str>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n").into())
}

fn find_caption_track(lib: &MpvLibrary, mpv: *mut MpvHandle) -> Option<i64> {
    let count = get_property_int(lib, mpv, "track-list/count")?;
    (0..count)
        .find(|index| {
            get_property_string(lib, mpv, &format!("track-list/{index}/type")).as_deref()
                == Some("sub")
        })
        .and_then(|index| get_property_int(lib, mpv, &format!("track-list/{index}/id")))
}

fn select_caption_track(lib: &MpvLibrary, mpv: *mut MpvHandle, track: Option<i64>) {
    let value = track.map_or_else(|| "no".to_owned(), |track| track.to_string());
    let _ = set_property_str(lib, mpv, "sid", &value);
}

fn skip_frame(lib: &MpvLibrary, render_ctx: *mut MpvRenderContext) {
    let mut skip: c_int = 1;
    let mut block: c_int = 0;
    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SKIP_RENDERING,
            data: (&mut skip as *mut c_int) as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&mut block as *mut c_int) as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];
    unsafe {
        let _ = (lib.mpv_render_context_render)(render_ctx, params.as_mut_ptr());
        (lib.mpv_render_context_report_swap)(render_ctx);
    }
}

fn render_sw_frame(
    lib: &MpvLibrary,
    render_ctx: *mut MpvRenderContext,
    width: u32,
    height: u32,
    use_bgra_format: &mut bool,
) -> Option<Vec<u8>> {
    let stride = (width as usize) * 4;
    let mut buffer = vec![0u8; stride * (height as usize)];
    let mut size: [c_int; 2] = [width as c_int, height as c_int];
    let mut stride_val: usize = stride;
    let mut block: c_int = 1;

    let fmt_ptr = if *use_bgra_format {
        c"bgra".as_ptr()
    } else {
        c"bgr0".as_ptr()
    };

    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_SIZE,
            data: size.as_mut_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_FORMAT,
            data: fmt_ptr as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_STRIDE,
            data: (&mut stride_val as *mut usize) as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_POINTER,
            data: buffer.as_mut_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&mut block as *mut c_int) as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];

    let mut rc = unsafe { (lib.mpv_render_context_render)(render_ctx, params.as_mut_ptr()) };
    if rc < 0 && *use_bgra_format {
        *use_bgra_format = false;
        params[1].data = c"bgr0".as_ptr() as *mut c_void;
        rc = unsafe { (lib.mpv_render_context_render)(render_ctx, params.as_mut_ptr()) };
    }

    if rc < 0 {
        return None;
    }

    unsafe {
        (lib.mpv_render_context_report_swap)(render_ctx);
    }

    if !*use_bgra_format {
        for pixel in buffer.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }

    Some(buffer)
}

fn set_option_str(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    name: &str,
    value: &str,
) -> Result<(), MediaError> {
    let k = cstring(name)?;
    let v = cstring(value)?;
    let rc = unsafe { (lib.mpv_set_option_string)(mpv, k.as_ptr(), v.as_ptr()) };
    lib.check(rc)
}

fn set_property_str(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    name: &str,
    value: &str,
) -> Result<(), MediaError> {
    let k = cstring(name)?;
    let v = cstring(value)?;
    let rc = unsafe { (lib.mpv_set_property_string)(mpv, k.as_ptr(), v.as_ptr()) };
    lib.check(rc)
}

fn get_property_int(lib: &MpvLibrary, mpv: *mut MpvHandle, name: &str) -> Option<i64> {
    let k = cstring(name).ok()?;
    let mut value: i64 = 0;
    let rc = unsafe {
        (lib.mpv_get_property)(
            mpv,
            k.as_ptr(),
            MPV_FORMAT_INT64,
            (&mut value as *mut i64) as *mut c_void,
        )
    };
    (rc >= 0).then_some(value)
}

fn get_property_string(lib: &MpvLibrary, mpv: *mut MpvHandle, name: &str) -> Option<String> {
    let k = cstring(name).ok()?;
    let value = unsafe { (lib.mpv_get_property_string)(mpv, k.as_ptr()) };
    if value.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned();
    unsafe { (lib.mpv_free)(value as *mut c_void) };
    Some(text)
}

fn set_property_flag(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    name: &str,
    value: bool,
) -> Result<(), MediaError> {
    let k = cstring(name)?;
    let mut flag: c_int = i32::from(value);
    let rc = unsafe {
        (lib.mpv_set_property)(
            mpv,
            k.as_ptr(),
            MPV_FORMAT_FLAG,
            (&mut flag as *mut c_int) as *mut c_void,
        )
    };
    lib.check(rc)
}

fn set_property_double(
    lib: &MpvLibrary,
    mpv: *mut MpvHandle,
    name: &str,
    mut value: f64,
) -> Result<(), MediaError> {
    let k = cstring(name)?;
    let rc = unsafe {
        (lib.mpv_set_property)(
            mpv,
            k.as_ptr(),
            MPV_FORMAT_DOUBLE,
            (&mut value as *mut c_double) as *mut c_void,
        )
    };
    lib.check(rc)
}

fn run_command(lib: &MpvLibrary, mpv: *mut MpvHandle, args: &[&str]) -> Result<(), MediaError> {
    let cstrings: Vec<_> = args
        .iter()
        .map(|arg| cstring(arg))
        .collect::<Result<_, _>>()?;
    let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(ptr::null());
    let rc = unsafe { (lib.mpv_command)(mpv, ptrs.as_ptr()) };
    lib.check(rc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn spawns_renders_a_frame_and_shuts_down_cleanly_when_libmpv_available() {
        if !crate::is_available() {
            return;
        }
        let frames_notified = Arc::new(AtomicUsize::new(0));
        let notified_clone = frames_notified.clone();
        let config = PlayerConfig {
            initial_muted: true,
            audio_enabled: false,
            hardware_decoding: false,
            ..Default::default()
        };
        let player = MpvPlayer::spawn(
            "test",
            config,
            Some(Arc::new(move || {
                notified_clone.fetch_add(1, Ordering::Relaxed);
            })),
        )
        .expect("spawn mpv player");
        player.set_target_size(320, 180);
        player.load_url(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/captions.ts"
        ));

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(frame) = player.latest_frame() {
                assert_eq!(frame.width, 320);
                assert_eq!(frame.height, 180);
                assert_eq!(frame.bgra.len(), 320 * 180 * 4);
                assert!(frame.bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
                assert!(frames_notified.load(Ordering::Relaxed) >= 1);
                player.close();
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("expected libmpv to render at least one BGRA frame");
    }

    fn shown_per_second(source_fps: f64, max_fps: u32) -> usize {
        let mut last_shown = -1.0;
        let mut shown = 0;
        for frame in 0..source_fps as u32 {
            let displayed_at = f64::from(frame) / source_fps;
            let received_at = displayed_at - 1.0 / source_fps;
            let since_last = Duration::from_secs_f64((received_at - last_shown).max(0.0));
            if is_frame_due(since_last, source_fps, max_fps) {
                last_shown = displayed_at;
                shown += 1;
            }
        }
        shown
    }

    #[test]
    fn frame_cap_keeps_an_even_share_of_frames() {
        assert_eq!(shown_per_second(60.0, 60), 60);
        assert_eq!(shown_per_second(60.0, 30), 30);
        assert_eq!(shown_per_second(50.0, 30), 25);
        assert_eq!(shown_per_second(30.0, 30), 30);
        assert_eq!(shown_per_second(60.0, 0), 0);
        assert!(is_frame_due(Duration::ZERO, 0.0, 30));
    }

    #[test]
    fn cleans_caption_rows() {
        assert_eq!(
            clean_caption("  HELLO CHAT \n\n  SECOND LINE").as_deref(),
            Some("HELLO CHAT\nSECOND LINE")
        );
        assert_eq!(clean_caption(" \n "), None);
    }

    fn play_captions(enabled: bool) -> (bool, Vec<Arc<str>>) {
        let config = PlayerConfig {
            initial_muted: true,
            audio_enabled: false,
            hardware_decoding: false,
            captions_enabled: enabled,
            ..Default::default()
        };
        let player = MpvPlayer::spawn("captions", config, None).expect("spawn mpv player");
        player.set_target_size(64, 36);
        player.load_url(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/captions.ts"
        ));
        let mut available = false;
        let mut captions: Vec<Arc<str>> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut started = false;
        while Instant::now() < deadline {
            let stats = player.stats();
            available |= stats.captions_available;
            if let Some(caption) = stats.caption
                && captions.last() != Some(&caption)
            {
                captions.push(caption);
            }
            started |= stats.frames_rendered > 0;
            if started && stats.core_idle && !stats.buffering {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        player.close();
        (available, captions)
    }

    #[test]
    fn embedded_captions_are_read_only_while_enabled() {
        if !crate::is_available() {
            return;
        }
        let ((available, captions), (still_available, hidden)) = thread::scope(|scope| {
            let shown = scope.spawn(|| play_captions(true));
            let hidden = scope.spawn(|| play_captions(false));
            (shown.join().unwrap(), hidden.join().unwrap())
        });
        assert_eq!(available, still_available);
        assert!(hidden.is_empty());
        if available {
            assert!(captions.iter().any(|text| &**text == "HELLO CHAT"));
            assert!(
                captions
                    .iter()
                    .any(|text| &**text == "HELLO CHAT\nSECOND LINE")
            );
        } else {
            assert!(captions.is_empty());
        }
        eprintln!("captions available: {available}");
    }
}
