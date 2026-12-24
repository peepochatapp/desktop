use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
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

const DEFAULT_GQL_ENDPOINT: &str = "https://gql.twitch.tv/gql";
const DEFAULT_USHER_BASE: &str = "https://usher.ttvnw.net/api/channel/hls";
const SEEN_CAPACITY: usize = 256;
const INITIAL_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(8);
const OFFLINE_RETRY: Duration = Duration::from_secs(10);
const BACKUP_RETRY: Duration = Duration::from_secs(5);

pub trait StreamSink: Send + Sync + 'static {
    fn push_bytes(&self, bytes: &[u8]) -> bool;
    fn restart(&self) -> bool;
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
        }
    }
}

#[derive(Clone)]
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

impl std::fmt::Debug for StreamConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamConfig")
            .field("channel", &self.channel)
            .field("preferred_quality", &self.preferred_quality)
            .field("low_latency", &self.low_latency)
            .field("ad_filtering_enabled", &self.ad_filtering_enabled)
            .field("proxied", &self.proxy.is_proxied())
            .field("authenticated", &self.web_auth_token.is_some())
            .finish_non_exhaustive()
    }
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
        let mut normalized_config = config;
        normalized_config.channel = channel;

        let task = rt.spawn(async move {
            run_fetcher(normalized_config, clients, sink, cmd_rx, telemetry_tx).await;
        });

        Ok(Self {
            cmd_tx,
            telemetry_rx,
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

#[derive(Default)]
enum Container {
    #[default]
    Empty,
    TransportStream,
    FragmentedMp4 {
        uri: String,
        init: Vec<u8>,
    },
    Damaged,
}

impl Container {
    fn end_broadcast(&mut self) {
        if !matches!(self, Self::Empty) {
            *self = Self::Damaged;
        }
    }
}

struct Feed {
    url: String,
    seen: SeenSet,
    initialized: bool,
}

impl Feed {
    fn new(url: String) -> Self {
        Self {
            url,
            seen: SeenSet::new(),
            initialized: false,
        }
    }

    fn sync(&mut self, playlist: &MediaPlaylist, low_latency: bool) {
        if self.initialized {
            self.seen.check_sequence_reset(playlist);
        } else {
            seed_initial_seen(playlist, &mut self.seen, low_latency);
            self.initialized = true;
        }
    }

    fn rejoin_live_edge(&mut self, playlist: &MediaPlaylist, low_latency: bool) {
        self.seen.clear();
        self.initialized = true;
        let after_ads = playlist
            .segments
            .iter()
            .rposition(|segment| segment.is_ad)
            .map_or(0, |index| index + 1);
        let live_edge = playlist
            .segments
            .len()
            .saturating_sub(live_tail_len(playlist, low_latency));
        for segment in &playlist.segments[..after_ads.max(live_edge)] {
            self.seen.mark_seen(segment.sequence, segment.url.clone());
        }
    }
}

fn plays_ads_at_live_edge(playlist: &MediaPlaylist) -> bool {
    playlist
        .segments
        .last()
        .map_or(playlist.has_ad_daterange, |segment| segment.is_ad)
}

fn switch_quality(
    qualities: &[StreamQuality],
    preference: &str,
    primary: &mut Feed,
    active_quality: &mut String,
    telemetry_tx: &watch::Sender<StreamTelemetry>,
) -> bool {
    let Some(next) = select_quality(qualities, preference) else {
        return false;
    };
    if next.url == primary.url {
        return false;
    }
    *primary = Feed::new(next.url.clone());
    *active_quality = next.display_label();
    telemetry_tx.send_modify(|t| {
        t.active_quality = Some(active_quality.clone());
        t.using_backup_stream = false;
    });
    true
}

async fn run_fetcher(
    mut config: StreamConfig,
    clients: ProxyClients,
    sink: Arc<dyn StreamSink>,
    mut cmd_rx: mpsc::UnboundedReceiver<StreamCommand>,
    telemetry_tx: watch::Sender<StreamTelemetry>,
) {
    let mut backoff = INITIAL_BACKOFF;
    let mut bitrate = BitrateWindow::new();
    let mut container = Container::default();
    let mut retry_after: Option<Duration> = None;

    'outer: loop {
        if let Some(delay) = retry_after.take()
            && wait_or_command(&mut cmd_rx, &mut config, delay).await == LoopControl::Stop
        {
            break 'outer;
        }
        telemetry_tx.send_modify(|t| {
            if !matches!(t.state, StreamState::Offline) {
                t.state = StreamState::Connecting;
            }
            t.using_backup_stream = false;
        });

        let qualities = match fetch_master_qualities(&config, &clients, PlayerType::Site).await {
            Ok(q) => q,
            Err(StreamError::Offline) => {
                telemetry_tx.send_modify(|t| {
                    t.state = StreamState::Offline;
                    t.qualities.clear();
                    t.active_quality = None;
                });
                container.end_broadcast();
                retry_after = Some(OFFLINE_RETRY);
                continue 'outer;
            }
            Err(err) => {
                tracing::warn!(channel = %config.channel, %err, "master playlist fetch failed");
                telemetry_tx.send_modify(|t| {
                    t.state = StreamState::Error(err.to_string());
                });
                retry_after = Some(next_backoff(&mut backoff));
                continue 'outer;
            }
        };

        let Some(selected) = select_quality(&qualities, &config.preferred_quality) else {
            telemetry_tx
                .send_modify(|t| t.state = StreamState::Error("no playable quality".into()));
            break 'outer;
        };

        let mut primary = Feed::new(selected.url.clone());
        let mut active_quality = selected.display_label();
        let mut backup: Option<Feed> = None;
        let mut backup_retry_at: Option<Instant> = None;
        let mut consecutive_poll_errors: u32 = 0;
        let mut delivered = false;

        telemetry_tx.send_modify(|t| {
            t.qualities = qualities.clone();
            t.active_quality = Some(active_quality.clone());
        });

        loop {
            let poll_started = Instant::now();
            let mut poll_delay = None;

            match fetch_media_playlist(&clients.direct, &primary.url).await {
                Ok(playlist) if playlist.is_endlist => {
                    telemetry_tx.send_modify(|t| t.state = StreamState::Offline);
                    container.end_broadcast();
                    retry_after = Some(OFFLINE_RETRY);
                    continue 'outer;
                }
                Ok(playlist) => {
                    consecutive_poll_errors = 0;
                    primary.sync(&playlist, config.low_latency);
                    let ads_blocking =
                        config.ad_filtering_enabled && plays_ads_at_live_edge(&playlist);

                    if !ads_blocking && backup.take().is_some() {
                        primary.rejoin_live_edge(&playlist, config.low_latency);
                    }
                    if ads_blocking
                        && backup.is_none()
                        && backup_retry_at.is_none_or(|at| Instant::now() >= at)
                    {
                        backup = acquire_backup_variant(&config, &clients, &active_quality)
                            .await
                            .map(Feed::new);
                        backup_retry_at = Some(Instant::now() + BACKUP_RETRY);
                    }

                    let mut pushed = false;
                    if let Some(feed) = backup.as_mut() {
                        for segment in playlist.segments.iter().filter(|s| s.is_ad) {
                            if !primary.seen.is_seen(segment.sequence, &segment.url) {
                                primary
                                    .seen
                                    .mark_seen(segment.sequence, segment.url.clone());
                                telemetry_tx.send_modify(|t| t.ad_segments_skipped += 1);
                            }
                        }
                        match fetch_media_playlist(&clients.direct, &feed.url).await {
                            Ok(backup_playlist)
                                if !backup_playlist.is_endlist
                                    && !plays_ads_at_live_edge(&backup_playlist) =>
                            {
                                feed.sync(&backup_playlist, config.low_latency);
                                match stream_playlist_segments(
                                    &clients.direct,
                                    &backup_playlist,
                                    &mut feed.seen,
                                    &mut container,
                                    config.low_latency,
                                    true,
                                    &sink,
                                    &mut bitrate,
                                    &telemetry_tx,
                                    true,
                                )
                                .await
                                {
                                    SegmentBatchOutcome::Pushed => {
                                        pushed = true;
                                        telemetry_tx.send_modify(|t| {
                                            t.state = StreamState::Live;
                                            t.using_backup_stream = true;
                                        });
                                    }
                                    SegmentBatchOutcome::NoNewSegments => {
                                        telemetry_tx.send_modify(|t| t.using_backup_stream = true);
                                    }
                                    SegmentBatchOutcome::SinkClosed => break 'outer,
                                }
                            }
                            _ => {
                                backup = None;
                                telemetry_tx.send_modify(|t| {
                                    t.state = StreamState::AdSkipped;
                                    t.using_backup_stream = false;
                                });
                            }
                        }
                    } else {
                        match stream_playlist_segments(
                            &clients.direct,
                            &playlist,
                            &mut primary.seen,
                            &mut container,
                            config.low_latency,
                            config.ad_filtering_enabled,
                            &sink,
                            &mut bitrate,
                            &telemetry_tx,
                            false,
                        )
                        .await
                        {
                            SegmentBatchOutcome::Pushed => {
                                pushed = true;
                                telemetry_tx.send_modify(|t| {
                                    t.state = StreamState::Live;
                                    t.using_backup_stream = false;
                                });
                            }
                            SegmentBatchOutcome::NoNewSegments => {}
                            SegmentBatchOutcome::SinkClosed => break 'outer,
                        }
                    }
                    if pushed {
                        delivered = true;
                        backoff = INITIAL_BACKOFF;
                        let target =
                            Duration::from_millis(if config.low_latency { 600 } else { 1000 });
                        poll_delay = Some(target.saturating_sub(poll_started.elapsed()));
                    }
                }
                Err(PlaylistFetchError::Expired) => {
                    telemetry_tx.send_modify(|t| t.state = StreamState::Reconnecting);
                    if !delivered {
                        retry_after = Some(next_backoff(&mut backoff));
                    }
                    continue 'outer;
                }
                Err(PlaylistFetchError::Offline) => {
                    telemetry_tx.send_modify(|t| t.state = StreamState::Offline);
                    container.end_broadcast();
                    retry_after = Some(OFFLINE_RETRY);
                    continue 'outer;
                }
                Err(PlaylistFetchError::Transient(msg)) => {
                    consecutive_poll_errors += 1;
                    tracing::debug!(channel = %config.channel, %msg, "media playlist poll failed");
                    if consecutive_poll_errors >= 4 {
                        telemetry_tx.send_modify(|t| t.state = StreamState::Reconnecting);
                        if !delivered {
                            retry_after = Some(next_backoff(&mut backoff));
                        }
                        continue 'outer;
                    }
                    poll_delay = Some(Duration::from_millis(600));
                }
            }

            let poll_delay = poll_delay.unwrap_or(Duration::from_millis(if config.low_latency {
                300
            } else {
                700
            }));
            match wait_or_command(&mut cmd_rx, &mut config, poll_delay).await {
                LoopControl::Continue => {}
                LoopControl::Reload => continue 'outer,
                LoopControl::QualityChanged => {
                    if switch_quality(
                        &qualities,
                        &config.preferred_quality,
                        &mut primary,
                        &mut active_quality,
                        &telemetry_tx,
                    ) {
                        backup = None;
                        backup_retry_at = None;
                    }
                }
                LoopControl::Stop => break 'outer,
            }
        }
    }

    sink.finish();
    telemetry_tx.send_modify(|t| t.state = StreamState::Stopped);
}

fn next_backoff(backoff: &mut Duration) -> Duration {
    let delay = *backoff;
    *backoff = (delay * 2).min(MAX_BACKOFF);
    delay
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
        biased;
        cmd = cmd_rx.recv() => match cmd {
            Some(StreamCommand::Stop) | None => LoopControl::Stop,
            Some(StreamCommand::Reload) => LoopControl::Reload,
            Some(StreamCommand::SetQuality(pref)) => {
                config.preferred_quality = pref;
                LoopControl::QualityChanged
            }
        },
        _ = tokio::time::sleep(delay) => LoopControl::Continue,
    }
}

