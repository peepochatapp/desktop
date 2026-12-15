use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::{SinkExt, Stream, StreamExt};
use peepochat_irc::backoff::{ReconnectBackoffParams, compute_reconnect_delay_ms};
use peepochat_model::Timestamp;
use rand::RngExt;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::eventsub::subscriptions::DesiredSubscription;
use crate::helix::{HelixClient, HelixError};

pub const TWITCH_EVENTSUB_WS_URL: &str = "wss://eventsub.wss.twitch.tv/ws";
pub const MAX_EVENTSUB_SESSION_SUBSCRIPTIONS: usize = 290;

const SEEN_MESSAGE_IDS_LIMIT: usize = 500;
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type ConnectResult<S, R> = Result<(S, R), String>;

pub trait EventSubApi: Send + Sync + 'static {
    fn create_subscription<'a>(
        &'a self,
        subscription: &'a DesiredSubscription,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<String, HelixError>>;

    fn delete_subscription<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), HelixError>>;
}

impl EventSubApi for HelixClient {
    fn create_subscription<'a>(
        &'a self,
        subscription: &'a DesiredSubscription,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<String, HelixError>> {
        Box::pin(async move {
            self.create_eventsub_subscription(
                &subscription.kind,
                &subscription.version,
                &subscription.condition,
                session_id,
            )
            .await
        })
    }

    fn delete_subscription<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), HelixError>> {
        Box::pin(async move { self.delete_eventsub_subscription(id).await })
    }
}

#[derive(Debug, Clone)]
pub struct EventSubTimings {
    pub url: String,
    pub welcome_timeout: Duration,
    pub stable_connection: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    pub transient_retry_min: Duration,
    pub transient_retry_max: Duration,
    pub min_immediate_reconnect_gap: Duration,
    pub max_subscriptions: usize,
    pub create_retry_max: usize,
    pub create_retry_fallback: Duration,
    pub create_concurrency: usize,
    pub delete_concurrency: usize,
    pub keepalive_grace: Duration,
    pub jitter_override: Option<f64>,
}

impl Default for EventSubTimings {
    fn default() -> Self {
        Self {
            url: TWITCH_EVENTSUB_WS_URL.to_owned(),
            welcome_timeout: Duration::from_secs(10),
            stable_connection: Duration::from_secs(10),
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(60),
            transient_retry_min: Duration::from_secs(2),
            transient_retry_max: Duration::from_secs(60),
            min_immediate_reconnect_gap: Duration::from_secs(1),
            max_subscriptions: MAX_EVENTSUB_SESSION_SUBSCRIPTIONS,
            create_retry_max: 5,
            create_retry_fallback: Duration::from_secs(1),
            create_concurrency: 3,
            delete_concurrency: 3,
            keepalive_grace: Duration::from_secs(2),
            jitter_override: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportIncoming {
    Text(String),
    Ping(Vec<u8>),
    Closed { reason: Option<String> },
    Error(String),
}

pub trait EventSubSink: Send + 'static {
    fn pong(&mut self, _payload: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn close(&mut self) -> BoxFuture<'_, ()>;
}

pub trait EventSubTransportFactory: Send + Sync + 'static {
    type Sink: EventSubSink;
    type Stream: Stream<Item = TransportIncoming> + Unpin + Send + 'static;

    fn connect(&self, url: String) -> BoxFuture<'_, ConnectResult<Self::Sink, Self::Stream>>;
}

pub struct WebSocketTransport;

pub struct WsSink {
    inner: futures::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        WsMessage,
    >,
}

impl EventSubSink for WsSink {
    fn pong(&mut self, payload: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = tokio::time::timeout(
                WS_WRITE_TIMEOUT,
                self.inner.send(WsMessage::Pong(payload.into())),
            )
            .await;
        })
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let frame = CloseFrame {
                code: CloseCode::Normal,
                reason: "".into(),
            };
            let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, async {
                let _ = self.inner.send(WsMessage::Close(Some(frame))).await;
                let _ = self.inner.close().await;
            })
            .await;
        })
    }
}

pub struct WsStream {
    inner: futures::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
}

impl Stream for WsStream {
    type Item = TransportIncoming;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        loop {
            match Pin::new(&mut self.inner).poll_next(cx) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(None) => return std::task::Poll::Ready(None),
                std::task::Poll::Ready(Some(Ok(WsMessage::Text(text)))) => {
                    return std::task::Poll::Ready(Some(TransportIncoming::Text(text.to_string())));
                }
                std::task::Poll::Ready(Some(Ok(WsMessage::Ping(payload)))) => {
                    return std::task::Poll::Ready(Some(TransportIncoming::Ping(payload.to_vec())));
                }
                std::task::Poll::Ready(Some(Ok(WsMessage::Close(frame)))) => {
                    let reason = frame
                        .map(|f| f.reason.to_string())
                        .filter(|s| !s.is_empty());
                    return std::task::Poll::Ready(Some(TransportIncoming::Closed { reason }));
                }
                std::task::Poll::Ready(Some(Ok(_))) => continue,
                std::task::Poll::Ready(Some(Err(err))) => {
                    return std::task::Poll::Ready(Some(TransportIncoming::Error(err.to_string())));
                }
            }
        }
    }
}

impl EventSubTransportFactory for WebSocketTransport {
    type Sink = WsSink;
    type Stream = WsStream;

