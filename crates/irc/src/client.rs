use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use futures::{SinkExt, Stream, StreamExt};
use peepochat_model::{ChatEvent, ConnectionRole, normalize_login};
use rand::RngExt;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::backoff::{ReconnectBackoffParams, compute_reconnect_delay_ms};
use crate::join_queue::{DEFAULT_JOIN_BUCKET_CAPACITY, DEFAULT_JOIN_BUCKET_WINDOW, IrcJoinQueue};
use crate::line::parse_line_borrowed;
use crate::parse::{
    parse_clearchat_borrowed, parse_clearmsg_borrowed, parse_notice_borrowed,
    parse_privmsg_borrowed, parse_roomstate_borrowed, parse_usernotice_borrowed,
    parse_userstate_borrowed,
};

pub const TWITCH_IRC_WS_URL: &str = "wss://irc-ws.chat.twitch.tv:443";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub login: String,
    pub access_token: String,
}

impl Credentials {
    fn normalized(self) -> Option<Self> {
        let login = self.login.trim().to_lowercase();
        let access_token = self.access_token.trim().to_owned();
        if login.is_empty() || access_token.is_empty() {
            None
        } else {
            Some(Self {
                login,
                access_token,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrcClientOptions {
    pub role: ConnectionRole,
    pub credentials: Option<Credentials>,
}

#[derive(Debug, Clone)]
pub struct IrcTimings {
    pub url: String,
    pub join_bucket_capacity: usize,
    pub join_bucket_window: Duration,
    pub join_ack_timeout: Duration,
    pub join_max_retries: usize,
    pub handshake_timeout: Duration,
    pub stable_connection: Duration,
    pub reconnect_delay: Duration,
    pub reconnect_max: Duration,
    pub prompt_reconnect_max_jitter: Duration,
    pub min_immediate_reconnect_gap: Duration,
    pub heartbeat_interval: Duration,
    pub heartbeat_pong_timeout: Duration,
    pub jitter_override: Option<f64>,
}

impl Default for IrcTimings {
    fn default() -> Self {
        Self {
            url: TWITCH_IRC_WS_URL.to_owned(),
            join_bucket_capacity: DEFAULT_JOIN_BUCKET_CAPACITY,
            join_bucket_window: DEFAULT_JOIN_BUCKET_WINDOW,
            join_ack_timeout: Duration::from_millis(7_500),
            join_max_retries: 1,
            handshake_timeout: Duration::from_secs(10),
            stable_connection: Duration::from_secs(10),
            reconnect_delay: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(60),
            prompt_reconnect_max_jitter: Duration::from_millis(250),
            min_immediate_reconnect_gap: Duration::from_secs(1),
            heartbeat_interval: Duration::from_secs(5),
            heartbeat_pong_timeout: Duration::from_secs(4),
            jitter_override: None,
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SendError {
    #[error("cannot send messages on a read-only IRC connection")]
    ReadOnlyConnection,
    #[error("message or channel is empty")]
    EmptyMessage,
    #[error("IRC connection is not connected")]
    NotConnected,
    #[error("IRC client has been shut down")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportIncoming {
    Text(String),
    Closed { reason: Option<String> },
    Error(String),
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type ConnectResult<S, R> = Result<(S, R), String>;

pub trait IrcSink: Send + 'static {
    fn send_line(&mut self, line: String) -> BoxFuture<'_, Result<(), String>>;
    fn close(&mut self, reason: Option<String>) -> BoxFuture<'_, ()>;
}

pub trait IrcTransportFactory: Send + Sync + 'static {
    type Sink: IrcSink;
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

const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

impl IrcSink for WsSink {
    fn send_line(&mut self, line: String) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            match tokio::time::timeout(
                WS_WRITE_TIMEOUT,
                self.inner.send(WsMessage::Text(line.into())),
            )
            .await
            {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(_) => Err("IRC write timed out".to_owned()),
            }
        })
    }

    fn close(&mut self, reason: Option<String>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let frame = reason.map(|text| CloseFrame {
                code: CloseCode::Library(4000),
                reason: text.into(),
            });
            let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, async {
                let _ = self.inner.send(WsMessage::Close(frame)).await;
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

impl IrcTransportFactory for WebSocketTransport {
    type Sink = WsSink;
    type Stream = WsStream;

    fn connect(&self, url: String) -> BoxFuture<'_, Result<(Self::Sink, Self::Stream), String>> {
        Box::pin(async move {
            let (ws_stream, _) = tokio_tungstenite::connect_async(&url)
                .await
                .map_err(|err| err.to_string())?;
            let (sink, stream) = ws_stream.split();
            Ok((WsSink { inner: sink }, WsStream { inner: stream }))
        })
    }
}

enum ClientCommand {
    SetChannels(Vec<String>),
    SendRaw(String),
    ProbeSendStatus(Vec<String>),
    SetCredentials(Option<Credentials>),
    Reconnect,
    ReconnectIfNeeded,
    Shutdown,
}

#[derive(Clone)]
pub struct IrcHandle {
    role: ConnectionRole,
    cmd_tx: mpsc::UnboundedSender<ClientCommand>,
    connected: Arc<AtomicBool>,
}

impl IrcHandle {
    pub fn role(&self) -> ConnectionRole {
        self.role
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn set_channels(&self, channels: Vec<String>) {
        let _ = self.cmd_tx.send(ClientCommand::SetChannels(channels));
    }

    pub fn send_privmsg(
        &self,
        channel: impl Into<String>,
        text: impl Into<String>,
        reply_parent_message_id: Option<String>,
    ) -> Result<(), SendError> {
        self.send_privmsg_internal(channel.into(), text.into(), reply_parent_message_id, false)
    }

    pub fn send_action(
        &self,
        channel: impl Into<String>,
        text: impl Into<String>,
        reply_parent_message_id: Option<String>,
    ) -> Result<(), SendError> {
        self.send_privmsg_internal(channel.into(), text.into(), reply_parent_message_id, true)
    }

    fn send_privmsg_internal(
        &self,
        channel: String,
        text: String,
        reply_parent_message_id: Option<String>,
        is_action: bool,
    ) -> Result<(), SendError> {
        if self.role != ConnectionRole::Send {
            return Err(SendError::ReadOnlyConnection);
        }

        let normalized_channel = normalize_login(&channel);
        let sanitized_text = sanitize_outbound_text(&text);
        if normalized_channel.is_empty() || sanitized_text.is_empty() {
            return Err(SendError::EmptyMessage);
        }

        if !self.is_connected() {
            return Err(SendError::NotConnected);
        }

        let reply_tag = reply_parent_message_id
            .as_deref()
            .map(sanitize_tag_token)
            .filter(|s| !s.is_empty())
            .map(|id| format!("@reply-parent-msg-id={id} "))
            .unwrap_or_default();

        let payload = if is_action {
            format!("\x01ACTION {sanitized_text}\x01")
        } else {
            sanitized_text
        };

        let line = format!("{reply_tag}PRIVMSG #{normalized_channel} :{payload}");
        self.cmd_tx
            .send(ClientCommand::SendRaw(line))
            .map_err(|_| SendError::Closed)
    }

    pub fn probe_send_status(&self, channels: Vec<String>) {
        let _ = self.cmd_tx.send(ClientCommand::ProbeSendStatus(channels));
    }

    pub fn set_credentials(&self, credentials: Option<Credentials>) {
        let _ = self.cmd_tx.send(ClientCommand::SetCredentials(credentials));
    }

    pub fn reconnect(&self) {
        let _ = self.cmd_tx.send(ClientCommand::Reconnect);
    }

    pub fn reconnect_if_needed(&self) {
        let _ = self.cmd_tx.send(ClientCommand::ReconnectIfNeeded);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(ClientCommand::Shutdown);
    }
}

fn sanitize_outbound_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(' ');
        } else if ch == '\n' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn sanitize_tag_token(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|&c| !matches!(c, '\r' | '\n' | ' ' | ';'))
        .collect()
}

fn generate_anonymous_nick() -> String {
    let suffix: u32 = rand::rng().random_range(10_000..=99_999);
    format!("justinfan{suffix}")
}

pub struct IrcClient;

impl IrcClient {
    pub fn spawn(options: IrcClientOptions) -> (IrcHandle, async_channel::Receiver<ChatEvent>) {
        Self::spawn_with_timings(options, IrcTimings::default())
    }

    pub fn spawn_with_timings(
        options: IrcClientOptions,
        timings: IrcTimings,
    ) -> (IrcHandle, async_channel::Receiver<ChatEvent>) {
        Self::spawn_with_transport(options, timings, WebSocketTransport)
    }

    pub fn spawn_with_transport<T: IrcTransportFactory>(
        options: IrcClientOptions,
        timings: IrcTimings,
        transport: T,
    ) -> (IrcHandle, async_channel::Receiver<ChatEvent>) {
        let (event_tx, event_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let connected = Arc::new(AtomicBool::new(false));
        let role = options.role;

        let actor = IrcClientActor::new(
            options,
            timings,
            transport,
            cmd_rx,
            event_tx,
            Arc::clone(&connected),
        );
        tokio::spawn(actor.run());

        (
            IrcHandle {
                role,
                cmd_tx,
                connected,
            },
            event_rx,
        )
    }
}

struct ActiveConnection<T: IrcTransportFactory> {
    sink: T::Sink,
    stream: T::Stream,
}

type PendingConnect<T> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    (
                        <T as IrcTransportFactory>::Sink,
                        <T as IrcTransportFactory>::Stream,
                    ),
                    String,
                >,
            > + Send,
    >,
>;

struct IrcClientActor<T: IrcTransportFactory> {
    role: ConnectionRole,
    credentials: Option<Credentials>,
    anonymous_nick: String,
    timings: IrcTimings,
    transport: Arc<T>,
    cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
    event_tx: async_channel::Sender<ChatEvent>,
    connected_flag: Arc<AtomicBool>,

    conn: Option<ActiveConnection<T>>,
    pending_connect: Option<PendingConnect<T>>,

    desired_channels: HashSet<String>,
    has_channel_filter: bool,
    joined_channels: HashSet<String>,
    pending_joins: HashMap<String, Instant>,
    join_attempts: HashMap<String, usize>,
    pending_parts: HashSet<String>,
    status_probe_channels: HashSet<String>,
    join_queue: IrcJoinQueue,

    handshake_deadline: Option<Instant>,
    stable_connection_deadline: Option<Instant>,
    reconnect_deadline: Option<Instant>,
    heartbeat_interval_deadline: Option<Instant>,
    heartbeat_pong_deadline: Option<Instant>,

    last_immediate_reconnect_at: Option<Instant>,
    prompt_reconnect_pending: bool,
    intentional_close: bool,
    session_open: bool,
    auth_failed: bool,
    welcome_received: bool,
    reconnect_attempt: u32,
}

impl<T: IrcTransportFactory> IrcClientActor<T> {
    fn new(
        options: IrcClientOptions,
        timings: IrcTimings,
        transport: T,
        cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
        event_tx: async_channel::Sender<ChatEvent>,
        connected_flag: Arc<AtomicBool>,
    ) -> Self {
        let join_queue =
            IrcJoinQueue::new(timings.join_bucket_capacity, timings.join_bucket_window);
        let credentials = options.credentials.and_then(Credentials::normalized);
        let should_open_initially = match options.role {
            ConnectionRole::Read => true,
            ConnectionRole::Send => credentials.is_some(),
        };

        Self {
            role: options.role,
            credentials,
            anonymous_nick: generate_anonymous_nick(),
            timings,
            transport: Arc::new(transport),
            cmd_rx,
            event_tx,
            connected_flag,
            conn: None,
            pending_connect: None,
            desired_channels: HashSet::new(),
            has_channel_filter: false,
            joined_channels: HashSet::new(),
            pending_joins: HashMap::new(),
            join_attempts: HashMap::new(),
            pending_parts: HashSet::new(),
            status_probe_channels: HashSet::new(),
            join_queue,
            handshake_deadline: None,
            stable_connection_deadline: None,
            reconnect_deadline: None,
            heartbeat_interval_deadline: None,
            heartbeat_pong_deadline: None,
            last_immediate_reconnect_at: None,
            prompt_reconnect_pending: false,
            intentional_close: false,
            session_open: should_open_initially,
            auth_failed: false,
            welcome_received: false,
            reconnect_attempt: 0,
        }
    }

    async fn run(mut self) {
        if self.session_open {
            self.start_connect();
        }

        loop {
            if self.event_tx.is_closed() {
                self.close_connection_silently().await;
                break;
            }

            let now = Instant::now();
            let next_deadline = self.next_timer_deadline(now);

            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(ClientCommand::Shutdown) | None => {
                            self.handle_shutdown().await;
                            break;
                        }
                        Some(other) => self.handle_command(other).await,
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
                            self.handle_text_frame(&text).await;
                        }
                        Some(TransportIncoming::Closed { reason }) => {
                            self.handle_transport_closed(reason).await;
                        }
                        Some(TransportIncoming::Error(err)) => {
                            self.emit(ChatEvent::Error { text: err.clone() });
                            self.handle_transport_closed(Some(err)).await;
                        }
                        None => {
                            self.handle_transport_closed(None).await;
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

    fn emit(&self, event: ChatEvent) {
        let _ = self.event_tx.try_send(event);
    }

    fn random_unit(&self) -> f64 {
        self.timings
            .jitter_override
            .unwrap_or_else(|| rand::rng().random::<f64>())
    }

    fn is_channel_desired(&self, channel: &str) -> bool {
        match self.role {
            ConnectionRole::Send => self.status_probe_channels.contains(channel),
            ConnectionRole::Read => {
                !self.has_channel_filter || self.desired_channels.contains(channel)
            }
        }
    }

    fn should_reconnect(&self) -> bool {
        if !self.session_open || self.intentional_close || self.auth_failed {
            return false;
        }
        match self.role {
            ConnectionRole::Read => !self.has_channel_filter || !self.desired_channels.is_empty(),
            ConnectionRole::Send => self.credentials.is_some(),
        }
    }

    fn next_timer_deadline(&mut self, now: Instant) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        let mut consider = |candidate: Option<Instant>| {
            if let Some(instant) = candidate {
                earliest = Some(match earliest {
                    Some(current) => current.min(instant),
                    None => instant,
                });
            }
        };

        consider(self.handshake_deadline);
        consider(self.stable_connection_deadline);
        consider(self.reconnect_deadline);
        consider(self.heartbeat_interval_deadline);
        consider(self.heartbeat_pong_deadline);

        if self.conn.is_some() && self.welcome_received {
            consider(self.join_queue.next_drain_at(now));
            consider(self.pending_joins.values().min().copied());
        }

        earliest
    }

    fn clear_timers(&mut self) {
        self.handshake_deadline = None;
        self.stable_connection_deadline = None;
        self.reconnect_deadline = None;
        self.heartbeat_interval_deadline = None;
        self.heartbeat_pong_deadline = None;
    }

    fn clear_join_state(&mut self, reset_tokens: bool) {
        self.join_queue.clear(reset_tokens);
        self.pending_joins.clear();
        self.join_attempts.clear();
        self.pending_parts.clear();
    }

    fn start_connect(&mut self) {
        if self.conn.is_some() || self.pending_connect.is_some() {
            return;
        }
        if self.role == ConnectionRole::Send && self.credentials.is_none() {
            return;
        }

        self.reconnect_deadline = None;
        self.stable_connection_deadline = None;
        self.welcome_received = false;
        self.connected_flag.store(false, Ordering::Release);

        let now = Instant::now();
        self.handshake_deadline = Some(now + self.timings.handshake_timeout);

        let transport = Arc::clone(&self.transport);
        let url = self.timings.url.clone();
        self.pending_connect = Some(Box::pin(async move { transport.connect(url).await }));
    }

    async fn handle_connect_result(&mut self, result: Result<(T::Sink, T::Stream), String>) {
        match result {
            Ok((sink, stream)) => {
                self.conn = Some(ActiveConnection { sink, stream });
                self.handshake_deadline = Some(Instant::now() + self.timings.handshake_timeout);

                let (pass, nick) = match &self.credentials {
                    Some(creds) => {
                        let pass = if creds.access_token.starts_with("oauth:") {
                            creds.access_token.clone()
                        } else {
                            format!("oauth:{}", creds.access_token)
                        };
                        (pass, creds.login.clone())
                    }
                    None => ("oauth:anonymous".to_owned(), self.anonymous_nick.clone()),
                };

                let lines = [
                    "CAP REQ :twitch.tv/tags twitch.tv/commands".to_owned(),
                    format!("PASS {pass}"),
                    format!("NICK {nick}"),
                ];
                for line in lines {
                    if !self.send_wire_line(line).await {
                        return;
                    }
                }
            }
            Err(err) => {
                self.handshake_deadline = None;
                self.emit(ChatEvent::Error { text: err.clone() });
                if self.should_reconnect() {
                    self.emit(ChatEvent::Disconnected { reason: Some(err) });
                    self.schedule_reconnect(false);
                } else {
                    self.emit(ChatEvent::Disconnected { reason: None });
                }
            }
        }
    }

    async fn send_wire_line(&mut self, line: String) -> bool {
        if !is_single_wire_line(&line) {
            tracing::warn!("refusing to send IRC line containing a line break or NUL");
            return false;
        }
        let Some(conn) = self.conn.as_mut() else {
            return false;
        };
        if let Err(err) = conn.sink.send_line(line).await {
            self.emit(ChatEvent::Error { text: err.clone() });
            self.handle_transport_closed(Some(err)).await;
            return false;
        }
        true
    }

    async fn close_connection_silently(&mut self) {
        self.pending_connect = None;
        if let Some(mut conn) = self.conn.take() {
            conn.sink.close(None).await;
        }
        self.connected_flag.store(false, Ordering::Release);
        self.welcome_received = false;
    }

    async fn handle_shutdown(&mut self) {
        let was_active = self.conn.is_some() || self.pending_connect.is_some();
        self.intentional_close = true;
        self.session_open = false;
        self.desired_channels.clear();
        self.status_probe_channels.clear();
        self.joined_channels.clear();
        self.clear_timers();
        self.clear_join_state(true);
        self.reconnect_attempt = 0;
        self.prompt_reconnect_pending = false;
        self.last_immediate_reconnect_at = None;
        self.close_connection_silently().await;
        if was_active {
            self.emit(ChatEvent::Disconnected { reason: None });
        }
    }

    async fn handle_command(&mut self, command: ClientCommand) {
        match command {
            ClientCommand::SetChannels(channels) => {
                if self.role == ConnectionRole::Send {
                    return;
                }

                let mut normalized = HashSet::new();
                for channel in channels {
                    let login = normalize_login(&channel);
                    if !login.is_empty() {
                        normalized.insert(login);
                    }
                }

                self.has_channel_filter = true;
                self.desired_channels = normalized;

                if !self.session_open {
                    if self.desired_channels.is_empty() {
                        return;
                    }
                    self.intentional_close = false;
                    self.session_open = true;
                    self.auth_failed = false;
                    self.start_connect();
                    return;
                }

                if self.conn.is_none()
                    && self.pending_connect.is_none()
                    && !self.desired_channels.is_empty()
                    && !self.auth_failed
                    && self.reconnect_deadline.is_none()
                {
                    self.start_connect();
                    return;
                }

                if self.conn.is_some() && self.welcome_received {
                    self.sync_joins().await;
                }
            }
            ClientCommand::SendRaw(line) => {
                if self.role == ConnectionRole::Send && self.conn.is_some() && self.welcome_received
                {
                    let _ = self.send_wire_line(line).await;
                }
            }
            ClientCommand::ProbeSendStatus(channels) => {
                if self.role != ConnectionRole::Send
                    || self.conn.is_none()
                    || !self.welcome_received
                {
                    return;
                }
                for channel in channels {
                    let normalized = normalize_login(&channel);
                    if normalized.is_empty()
                        || self.status_probe_channels.contains(&normalized)
                        || self.joined_channels.contains(&normalized)
                        || self.pending_joins.contains_key(&normalized)
                        || self.join_queue.contains(&normalized)
                    {
                        continue;
                    }
                    self.status_probe_channels.insert(normalized.clone());
                    self.pending_parts.remove(&normalized);
                    self.join_queue.enqueue(normalized);
                }
                self.drain_join_queue().await;
            }
            ClientCommand::SetCredentials(new_creds) => {
                self.credentials = new_creds.and_then(Credentials::normalized);
                self.auth_failed = false;
                self.reconnect_attempt = 0;
                self.prompt_reconnect_pending = false;
                self.clear_timers();
                self.clear_join_state(false);

                let had_conn = self.conn.is_some() || self.pending_connect.is_some();
                if self.role == ConnectionRole::Read {
                    let parted: Vec<String> = self.joined_channels.drain().collect();
                    for channel in parted {
                        if self.is_channel_desired(&channel) {
                            self.emit(ChatEvent::ChannelParted { channel });
                        }
                    }
                } else {
                    self.joined_channels.clear();
                    self.status_probe_channels.clear();
                }

                self.close_connection_silently().await;
                if had_conn {
                    self.emit(ChatEvent::Disconnected { reason: None });
                }

                match self.role {
                    ConnectionRole::Send => {
                        if self.credentials.is_some() {
                            self.intentional_close = false;
                            self.session_open = true;
                            self.start_connect();
                        } else {
                            self.session_open = false;
                        }
                    }
                    ConnectionRole::Read => {
                        self.intentional_close = false;
                        self.session_open = true;
                        if !self.has_channel_filter || !self.desired_channels.is_empty() {
                            self.start_connect();
                        }
                    }
                }
            }
            ClientCommand::Reconnect => {
                if !self.session_open || self.intentional_close || self.auth_failed {
                    return;
                }
                let reason = "Connection lost".to_owned();
                self.emit(ChatEvent::ConnectionLost {
                    reason: reason.clone(),
                });
                if let Some(mut conn) = self.conn.take() {
                    conn.sink.close(Some(reason.clone())).await;
                    self.handle_disconnect_cleanup(Some(reason)).await;
                    return;
                }
                if self.pending_connect.take().is_some() {
                    self.handle_disconnect_cleanup(Some(reason)).await;
                    return;
                }
                self.emit(ChatEvent::Disconnected {
                    reason: Some(reason),
                });
                self.schedule_reconnect(false);
            }
            ClientCommand::ReconnectIfNeeded => {
                if !self.should_reconnect() {
                    return;
                }
                if self.conn.is_some() || self.pending_connect.is_some() {
                    if self.conn.is_some() && self.welcome_received {
                        self.heartbeat_interval_deadline =
                            Some(Instant::now() + self.timings.heartbeat_interval);
                    }
                    return;
                }
                let now = Instant::now();
                if let Some(last) = self.last_immediate_reconnect_at
                    && now.saturating_duration_since(last)
                        < self.timings.min_immediate_reconnect_gap
                {
                    return;
                }
                self.last_immediate_reconnect_at = Some(now);
                self.reconnect_deadline = None;
                self.welcome_received = false;
                if self.role == ConnectionRole::Read {
                    self.joined_channels.clear();
                }
                self.start_connect();
            }
            ClientCommand::Shutdown => {}
        }
    }

    async fn handle_timers(&mut self) {
        let now = Instant::now();

        if let Some(deadline) = self.handshake_deadline
            && now >= deadline
        {
            self.handshake_deadline = None;
            if !self.welcome_received && !self.intentional_close {
                self.emit(ChatEvent::ConnectionLost {
                    reason: "Twitch IRC handshake timed out".to_owned(),
                });
                self.emit(ChatEvent::Error {
                    text: "Twitch IRC handshake timed out - reconnecting".to_owned(),
                });
                self.pending_connect = None;
                if let Some(mut conn) = self.conn.take() {
                    conn.sink.close(Some("Handshake timeout".to_owned())).await;
                }
                self.handle_disconnect_cleanup(Some("Handshake timeout".to_owned()))
                    .await;
                return;
            }
        }

        if let Some(deadline) = self.reconnect_deadline
            && now >= deadline
        {
            self.reconnect_deadline = None;
            if self.should_reconnect() {
                self.welcome_received = false;
                if self.role == ConnectionRole::Read {
                    self.joined_channels.clear();
                }
                self.start_connect();
            }
            return;
        }

        if let Some(deadline) = self.stable_connection_deadline
            && now >= deadline
        {
            self.stable_connection_deadline = None;
            if self.welcome_received && self.conn.is_some() {
                self.reconnect_attempt = 0;
            }
        }

        if let Some(deadline) = self.heartbeat_pong_deadline
            && now >= deadline
        {
            self.heartbeat_pong_deadline = None;
            self.emit(ChatEvent::ConnectionLost {
                reason: "No PONG from Twitch".to_owned(),
            });
            self.emit(ChatEvent::Error {
                text: "No PONG from Twitch - reconnecting".to_owned(),
            });
            if let Some(mut conn) = self.conn.take() {
                conn.sink
                    .close(Some("No PONG from Twitch".to_owned()))
                    .await;
            }
            self.handle_disconnect_cleanup(Some("No PONG from Twitch".to_owned()))
                .await;
            return;
        }

        if let Some(deadline) = self.heartbeat_interval_deadline
            && now >= deadline
        {
            if self.conn.is_some() && self.welcome_received {
                self.heartbeat_interval_deadline = Some(now + self.timings.heartbeat_interval);
                if self.heartbeat_pong_deadline.is_none() {
                    self.send_heartbeat_ping(now).await;
                    if self.conn.is_none() {
                        return;
                    }
                }
            } else {
                self.heartbeat_interval_deadline = None;
            }
        }

        if self.conn.is_some() && self.welcome_received {
            let expired_joins: Vec<String> = self
                .pending_joins
                .iter()
                .filter(|&(_, &deadline)| now >= deadline)
                .map(|(channel, _)| channel.clone())
                .collect();

            for channel in expired_joins {
                self.handle_join_ack_timeout(channel);
            }

            self.drain_join_queue().await;
        }
    }

    async fn send_heartbeat_ping(&mut self, now: Instant) {
        if self.conn.is_none() || self.heartbeat_pong_deadline.is_some() {
            return;
        }
        self.heartbeat_pong_deadline = Some(now + self.timings.heartbeat_pong_timeout);
        let _ = self.send_wire_line("PING :tmi.twitch.tv".to_owned()).await;
    }

    async fn handle_text_frame(&mut self, frame: &str) {
        for raw_line in frame.split("\r\n") {
            for line in raw_line.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line);
                if line.is_empty() {
                    continue;
                }
                self.handle_line(line).await;
                if self.conn.is_none() {
                    return;
                }
            }
        }
    }

    fn is_raw_channel_desired(&self, channel: &str) -> bool {
        if self.role == ConnectionRole::Read && !self.has_channel_filter {
            return true;
        }
        let trimmed = channel.trim();
        let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if stripped
            .bytes()
            .all(|b| !b.is_ascii_uppercase() && b.is_ascii())
        {
            self.is_channel_desired(stripped)
        } else {
            self.is_channel_desired(&normalize_login(channel))
        }
    }

    async fn handle_line(&mut self, raw: &str) {
        self.heartbeat_pong_deadline = None;

        if raw.starts_with("PING") {
            let pong = raw.replacen("PING", "PONG", 1);
            let _ = self.send_wire_line(pong).await;
            return;
        }

        let Some(message) = parse_line_borrowed(raw) else {
            return;
        };

        if message.is_privmsg() {
            if self.role == ConnectionRole::Read
                && let Some(ch) = message.channel()
                && !self.is_raw_channel_desired(ch)
            {
                return;
            }
            if let Some(chat_msg) = parse_privmsg_borrowed(&message, Utc::now()) {
                self.emit(ChatEvent::Message(Box::new(chat_msg)));
            }
            return;
        }

        if message.is_pong() {
            return;
        }

        if message.is_welcome() {
            let now = Instant::now();
            self.handshake_deadline = None;
            self.welcome_received = true;
            self.connected_flag.store(true, Ordering::Release);

            if self.timings.stable_connection.is_zero() {
                self.reconnect_attempt = 0;
            } else {
                self.stable_connection_deadline = Some(now + self.timings.stable_connection);
            }

            self.send_heartbeat_ping(now).await;
            if self.conn.is_none() {
                return;
            }
            self.heartbeat_interval_deadline = Some(now + self.timings.heartbeat_interval);
            self.emit(ChatEvent::Connected);

            if self.role == ConnectionRole::Read {
                self.sync_joins().await;
            }
            return;
        }

        if message.is_reconnect() {
            self.handle_server_reconnect().await;
            return;
        }

        if message.is_join() {
            if let Some(channel) = message.channel() {
                let normalized = normalize_login(channel);
                self.mark_channel_joined(normalized).await;
            }
            return;
        }

        if message.is_part() {
            if let Some(channel) = message.channel() {
                let normalized = normalize_login(channel);
                self.handle_part_echo(&normalized);
            }
            return;
        }

        if message.is_roomstate() {
            if let Some(state) = parse_roomstate_borrowed(&message) {
                let channel = normalize_login(&state.channel);
                if self.role == ConnectionRole::Read && !self.is_channel_desired(&channel) {
                    if !self.pending_parts.contains(&channel) {
                        self.send_part(&channel).await;
                    }
                    return;
                }
                self.clear_pending_join(&channel, true);
                self.emit(ChatEvent::RoomState(state));
            }
            return;
        }

        if message.is_userstate() || message.is_globaluserstate() {
            if let Some(state) = parse_userstate_borrowed(&message) {
                let probe_channel = state.channel.clone();
                self.emit(ChatEvent::SelfState(state));
                if self.role == ConnectionRole::Send && !probe_channel.is_empty() {
                    self.complete_status_probe(&probe_channel).await;
                }
            }
            return;
        }

        if message.is_usernotice() {
            if self.role == ConnectionRole::Read
                && let Some(ch) = message.channel()
                && !self.is_raw_channel_desired(ch)
            {
                return;
            }
            if let Some(sys_msg) = parse_usernotice_borrowed(&message, Utc::now()) {
                self.emit(ChatEvent::System(Box::new(sys_msg)));
            }
            return;
        }

        if message.is_clearmsg() {
            if self.role == ConnectionRole::Read
                && let Some(ch) = message.channel()
                && !self.is_raw_channel_desired(ch)
            {
                return;
            }
            if let Some(clear_msg) = parse_clearmsg_borrowed(&message) {
                self.emit(ChatEvent::ClearMessage(clear_msg));
            }
            return;
        }

        if message.is_clearchat() {
            if self.role == ConnectionRole::Read
                && let Some(ch) = message.channel()
                && !self.is_raw_channel_desired(ch)
            {
                return;
            }
            if let Some(clear_chat) = parse_clearchat_borrowed(&message) {
                self.emit(ChatEvent::ClearChat(clear_chat));
            }
            return;
        }

        if message.auth_failure_notice().is_some() {
            self.handle_auth_failure().await;
            return;
        }

        if message.is_notice()
            && let Some(notice_msg) = parse_notice_borrowed(&message, Utc::now())
        {
            let probe_channel = notice_msg.channel.clone();
            self.emit(ChatEvent::System(Box::new(notice_msg)));
            if self.role == ConnectionRole::Send
                && let Some(ch) = probe_channel
            {
                self.complete_status_probe(&ch).await;
            }
        }
    }

    async fn handle_server_reconnect(&mut self) {
        if !self.session_open || self.intentional_close {
            return;
        }

        self.reconnect_attempt = 0;
        self.prompt_reconnect_pending = true;
        let reason = "Twitch requested reconnect".to_owned();
        self.emit(ChatEvent::ConnectionLost {
            reason: reason.clone(),
        });

        if let Some(mut conn) = self.conn.take() {
            conn.sink.close(Some(reason.clone())).await;
            self.handle_disconnect_cleanup(Some(reason)).await;
            return;
        }

        self.prompt_reconnect_pending = false;
        self.schedule_reconnect(true);
    }

    async fn handle_auth_failure(&mut self) {
        if self.intentional_close {
            return;
        }
        self.clear_timers();
        self.clear_join_state(false);
        self.auth_failed = true;
        self.intentional_close = true;
        self.emit(ChatEvent::AuthFailure);
        if let Some(mut conn) = self.conn.take() {
            conn.sink
                .close(Some("Authentication failed".to_owned()))
                .await;
        }
        self.connected_flag.store(false, Ordering::Release);
        self.welcome_received = false;
        self.joined_channels.clear();
        self.status_probe_channels.clear();
        self.emit(ChatEvent::Disconnected { reason: None });
    }

    async fn handle_transport_closed(&mut self, reason: Option<String>) {
        self.conn = None;
        self.handle_disconnect_cleanup(reason).await;
    }

    async fn handle_disconnect_cleanup(&mut self, reason: Option<String>) {
        self.connected_flag.store(false, Ordering::Release);
        self.welcome_received = false;
        self.clear_timers();
        self.clear_join_state(false);

        if self.role == ConnectionRole::Read {
            let parted: Vec<String> = self.joined_channels.drain().collect();
            for channel in parted {
                if self.is_channel_desired(&channel) {
                    self.emit(ChatEvent::ChannelParted { channel });
                }
            }
        } else {
            self.joined_channels.clear();
            self.status_probe_channels.clear();
        }

        let prompt = self.prompt_reconnect_pending;
        self.prompt_reconnect_pending = false;

        if !self.intentional_close && self.session_open && !self.auth_failed {
            self.emit(ChatEvent::Disconnected {
                reason: Some(reason.unwrap_or_else(|| "Connection lost".to_owned())),
            });
            self.schedule_reconnect(prompt);
        } else {
            self.emit(ChatEvent::Disconnected { reason: None });
        }
    }

    fn schedule_reconnect(&mut self, prompt: bool) {
        self.reconnect_deadline = None;
        if !self.should_reconnect() {
            return;
        }

        let delay = if prompt {
            let max_ms = self.timings.prompt_reconnect_max_jitter.as_millis() as f64;
            let jitter_ms = (max_ms * self.random_unit().clamp(0.0, 1.0)).floor() as u64;
            Duration::from_millis(jitter_ms)
        } else {
            let attempt = self.reconnect_attempt;
            self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
            let params = ReconnectBackoffParams::new(
                attempt,
                self.timings.reconnect_delay.as_millis() as u64,
                self.timings.reconnect_max.as_millis() as u64,
            );
            Duration::from_millis(compute_reconnect_delay_ms(params, self.random_unit()))
        };

        self.reconnect_deadline = Some(Instant::now() + delay);
    }

    async fn sync_joins(&mut self) {
        let queued = self.join_queue.queued_channels();
        for channel in queued {
            if !self.desired_channels.contains(&channel) {
                self.join_queue.remove(&channel);
                self.join_attempts.remove(&channel);
            }
        }

        let undesired_pending: Vec<String> = self
            .pending_joins
            .keys()
            .filter(|ch| !self.desired_channels.contains(*ch))
            .cloned()
            .collect();
        for channel in undesired_pending {
            self.clear_pending_join(&channel, true);
            self.send_part(&channel).await;
        }

        let undesired_joined: Vec<String> = self
            .joined_channels
            .iter()
            .filter(|ch| !self.desired_channels.contains(*ch))
            .cloned()
            .collect();
        for channel in undesired_joined {
            self.part_channel(&channel).await;
        }

        let mut to_enqueue: Vec<String> = self
            .desired_channels
            .iter()
            .filter(|ch| {
                !self.joined_channels.contains(*ch)
                    && !self.pending_joins.contains_key(*ch)
                    && !self.join_queue.contains(ch)
            })
            .cloned()
            .collect();
        to_enqueue.sort();
        for channel in to_enqueue {
            self.pending_parts.remove(&channel);
            self.join_queue.enqueue(channel);
        }

        self.drain_join_queue().await;
    }

    async fn drain_join_queue(&mut self) {
        if self.conn.is_none() || !self.welcome_received {
            return;
        }
        let now = Instant::now();
        let ready = self.join_queue.pop_ready(now);
        for channel in ready {
            self.dispatch_join(channel, now).await;
            if self.conn.is_none() {
                return;
            }
        }
    }

    async fn dispatch_join(&mut self, channel: String, now: Instant) {
        if self.conn.is_none()
            || !self.is_channel_desired(&channel)
            || self.joined_channels.contains(&channel)
        {
            return;
        }

        self.pending_parts.remove(&channel);
        if !self.send_wire_line(format!("JOIN #{channel}")).await {
            return;
        }

        let attempts = self.join_attempts.get(&channel).copied().unwrap_or(0) + 1;
        self.join_attempts.insert(channel.clone(), attempts);
        self.pending_joins
            .insert(channel, now + self.timings.join_ack_timeout);
    }

    fn handle_join_ack_timeout(&mut self, channel: String) {
        if self.pending_joins.remove(&channel).is_none() {
            return;
        }
        if self.conn.is_none() {
            return;
        }
        if !self.is_channel_desired(&channel) || self.joined_channels.contains(&channel) {
            self.join_attempts.remove(&channel);
            return;
        }

        let attempts = self.join_attempts.get(&channel).copied().unwrap_or(1);
        if attempts <= self.timings.join_max_retries {
            self.join_queue.enqueue(channel);
            return;
        }

        self.join_attempts.remove(&channel);
        if self.role == ConnectionRole::Send {
            self.status_probe_channels.remove(&channel);
            return;
        }

        self.emit(ChatEvent::ChannelJoinFailed { channel });
    }

    fn clear_pending_join(&mut self, channel: &str, reset_attempts: bool) {
        self.pending_joins.remove(channel);
        if reset_attempts {
            self.join_attempts.remove(channel);
        }
    }

    async fn send_part(&mut self, channel: &str) {
        if self.conn.is_none() {
            return;
        }
        self.pending_parts.insert(channel.to_owned());
        let _ = self.send_wire_line(format!("PART #{channel}")).await;
    }

    async fn part_channel(&mut self, channel: &str) {
        self.join_queue.remove(channel);
        self.clear_pending_join(channel, true);
        let was_joined = self.joined_channels.remove(channel);

        if self.conn.is_some() {
            self.send_part(channel).await;
        }

        if self.role == ConnectionRole::Read && was_joined {
            self.emit(ChatEvent::ChannelParted {
                channel: channel.to_owned(),
            });
        }
    }

    async fn mark_channel_joined(&mut self, channel: String) {
        self.clear_pending_join(&channel, true);

        if !self.is_channel_desired(&channel) {
            self.send_part(&channel).await;
            return;
        }

        if !self.joined_channels.insert(channel.clone()) {
            return;
        }

        self.pending_parts.remove(&channel);
        if self.role == ConnectionRole::Read {
            self.emit(ChatEvent::ChannelJoined { channel });
        }
    }

    fn handle_part_echo(&mut self, channel: &str) {
        self.pending_parts.remove(channel);
        let was_joined = self.joined_channels.remove(channel);
        if self.role == ConnectionRole::Read && was_joined && self.is_channel_desired(channel) {
            self.emit(ChatEvent::ChannelParted {
                channel: channel.to_owned(),
            });
        }
    }

    async fn complete_status_probe(&mut self, channel: &str) {
        let normalized = normalize_login(channel);
        let was_probing = self.status_probe_channels.remove(&normalized);
        let was_queued = self.join_queue.remove(&normalized);
        let was_pending = self.pending_joins.contains_key(&normalized);
        self.clear_pending_join(&normalized, true);
        let was_joined = self.joined_channels.remove(&normalized);

        if !was_probing && !was_queued && !was_pending && !was_joined {
            return;
        }

        if was_joined || was_pending {
            self.send_part(&normalized).await;
        }
    }
}

fn is_single_wire_line(line: &str) -> bool {
    !line
        .bytes()
        .any(|byte| matches!(byte, b'\r' | b'\n' | b'\0'))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futures::Stream;
    use peepochat_model::{ChatEvent, ConnectionRole};
    use pretty_assertions::assert_eq;
    use tokio::sync::mpsc;
    use tokio::time::advance;

    use super::{
        BoxFuture, Credentials, IrcClient, IrcClientOptions, IrcSink, IrcTimings,
        IrcTransportFactory, SendError, TransportIncoming,
    };

    struct MockConnectionController {
        incoming_tx: mpsc::UnboundedSender<TransportIncoming>,
        sent: Arc<Mutex<Vec<String>>>,
        closed: Arc<Mutex<bool>>,
    }

    impl MockConnectionController {
        fn receive(&self, lines: &[&str]) {
            let _ = self
                .incoming_tx
                .send(TransportIncoming::Text(lines.join("\r\n")));
        }

        fn close_from_server(&self, reason: Option<&str>) {
            let _ = self.incoming_tx.send(TransportIncoming::Closed {
                reason: reason.map(str::to_owned),
            });
        }

        fn sent(&self) -> Vec<String> {
            self.sent.lock().unwrap().clone()
        }

        fn is_closed(&self) -> bool {
            *self.closed.lock().unwrap()
        }
    }

    struct MockSink {
        sent: Arc<Mutex<Vec<String>>>,
        closed: Arc<Mutex<bool>>,
    }

    impl IrcSink for MockSink {
        fn send_line(&mut self, line: String) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async move {
                self.sent.lock().unwrap().push(line);
                Ok(())
            })
        }

        fn close(&mut self, _reason: Option<String>) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                *self.closed.lock().unwrap() = true;
            })
        }
    }

    struct MockStream {
        rx: mpsc::UnboundedReceiver<TransportIncoming>,
    }

    impl Stream for MockStream {
        type Item = TransportIncoming;

        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            self.rx.poll_recv(cx)
        }
    }

