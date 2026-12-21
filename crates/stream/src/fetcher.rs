use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use parking_lot::Mutex;
use tokio::sync::{mpsc, watch};
use url::Url;

use crate::StreamError;
use crate::gql::{
    PlayerType, build_usher_url_at, fetch_playback_access_token_at, normalize_channel,
};
use crate::hls::{
    MediaPlaylist, StreamQuality, parse_master_playlist, parse_media_playlist, select_quality,
};
use crate::proxy::{ProxyClients, ProxyConfig};
use crate::ring::SegmentRingBuffer;

const DEFAULT_GQL_ENDPOINT: &str = "https://gql.twitch.tv/gql";
const DEFAULT_USHER_BASE: &str = "https://usher.ttvnw.net/api/channel/hls";
const SEEN_CAPACITY: usize = 256;
const MAX_RING_SEGMENT_BYTES: usize = 16 * 1024 * 1024;

pub trait StreamSink: Send + Sync + 'static {
    fn push_bytes(&self, bytes: &[u8]) -> bool;
    fn finish(&self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamState {
    Connecting,
    Live,
    AdSkipped,
    Reconnecting,
    Offline,
    Error(String),
    Stopped,
}

#[derive(Debug, Clone)]
pub struct StreamTelemetry {
    pub state: StreamState,
    pub qualities: Vec<StreamQuality>,
    pub active_quality: Option<String>,
    pub ad_segments_skipped: u64,
    pub bytes_received: u64,
    pub bitrate_kbps: u32,
    pub estimated_latency_ms: Option<u32>,
    pub using_backup_stream: bool,
    pub using_proxy: bool,
    pub low_latency: bool,
    pub buffered_clip_secs: f64,
}

impl Default for StreamTelemetry {
    fn default() -> Self {
        Self {
            state: StreamState::Connecting,
            qualities: Vec::new(),
            active_quality: None,
            ad_segments_skipped: 0,
            bytes_received: 0,
            bitrate_kbps: 0,
            estimated_latency_ms: None,
            using_backup_stream: false,
            using_proxy: false,
            low_latency: true,
            buffered_clip_secs: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StreamConfig {
    pub channel: String,
    pub preferred_quality: String,
    pub low_latency: bool,
    pub ad_filtering_enabled: bool,
    pub proxy: ProxyConfig,
    pub web_auth_token: Option<String>,
    pub gql_endpoint: Option<String>,
    pub usher_base: Option<String>,
}

impl StreamConfig {
    pub fn new(channel: impl Into<String>) -> Self {
        Self {
            channel: channel.into(),
            preferred_quality: "auto".to_owned(),
            low_latency: true,
            ad_filtering_enabled: true,
            proxy: ProxyConfig::Direct,
            web_auth_token: None,
            gql_endpoint: None,
            usher_base: None,
        }
    }
}

#[derive(Debug)]
pub enum StreamCommand {
    SetQuality(String),
    Reload,
    Stop,
}

pub struct StreamHandle {
    cmd_tx: mpsc::UnboundedSender<StreamCommand>,
    telemetry_rx: watch::Receiver<StreamTelemetry>,
    ring: Arc<Mutex<SegmentRingBuffer>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl StreamHandle {
    pub fn spawn(
        rt: &tokio::runtime::Handle,
        config: StreamConfig,
        sink: Arc<dyn StreamSink>,
    ) -> Result<Self, StreamError> {
        let channel = normalize_channel(&config.channel)?;
        let clients = ProxyClients::build(&config.proxy)?;
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let initial = StreamTelemetry {
            state: StreamState::Connecting,
            using_proxy: config.proxy.is_proxied(),
            low_latency: config.low_latency,
            ..Default::default()
        };
        let (telemetry_tx, telemetry_rx) = watch::channel(initial);
        let ring = Arc::new(Mutex::new(SegmentRingBuffer::default()));
        let ring_clone = ring.clone();
        let mut normalized_config = config;
        normalized_config.channel = channel;

        let task = rt.spawn(async move {
            run_fetcher(
                normalized_config,
                clients,
                sink,
                cmd_rx,
                telemetry_tx,
                ring_clone,
            )
            .await;
        });

        Ok(Self {
            cmd_tx,
            telemetry_rx,
            ring,
            task: Some(task),
        })
    }

    pub fn set_quality(&self, quality: impl Into<String>) {
        let _ = self.cmd_tx.send(StreamCommand::SetQuality(quality.into()));
    }

    pub fn reload(&self) {
        let _ = self.cmd_tx.send(StreamCommand::Reload);
    }

    pub fn stop(&self) {
        let _ = self.cmd_tx.send(StreamCommand::Stop);
    }

    pub fn telemetry(&self) -> StreamTelemetry {
        self.telemetry_rx.borrow().clone()
    }

    pub fn subscribe_telemetry(&self) -> watch::Receiver<StreamTelemetry> {
        self.telemetry_rx.clone()
    }

    pub fn save_clip(&self, path: &Path, seconds: f64) -> Result<usize, StreamError> {
        self.ring.lock().save_clip_to_path(path, seconds)
    }

    pub fn export_clip_bytes(&self, seconds: f64) -> (Vec<u8>, bool) {
        let guard = self.ring.lock();
        (guard.export_last_seconds(seconds), guard.is_fmp4())
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(StreamCommand::Stop);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

struct SeenSet {
    order: VecDeque<String>,
    set: HashSet<String>,
    last_sequence: Option<u64>,
}

impl SeenSet {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(SEEN_CAPACITY),
            set: HashSet::with_capacity(SEEN_CAPACITY),
            last_sequence: None,
        }
    }

    fn is_seen(&self, sequence: u64, url: &str) -> bool {
        self.last_sequence.is_some_and(|last| sequence <= last) || self.set.contains(url)
    }

    fn mark_seen(&mut self, sequence: u64, url: String) {
        self.last_sequence = Some(
            self.last_sequence
                .map_or(sequence, |prev| prev.max(sequence)),
        );
        if self.set.contains(&url) {
            return;
        }
        if self.order.len() >= SEEN_CAPACITY
            && let Some(oldest) = self.order.pop_front()
        {
            self.set.remove(&oldest);
        }
        self.set.insert(url.clone());
        self.order.push_back(url);
    }

    fn check_sequence_reset(&mut self, playlist: &MediaPlaylist) {
        let Some(last) = self.last_sequence else {
            return;
        };
        let highest_in_playlist = playlist
            .prefetch_segments
            .last()
            .map(|p| p.sequence)
            .or_else(|| playlist.segments.last().map(|s| s.sequence));
        if let Some(highest) = highest_in_playlist
            && highest.saturating_add(16) < last
        {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.set.clear();
        self.last_sequence = None;
    }
}

struct BitrateWindow {
    samples: VecDeque<(Instant, usize)>,
}

impl BitrateWindow {
    fn new() -> Self {
        Self {
            samples: VecDeque::new(),
        }
    }

    fn record(&mut self, bytes: usize) -> u32 {
        let now = Instant::now();
        self.samples.push_back((now, bytes));
        let cutoff = now.checked_sub(Duration::from_secs(6)).unwrap_or(now);
        while let Some((ts, _)) = self.samples.front() {
            if *ts < cutoff {
                self.samples.pop_front();
            } else {
                break;
            }
        }
        let total_bytes: usize = self.samples.iter().map(|(_, b)| *b).sum();
        let span = self
            .samples
            .front()
            .map(|(ts, _)| now.duration_since(*ts).as_secs_f64())
            .unwrap_or(0.0)
            .max(1.0);
        ((total_bytes as f64 * 8.0) / span / 1000.0).round() as u32
    }
}

async fn run_fetcher(
    mut config: StreamConfig,
    clients: ProxyClients,
    sink: Arc<dyn StreamSink>,
    mut cmd_rx: mpsc::UnboundedReceiver<StreamCommand>,
    telemetry_tx: watch::Sender<StreamTelemetry>,
    ring: Arc<Mutex<SegmentRingBuffer>>,
) {
    let mut backoff_ms: u64 = 500;
    let mut bitrate = BitrateWindow::new();

    'outer: loop {
        telemetry_tx.send_modify(|t| {
            if !matches!(t.state, StreamState::Offline) {
                t.state = StreamState::Connecting;
            }
            t.using_backup_stream = false;
        });

        let qualities = match fetch_master_qualities(&config, &clients, PlayerType::Site).await {
            Ok(q) => {
                backoff_ms = 500;
                q
            }
            Err(StreamError::Offline) => {
                telemetry_tx.send_modify(|t| {
                    t.state = StreamState::Offline;
                    t.qualities.clear();
                    t.active_quality = None;
                });
                if wait_or_command(&mut cmd_rx, &mut config, Duration::from_secs(10)).await
                    == LoopControl::Stop
                {
                    break 'outer;
                }
                continue 'outer;
            }
            Err(err) => {
                tracing::warn!(channel = %config.channel, %err, "master playlist fetch failed");
                telemetry_tx.send_modify(|t| {
                    t.state = StreamState::Error(err.to_string());
                });
                let wait = Duration::from_millis(backoff_ms);
                backoff_ms = (backoff_ms * 2).min(8000);
                if wait_or_command(&mut cmd_rx, &mut config, wait).await == LoopControl::Stop {
                    break 'outer;
                }
                continue 'outer;
            }
        };

        let Some(selected) = select_quality(&qualities, &config.preferred_quality).cloned() else {
            telemetry_tx
                .send_modify(|t| t.state = StreamState::Error("no playable quality".into()));
            break 'outer;
        };

        let mut primary_url = selected.url.clone();
        let mut active_quality_label = selected.display_label();
        let mut backup_url: Option<String> = None;
        let mut sent_init_uri: Option<String> = None;
        let mut seen = SeenSet::new();
        let mut backup_seen = SeenSet::new();
        let mut initialized = false;
        let mut backup_initialized = false;
        let mut consecutive_poll_errors: u32 = 0;

        telemetry_tx.send_modify(|t| {
            t.qualities = qualities.clone();
            t.active_quality = Some(active_quality_label.clone());
        });

        loop {
            let poll_started = Instant::now();
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    StreamCommand::Stop => break 'outer,
                    StreamCommand::Reload => {
                        ring.lock().clear();
                        continue 'outer;
                    }
                    StreamCommand::SetQuality(pref) => {
                        config.preferred_quality = pref;
                        if let Some(next_q) = select_quality(&qualities, &config.preferred_quality)
                        {
                            let next_label = next_q.display_label();
                            if next_q.url != primary_url {
                                primary_url = next_q.url.clone();
                                active_quality_label = next_label.clone();
                                backup_url = None;
                                sent_init_uri = None;
                                seen.clear();
                                backup_seen.clear();
                                initialized = false;
                                backup_initialized = false;
                                telemetry_tx.send_modify(|t| {
                                    t.active_quality = Some(next_label);
                                    t.using_backup_stream = false;
                                });
                            }
                        }
                    }
                }
            }

            let primary_playlist = match fetch_media_playlist(&clients.direct, &primary_url).await {
                Ok(pl) => {
                    consecutive_poll_errors = 0;
                    pl
                }
                Err(PlaylistFetchError::Expired) => {
                    telemetry_tx.send_modify(|t| t.state = StreamState::Reconnecting);
                    continue 'outer;
                }
                Err(PlaylistFetchError::Offline) => {
                    telemetry_tx.send_modify(|t| t.state = StreamState::Offline);
                    continue 'outer;
                }
                Err(PlaylistFetchError::Transient(msg)) => {
                    consecutive_poll_errors += 1;
                    tracing::debug!(channel = %config.channel, %msg, "media playlist poll failed");
                    if consecutive_poll_errors >= 4 {
                        telemetry_tx.send_modify(|t| t.state = StreamState::Reconnecting);
                        continue 'outer;
                    }
                    if wait_or_command(&mut cmd_rx, &mut config, Duration::from_millis(600)).await
                        == LoopControl::Stop
                    {
                        break 'outer;
                    }
                    continue;
                }
            };

            if primary_playlist.is_endlist {
                telemetry_tx.send_modify(|t| t.state = StreamState::Offline);
                continue 'outer;
            }

            if !initialized {
                seed_initial_seen(&primary_playlist, &mut seen, config.low_latency);
                initialized = true;
            } else {
                seen.check_sequence_reset(&primary_playlist);
            }

            let unseen_primary_ads = primary_playlist
                .segments
                .iter()
                .filter(|s| s.is_ad && !seen.is_seen(s.sequence, &s.url))
                .count();
            let unseen_primary_live = primary_playlist
                .segments
                .iter()
                .filter(|s| !s.is_ad && !seen.is_seen(s.sequence, &s.url))
                .count();

            let ads_blocking_primary = config.ad_filtering_enabled
                && (unseen_primary_ads > 0
                    || (primary_playlist.has_ad_daterange && unseen_primary_live == 0));

            let mut pushed_any = false;

            if ads_blocking_primary || backup_url.is_some() {
                if ads_blocking_primary {
                    for seg in &primary_playlist.segments {
                        if seg.is_ad && !seen.is_seen(seg.sequence, &seg.url) {
                            seen.mark_seen(seg.sequence, seg.url.clone());
                            telemetry_tx.send_modify(|t| {
                                t.ad_segments_skipped += 1;
                                t.state = StreamState::AdSkipped;
                            });
                        }
                    }
                }

                if backup_url.is_none() {
                    backup_url =
                        acquire_backup_variant(&config, &clients, &active_quality_label).await;
                    backup_seen.clear();
                    backup_initialized = false;
                }

                if let Some(ref b_url) = backup_url {
                    match fetch_media_playlist(&clients.direct, b_url).await {
                        Ok(backup_pl) if !backup_pl.is_endlist => {
                            if !backup_initialized {
                                seed_initial_seen(&backup_pl, &mut backup_seen, config.low_latency);
                                backup_initialized = true;
                            } else {
                                backup_seen.check_sequence_reset(&backup_pl);
                            }
                            let delivered = stream_playlist_segments(
                                &clients.direct,
                                &backup_pl,
                                &mut backup_seen,
                                &mut sent_init_uri,
                                config.low_latency,
                                true,
                                &sink,
                                &ring,
                                &mut bitrate,
                                &telemetry_tx,
                                true,
                            )
                            .await;
                            match delivered {
                                SegmentBatchOutcome::Pushed => {
                                    pushed_any = true;
                                    telemetry_tx.send_modify(|t| {
                                        t.state = StreamState::Live;
                                        t.using_backup_stream = true;
                                    });
                                }
                                SegmentBatchOutcome::NoNewSegments => {
                                    telemetry_tx.send_modify(|t| {
                                        t.using_backup_stream = true;
                                    });
                                }
                                SegmentBatchOutcome::SinkClosed => break 'outer,
                            }
                        }
                        _ => {
                            backup_url = None;
                            backup_seen.clear();
                            backup_initialized = false;
                            telemetry_tx.send_modify(|t| t.using_backup_stream = false);
                        }
                    }
                }
            } else {
                match stream_playlist_segments(
                    &clients.direct,
                    &primary_playlist,
                    &mut seen,
                    &mut sent_init_uri,
                    config.low_latency,
                    config.ad_filtering_enabled,
                    &sink,
                    &ring,
                    &mut bitrate,
                    &telemetry_tx,
                    false,
                )
                .await
                {
                    SegmentBatchOutcome::Pushed => {
                        pushed_any = true;
                        telemetry_tx.send_modify(|t| {
                            t.state = StreamState::Live;
                            t.using_backup_stream = false;
                        });
                    }
                    SegmentBatchOutcome::NoNewSegments => {}
                    SegmentBatchOutcome::SinkClosed => break 'outer,
                }
            }

            let target_poll = if config.low_latency {
                Duration::from_millis(600)
            } else {
                Duration::from_millis(1000)
            };
            let poll_delay = if pushed_any {
                target_poll.saturating_sub(poll_started.elapsed())
            } else {
                Duration::from_millis(if config.low_latency { 300 } else { 700 })
            };

            if !poll_delay.is_zero() {
                match wait_or_command(&mut cmd_rx, &mut config, poll_delay).await {
                    LoopControl::Continue => {}
                    LoopControl::Reload => {
                        ring.lock().clear();
                        continue 'outer;
                    }
                    LoopControl::QualityChanged => {
                        if let Some(next_q) = select_quality(&qualities, &config.preferred_quality)
                        {
                            let next_label = next_q.display_label();
                            if next_q.url != primary_url {
                                primary_url = next_q.url.clone();
                                active_quality_label = next_label.clone();
                                backup_url = None;
                                sent_init_uri = None;
                                seen.clear();
                                backup_seen.clear();
                                initialized = false;
                                backup_initialized = false;
                                telemetry_tx.send_modify(|t| {
                                    t.active_quality = Some(next_label);
                                    t.using_backup_stream = false;
                                });
                            }
                        }
                    }
                    LoopControl::Stop => break 'outer,
                }
            }
        }
    }

    sink.finish();
    telemetry_tx.send_modify(|t| t.state = StreamState::Stopped);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopControl {
    Continue,
    Reload,
    QualityChanged,
    Stop,
}

async fn wait_or_command(
    cmd_rx: &mut mpsc::UnboundedReceiver<StreamCommand>,
    config: &mut StreamConfig,
    delay: Duration,
) -> LoopControl {
    tokio::select! {
        _ = tokio::time::sleep(delay) => LoopControl::Continue,
        cmd = cmd_rx.recv() => match cmd {
            Some(StreamCommand::Stop) | None => LoopControl::Stop,
            Some(StreamCommand::Reload) => LoopControl::Reload,
            Some(StreamCommand::SetQuality(pref)) => {
                config.preferred_quality = pref;
                LoopControl::QualityChanged
            }
        }
    }
}

fn seed_initial_seen(playlist: &MediaPlaylist, seen: &mut SeenSet, low_latency: bool) {
    let keep_tail = if low_latency {
        if playlist.prefetch_segments.is_empty() {
            2
        } else {
            1
        }
    } else {
        3
    };
    let live_indices: Vec<usize> = playlist
        .segments
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_ad)
        .map(|(i, _)| i)
        .collect();
    let cutoff = live_indices.len().saturating_sub(keep_tail);
    for &idx in &live_indices[..cutoff] {
        let seg = &playlist.segments[idx];
        seen.mark_seen(seg.sequence, seg.url.clone());
    }
}

enum SegmentBatchOutcome {
    Pushed,
    NoNewSegments,
    SinkClosed,
}

#[allow(clippy::too_many_arguments)]
async fn stream_playlist_segments(
    client: &reqwest::Client,
    playlist: &MediaPlaylist,
    seen: &mut SeenSet,
    sent_init_uri: &mut Option<String>,
    low_latency: bool,
    filter_ads: bool,
    sink: &Arc<dyn StreamSink>,
    ring: &Arc<Mutex<SegmentRingBuffer>>,
    bitrate: &mut BitrateWindow,
    telemetry_tx: &watch::Sender<StreamTelemetry>,
    is_backup: bool,
) -> SegmentBatchOutcome {
    let mut pushed = false;

    for seg in &playlist.segments {
        if seen.is_seen(seg.sequence, &seg.url) {
            continue;
        }
        if filter_ads && seg.is_ad {
            seen.mark_seen(seg.sequence, seg.url.clone());
            if !is_backup {
                telemetry_tx.send_modify(|t| {
                    t.ad_segments_skipped += 1;
                    t.state = StreamState::AdSkipped;
                });
            }
            continue;
        }
        if let Some(ref map_uri) = seg.map_uri {
            match ensure_init_segment(client, map_uri, sent_init_uri, sink, ring).await {
                DownloadOutcome::Ok => {}
                DownloadOutcome::Failed => continue,
                DownloadOutcome::SinkClosed => return SegmentBatchOutcome::SinkClosed,
            }
        }
        if let Some(pdt) = seg.program_date_time {
            let latency_ms = (Utc::now() - pdt).num_milliseconds().max(0) as u32;
            telemetry_tx.send_modify(|t| t.estimated_latency_ms = Some(latency_ms));
        }
        match download_segment_to_sink(
            client,
            &seg.url,
            seg.duration,
            sink,
            ring,
            bitrate,
            telemetry_tx,
        )
        .await
        {
            DownloadOutcome::Ok => {
                seen.mark_seen(seg.sequence, seg.url.clone());
                pushed = true;
            }
            DownloadOutcome::Failed => {}
            DownloadOutcome::SinkClosed => return SegmentBatchOutcome::SinkClosed,
        }
    }

    if low_latency
        && !playlist.has_ad_daterange
        && let Some(prefetch) = playlist
            .prefetch_segments
            .iter()
            .find(|p| !seen.is_seen(p.sequence, &p.url))
    {
        if let Some(ref map_uri) = prefetch.map_uri {
            match ensure_init_segment(client, map_uri, sent_init_uri, sink, ring).await {
                DownloadOutcome::Ok => {}
                DownloadOutcome::Failed => {
                    return if pushed {
                        SegmentBatchOutcome::Pushed
                    } else {
                        SegmentBatchOutcome::NoNewSegments
                    };
                }
                DownloadOutcome::SinkClosed => return SegmentBatchOutcome::SinkClosed,
            }
        }
        match download_segment_to_sink(
            client,
            &prefetch.url,
            playlist.target_duration.min(2.0),
            sink,
            ring,
            bitrate,
            telemetry_tx,
        )
        .await
        {
            DownloadOutcome::Ok => {
                seen.mark_seen(prefetch.sequence, prefetch.url.clone());
                pushed = true;
            }
            DownloadOutcome::Failed => {}
            DownloadOutcome::SinkClosed => return SegmentBatchOutcome::SinkClosed,
        }
    }

    if pushed {
        SegmentBatchOutcome::Pushed
    } else {
        SegmentBatchOutcome::NoNewSegments
    }
}

async fn ensure_init_segment(
    client: &reqwest::Client,
    map_uri: &str,
    sent_init_uri: &mut Option<String>,
    sink: &Arc<dyn StreamSink>,
    ring: &Arc<Mutex<SegmentRingBuffer>>,
) -> DownloadOutcome {
    if sent_init_uri.as_deref() == Some(map_uri) {
        return DownloadOutcome::Ok;
    }
    let response = match client.get(map_uri).send().await {
        Ok(resp) if resp.status().is_success() => resp,
        Ok(resp) => {
            tracing::debug!(status = %resp.status(), map_uri, "init segment returned non-200");
            return DownloadOutcome::Failed;
        }
        Err(err) => {
            tracing::debug!(%err, map_uri, "init segment download failed");
            return DownloadOutcome::Failed;
        }
    };
    let bytes = match response.bytes().await {
        Ok(b) if !b.is_empty() => b,
        _ => return DownloadOutcome::Failed,
    };
    if !sink.push_bytes(&bytes) {
        return DownloadOutcome::SinkClosed;
    }
    ring.lock().set_init_segment(Some(bytes.to_vec()));
    *sent_init_uri = Some(map_uri.to_owned());
    DownloadOutcome::Ok
}

enum DownloadOutcome {
    Ok,
    Failed,
    SinkClosed,
}

async fn download_segment_to_sink(
    client: &reqwest::Client,
    url: &str,
    duration_secs: f64,
    sink: &Arc<dyn StreamSink>,
    ring: &Arc<Mutex<SegmentRingBuffer>>,
    bitrate: &mut BitrateWindow,
    telemetry_tx: &watch::Sender<StreamTelemetry>,
) -> DownloadOutcome {
    let response = match client.get(url).send().await {
        Ok(resp) if resp.status().is_success() => resp,
        Ok(resp) => {
            tracing::debug!(status = %resp.status(), url, "segment download returned non-200");
            return DownloadOutcome::Failed;
        }
        Err(err) => {
            tracing::debug!(%err, url, "segment download failed");
            return DownloadOutcome::Failed;
        }
    };

    let mut resp = response;
    let mut segment_buf = Vec::new();
    let mut got_bytes = false;

    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    continue;
                }
                got_bytes = true;
                if !sink.push_bytes(&chunk) {
                    return DownloadOutcome::SinkClosed;
                }
                if segment_buf.len() + chunk.len() <= MAX_RING_SEGMENT_BYTES {
                    segment_buf.extend_from_slice(&chunk);
                }
                let kbps = bitrate.record(chunk.len());
                let len = chunk.len() as u64;
                telemetry_tx.send_modify(|t| {
                    t.bytes_received = t.bytes_received.saturating_add(len);
                    t.bitrate_kbps = kbps;
                });
            }
            Ok(None) => break,
            Err(err) => {
                tracing::debug!(%err, url, "segment stream interrupted");
                break;
            }
        }
    }

    if !segment_buf.is_empty() {
        let buffered_secs = {
            let mut guard = ring.lock();
            guard.push(duration_secs, segment_buf);
            guard.buffered_duration_secs()
        };
        telemetry_tx.send_modify(|t| t.buffered_clip_secs = buffered_secs);
    }

    if got_bytes {
        DownloadOutcome::Ok
    } else {
        DownloadOutcome::Failed
    }
}