fn live_tail_len(playlist: &MediaPlaylist, low_latency: bool) -> usize {
    match (low_latency, playlist.prefetch_segments.is_empty()) {
        (true, true) => 2,
        (true, false) => 1,
        (false, _) => 3,
    }
}

fn seed_initial_seen(playlist: &MediaPlaylist, seen: &mut SeenSet, low_latency: bool) {
    let keep_tail = live_tail_len(playlist, low_latency);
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
    container: &mut Container,
    low_latency: bool,
    filter_ads: bool,
    sink: &Arc<dyn StreamSink>,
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
        match prepare_container(client, seg.map_uri.as_deref(), container, sink).await {
            DownloadOutcome::Ok => {}
            DownloadOutcome::Failed => continue,
            DownloadOutcome::SinkClosed => return SegmentBatchOutcome::SinkClosed,
        }
        if let Some(pdt) = seg.program_date_time {
            let latency_ms = (Utc::now() - pdt).num_milliseconds().max(0) as u32;
            telemetry_tx.send_modify(|t| t.estimated_latency_ms = Some(latency_ms));
        }
        match download_segment_to_sink(client, &seg.url, container, sink, bitrate, telemetry_tx)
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
        match prepare_container(client, prefetch.map_uri.as_deref(), container, sink).await {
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
        match download_segment_to_sink(
            client,
            &prefetch.url,
            container,
            sink,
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

async fn prepare_container(
    client: &reqwest::Client,
    map_uri: Option<&str>,
    container: &mut Container,
    sink: &Arc<dyn StreamSink>,
) -> DownloadOutcome {
    let Some(map_uri) = map_uri else {
        if matches!(
            container,
            Container::FragmentedMp4 { .. } | Container::Damaged
        ) && !sink.restart()
        {
            return DownloadOutcome::SinkClosed;
        }
        *container = Container::TransportStream;
        return DownloadOutcome::Ok;
    };
    if matches!(container, Container::FragmentedMp4 { uri, .. } if uri == map_uri) {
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
    if let Container::FragmentedMp4 { uri, init } = container
        && *init == bytes
    {
        *uri = map_uri.to_owned();
        return DownloadOutcome::Ok;
    }
    if !matches!(container, Container::Empty) && !sink.restart() {
        return DownloadOutcome::SinkClosed;
    }
    if !sink.push_bytes(&bytes) {
        return DownloadOutcome::SinkClosed;
    }
    *container = Container::FragmentedMp4 {
        uri: map_uri.to_owned(),
        init: bytes.to_vec(),
    };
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
    container: &mut Container,
    sink: &Arc<dyn StreamSink>,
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
                if got_bytes && matches!(container, Container::FragmentedMp4 { .. }) {
                    *container = Container::Damaged;
                }
                break;
            }
        }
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
            match fetch_media_playlist(&clients.direct, &q.url).await {
                Ok(playlist) if !playlist.is_endlist && !plays_ads_at_live_edge(&playlist) => {
                    return Some(q.url.clone());
                }
                _ => {}
            }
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
        .map_err(|err| PlaylistFetchError::Transient(err.without_url().to_string()))?;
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
        .map_err(|err| PlaylistFetchError::Transient(err.without_url().to_string()))?;
    parse_media_playlist(&body, parsed_url.as_ref())
        .map_err(|err| PlaylistFetchError::Transient(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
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

        fn restart(&self) -> bool {
            self.data.lock().extend_from_slice(b"|restart|");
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

    type Route = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

    struct Served {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    async fn serve(
        route: impl Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> Served {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let route_base = base.clone();
        let route: Arc<Route> = Arc::new(Box::new(move |path| {
            if path == "/gql" {
                Some(
                    br#"{"data":{"streamPlaybackAccessToken":{"value":"tok","signature":"sig"}}}"#
                        .to_vec(),
                )
            } else {
                route(&route_base, path)
            }
        }));
        let log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let route = route.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let request = String::from_utf8_lossy(&request).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let path = path.split('?').next().unwrap_or(path);
                    log.lock().push(path.to_owned());
                    let (status, body) = match route(path) {
                        Some(body) => ("200 OK", body),
                        None => ("404 Not Found", Vec::new()),
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        Served { base, requests }
    }

    fn master(base: &str, variants: &[(&str, u32)]) -> Vec<u8> {
        let mut body = String::from("#EXTM3U\n");
        for (name, height) in variants {
            body.push_str(&format!(
                "#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"{name}\",NAME=\"{name}\"\n\
                 #EXT-X-STREAM-INF:BANDWIDTH={height}000,RESOLUTION=1x{height},VIDEO=\"{name}\"\n\
                 {base}/{name}.m3u8\n"
            ));
        }
        body.into_bytes()
    }

    fn start(served: &Served) -> (StreamHandle, Arc<VecSink>) {
        let sink = Arc::new(VecSink {
            data: Mutex::new(Vec::new()),
        });
        let mut cfg = StreamConfig::new("channel");
        cfg.gql_endpoint = Some(format!("{}/gql", served.base));
        cfg.usher_base = Some(format!("{}/usher", served.base));
        let handle =
            StreamHandle::spawn(&tokio::runtime::Handle::current(), cfg, sink.clone()).unwrap();
        (handle, sink)
    }

    async fn wait_for(sink: &VecSink, expected: &str) -> String {
        for _ in 0..200 {
            let received = String::from_utf8_lossy(&sink.data.lock()).into_owned();
            if received.contains(expected) {
                return received;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "never received {expected}: {}",
            String::from_utf8_lossy(&sink.data.lock())
        );
    }

    #[tokio::test]
    async fn ended_and_missing_playlists_do_not_spin() {
        for ended in [true, false] {
            let served = serve(move |base, path| match path {
                "/usher/channel.m3u8" => Some(master(base, &[("chunked", 1080)])),
                "/chunked.m3u8" if ended => Some(b"#EXTM3U\n#EXT-X-ENDLIST\n".to_vec()),
                _ => None,
            })
            .await;
            let (handle, _) = start(&served);
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert_eq!(handle.telemetry().state, StreamState::Offline);
            let polls = served
                .requests
                .lock()
                .iter()
                .filter(|path| *path == "/chunked.m3u8")
                .count();
            assert_eq!(polls, 1);
        }
    }

    #[tokio::test]
    async fn new_init_segments_restart_the_container() {
        let served = serve(|base, path| match path {
            "/usher/channel.m3u8" => Some(master(base, &[("chunked", 1080), ("360p", 360)])),
            "/chunked.m3u8" | "/360p.m3u8" => {
                let name = path.trim_start_matches('/').trim_end_matches(".m3u8");
                Some(
                    format!(
                        "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:5\n\
                         #EXT-X-MAP:URI=\"{base}/init-{name}\"\n\
                         #EXTINF:2.0,live\n{base}/seg-{name}\n"
                    )
                    .into_bytes(),
                )
            }
            _ => Some(format!("[{}]", &path[1..]).into_bytes()),
        })
        .await;
        let (handle, sink) = start(&served);
        wait_for(&sink, "[seg-chunked]").await;
        handle.set_quality("360p");
        let received = wait_for(&sink, "[seg-360p]").await;
        assert_eq!(
            received,
            "[init-chunked][seg-chunked]|restart|[init-360p][seg-360p]"
        );
    }

    #[tokio::test]
    async fn returns_to_the_primary_stream_after_an_ad_break() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let masters = AtomicUsize::new(0);
        let polls = AtomicUsize::new(0);
        let served = serve(move |base, path| match path {
            "/usher/channel.m3u8" => Some(master(
                base,
                &[(
                    if masters.fetch_add(1, Ordering::SeqCst) == 0 {
                        "chunked"
                    } else {
                        "backup"
                    },
                    1080,
                )],
            )),
            "/backup.m3u8" => Some(
                format!("#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXTINF:2.0,live\n{base}/backup7\n")
                    .into_bytes(),
            ),
            "/chunked.m3u8" => {
                let mut body = format!(
                    "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:10\n\
                     #EXT-X-DATERANGE:ID=\"ad\",CLASS=\"twitch-stitched-ad\"\n\
                     #EXTINF:2.0,live\n{base}/live10\n#EXTINF:2.0,Amazon\n{base}/ad11\n"
                );
                if polls.fetch_add(1, Ordering::SeqCst) >= 3 {
                    body.push_str(&format!("#EXTINF:2.0,live\n{base}/live12\n"));
                }
                Some(body.into_bytes())
            }
            _ => Some(format!("[{}]", &path[1..]).into_bytes()),
        })
        .await;
        let (handle, sink) = start(&served);
        wait_for(&sink, "[live12]").await;
        tokio::time::sleep(Duration::from_millis(900)).await;
        let received = String::from_utf8_lossy(&sink.data.lock()).into_owned();
        assert_eq!(received, "[backup7][live12]");
        let telemetry = handle.telemetry();
        assert!(!telemetry.using_backup_stream);
        assert_eq!(telemetry.state, StreamState::Live);
        assert_eq!(telemetry.ad_segments_skipped, 1);
    }

    #[tokio::test]
    async fn a_new_broadcast_restarts_an_identical_container() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let polls = AtomicUsize::new(0);
        let served = serve(move |base, path| match path {
            "/usher/channel.m3u8" => Some(master(base, &[("chunked", 1080)])),
            "/chunked.m3u8" => Some(match polls.fetch_add(1, Ordering::SeqCst) {
                1 => b"#EXTM3U\n#EXT-X-ENDLIST\n".to_vec(),
                poll => {
                    let broadcast = poll.min(2);
                    format!(
                        "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-MAP:URI=\"{base}/init\"\n\
                         #EXTINF:2.0,live\n{base}/broadcast{broadcast}\n"
                    )
                    .into_bytes()
                }
            }),
            _ => Some(format!("[{}]", &path[1..]).into_bytes()),
        })
        .await;
        let (handle, sink) = start(&served);
        let mut telemetry = handle.subscribe_telemetry();
        telemetry
            .wait_for(|t| t.state == StreamState::Offline)
            .await
            .unwrap();
        handle.reload();
        let received = wait_for(&sink, "[broadcast2]").await;
        assert_eq!(received, "[init][broadcast0]|restart|[init][broadcast2]");
    }

    #[test]
    fn debug_output_hides_credentials() {
        let mut config = StreamConfig::new("channel");
        config.web_auth_token = Some("secret-token".into());
        config.proxy = ProxyConfig::HttpProxy {
            url: "http://user:secret-pass@proxy".into(),
        };
        assert!(!format!("{config:?}").contains("secret"));
    }
}