    struct MockTransport {
        connections: Arc<Mutex<Vec<Arc<MockConnectionController>>>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                connections: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn count(&self) -> usize {
            self.connections.lock().unwrap().len()
        }

        fn conn(&self, idx: usize) -> Arc<MockConnectionController> {
            Arc::clone(&self.connections.lock().unwrap()[idx])
        }
    }

    impl Clone for MockTransport {
        fn clone(&self) -> Self {
            Self {
                connections: Arc::clone(&self.connections),
            }
        }
    }

    impl IrcTransportFactory for MockTransport {
        type Sink = MockSink;
        type Stream = MockStream;

        fn connect(
            &self,
            _url: String,
        ) -> BoxFuture<'_, Result<(Self::Sink, Self::Stream), String>> {
            let connections = Arc::clone(&self.connections);
            Box::pin(async move {
                let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
                let sent = Arc::new(Mutex::new(Vec::new()));
                let closed = Arc::new(Mutex::new(false));
                let controller = Arc::new(MockConnectionController {
                    incoming_tx,
                    sent: Arc::clone(&sent),
                    closed: Arc::clone(&closed),
                });
                connections.lock().unwrap().push(controller);
                Ok((MockSink { sent, closed }, MockStream { rx: incoming_rx }))
            })
        }
    }

    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    fn drain_events(rx: &async_channel::Receiver<ChatEvent>) -> Vec<ChatEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    }

    #[tokio::test(start_paused = true)]
    async fn handshake_sends_cap_pass_nick_and_answers_ping() {
        let transport = MockTransport::new();
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            IrcTimings {
                jitter_override: Some(0.0),
                ..Default::default()
            },
            transport.clone(),
        );
        settle().await;

        assert_eq!(transport.count(), 1);
        let conn = transport.conn(0);
        let sent = conn.sent();
        assert_eq!(sent[0], "CAP REQ :twitch.tv/tags twitch.tv/commands");
        assert_eq!(sent[1], "PASS oauth:anonymous");
        assert!(sent[2].starts_with("NICK justinfan"));
        assert_eq!(sent[2].len(), "NICK justinfan".len() + 5);

        conn.receive(&["PING :tmi.twitch.tv"]);
        settle().await;
        assert!(conn.sent().contains(&"PONG :tmi.twitch.tv".to_owned()));
        assert!(drain_events(&rx).is_empty());

        handle.shutdown();
        settle().await;
        assert!(conn.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn paces_joins_retries_unacked_joins_and_emits_join_failed() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            join_bucket_capacity: 2,
            join_bucket_window: Duration::from_millis(50),
            join_ack_timeout: Duration::from_millis(35),
            join_max_retries: 1,
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["alpha".into(), "beta".into(), "gamma".into()]);
        settle().await;

        let conn = transport.conn(0);
        conn.receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;

        let joins: Vec<String> = conn
            .sent()
            .into_iter()
            .filter(|l| l.starts_with("JOIN "))
            .collect();
        assert_eq!(joins, vec!["JOIN #alpha", "JOIN #beta"]);

        conn.receive(&[
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #alpha",
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #beta",
        ]);
        settle().await;

        advance(Duration::from_millis(40)).await;
        settle().await;
        assert!(
            !drain_events(&rx)
                .iter()
                .any(|e| matches!(e, ChatEvent::ChannelJoinFailed { .. }))
        );

        advance(Duration::from_millis(15)).await;
        settle().await;
        assert_eq!(
            conn.sent().iter().filter(|l| *l == "JOIN #gamma").count(),
            1
        );

        advance(Duration::from_millis(35)).await;
        settle().await;
        assert_eq!(
            conn.sent().iter().filter(|l| *l == "JOIN #gamma").count(),
            2
        );

        advance(Duration::from_millis(35)).await;
        settle().await;
        let events = drain_events(&rx);
        assert!(events.contains(&ChatEvent::ChannelJoinFailed {
            channel: "gamma".to_owned(),
        }));

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn handles_a_to_b_to_a_race_and_filters_stale_channel_traffic() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["a".into()]);
        settle().await;

        let conn = transport.conn(0);
        conn.receive(&[
            ":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!",
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #a",
        ]);
        settle().await;
        let _ = drain_events(&rx);

        handle.set_channels(vec!["b".into()]);
        settle().await;
        assert!(conn.sent().contains(&"PART #a".to_owned()));
        assert!(conn.sent().contains(&"JOIN #b".to_owned()));

        handle.set_channels(vec!["a".into()]);
        settle().await;
        assert!(conn.sent().contains(&"PART #b".to_owned()));
        let _ = drain_events(&rx);

        conn.receive(&[
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #b",
            "@room-id=999 :tmi.twitch.tv ROOMSTATE #b",
            "@id=1;room-id=999 :u!u@u.tmi.twitch.tv PRIVMSG #b :stale",
        ]);
        settle().await;

        let events = drain_events(&rx);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, ChatEvent::ChannelJoined { channel } if channel == "b"))
        );
        assert!(!events.iter().any(|e| matches!(e, ChatEvent::RoomState(_))));
        assert!(!events.iter().any(|e| matches!(e, ChatEvent::Message(_))));
        assert!(conn.sent().iter().filter(|l| *l == "PART #b").count() >= 2);

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn handles_server_reconnect_promptly_and_rejoins_channels() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            reconnect_delay: Duration::from_secs(5),
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["alpha".into()]);
        settle().await;

        let first = transport.conn(0);
        first.receive(&[
            ":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!",
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #alpha",
        ]);
        settle().await;

        first.receive(&[":tmi.twitch.tv RECONNECT"]);
        settle().await;

        let events = drain_events(&rx);
        assert!(events.contains(&ChatEvent::ConnectionLost {
            reason: "Twitch requested reconnect".to_owned(),
        }));
        assert!(events.contains(&ChatEvent::ChannelParted {
            channel: "alpha".to_owned(),
        }));

        advance(Duration::from_millis(5)).await;
        settle().await;
        assert_eq!(transport.count(), 2);

        let second = transport.conn(1);
        second.receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;
        assert!(second.sent().contains(&"JOIN #alpha".to_owned()));

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn times_out_handshake_and_heartbeat_pong() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            handshake_timeout: Duration::from_millis(30),
            reconnect_delay: Duration::from_millis(25),
            heartbeat_interval: Duration::from_millis(50),
            heartbeat_pong_timeout: Duration::from_millis(20),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["alpha".into()]);
        settle().await;
        assert_eq!(transport.count(), 1);

        advance(Duration::from_millis(30)).await;
        settle().await;
        let events = drain_events(&rx);
        assert!(events.contains(&ChatEvent::ConnectionLost {
            reason: "Twitch IRC handshake timed out".to_owned(),
        }));

        advance(Duration::from_millis(25)).await;
        settle().await;
        assert_eq!(transport.count(), 2);

        let second = transport.conn(1);
        second.receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;
        let _ = drain_events(&rx);

        advance(Duration::from_millis(20)).await;
        settle().await;
        let pong_events = drain_events(&rx);
        assert!(pong_events.contains(&ChatEvent::ConnectionLost {
            reason: "No PONG from Twitch".to_owned(),
        }));

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn backs_off_on_flapping_and_resets_after_stable_period() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            reconnect_delay: Duration::from_millis(20),
            reconnect_max: Duration::from_millis(500),
            stable_connection: Duration::from_millis(60),
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, _rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["alpha".into()]);
        settle().await;

        transport
            .conn(0)
            .receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;
        transport.conn(0).close_from_server(None);
        settle().await;

        advance(Duration::from_millis(20)).await;
        settle().await;
        assert_eq!(transport.count(), 2);

        transport
            .conn(1)
            .receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;
        transport.conn(1).close_from_server(None);
        settle().await;

        advance(Duration::from_millis(25)).await;
        settle().await;
        assert_eq!(transport.count(), 2);

        advance(Duration::from_millis(15)).await;
        settle().await;
        assert_eq!(transport.count(), 3);

        transport
            .conn(2)
            .receive(&[":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!"]);
        settle().await;
        advance(Duration::from_millis(65)).await;
        settle().await;
        transport.conn(2).close_from_server(None);
        settle().await;

        advance(Duration::from_millis(20)).await;
        settle().await;
        assert_eq!(transport.count(), 4);

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn stops_reconnecting_on_auth_failure_until_credentials_change() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            reconnect_delay: Duration::from_millis(10),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: Some(Credentials {
                    login: "Me".to_owned(),
                    access_token: "bad-token".to_owned(),
                }),
            },
            timings,
            transport.clone(),
        );
        settle().await;
        assert_eq!(transport.count(), 1);
        assert_eq!(transport.conn(0).sent()[1], "PASS oauth:bad-token");
        assert_eq!(transport.conn(0).sent()[2], "NICK me");

        transport
            .conn(0)
            .receive(&[":tmi.twitch.tv NOTICE * :Login authentication failed"]);
        settle().await;

        let events = drain_events(&rx);
        assert!(events.contains(&ChatEvent::AuthFailure));

        advance(Duration::from_secs(5)).await;
        settle().await;
        assert_eq!(transport.count(), 1);

        handle.set_credentials(Some(Credentials {
            login: "me".to_owned(),
            access_token: "good-token".to_owned(),
        }));
        settle().await;
        assert_eq!(transport.count(), 2);
        assert_eq!(transport.conn(1).sent()[1], "PASS oauth:good-token");

        transport
            .conn(1)
            .receive(&[":tmi.twitch.tv 001 me :Welcome, GLHF!"]);
        settle().await;
        assert!(handle.is_connected());

        handle
            .send_privmsg("#Forsen", "hello\nworld", Some("parent-1".to_owned()))
            .unwrap();
        settle().await;
        assert!(
            transport
                .conn(1)
                .sent()
                .contains(&"@reply-parent-msg-id=parent-1 PRIVMSG #forsen :hello world".to_owned())
        );

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn send_privmsg_validates_role_connection_and_empty_messages() {
        let transport = MockTransport::new();
        let (read_handle, _rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            IrcTimings::default(),
            transport.clone(),
        );
        assert_eq!(
            read_handle.send_privmsg("forsen", "hi", None),
            Err(SendError::ReadOnlyConnection)
        );
        read_handle.shutdown();

        let (send_handle, _rx2) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: None,
            },
            IrcTimings::default(),
            transport,
        );
        assert_eq!(
            send_handle.send_privmsg("forsen", "   ", None),
            Err(SendError::EmptyMessage)
        );
        assert_eq!(
            send_handle.send_privmsg("forsen", "hi", None),
            Err(SendError::NotConnected)
        );
        send_handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn never_writes_lines_containing_line_breaks() {
        let transport = MockTransport::new();
        let (handle, _rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: Some(Credentials {
                    login: "me".to_owned(),
                    access_token: "tok".to_owned(),
                }),
            },
            IrcTimings {
                jitter_override: Some(0.0),
                ..Default::default()
            },
            transport.clone(),
        );
        settle().await;

        let conn = transport.conn(0);
        conn.receive(&[":tmi.twitch.tv 001 me :Welcome, GLHF!"]);
        settle().await;

        handle.probe_send_status(vec!["evil\r\nPRIVMSG #victim :hi".into(), "fine".into()]);
        settle().await;

        let sent = conn.sent();
        assert!(sent.iter().all(|line| !line.contains(['\r', '\n'])));
        assert!(sent.contains(&"JOIN #fine".to_owned()));

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn send_probe_paces_joins_and_parts_after_userstate() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            join_bucket_capacity: 2,
            join_bucket_window: Duration::from_millis(45),
            join_ack_timeout: Duration::from_millis(100),
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, _rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: Some(Credentials {
                    login: "me".to_owned(),
                    access_token: "tok".to_owned(),
                }),
            },
            timings,
            transport.clone(),
        );
        settle().await;

        let conn = transport.conn(0);
        conn.receive(&[":tmi.twitch.tv 001 me :Welcome, GLHF!"]);
        settle().await;

        handle.probe_send_status(vec!["one".into(), "two".into(), "three".into()]);
        settle().await;

        let joins: Vec<String> = conn
            .sent()
            .into_iter()
            .filter(|l| l.starts_with("JOIN "))
            .collect();
        assert_eq!(joins, vec!["JOIN #one", "JOIN #two"]);

        conn.receive(&[
            ":me!me@me.tmi.twitch.tv JOIN #one",
            "@badges=;color=;display-name=Me;mod=0;subscriber=0 :tmi.twitch.tv USERSTATE #one",
        ]);
        settle().await;
        assert!(conn.sent().contains(&"PART #one".to_owned()));

        advance(Duration::from_millis(45)).await;
        settle().await;
        assert!(conn.sent().contains(&"JOIN #three".to_owned()));

        handle.shutdown();
    }

    #[test]
    fn irc_handle_is_clone_send_and_sync() {
        fn assert_bounds<T: Clone + Send + Sync>() {}
        assert_bounds::<super::IrcHandle>();
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_if_needed_cancels_backoff_without_storming() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            reconnect_delay: Duration::from_secs(60),
            min_immediate_reconnect_gap: Duration::from_secs(1),
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (handle, _rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings,
            transport.clone(),
        );
        handle.set_channels(vec!["alpha".into()]);
        settle().await;

        transport.conn(0).close_from_server(None);
        settle().await;
        assert_eq!(transport.count(), 1);

        handle.reconnect_if_needed();
        settle().await;
        assert_eq!(transport.count(), 2);

        transport.conn(1).close_from_server(None);
        settle().await;
        handle.reconnect_if_needed();
        settle().await;
        assert_eq!(transport.count(), 2);

        advance(Duration::from_millis(1_500)).await;
        handle.reconnect_if_needed();
        settle().await;
        assert_eq!(transport.count(), 3);

        handle.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn explicit_reconnect_multiline_frames_join_dedupe_and_action_send() {
        let transport = MockTransport::new();
        let timings = IrcTimings {
            reconnect_delay: Duration::from_millis(20),
            heartbeat_interval: Duration::from_secs(60),
            heartbeat_pong_timeout: Duration::from_secs(30),
            jitter_override: Some(0.0),
            ..Default::default()
        };
        let (read_handle, rx) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Read,
                credentials: None,
            },
            timings.clone(),
            transport.clone(),
        );
        read_handle.set_channels(vec!["Forsen".into()]);
        settle().await;

        let conn = transport.conn(0);
        conn.receive(&[
            ":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!",
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #Forsen",
            ":justinfan12345!justinfan12345@justinfan12345.tmi.twitch.tv JOIN #forsen",
            "@id=1 :a!a@a.tmi.twitch.tv PRIVMSG #forsen :one",
            "@id=2 :b!b@b.tmi.twitch.tv PRIVMSG #forsen :two",
            "@@@malformed-junk-without-body",
            "",
        ]);
        settle().await;

        let events = drain_events(&rx);
        let joined: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::ChannelJoined { channel } => Some(channel.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(joined, vec!["forsen"]);
        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::Message(msg) => Some(msg.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["one", "two"]);

        read_handle.reconnect();
        settle().await;
        let reconn_events = drain_events(&rx);
        assert!(reconn_events.contains(&ChatEvent::ConnectionLost {
            reason: "Connection lost".to_owned(),
        }));
        advance(Duration::from_millis(20)).await;
        settle().await;
        assert_eq!(transport.count(), 2);

        read_handle.shutdown();

        let send_transport = MockTransport::new();
        let (send_handle, _rx2) = IrcClient::spawn_with_transport(
            IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: Some(Credentials {
                    login: "me".to_owned(),
                    access_token: "oauth:already-prefixed".to_owned(),
                }),
            },
            timings,
            send_transport.clone(),
        );
        settle().await;
        assert_eq!(
            send_transport.conn(0).sent()[1],
            "PASS oauth:already-prefixed"
        );
        send_transport
            .conn(0)
            .receive(&[":tmi.twitch.tv 001 me :Welcome, GLHF!"]);
        settle().await;
        send_handle.send_action("#Forsen", "waves", None).unwrap();
        settle().await;
        assert!(
            send_transport
                .conn(0)
                .sent()
                .contains(&"PRIVMSG #forsen :\x01ACTION waves\x01".to_owned())
        );
        send_handle.shutdown();
    }
}