    fn connect(&self, url: String) -> BoxFuture<'_, ConnectResult<Self::Sink, Self::Stream>> {
        Box::pin(async move {
            let (ws_stream, _) = tokio_tungstenite::connect_async(&url)
                .await
                .map_err(|err| err.to_string())?;
            let (sink, stream) = ws_stream.split();
            Ok((WsSink { inner: sink }, WsStream { inner: stream }))
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EventSubNotification {
    pub message_id: String,
    pub message_timestamp: Option<Timestamp>,
    pub subscription_type: String,
    pub subscription_version: String,
    pub subscription_id: String,
    pub condition: BTreeMap<String, String>,
    pub event: Value,
    pub channel_login: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventSubEvent {
    Connected { session_id: String },
    Disconnected,
    Notification(Box<EventSubNotification>),
    AuthFailure,
}

enum ClientCommand {
    SetSubscriptions(Vec<DesiredSubscription>),
    ReconnectIfNeeded,
    Shutdown,
}

#[derive(Clone)]
pub struct EventSubHandle {
    cmd_tx: mpsc::UnboundedSender<ClientCommand>,
}

impl EventSubHandle {
    pub fn set_subscriptions(&self, subscriptions: Vec<DesiredSubscription>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::SetSubscriptions(subscriptions));
    }

    pub fn reconnect_if_needed(&self) {
        let _ = self.cmd_tx.send(ClientCommand::ReconnectIfNeeded);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(ClientCommand::Shutdown);
    }
}

pub struct EventSubClient;

impl EventSubClient {
    pub fn spawn(
        api: Arc<dyn EventSubApi>,
    ) -> (EventSubHandle, async_channel::Receiver<EventSubEvent>) {
        Self::spawn_with(api, EventSubTimings::default(), WebSocketTransport)
    }

    pub fn spawn_with(
        api: Arc<dyn EventSubApi>,
        timings: EventSubTimings,
        transport: impl EventSubTransportFactory,
    ) -> (EventSubHandle, async_channel::Receiver<EventSubEvent>) {
        let (event_tx, event_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let actor = EventSubClientActor::new(api, timings, transport, cmd_rx, event_tx);
        tokio::spawn(actor.run());
        (EventSubHandle { cmd_tx }, event_rx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubscriptionStatus {
    Pending,
    Enabled,
    Failed,
    Rejected,
}

struct ActiveSubscription {
    kind: String,
    condition: BTreeMap<String, String>,
    channel_login: Option<String>,
    helix_id: Option<String>,
    status: SubscriptionStatus,
}

struct ActiveConnection<T: EventSubTransportFactory> {
    sink: T::Sink,
    stream: T::Stream,
}

type PendingConnect<T> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    (
                        <T as EventSubTransportFactory>::Sink,
                        <T as EventSubTransportFactory>::Stream,
                    ),
                    String,
                >,
            > + Send,
    >,
>;

enum CreateOutcome {
    Created(String),
    Conflict409,
    Unauthorized401,
    Forbidden403,
    Transient,
    Rejected,
}

enum SyncMsg {
    DeletesFinished {
        generation: u64,
        session_id: String,
    },
    CreateResult {
        generation: u64,
        session_id: String,
        key: String,
        outcome: CreateOutcome,
    },
    CreatesFinished {
        generation: u64,
        session_id: String,
        expired_reported: bool,
        had_transient_failure: bool,
    },
}

fn condition_key(condition: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (idx, (k, v)) in condition.iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out
}

fn subscription_key(kind: &str, version: &str, condition: &BTreeMap<String, String>) -> String {
    format!("{kind}|{version}|{}", condition_key(condition))
}

fn desired_signature(keys: &[String]) -> String {
    let mut sorted = keys.to_vec();
    sorted.sort();
    sorted.join("\n")
}

struct EventSubClientActor<T: EventSubTransportFactory> {
    api: Arc<dyn EventSubApi>,
    timings: EventSubTimings,
    transport: Arc<T>,
    cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
    event_tx: async_channel::Sender<EventSubEvent>,
    sync_tx: mpsc::UnboundedSender<SyncMsg>,
    sync_rx: mpsc::UnboundedReceiver<SyncMsg>,

    desired: HashMap<String, DesiredSubscription>,
    desired_order: Vec<String>,
    desired_signature: String,
    active: HashMap<String, ActiveSubscription>,
    permission_denied_keys: HashSet<String>,

    conn: Option<ActiveConnection<T>>,
    pending_connect: Option<PendingConnect<T>>,
    migrating_from: Option<ActiveConnection<T>>,
    migrating_session: bool,

    session_id: Option<String>,
    keepalive_timeout_secs: f64,
    last_message_at: Instant,

    welcome_deadline: Option<Instant>,
    keepalive_deadline: Option<Instant>,
    stable_connection_deadline: Option<Instant>,
    reconnect_deadline: Option<Instant>,
    transient_retry_deadline: Option<Instant>,

    reconnect_attempt: u32,
    last_immediate_reconnect_at: Option<Instant>,
    transient_retry_attempt: u32,
    should_reconnect: bool,

    sync_generation: Arc<AtomicU64>,
    in_flight_sync_gen: Option<u64>,
    sync_queued: bool,
    sync_auth_failure_emitted: bool,

    seen_message_ids: HashSet<Arc<str>>,
    seen_message_id_order: VecDeque<Arc<str>>,
}

impl<T: EventSubTransportFactory> EventSubClientActor<T> {
    fn new(
        api: Arc<dyn EventSubApi>,
        timings: EventSubTimings,
        transport: T,
        cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
        event_tx: async_channel::Sender<EventSubEvent>,
    ) -> Self {
        let (sync_tx, sync_rx) = mpsc::unbounded_channel();
        Self {
            api,
            timings,
            transport: Arc::new(transport),
            cmd_rx,
            event_tx,
            sync_tx,
            sync_rx,
            desired: HashMap::new(),
            desired_order: Vec::new(),
            desired_signature: String::new(),
            active: HashMap::new(),
            permission_denied_keys: HashSet::new(),
            conn: None,
            pending_connect: None,
            migrating_from: None,
            migrating_session: false,
            session_id: None,
            keepalive_timeout_secs: 10.0,
            last_message_at: Instant::now(),
            welcome_deadline: None,
            keepalive_deadline: None,
            stable_connection_deadline: None,
            reconnect_deadline: None,
            transient_retry_deadline: None,
            reconnect_attempt: 0,
            last_immediate_reconnect_at: None,
            transient_retry_attempt: 0,
            should_reconnect: false,
            sync_generation: Arc::new(AtomicU64::new(0)),
            in_flight_sync_gen: None,
            sync_queued: false,
            sync_auth_failure_emitted: false,
            seen_message_ids: HashSet::new(),
            seen_message_id_order: VecDeque::new(),
        }
    }

    async fn run(mut self) {
        loop {
            if self.event_tx.is_closed() {
                self.close_all_sockets().await;
                break;
            }

            let next_deadline = self.next_timer_deadline();

            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(ClientCommand::Shutdown) | None => {
                            self.disconnect().await;
                            break;
                        }
                        Some(ClientCommand::SetSubscriptions(subs)) => {
                            self.handle_set_subscriptions(subs).await;
                        }
                        Some(ClientCommand::ReconnectIfNeeded) => {
                            self.handle_reconnect_if_needed().await;
                        }
                    }
                }
                sync_msg = self.sync_rx.recv() => {
                    if let Some(msg) = sync_msg {
                        self.handle_sync_msg(msg);
                    }
                }
                connect_res = async {
                    match self.pending_connect.as_mut() {
                        Some(fut) => fut.await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.pending_connect = None;
                    self.handle_connect_result(connect_res).await;
                }
                incoming = async {
                    match self.conn.as_mut() {
                        Some(conn) => conn.stream.next().await,
                        None => std::future::pending().await,
                    }
                } => {
                    match incoming {
                        Some(TransportIncoming::Text(text)) => {
                            self.handle_text_frame(&text, true).await;
                        }
                        Some(TransportIncoming::Ping(payload)) => {
                            if let Some(conn) = self.conn.as_mut() {
                                conn.sink.pong(payload).await;
                            }
                        }
                        Some(TransportIncoming::Closed { .. } | TransportIncoming::Error(_)) | None => {
                            self.handle_current_socket_closed().await;
                        }
                    }
                }
                migrating_incoming = async {
                    match self.migrating_from.as_mut() {
                        Some(conn) => conn.stream.next().await,
                        None => std::future::pending().await,
                    }
                } => {
                    match migrating_incoming {
                        Some(TransportIncoming::Text(text)) => {
                            self.handle_text_frame(&text, false).await;
                        }
                        Some(TransportIncoming::Ping(payload)) => {
                            if let Some(conn) = self.migrating_from.as_mut() {
                                conn.sink.pong(payload).await;
                            }
                        }
                        Some(TransportIncoming::Closed { .. } | TransportIncoming::Error(_)) | None => {
                            self.migrating_from = None;
                        }
                    }
                }
                _ = async {
                    match next_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.handle_timers().await;
                }
            }
        }
    }

    fn emit(&self, event: EventSubEvent) {
        let _ = self.event_tx.try_send(event);
    }

    fn random_unit(&self) -> f64 {
        self.timings
            .jitter_override
            .unwrap_or_else(|| rand::rng().random::<f64>())
    }

    fn current_sync_generation(&self) -> u64 {
        self.sync_generation.load(Ordering::Acquire)
    }

    fn bump_sync_generation(&mut self) -> u64 {
        let next = self.sync_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.in_flight_sync_gen = None;
        self.sync_queued = false;
        next
    }

    fn keepalive_timeout(&self) -> Duration {
        let base = Duration::from_secs_f64(self.keepalive_timeout_secs)
            .saturating_add(self.timings.keepalive_grace);
        base.max(self.timings.welcome_timeout)
    }

    fn next_timer_deadline(&self) -> Option<Instant> {
        [
            self.welcome_deadline,
            self.keepalive_deadline,
            self.stable_connection_deadline,
            self.reconnect_deadline,
            self.transient_retry_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn clear_session_timers(&mut self) {
        self.welcome_deadline = None;
        self.keepalive_deadline = None;
        self.stable_connection_deadline = None;
        self.transient_retry_deadline = None;
    }

    async fn close_all_sockets(&mut self) {
        self.pending_connect = None;
        if let Some(mut old) = self.migrating_from.take() {
            old.sink.close().await;
        }
        if let Some(mut conn) = self.conn.take() {
            conn.sink.close().await;
        }
        self.migrating_session = false;
    }

    async fn disconnect(&mut self) {
        self.should_reconnect = false;
        self.bump_sync_generation();
        self.reconnect_attempt = 0;
        self.last_immediate_reconnect_at = None;
        self.transient_retry_attempt = 0;
        self.reconnect_deadline = None;
        self.clear_session_timers();
        self.close_all_sockets().await;
        let had_session = self.session_id.take().is_some();
        self.active.clear();
        self.permission_denied_keys.clear();
        if had_session {
            self.emit(EventSubEvent::Disconnected);
        }
    }

    async fn handle_set_subscriptions(&mut self, subscriptions: Vec<DesiredSubscription>) {
        let mut next: HashMap<String, DesiredSubscription> = HashMap::new();
        let mut next_order: Vec<String> = Vec::new();
        for subscription in subscriptions {
            let key = subscription_key(
                &subscription.kind,
                &subscription.version,
                &subscription.condition,
            );
            if let Some(existing) = next.get_mut(&key) {
                *existing = subscription;
                continue;
            }
            if next.len() >= self.timings.max_subscriptions {
                continue;
            }
            next_order.push(key.clone());
            next.insert(key, subscription);
        }

        let next_signature = desired_signature(&next_order);
        let signature_changed = next_signature != self.desired_signature;

        self.permission_denied_keys
            .retain(|key| next.contains_key(key));

        for (key, desired) in &next {
            if let Some(existing) = self.active.get_mut(key) {
                existing.channel_login = desired.channel_login.clone();
            }
        }

        self.desired = next;
        self.desired_order = next_order;
        self.desired_signature = next_signature;

        if self.desired.is_empty() {
            self.disconnect().await;
            return;
        }

        self.ensure_connected().await;
        if signature_changed || self.needs_subscription_sync() {
            self.queue_sync_subscriptions();
        }
    }

    async fn ensure_connected(&mut self) {
        self.should_reconnect = true;
        if self.conn.is_some() || self.pending_connect.is_some() {
            return;
        }
        let url = self.timings.url.clone();
        self.open_socket(url, false).await;
    }

    async fn handle_reconnect_if_needed(&mut self) {
        if !self.should_reconnect || self.desired.is_empty() {
            return;
        }
        if self.conn.is_some() || self.pending_connect.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_immediate_reconnect_at
            && now.saturating_duration_since(last) < self.timings.min_immediate_reconnect_gap
        {
            return;
        }
        self.last_immediate_reconnect_at = Some(now);
        self.reconnect_deadline = None;
        let url = self.timings.url.clone();
        self.open_socket(url, false).await;
    }

    async fn open_socket(&mut self, url: String, is_reconnect_migration: bool) {
        self.reconnect_deadline = None;
        self.welcome_deadline = None;
        self.keepalive_deadline = None;

        if !is_reconnect_migration {
            self.transient_retry_deadline = None;
            self.stable_connection_deadline = None;
            self.transient_retry_attempt = 0;
            self.close_all_sockets().await;
            let had_session = self.session_id.take().is_some();
            self.active.clear();
            self.bump_sync_generation();
            if had_session {
                self.emit(EventSubEvent::Disconnected);
            }
        } else {
            self.migrating_session = true;
        }

        let now = Instant::now();
        self.last_message_at = now;
        self.welcome_deadline = Some(now + self.timings.welcome_timeout);

        let transport = Arc::clone(&self.transport);
        self.pending_connect = Some(Box::pin(async move { transport.connect(url).await }));
    }

    async fn handle_connect_result(&mut self, result: ConnectResult<T::Sink, T::Stream>) {
        match result {
            Ok((sink, stream)) => {
                self.conn = Some(ActiveConnection { sink, stream });
                let now = Instant::now();
                self.last_message_at = now;
                self.welcome_deadline = Some(now + self.timings.welcome_timeout);
            }
            Err(err) => {
                tracing::debug!(error = %err, "EventSub WebSocket connect failed");
                self.handle_current_socket_closed().await;
            }
        }
    }

    async fn handle_current_socket_closed(&mut self) {
        self.conn = None;
        self.pending_connect = None;
        self.clear_session_timers();
        self.transient_retry_attempt = 0;
        self.migrating_session = false;

        if let Some(mut old) = self.migrating_from.take() {
            old.sink.close().await;
        }

        let had_session = self.session_id.take().is_some();
        self.active.clear();
        self.bump_sync_generation();

        if had_session {
            self.emit(EventSubEvent::Disconnected);
        }

        if self.should_reconnect && !self.desired.is_empty() {
            self.schedule_reconnect();
        }
    }

    async fn handle_timers(&mut self) {
        let now = Instant::now();

        if let Some(deadline) = self.stable_connection_deadline
            && now >= deadline
        {
            self.stable_connection_deadline = None;
            if self.session_id.is_some() {
                self.reconnect_attempt = 0;
            }
        }

        if let Some(deadline) = self.welcome_deadline
            && now >= deadline
        {
            self.welcome_deadline = None;
            self.abort_session_and_reconnect().await;
            return;
        }

        if let Some(deadline) = self.keepalive_deadline
            && now >= deadline
        {
            self.keepalive_deadline = None;
            if self.should_reconnect {
                self.abort_session_and_reconnect().await;
                return;
            }
        }

        if let Some(deadline) = self.transient_retry_deadline
            && now >= deadline
        {
            self.transient_retry_deadline = None;
            if self.session_id.is_some()
                && !self.desired.is_empty()
                && self.needs_subscription_sync()
            {
                self.queue_sync_subscriptions();
            }
        }

        if let Some(deadline) = self.reconnect_deadline
            && now >= deadline
        {
            self.reconnect_deadline = None;
            if self.should_reconnect
                && !self.desired.is_empty()
                && self.conn.is_none()
                && self.pending_connect.is_none()
            {
                let url = self.timings.url.clone();
                self.open_socket(url, false).await;
            }
        }
    }

    async fn abort_session_and_reconnect(&mut self) {
        self.bump_sync_generation();
        self.clear_session_timers();
        self.transient_retry_attempt = 0;
        self.close_all_sockets().await;
        let had_session = self.session_id.take().is_some();
        self.active.clear();
        if had_session {
            self.emit(EventSubEvent::Disconnected);
        }
        if self.should_reconnect && !self.desired.is_empty() {
            self.schedule_reconnect();
        }
    }

    async fn handle_text_frame(&mut self, raw: &str, is_current_socket: bool) {
        let Ok(frame) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        let Some(metadata) = frame.get("metadata").and_then(Value::as_object) else {
            return;
        };
        let message_type = metadata
            .get("message_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if message_type.is_empty() {
            return;
        }

        let message_id = metadata
            .get("message_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !message_id.is_empty() {
            if self.seen_message_ids.contains(message_id) {
                return;
            }
            self.remember_message_id(message_id.to_owned());
        }

        let now = Instant::now();
        self.last_message_at = now;
        if self.keepalive_deadline.is_some() {
            self.keepalive_deadline = Some(now + self.keepalive_timeout());
        }

        let payload = frame.get("payload");

        match message_type {
            "session_welcome" if is_current_socket => {
                self.handle_welcome(payload).await;
            }
            "session_keepalive" => {}
            "session_reconnect" if is_current_socket => {
                self.handle_reconnect(payload).await;
            }
            "notification" => {
                self.handle_notification(metadata, payload);
            }
            "revocation" => {
                self.handle_revocation(payload);
            }
            _ => {}
        }
    }

    async fn handle_welcome(&mut self, payload: Option<&Value>) {
        let Some(session) = payload
            .and_then(Value::as_object)
            .and_then(|p| p.get("session"))
            .and_then(Value::as_object)
        else {
            return;
        };
        let session_id = session
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if session_id.is_empty() {
            return;
        }

        self.welcome_deadline = None;

        if let Some(keepalive) = session
            .get("keepalive_timeout_seconds")
            .and_then(Value::as_f64)
            && keepalive.is_finite()
            && keepalive > 0.0
        {
            self.keepalive_timeout_secs = keepalive;
        }

        self.session_id = Some(session_id.clone());
        self.keepalive_deadline = Some(self.last_message_at + self.keepalive_timeout());
        self.arm_stable_connection_reset();

        let was_migration = self.migrating_session;
        self.migrating_session = false;
        if let Some(mut old_conn) = self.migrating_from.take() {
            old_conn.sink.close().await;
        }

        if !was_migration {
            self.active.clear();
            self.transient_retry_attempt = 0;
            self.transient_retry_deadline = None;
            self.emit(EventSubEvent::Connected { session_id });
        }

        self.queue_sync_subscriptions();
    }

    async fn handle_reconnect(&mut self, payload: Option<&Value>) {
        let reconnect_url = payload
            .and_then(Value::as_object)
            .and_then(|p| p.get("session"))
            .and_then(Value::as_object)
            .and_then(|s| s.get("reconnect_url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();

        if reconnect_url.is_empty() {
            self.abort_session_and_reconnect().await;
            return;
        }

        if let Some(mut previous_migrating) = self.migrating_from.take() {
            previous_migrating.sink.close().await;
        }
        self.migrating_from = self.conn.take();
        self.open_socket(reconnect_url, true).await;
    }

    fn handle_notification(
        &mut self,
        metadata: &serde_json::Map<String, Value>,
        payload: Option<&Value>,
    ) {
        let Some(payload_obj) = payload.and_then(Value::as_object) else {
            return;
        };
        let Some(subscription) = payload_obj.get("subscription").and_then(Value::as_object) else {
            return;
        };
        let Some(event) = payload_obj.get("event").filter(|v| v.is_object()) else {
            return;
        };

        let subscription_type = subscription
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let subscription_version = subscription
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let subscription_id = subscription
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let condition = extract_condition(subscription.get("condition"));

        let key = subscription_key(&subscription_type, &subscription_version, &condition);
        let channel_login = if let Some(active) = self.active.get_mut(&key) {
            if active.helix_id.is_none() && !subscription_id.is_empty() {
                active.helix_id = Some(subscription_id.clone());
                active.status = SubscriptionStatus::Enabled;
            }
            active.channel_login.clone()
        } else {
            None
        };

        let message_id = metadata
            .get("message_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let message_timestamp = metadata
            .get("message_timestamp")
            .and_then(Value::as_str)
            .and_then(|raw| DateTime::parse_from_rfc3339(raw.trim()).ok())
            .map(|dt| dt.with_timezone(&Utc));

        self.emit(EventSubEvent::Notification(Box::new(
            EventSubNotification {
                message_id,
                message_timestamp,
                subscription_type,
                subscription_version,
                subscription_id,
                condition,
                event: event.clone(),
                channel_login,
            },
        )));
    }

    fn handle_revocation(&mut self, payload: Option<&Value>) {
        let Some(subscription) = payload
            .and_then(Value::as_object)
            .and_then(|p| p.get("subscription"))
            .and_then(Value::as_object)
        else {
            return;
        };

        let kind = subscription
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let cond_key = condition_key(&extract_condition(subscription.get("condition")));

        let before = self.active.len();
        self.active.retain(|_, active| {
            !(active.kind == kind && condition_key(&active.condition) == cond_key)
        });

        if self.active.len() != before && !self.desired.is_empty() {
            self.queue_sync_subscriptions();
        }
    }

    fn needs_subscription_sync(&self) -> bool {
        if self.session_id.is_none() {
            return false;
        }
        for key in self.desired.keys() {
            if self.permission_denied_keys.contains(key) {
                continue;
            }
            match self.active.get(key) {
                None => return true,
                Some(active) => match active.status {
                    SubscriptionStatus::Failed => return true,
                    SubscriptionStatus::Rejected => continue,
                    SubscriptionStatus::Pending if active.helix_id.is_none() => continue,
                    SubscriptionStatus::Enabled => continue,
                    SubscriptionStatus::Pending => return true,
                },
            }
        }
        for key in self.active.keys() {
            if !self.desired.contains_key(key) {
                return true;
            }
        }
        false
    }

    fn has_retryable_failed_subscriptions(&self) -> bool {
        self.desired.keys().any(|key| {
            !self.permission_denied_keys.contains(key)
                && self
                    .active
                    .get(key)
                    .is_some_and(|active| active.status == SubscriptionStatus::Failed)
        })
    }

    fn queue_sync_subscriptions(&mut self) {
        if self.in_flight_sync_gen.is_some() {
            self.sync_queued = true;
            return;
        }
        self.start_sync_subscriptions();
    }

    fn start_sync_subscriptions(&mut self) {
        let Some(session_id) = self.session_id.clone() else {
            return;
        };

        let generation = self.sync_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.in_flight_sync_gen = Some(generation);
        self.sync_auth_failure_emitted = false;
        self.transient_retry_deadline = None;

        let stale_keys: Vec<String> = self
            .active
            .keys()
            .filter(|key| !self.desired.contains_key(*key))
            .cloned()
            .collect();
        let mut stale_helix_ids = Vec::new();
        for key in stale_keys {
            if let Some(removed) = self.active.remove(&key)
                && let Some(helix_id) = removed.helix_id
            {
                stale_helix_ids.push(helix_id);
            }
        }

        if stale_helix_ids.is_empty() {
            self.start_create_phase(generation, session_id);
            return;
        }

        let api = Arc::clone(&self.api);
        let sync_gen = Arc::clone(&self.sync_generation);
        let sync_tx = self.sync_tx.clone();
        let concurrency = self
            .timings
            .delete_concurrency
            .max(1)
            .min(stale_helix_ids.len());

        tokio::spawn(async move {
            let ids = Arc::new(stale_helix_ids);
            let cursor = Arc::new(AtomicUsize::new(0));
            let workers = (0..concurrency).map(|_| {
                let api = Arc::clone(&api);
                let sync_gen = Arc::clone(&sync_gen);
                let ids = Arc::clone(&ids);
                let cursor = Arc::clone(&cursor);
                async move {
                    loop {
                        if sync_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        let idx = cursor.fetch_add(1, Ordering::AcqRel);
                        let Some(id) = ids.get(idx) else {
                            break;
                        };
                        let _ = api.delete_subscription(id).await;
                    }
                }
            });
            futures::future::join_all(workers).await;
            let _ = sync_tx.send(SyncMsg::DeletesFinished {
                generation,
                session_id,
            });
        });
    }

    fn start_create_phase(&mut self, generation: u64, session_id: String) {
        let mut to_create: Vec<(String, DesiredSubscription)> = Vec::new();
        for key in &self.desired_order {
            if self.permission_denied_keys.contains(key) {
                continue;
            }
            let Some(desired) = self.desired.get(key) else {
                continue;
            };
            if let Some(existing) = self.active.get_mut(key)
                && matches!(
                    existing.status,
                    SubscriptionStatus::Enabled
                        | SubscriptionStatus::Pending
                        | SubscriptionStatus::Rejected
                )
            {
                existing.channel_login = desired.channel_login.clone();
                continue;
            }
            let existing_helix_id = self
                .active
                .get(key)
                .and_then(|existing| existing.helix_id.clone());
            self.active.insert(
                key.clone(),
                ActiveSubscription {
                    kind: desired.kind.clone(),
                    condition: desired.condition.clone(),
                    channel_login: desired.channel_login.clone(),
                    helix_id: existing_helix_id,
                    status: SubscriptionStatus::Pending,
                },
            );
            to_create.push((key.clone(), desired.clone()));
        }

        if to_create.is_empty() {
            if !self.has_retryable_failed_subscriptions() {
                self.transient_retry_attempt = 0;
            }
            self.finish_sync(generation);
            return;
        }

        let api = Arc::clone(&self.api);
        let sync_gen = Arc::clone(&self.sync_generation);
        let sync_tx = self.sync_tx.clone();
        let create_retry_max = self.timings.create_retry_max;
        let create_retry_fallback = self.timings.create_retry_fallback;
        let concurrency = self.timings.create_concurrency.max(1).min(to_create.len());

        tokio::spawn(async move {
            let items = Arc::new(to_create);
            let cursor = Arc::new(AtomicUsize::new(0));
            let expired_reported = Arc::new(AtomicBool::new(false));
            let had_transient_failure = Arc::new(AtomicBool::new(false));

            let workers = (0..concurrency).map(|_| {
                let api = Arc::clone(&api);
                let sync_gen = Arc::clone(&sync_gen);
                let sync_tx = sync_tx.clone();
                let items = Arc::clone(&items);
                let cursor = Arc::clone(&cursor);
                let expired_reported = Arc::clone(&expired_reported);
                let had_transient_failure = Arc::clone(&had_transient_failure);
                let session_id = session_id.clone();

                async move {
                    loop {
                        if sync_gen.load(Ordering::Acquire) != generation
                            || expired_reported.load(Ordering::Acquire)
                        {
                            break;
                        }
                        let idx = cursor.fetch_add(1, Ordering::AcqRel);
                        let Some((key, desired)) = items.get(idx) else {
                            break;
                        };

                        let result = create_subscription_with_retry(
                            api.as_ref(),
                            desired,
                            &session_id,
                            generation,
                            sync_gen.as_ref(),
                            create_retry_max,
                            create_retry_fallback,
                        )
                        .await;

                        if sync_gen.load(Ordering::Acquire) != generation {
                            break;
                        }

                        let outcome = match result {
                            Ok(id) => CreateOutcome::Created(id),
                            Err(err) => match err.status_code() {
                                Some(409) => CreateOutcome::Conflict409,
                                Some(401) => {
                                    expired_reported.store(true, Ordering::Release);
                                    CreateOutcome::Unauthorized401
                                }
                                Some(403) => CreateOutcome::Forbidden403,
                                _ if err.is_retryable() => {
                                    had_transient_failure.store(true, Ordering::Release);
                                    CreateOutcome::Transient
                                }
                                _ => CreateOutcome::Rejected,
                            },
                        };

                        let _ = sync_tx.send(SyncMsg::CreateResult {
                            generation,
                            session_id: session_id.clone(),
                            key: key.clone(),
                            outcome,
                        });
                    }
                }
            });

            futures::future::join_all(workers).await;

            let _ = sync_tx.send(SyncMsg::CreatesFinished {
                generation,
                session_id,
                expired_reported: expired_reported.load(Ordering::Acquire),
                had_transient_failure: had_transient_failure.load(Ordering::Acquire),
            });
        });
    }

    fn handle_sync_msg(&mut self, msg: SyncMsg) {
        match msg {
            SyncMsg::DeletesFinished {
                generation,
                session_id,
            } => {
                if generation != self.current_sync_generation()
                    || self.session_id.as_deref() != Some(session_id.as_str())
                {
                    return;
                }
                self.start_create_phase(generation, session_id);
            }
            SyncMsg::CreateResult {
                generation,
                session_id,
                key,
                outcome,
            } => {
                if generation != self.current_sync_generation()
                    || self.session_id.as_deref() != Some(session_id.as_str())
                {
                    return;
                }
                match outcome {
                    CreateOutcome::Created(helix_id) => {
                        if let Some(active) = self.active.get_mut(&key) {
                            active.helix_id = Some(helix_id);
                            active.status = SubscriptionStatus::Enabled;
                        }
                    }
                    CreateOutcome::Conflict409 => {
                        if let Some(active) = self.active.get_mut(&key) {
                            active.status = SubscriptionStatus::Enabled;
                        }
                    }
                    CreateOutcome::Unauthorized401 => {
                        if let Some(active) = self.active.get_mut(&key)
                            && active.status != SubscriptionStatus::Enabled
                        {
                            active.status = SubscriptionStatus::Failed;
                        }
                        if !self.sync_auth_failure_emitted {
                            self.sync_auth_failure_emitted = true;
                            self.emit(EventSubEvent::AuthFailure);
                        }
                    }
                    CreateOutcome::Forbidden403 => {
                        if let Some(active) = self.active.get_mut(&key)
                            && active.status != SubscriptionStatus::Enabled
                        {
                            active.status = SubscriptionStatus::Failed;
                        }
                        self.permission_denied_keys.insert(key);
                    }
                    CreateOutcome::Transient => {
                        if let Some(active) = self.active.get_mut(&key)
                            && active.status != SubscriptionStatus::Enabled
                        {
                            active.status = SubscriptionStatus::Failed;
                        }
                    }
                    CreateOutcome::Rejected => {
                        if let Some(active) = self.active.get_mut(&key)
                            && active.status != SubscriptionStatus::Enabled
                        {
                            active.status = SubscriptionStatus::Rejected;
                        }
                    }
                }
            }
            SyncMsg::CreatesFinished {
                generation,
                session_id,
                expired_reported,
                had_transient_failure,
            } => {
                if generation != self.current_sync_generation()
                    || self.session_id.as_deref() != Some(session_id.as_str())
                {
                    return;
                }

                if expired_reported {
                    for active in self.active.values_mut() {
                        if active.status == SubscriptionStatus::Pending && active.helix_id.is_none()
                        {
                            active.status = SubscriptionStatus::Failed;
                        }
                    }
                    self.transient_retry_deadline = None;
                } else if had_transient_failure || self.has_retryable_failed_subscriptions() {
                    self.schedule_transient_retry();
                } else {
                    self.transient_retry_attempt = 0;
                    self.transient_retry_deadline = None;
                }

                self.finish_sync(generation);
            }
        }
    }

    fn finish_sync(&mut self, generation: u64) {
        if self.in_flight_sync_gen != Some(generation) {
            return;
        }
        self.in_flight_sync_gen = None;
        if self.sync_queued {
            self.sync_queued = false;
            self.queue_sync_subscriptions();
        }
    }

    fn schedule_transient_retry(&mut self) {
        if self.session_id.is_none() || self.desired.is_empty() {
            return;
        }
        if self.transient_retry_deadline.is_some() {
            return;
        }
        let multiplier = 1u64
            .checked_shl(self.transient_retry_attempt.min(31))
            .unwrap_or(u64::MAX);
        let delay_ms = (self.timings.transient_retry_min.as_millis() as u64)
            .saturating_mul(multiplier)
            .min(self.timings.transient_retry_max.as_millis() as u64);
        self.transient_retry_attempt = self.transient_retry_attempt.saturating_add(1);
        self.transient_retry_deadline = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    fn schedule_reconnect(&mut self) {
        if !self.should_reconnect || self.desired.is_empty() {
            return;
        }
        if self.reconnect_deadline.is_some() {
            return;
        }
        let params = ReconnectBackoffParams::new(
            self.reconnect_attempt,
            self.timings.reconnect_min.as_millis() as u64,
            self.timings.reconnect_max.as_millis() as u64,
        );
        let delay_ms = compute_reconnect_delay_ms(params, self.random_unit());
        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
        self.reconnect_deadline = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    fn arm_stable_connection_reset(&mut self) {
        self.stable_connection_deadline = None;
        if self.timings.stable_connection.is_zero() {
            self.reconnect_attempt = 0;
            return;
        }
        self.stable_connection_deadline = Some(Instant::now() + self.timings.stable_connection);
    }

    fn remember_message_id(&mut self, message_id: String) {
        let shared: Arc<str> = Arc::from(message_id);
        self.seen_message_ids.insert(Arc::clone(&shared));
        self.seen_message_id_order.push_back(shared);
        while self.seen_message_id_order.len() > SEEN_MESSAGE_IDS_LIMIT {
            if let Some(oldest) = self.seen_message_id_order.pop_front() {
                self.seen_message_ids.remove(&oldest);
            }
        }
    }
}

async fn create_subscription_with_retry(
    api: &dyn EventSubApi,
    desired: &DesiredSubscription,
    session_id: &str,
    generation: u64,
    sync_gen: &AtomicU64,
    create_retry_max: usize,
    create_retry_fallback: Duration,
) -> Result<String, HelixError> {
    let mut attempt: usize = 0;
    loop {
        match api.create_subscription(desired, session_id).await {
            Ok(id) => return Ok(id),
            Err(err) => {
                if sync_gen.load(Ordering::Acquire) != generation {
                    return Err(err);
                }
                if err.status_code() != Some(429) || attempt >= create_retry_max {
                    return Err(err);
                }
                attempt += 1;
                let delay = err
                    .retry_after()
                    .filter(|d| !d.is_zero())
                    .unwrap_or_else(|| {
                        let factor = 1u32
                            .checked_shl((attempt - 1).min(31) as u32)
                            .unwrap_or(u32::MAX);
                        create_retry_fallback.saturating_mul(factor)
                    });
                tokio::time::sleep(delay).await;
            }
        }
    }
}

fn extract_condition(value: Option<&Value>) -> BTreeMap<String, String> {
    let Some(map) = value.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    map.iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use pretty_assertions::assert_eq;
    use serde_json::json;
    use tokio::time::advance;

    use super::*;

    struct MockSocketController {
        url: String,
        incoming_tx: mpsc::UnboundedSender<TransportIncoming>,
        closed: Arc<AtomicBool>,
    }

    impl MockSocketController {
        fn send_json(&self, value: &Value) {
            let _ = self
                .incoming_tx
                .send(TransportIncoming::Text(value.to_string()));
        }

        fn welcome(&self, session_id: &str, keepalive_seconds: u64) {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            self.send_json(&json!({
                "metadata": {
                    "message_id": format!("welcome-{session_id}-{seq}"),
                    "message_type": "session_welcome",
                    "message_timestamp": "2026-01-01T00:00:00Z",
                },
                "payload": {
                    "session": {
                        "id": session_id,
                        "keepalive_timeout_seconds": keepalive_seconds,
                        "reconnect_url": null,
                    }
                }
            }));
        }

        fn keepalive(&self, msg_id: &str) {
            self.send_json(&json!({
                "metadata": {
                    "message_id": msg_id,
                    "message_type": "session_keepalive",
                    "message_timestamp": "2026-01-01T00:00:05Z",
                },
                "payload": {}
            }));
        }

        fn reconnect(&self, reconnect_url: Option<&str>) {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            self.send_json(&json!({
                "metadata": {
                    "message_id": format!("reconnect-{seq}"),
                    "message_type": "session_reconnect",
                    "message_timestamp": "2026-01-01T00:00:00Z",
                },
                "payload": {
                    "session": {
                        "id": "old",
                        "reconnect_url": reconnect_url,
                    }
                }
            }));
        }

        fn notification(
            &self,
            msg_id: &str,
            sub: &DesiredSubscription,
            sub_id: &str,
            event: Value,
        ) {
            self.send_json(&json!({
                "metadata": {
                    "message_id": msg_id,
                    "message_type": "notification",
                    "message_timestamp": "2026-01-01T00:01:00Z",
                },
                "payload": {
                    "subscription": {
                        "id": sub_id,
                        "type": sub.kind,
                        "version": sub.version,
                        "condition": sub.condition,
                    },
                    "event": event,
                }
            }));
        }

        fn revocation(&self, msg_id: &str, sub: &DesiredSubscription) {
            self.send_json(&json!({
                "metadata": {
                    "message_id": msg_id,
                    "message_type": "revocation",
                    "message_timestamp": "2026-01-01T00:02:00Z",
                },
                "payload": {
                    "subscription": {
                        "id": "revoked-id",
                        "type": sub.kind,
                        "status": "authorization_revoked",
                        "condition": sub.condition,
                    }
                }
            }));
        }

        fn close_from_server(&self) {
            let _ = self
                .incoming_tx
                .send(TransportIncoming::Closed { reason: None });
        }

        fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }

    struct MockSink {
        closed: Arc<AtomicBool>,
    }

    impl EventSubSink for MockSink {
        fn close(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.closed.store(true, Ordering::Release);
            })
        }
    }

    struct MockStream {
        rx: mpsc::UnboundedReceiver<TransportIncoming>,
    }

    impl Stream for MockStream {
        type Item = TransportIncoming;

        fn poll_next(
            mut self: Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            self.rx.poll_recv(cx)
        }
    }

    #[derive(Clone)]
    struct MockTransport {
        sockets: Arc<Mutex<Vec<Arc<MockSocketController>>>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                sockets: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn count(&self) -> usize {
            self.sockets.lock().unwrap().len()
        }

        fn socket(&self, idx: usize) -> Arc<MockSocketController> {
            Arc::clone(&self.sockets.lock().unwrap()[idx])
        }
    }

    impl EventSubTransportFactory for MockTransport {
        type Sink = MockSink;
        type Stream = MockStream;

        fn connect(&self, url: String) -> BoxFuture<'_, ConnectResult<Self::Sink, Self::Stream>> {
            let sockets = Arc::clone(&self.sockets);
            Box::pin(async move {
                let (tx, rx) = mpsc::unbounded_channel();
                let closed = Arc::new(AtomicBool::new(false));
                let ctrl = Arc::new(MockSocketController {
                    url,
                    incoming_tx: tx,
                    closed: Arc::clone(&closed),
                });
                sockets.lock().unwrap().push(ctrl);
                Ok((MockSink { closed }, MockStream { rx }))
            })
        }
    }

    type CreateHandler =
        dyn Fn(&DesiredSubscription, &str) -> Result<String, HelixError> + Send + Sync;

    struct FakeApi {
        create_handler: Box<CreateHandler>,
        created: Mutex<Vec<(String, String)>>,
        deleted: Mutex<Vec<String>>,
    }

    impl FakeApi {
        fn new<F>(handler: F) -> Arc<Self>
        where
            F: Fn(&DesiredSubscription, &str) -> Result<String, HelixError> + Send + Sync + 'static,
        {
            Arc::new(Self {
                create_handler: Box::new(handler),
                created: Mutex::new(Vec::new()),
                deleted: Mutex::new(Vec::new()),
            })
        }

        fn created_broadcasters(&self) -> Vec<String> {
            self.created
                .lock()
                .unwrap()
                .iter()
                .map(|(b, _)| b.clone())
                .collect()
        }

        fn clear_created(&self) {
            self.created.lock().unwrap().clear();
        }

        fn deleted_ids(&self) -> Vec<String> {
            self.deleted.lock().unwrap().clone()
        }
    }

    impl EventSubApi for FakeApi {
        fn create_subscription<'a>(
            &'a self,
            subscription: &'a DesiredSubscription,
            session_id: &'a str,
        ) -> BoxFuture<'a, Result<String, HelixError>> {
            let broadcaster = subscription
                .condition
                .get("broadcaster_user_id")
                .cloned()
                .unwrap_or_default();
            self.created
                .lock()
                .unwrap()
                .push((broadcaster, session_id.to_owned()));
            let res = (self.create_handler)(subscription, session_id);
            Box::pin(async move { res })
        }

        fn delete_subscription<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), HelixError>> {
            self.deleted.lock().unwrap().push(id.to_owned());
            Box::pin(async move { Ok(()) })
        }
    }

    fn sub(broadcaster_id: &str) -> DesiredSubscription {
        DesiredSubscription {
            kind: "automod.message.hold".to_owned(),
            version: "2".to_owned(),
            condition: BTreeMap::from([
                ("broadcaster_user_id".to_owned(), broadcaster_id.to_owned()),
                ("moderator_user_id".to_owned(), "mod-1".to_owned()),
            ]),
            channel_login: Some(format!("chan{broadcaster_id}")),
        }
    }

    async fn flush_tasks() {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }

    fn fast_timings() -> EventSubTimings {
        EventSubTimings {
            jitter_override: Some(0.0),
            ..EventSubTimings::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn welcome_creates_subs_diffs_desired_and_caps_deterministically() {
        assert_eq!(MAX_EVENTSUB_SESSION_SUBSCRIPTIONS, 290);
        let transport = MockTransport::new();
        let api = FakeApi::new(|s, _| {
            Ok(format!(
                "helix-{}",
                s.condition.get("broadcaster_user_id").unwrap()
            ))
        });

        let mut timings = fast_timings();
        timings.max_subscriptions = 3;
        let (handle, rx) = EventSubClient::spawn_with(api.clone(), timings, transport.clone());

        flush_tasks().await;
        assert_eq!(transport.count(), 0);

        handle.set_subscriptions(vec![sub("1"), sub("2"), sub("3"), sub("4"), sub("5")]);
        flush_tasks().await;
        assert_eq!(transport.count(), 1);

        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;

        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-1".to_owned()
            }
        );

        let mut created = api.created_broadcasters();
        created.sort();
        assert_eq!(created, vec!["1", "2", "3"]);

        api.clear_created();
        handle.set_subscriptions(vec![sub("0"), sub("1"), sub("2"), sub("3")]);
        flush_tasks().await;

        assert_eq!(api.deleted_ids(), vec!["helix-3"]);
        assert_eq!(api.created_broadcasters(), vec!["0"]);

        handle.set_subscriptions(vec![]);
        flush_tasks().await;
        assert!(transport.socket(0).is_closed());
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);
    }

    #[tokio::test(start_paused = true)]
    async fn retries_transient_5xx_and_429_and_handles_409_403_401() {
        let transport = MockTransport::new();
        let attempts: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
        let attempts_clone = Arc::clone(&attempts);
        let deny_1 = Arc::new(AtomicBool::new(true));
        let deny_1_clone = Arc::clone(&deny_1);

        let api = FakeApi::new(move |s, _| {
            let id = s.condition.get("broadcaster_user_id").unwrap().clone();
            let mut guard = attempts_clone.lock().unwrap();
            let count = *guard.get(&id).unwrap_or(&0) + 1;
            guard.insert(id.clone(), count);
            drop(guard);

            match id.as_str() {
                "1" if deny_1_clone.load(Ordering::Acquire) => Err(HelixError::Forbidden {
                    message: "forbidden".to_owned(),
                }),
                "2" if count == 1 => Err(HelixError::Status {
                    code: 503,
                    message: "unavailable".to_owned(),
                }),
                "3" if count == 1 => Err(HelixError::RateLimited {
                    retry_after: Some(Duration::from_millis(500)),
                    message: "slow down".to_owned(),
                }),
                "4" => Err(HelixError::Status {
                    code: 409,
                    message: "already exists".to_owned(),
                }),
                "5" => Err(HelixError::Status {
                    code: 400,
                    message: "bad request".to_owned(),
                }),
                "6" => Err(HelixError::Unauthorized {
                    message: "expired".to_owned(),
                }),
                _ => Ok(format!("helix-{id}")),
            }
        });

        let mut timings = fast_timings();
        timings.transient_retry_min = Duration::from_secs(2);
        let (handle, rx) = EventSubClient::spawn_with(api.clone(), timings, transport.clone());

        handle.set_subscriptions(vec![sub("1"), sub("2"), sub("3"), sub("4"), sub("5")]);
        flush_tasks().await;
        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;
        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-1".to_owned()
            }
        );

        advance(Duration::from_millis(500)).await;
        flush_tasks().await;
        assert_eq!(attempts.lock().unwrap().get("3"), Some(&2));

        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(attempts.lock().unwrap().get("2"), Some(&2));
        assert_eq!(attempts.lock().unwrap().get("1"), Some(&1));
        assert_eq!(attempts.lock().unwrap().get("4"), Some(&1));
        assert_eq!(attempts.lock().unwrap().get("5"), Some(&1));

        api.clear_created();
        handle.set_subscriptions(vec![
            sub("1"),
            sub("2"),
            sub("3"),
            sub("4"),
            sub("5"),
            sub("6"),
        ]);
        flush_tasks().await;
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::AuthFailure);
        assert!(rx.try_recv().is_err());
        assert_eq!(api.created_broadcasters(), vec!["6"]);

        api.clear_created();
        handle.set_subscriptions(vec![sub("2"), sub("3"), sub("4"), sub("5")]);
        flush_tasks().await;
        assert!(api.created_broadcasters().is_empty());

        deny_1.store(false, Ordering::Release);
        handle.set_subscriptions(vec![sub("1"), sub("2"), sub("3"), sub("4"), sub("5")]);
        flush_tasks().await;
        assert_eq!(api.created_broadcasters(), vec!["1"]);
    }

    #[tokio::test(start_paused = true)]
    async fn session_reconnect_migrates_without_recreating_subs_and_closes_old_socket() {
        let transport = MockTransport::new();
        let api = FakeApi::new(|s, _| {
            Ok(format!(
                "helix-{}",
                s.condition.get("broadcaster_user_id").unwrap()
            ))
        });

        let (handle, rx) =
            EventSubClient::spawn_with(api.clone(), fast_timings(), transport.clone());

        handle.set_subscriptions(vec![sub("1")]);
        flush_tasks().await;
        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;
        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-1".to_owned()
            }
        );
        assert_eq!(api.created_broadcasters(), vec!["1"]);

        api.clear_created();
        transport
            .socket(0)
            .reconnect(Some("wss://eventsub.wss.twitch.tv/ws?migrate=1"));
        flush_tasks().await;
        assert_eq!(transport.count(), 2);
        assert_eq!(
            transport.socket(1).url,
            "wss://eventsub.wss.twitch.tv/ws?migrate=1"
        );
        assert!(!transport.socket(0).is_closed());

        transport
            .socket(0)
            .notification("n-during-mig", &sub("1"), "helix-1", json!({"x": 1}));
        flush_tasks().await;
        match rx.try_recv().unwrap() {
            EventSubEvent::Notification(notif) => {
                assert_eq!(notif.message_id, "n-during-mig");
                assert_eq!(notif.channel_login.as_deref(), Some("chan1"));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        transport.socket(1).welcome("sess-2", 30);
        flush_tasks().await;
        assert!(transport.socket(0).is_closed());
        assert!(api.created_broadcasters().is_empty());
        assert!(rx.try_recv().is_err());

        transport.socket(1).reconnect(None);
        flush_tasks().await;
        assert!(transport.socket(1).is_closed());
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);

        advance(Duration::from_secs(1)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 3);
        assert_eq!(transport.socket(2).url, TWITCH_EVENTSUB_WS_URL);
    }

    #[tokio::test(start_paused = true)]
    async fn welcome_timeout_and_keepalive_timeout_trigger_reconnect() {
        let transport = MockTransport::new();
        let api = FakeApi::new(|s, _| {
            Ok(format!(
                "helix-{}",
                s.condition.get("broadcaster_user_id").unwrap()
            ))
        });

        let mut timings = fast_timings();
        timings.welcome_timeout = Duration::from_secs(5);
        timings.reconnect_min = Duration::from_secs(1);
        timings.keepalive_grace = Duration::from_secs(2);

        let (handle, rx) = EventSubClient::spawn_with(api.clone(), timings, transport.clone());
        handle.set_subscriptions(vec![sub("1")]);
        flush_tasks().await;
        assert_eq!(transport.count(), 1);

        advance(Duration::from_secs(5)).await;
        flush_tasks().await;
        assert!(transport.socket(0).is_closed());
        assert!(rx.try_recv().is_err());

        advance(Duration::from_secs(1)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 2);

        transport.socket(1).welcome("sess-live", 10);
        flush_tasks().await;
        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-live".to_owned()
            }
        );