async fn fetch_master_qualities(
    config: &StreamConfig,
    clients: &ProxyClients,
    player_type: PlayerType,
) -> Result<Vec<StreamQuality>, StreamError> {
    if player_type == PlayerType::Site
        && let Some(relay_url) = config.proxy.relay_url_for(&config.channel)?
    {
        match fetch_master_from_url(&clients.playlist, &relay_url).await {
            Ok(qualities) => return Ok(qualities),
            Err(StreamError::Offline) => return Err(StreamError::Offline),
            Err(err) => {
                tracing::warn!(channel = %config.channel, %err, "playlist relay failed, falling back to direct GQL");
            }
        }
    }

    let gql_endpoint = config
        .gql_endpoint
        .as_deref()
        .unwrap_or(DEFAULT_GQL_ENDPOINT);
    let usher_base = config.usher_base.as_deref().unwrap_or(DEFAULT_USHER_BASE);

    let token = fetch_playback_access_token_at(
        &clients.playlist,
        gql_endpoint,
        &config.channel,
        player_type,
        config.web_auth_token.as_deref(),
    )
    .await?;

    let usher_url = build_usher_url_at(usher_base, &config.channel, &token, config.low_latency)?;
    fetch_master_from_url(&clients.playlist, &usher_url).await
}

async fn fetch_master_from_url(
    client: &reqwest::Client,
    url: &Url,
) -> Result<Vec<StreamQuality>, StreamError> {
    let response = client.get(url.clone()).send().await?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(StreamError::Offline);
    }
    if !status.is_success() {
        return Err(StreamError::PlaylistParse(format!(
            "master playlist returned HTTP {status}"
        )));
    }
    let body = response.text().await?;
    parse_master_playlist(&body, Some(url))
}

async fn acquire_backup_variant(
    config: &StreamConfig,
    clients: &ProxyClients,
    preferred_quality: &str,
) -> Option<String> {
    for player_type in PlayerType::BACKUP_CHAIN {
        let backup_config = StreamConfig {
            web_auth_token: None,
            ..config.clone()
        };
        if let Ok(qualities) = fetch_master_qualities(&backup_config, clients, player_type).await
            && let Some(q) = select_quality(&qualities, preferred_quality)
        {
            return Some(q.url.clone());
        }
    }
    None
}

enum PlaylistFetchError {
    Expired,
    Offline,
    Transient(String),
}

async fn fetch_media_playlist(
    client: &reqwest::Client,
    url: &str,
) -> Result<MediaPlaylist, PlaylistFetchError> {
    let parsed_url = Url::parse(url).ok();
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| PlaylistFetchError::Transient(err.to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
        return Err(PlaylistFetchError::Expired);
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(PlaylistFetchError::Offline);
    }
    if !status.is_success() {
        return Err(PlaylistFetchError::Transient(format!("HTTP {status}")));
    }
    let body = response
        .text()
        .await
        .map_err(|err| PlaylistFetchError::Transient(err.to_string()))?;
    parse_media_playlist(&body, parsed_url.as_ref())
        .map_err(|err| PlaylistFetchError::Transient(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct VecSink {
        data: Mutex<Vec<u8>>,
    }

    impl StreamSink for VecSink {
        fn push_bytes(&self, bytes: &[u8]) -> bool {
            self.data.lock().extend_from_slice(bytes);
            true
        }

        fn finish(&self) {}
    }

    #[tokio::test]
    async fn streams_live_and_prefetch_segments_and_skips_ads() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        let server_base = base.clone();
        let server = tokio::spawn(async move {
            for _ in 0..20 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let server_base = server_base.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (status, content_type, body): (&str, &str, Vec<u8>) = if path == "/gql" {
                        (
                            "200 OK",
                            "application/json",
                            br#"{"data":{"streamPlaybackAccessToken":{"value":"tok","signature":"sig"}}}"#
                                .to_vec(),
                        )
                    } else if path.starts_with("/usher/") {
                        (
                            "200 OK",
                            "application/vnd.apple.mpegurl",
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n\
                                #EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,FRAME-RATE=60.000,VIDEO=\"chunked\"\n\
                                {server_base}/variant.m3u8\n"
                            )
                            .into_bytes(),
                        )
                    } else if path == "/variant.m3u8" {
                        (
                            "200 OK",
                            "application/vnd.apple.mpegurl",
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-TARGETDURATION:2\n\
                                #EXT-X-MEDIA-SEQUENCE:10\n\
                                #EXTINF:2.000,live\n\
                                {server_base}/seg10.ts\n\
                                #EXTINF:2.000,Amazon|ad\n\
                                {server_base}/ad11.ts\n\
                                #EXT-X-TWITCH-PREFETCH:{server_base}/prefetch12.ts\n"
                            )
                            .into_bytes(),
                        )
                    } else if path == "/seg10.ts" {
                        ("200 OK", "video/mp2t", b"LIVE10".to_vec())
                    } else if path == "/ad11.ts" {
                        ("200 OK", "video/mp2t", b"AD_SHOULD_SKIP".to_vec())
                    } else if path == "/prefetch12.ts" {
                        ("200 OK", "video/mp2t", b"PREFETCH12".to_vec())
                    } else {
                        ("404 Not Found", "text/plain", b"not found".to_vec())
                    };

                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });

        let sink = Arc::new(VecSink {
            data: Mutex::new(Vec::new()),
        });
        let mut cfg = StreamConfig::new("testchannel");
        cfg.gql_endpoint = Some(format!("{base}/gql"));
        cfg.usher_base = Some(format!("{base}/usher"));
        cfg.low_latency = true;
        cfg.ad_filtering_enabled = true;

        let handle = StreamHandle::spawn(&tokio::runtime::Handle::current(), cfg, sink.clone())
            .expect("spawn stream");

        let mut rx = handle.subscribe_telemetry();
        let deadline = tokio::time::sleep(Duration::from_secs(3));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                res = rx.changed() => {
                    if res.is_err() { break; }
                    if sink.data.lock().len() >= b"LIVE10".len() {
                        break;
                    }
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(150)).await;
        let received = String::from_utf8_lossy(&sink.data.lock()).into_owned();
        assert!(!received.contains("AD_SHOULD_SKIP"));
        assert!(received.contains("LIVE10") || received.contains("PREFETCH12"));

        let telemetry = handle.telemetry();
        assert!(telemetry.ad_segments_skipped >= 1);
        assert_eq!(telemetry.qualities.len(), 1);

        handle.stop();
        server.abort();
    }

    #[tokio::test]
    async fn prepends_ext_x_map_init_segment_for_fmp4_live_streams() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        let server_base = base.clone();
        let server = tokio::spawn(async move {
            for _ in 0..20 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let server_base = server_base.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (status, content_type, body): (&str, &str, Vec<u8>) = if path == "/gql" {
                        (
                            "200 OK",
                            "application/json",
                            br#"{"data":{"streamPlaybackAccessToken":{"value":"tok","signature":"sig"}}}"#
                                .to_vec(),
                        )
                    } else if path.starts_with("/usher/") {
                        (
                            "200 OK",
                            "application/vnd.apple.mpegurl",
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n\
                                #EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,FRAME-RATE=60.000,VIDEO=\"chunked\"\n\
                                {server_base}/variant.m3u8\n"
                            )
                            .into_bytes(),
                        )
                    } else if path == "/variant.m3u8" {
                        (
                            "200 OK",
                            "application/vnd.apple.mpegurl",
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-TARGETDURATION:2\n\
                                #EXT-X-MEDIA-SEQUENCE:20\n\
                                #EXT-X-MAP:URI=\"{server_base}/init.mp4\"\n\
                                #EXTINF:2.000,live\n\
                                {server_base}/frag20.mp4\n"
                            )
                            .into_bytes(),
                        )
                    } else if path == "/init.mp4" {
                        ("200 OK", "video/mp4", b"FTYP_MOOV:".to_vec())
                    } else if path == "/frag20.mp4" {
                        ("200 OK", "video/mp4", b"MOOF_MDAT_20".to_vec())
                    } else {
                        ("404 Not Found", "text/plain", b"not found".to_vec())
                    };

                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });

        let sink = Arc::new(VecSink {
            data: Mutex::new(Vec::new()),
        });
        let mut cfg = StreamConfig::new("fmp4channel");
        cfg.gql_endpoint = Some(format!("{base}/gql"));
        cfg.usher_base = Some(format!("{base}/usher"));

        let handle = StreamHandle::spawn(&tokio::runtime::Handle::current(), cfg, sink.clone())
            .expect("spawn stream");

        let mut rx = handle.subscribe_telemetry();
        let deadline = tokio::time::sleep(Duration::from_secs(3));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                res = rx.changed() => {
                    if res.is_err() { break; }
                    if sink.data.lock().len() >= b"FTYP_MOOV:MOOF_MDAT_20".len() {
                        break;
                    }
                }
            }
        }

        let received = String::from_utf8_lossy(&sink.data.lock()).into_owned();
        assert!(received.starts_with("FTYP_MOOV:MOOF_MDAT_20"));
        let (clip, is_fmp4) = handle.export_clip_bytes(10.0);
        assert!(is_fmp4);
        assert_eq!(clip, b"FTYP_MOOV:MOOF_MDAT_20");

        handle.stop();
        server.abort();
    }

    #[tokio::test]
    async fn deduplicates_prefetch_segments_when_finalized_url_changes() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let variant_polls = Arc::new(AtomicUsize::new(0));

        let server_base = base.clone();
        let polls_clone = variant_polls.clone();
        let server = tokio::spawn(async move {
            for _ in 0..30 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let server_base = server_base.clone();
                let polls = polls_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (status, content_type, body): (&str, &str, Vec<u8>) = if path == "/gql" {
                        (
                            "200 OK",
                            "application/json",
                            br#"{"data":{"streamPlaybackAccessToken":{"value":"tok","signature":"sig"}}}"#
                                .to_vec(),
                        )
                    } else if path.starts_with("/usher/") {
                        (
                            "200 OK",
                            "application/vnd.apple.mpegurl",
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n\
                                #EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,FRAME-RATE=60.000,VIDEO=\"chunked\"\n\
                                {server_base}/variant.m3u8\n"
                            )
                            .into_bytes(),
                        )
                    } else if path == "/variant.m3u8" {
                        let poll = polls.fetch_add(1, Ordering::SeqCst);
                        let body = if poll == 0 {
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-TARGETDURATION:2\n\
                                #EXT-X-MEDIA-SEQUENCE:100\n\
                                #EXTINF:2.000,live\n\
                                {server_base}/reg100.mp4\n\
                                #EXT-X-TWITCH-PREFETCH:{server_base}/pref101.mp4\n\
                                #EXT-X-TWITCH-PREFETCH:{server_base}/pref102.mp4\n"
                            )
                        } else {
                            format!(
                                "#EXTM3U\n\
                                #EXT-X-TARGETDURATION:2\n\
                                #EXT-X-MEDIA-SEQUENCE:100\n\
                                #EXTINF:2.000,live\n\
                                {server_base}/reg100.mp4\n\
                                #EXTINF:2.000,live\n\
                                {server_base}/reg101_different_token.mp4\n\
                                #EXT-X-TWITCH-PREFETCH:{server_base}/pref102.mp4\n"
                            )
                        };
                        ("200 OK", "application/vnd.apple.mpegurl", body.into_bytes())
                    } else if path == "/reg100.mp4" {
                        ("200 OK", "video/mp4", b"[100]".to_vec())
                    } else if path == "/pref101.mp4" {
                        ("200 OK", "video/mp4", b"[101]".to_vec())
                    } else if path == "/reg101_different_token.mp4" {
                        ("200 OK", "video/mp4", b"[DUP101]".to_vec())
                    } else if path == "/pref102.mp4" {
                        ("200 OK", "video/mp4", b"[102]".to_vec())
                    } else {
                        ("404 Not Found", "text/plain", b"not found".to_vec())
                    };

                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });

        let sink = Arc::new(VecSink {
            data: Mutex::new(Vec::new()),
        });
        let mut cfg = StreamConfig::new("dedupchannel");
        cfg.gql_endpoint = Some(format!("{base}/gql"));
        cfg.usher_base = Some(format!("{base}/usher"));
        cfg.low_latency = true;

        let handle = StreamHandle::spawn(&tokio::runtime::Handle::current(), cfg, sink.clone())
            .expect("spawn stream");

        let mut rx = handle.subscribe_telemetry();
        let deadline = tokio::time::sleep(Duration::from_secs(3));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                res = rx.changed() => {
                    if res.is_err() { break; }
                    if String::from_utf8_lossy(&sink.data.lock()).contains("[102]") {
                        break;
                    }
                }
            }
        }

        let received = String::from_utf8_lossy(&sink.data.lock()).into_owned();
        assert_eq!(received, "[100][101][102]");

        handle.stop();
        server.abort();
    }
}