        advance(Duration::from_secs(11)).await;
        flush_tasks().await;
        transport.socket(1).keepalive("ka-1");
        flush_tasks().await;
        assert!(!transport.socket(1).is_closed());

        advance(Duration::from_secs(12)).await;
        flush_tasks().await;
        assert!(transport.socket(1).is_closed());
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);

        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn flapping_backoff_resets_after_stable_connection_and_reconnect_if_needed() {
        let transport = MockTransport::new();
        let api = FakeApi::new(|_, _| Ok("helix-1".to_owned()));

        let mut timings = fast_timings();
        timings.reconnect_min = Duration::from_secs(2);
        timings.reconnect_max = Duration::from_secs(60);
        timings.stable_connection = Duration::from_secs(10);
        timings.min_immediate_reconnect_gap = Duration::from_secs(1);

        let (handle, rx) = EventSubClient::spawn_with(api.clone(), timings, transport.clone());
        handle.set_subscriptions(vec![sub("1")]);
        flush_tasks().await;

        transport.socket(0).welcome("s1", 30);
        flush_tasks().await;
        let _ = rx.try_recv();
        transport.socket(0).close_from_server();
        flush_tasks().await;
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);

        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 2);

        transport.socket(1).welcome("s2", 30);
        flush_tasks().await;
        let _ = rx.try_recv();
        transport.socket(1).close_from_server();
        flush_tasks().await;
        let _ = rx.try_recv();

        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 2);
        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 3);

        transport.socket(2).welcome("s3", 30);
        flush_tasks().await;
        let _ = rx.try_recv();
        advance(Duration::from_secs(10)).await;
        flush_tasks().await;
        transport.socket(2).close_from_server();
        flush_tasks().await;
        let _ = rx.try_recv();

        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 4);

        transport.socket(3).close_from_server();
        flush_tasks().await;
        handle.reconnect_if_needed();
        flush_tasks().await;
        assert_eq!(transport.count(), 5);

        transport.socket(4).close_from_server();
        flush_tasks().await;
        handle.reconnect_if_needed();
        flush_tasks().await;
        assert_eq!(transport.count(), 5);

        advance(Duration::from_millis(1_100)).await;
        handle.reconnect_if_needed();
        flush_tasks().await;
        assert_eq!(transport.count(), 6);
    }

    #[tokio::test(start_paused = true)]
    async fn revocation_resyncs_duplicate_message_ids_dropped_and_shutdown_closes() {
        let transport = MockTransport::new();
        let api = FakeApi::new(|s, _| {
            Ok(format!(
                "helix-{}",
                s.condition.get("broadcaster_user_id").unwrap()
            ))
        });

        let (handle, rx) =
            EventSubClient::spawn_with(api.clone(), fast_timings(), transport.clone());
        let target = sub("1");
        handle.set_subscriptions(vec![target.clone()]);
        flush_tasks().await;

        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;
        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-1".to_owned()
            }
        );
        assert_eq!(api.created_broadcasters(), vec!["1"]);

        transport
            .socket(0)
            .notification("dup-id", &target, "helix-1", json!({"a": 1}));
        transport
            .socket(0)
            .notification("dup-id", &target, "helix-1", json!({"a": 2}));
        flush_tasks().await;

        match rx.try_recv().unwrap() {
            EventSubEvent::Notification(n) => {
                assert_eq!(n.message_id, "dup-id");
                assert_eq!(n.event, json!({"a": 1}));
                assert_eq!(n.channel_login.as_deref(), Some("chan1"));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(rx.try_recv().is_err());

        api.clear_created();
        transport.socket(0).revocation("rev-1", &target);
        flush_tasks().await;
        assert_eq!(api.created_broadcasters(), vec!["1"]);

        handle.shutdown();
        flush_tasks().await;
        assert!(transport.socket(0).is_closed());
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);
    }

    #[tokio::test(start_paused = true)]
    async fn migration_welcome_timeout_closes_both_sockets_and_reconnects_to_base_url() {
        let transport = MockTransport::new();
        let api = FakeApi::new(|s, _| {
            Ok(format!(
                "helix-{}",
                s.condition.get("broadcaster_user_id").unwrap()
            ))
        });

        let mut timings = fast_timings();
        timings.welcome_timeout = Duration::from_secs(5);
        timings.reconnect_min = Duration::from_secs(1);

        let (handle, rx) = EventSubClient::spawn_with(api.clone(), timings, transport.clone());
        handle.set_subscriptions(vec![sub("1")]);
        flush_tasks().await;
        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;
        assert_eq!(
            rx.try_recv().unwrap(),
            EventSubEvent::Connected {
                session_id: "sess-1".to_owned()
            }
        );

        transport
            .socket(0)
            .reconnect(Some("wss://eventsub.wss.twitch.tv/ws?migrate=1"));
        flush_tasks().await;
        assert_eq!(transport.count(), 2);
        assert_eq!(
            transport.socket(1).url,
            "wss://eventsub.wss.twitch.tv/ws?migrate=1"
        );

        advance(Duration::from_secs(5)).await;
        flush_tasks().await;
        assert!(transport.socket(0).is_closed());
        assert!(transport.socket(1).is_closed());
        assert_eq!(rx.try_recv().unwrap(), EventSubEvent::Disconnected);

        advance(Duration::from_secs(1)).await;
        flush_tasks().await;
        assert_eq!(transport.count(), 3);
        assert_eq!(transport.socket(2).url, TWITCH_EVENTSUB_WS_URL);
    }

    #[tokio::test(start_paused = true)]
    async fn notification_marks_pending_sub_enabled_and_429_fallback_backoff_works() {
        struct GatedApi {
            gate: Arc<tokio::sync::Notify>,
            attempts: Arc<AtomicUsize>,
            deleted: Arc<Mutex<Vec<String>>>,
        }

        impl EventSubApi for GatedApi {
            fn create_subscription<'a>(
                &'a self,
                subscription: &'a DesiredSubscription,
                _session_id: &'a str,
            ) -> BoxFuture<'a, Result<String, HelixError>> {
                let id = subscription
                    .condition
                    .get("broadcaster_user_id")
                    .cloned()
                    .unwrap_or_default();
                let gate = Arc::clone(&self.gate);
                let attempts = Arc::clone(&self.attempts);
                Box::pin(async move {
                    if id == "1" {
                        gate.notified().await;
                        return Err(HelixError::Status {
                            code: 409,
                            message: "conflict".to_owned(),
                        });
                    }
                    let n = attempts.fetch_add(1, Ordering::AcqRel) + 1;
                    if n <= 2 {
                        return Err(HelixError::RateLimited {
                            retry_after: None,
                            message: "rate limited".to_owned(),
                        });
                    }
                    Ok("helix-2".to_owned())
                })
            }

            fn delete_subscription<'a>(
                &'a self,
                id: &'a str,
            ) -> BoxFuture<'a, Result<(), HelixError>> {
                self.deleted.lock().unwrap().push(id.to_owned());
                Box::pin(async move { Ok(()) })
            }
        }

        let gate = Arc::new(tokio::sync::Notify::new());
        let attempts = Arc::new(AtomicUsize::new(0));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let api = Arc::new(GatedApi {
            gate: Arc::clone(&gate),
            attempts: Arc::clone(&attempts),
            deleted: Arc::clone(&deleted),
        });

        let transport = MockTransport::new();
        let mut timings = fast_timings();
        timings.create_retry_fallback = Duration::from_secs(1);

        let (handle, rx) = EventSubClient::spawn_with(api, timings, transport.clone());
        let s1 = sub("1");
        let s2 = sub("2");
        handle.set_subscriptions(vec![s1.clone(), s2]);
        flush_tasks().await;
        transport.socket(0).welcome("sess-1", 30);
        flush_tasks().await;
        let _ = rx.try_recv();

        transport
            .socket(0)
            .notification("notif-1", &s1, "helix-from-notif", json!({"ok": true}));
        flush_tasks().await;
        match rx.try_recv().unwrap() {
            EventSubEvent::Notification(n) => {
                assert_eq!(n.subscription_id, "helix-from-notif");
                assert_eq!(n.channel_login.as_deref(), Some("chan1"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        assert_eq!(attempts.load(Ordering::Acquire), 1);
        advance(Duration::from_secs(1)).await;
        flush_tasks().await;
        assert_eq!(attempts.load(Ordering::Acquire), 2);
        advance(Duration::from_secs(2)).await;
        flush_tasks().await;
        assert_eq!(attempts.load(Ordering::Acquire), 3);

        gate.notify_waiters();
        flush_tasks().await;

        handle.set_subscriptions(vec![sub("2")]);
        flush_tasks().await;
        assert_eq!(deleted.lock().unwrap().as_slice(), &["helix-from-notif"]);
    }
}
