use std::collections::{BTreeMap, HashMap, HashSet};
use std::pin::Pin;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use peepochat_model::{CatalogEmote, EmoteProvider};
use rand::RngExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, Sleep};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

pub use crate::providers::{
    SEVENTV_EMOTE_FLAG_ZERO_WIDTH, SevenTvActiveEmote, SevenTvEmoteData, SevenTvFile, SevenTvHost,
    SevenTvOwner, SevenTvOwnerConnection, SevenTvRoomBinding, ThirdPartyEmoteService,
};

pub const SEVENTV_EVENT_API_URL: &str = "wss://events.7tv.io/v3";

pub const DEFAULT_HEARTBEAT_INTERVAL_MS: u64 = 25_000;
const HEARTBEAT_TIMEOUT_MULTIPLIER: f64 = 1.5;
const HEARTBEAT_TIMEOUT_GRACE_MS: u64 = 5_000;
const HEARTBEAT_CHECK_MAX_INTERVAL_MS: u64 = 5_000;
const DEFAULT_HELLO_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_STABLE_CONNECTION_MS: u64 = 10_000;
const DEFAULT_RECONNECT_MIN_MS: u64 = 1_000;
const DEFAULT_RECONNECT_MAX_MS: u64 = 120_000;
const DEFAULT_MIN_IMMEDIATE_RECONNECT_GAP_MS: u64 = 1_000;
const CLOSE_CODE_ALREADY_SUBSCRIBED: u16 = 4009;
const ROOM_REFRESH_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
const ROOM_REFRESH_CONCURRENCY: usize = 4;

pub mod opcode {
    pub const DISPATCH: u64 = 0;
    pub const HELLO: u64 = 1;
    pub const HEARTBEAT: u64 = 2;
    pub const RECONNECT: u64 = 4;
    pub const ACK: u64 = 5;
    pub const ERROR: u64 = 6;
    pub const END_OF_STREAM: u64 = 7;
    pub const RESUME: u64 = 34;
    pub const SUBSCRIBE: u64 = 35;
    pub const UNSUBSCRIBE: u64 = 36;
}

pub fn is_seventv_zero_width(emote: &CatalogEmote) -> bool {
    emote.provider == EmoteProvider::SevenTv && emote.zero_width
}

pub fn compute_reconnect_delay_ms(
    attempt: u32,
    min_ms: u64,
    max_ms: u64,
    jitter_ratio: f64,
    max_exponent: u32,
    random_unit: f64,
) -> u64 {
    let exponent = attempt.min(max_exponent);
    let factor = 1u64.checked_shl(exponent).unwrap_or(u64::MAX);
    let base = min_ms.saturating_mul(factor).min(max_ms);
    let clamped_random = if random_unit.is_finite() {
        random_unit.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let jitter = ((base as f64) * jitter_ratio * clamped_random).floor() as u64;
    base.saturating_add(jitter).min(max_ms)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvRemovedEmote {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvRenamedEmote {
    pub id: String,
    pub old_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvEmoteSetUpdateEvent {
    pub emote_set_id: String,
    pub actor_name: String,
    pub added: Vec<SevenTvActiveEmote>,
    pub removed: Vec<SevenTvRemovedEmote>,
    pub renamed: Vec<SevenTvRenamedEmote>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvUserEmoteSetChangeEvent {
    pub user_id: String,
    pub actor_name: String,
    pub old_emote_set_id: String,
    pub emote_set_id: String,
    pub connection_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SevenTvEvent {
    EmoteSetUpdate(SevenTvEmoteSetUpdateEvent),
    UserEmoteSetChange(SevenTvUserEmoteSetChangeEvent),
    UpdatesMissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubscriptionType {
    EmoteSet,
    User,
}

impl SubscriptionType {
    fn as_str(self) -> &'static str {
        match self {
            SubscriptionType::EmoteSet => "emote_set.*",
            SubscriptionType::User => "user.*",
        }
    }

    fn from_ack_str(raw: &str) -> Option<Self> {
        match raw {
            "emote_set.*" | "emote_set.update" => Some(SubscriptionType::EmoteSet),
            "user.*" | "user.update" => Some(SubscriptionType::User),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubscriptionCondition {
    ObjectId(String),
    TwitchChannel(String),
}

impl SubscriptionCondition {
    fn to_json(&self) -> Value {
        match self {
            SubscriptionCondition::ObjectId(id) => json!({ "object_id": id }),
            SubscriptionCondition::TwitchChannel(id) => json!({
                "ctx": "channel",
                "platform": "TWITCH",
                "id": id,
            }),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        if let Some(id) = obj.get("object_id").and_then(Value::as_str)
            && !id.is_empty()
        {
            return Some(SubscriptionCondition::ObjectId(id.to_string()));
        }
        if obj.get("ctx").and_then(Value::as_str) == Some("channel")
            && obj.get("platform").and_then(Value::as_str) == Some("TWITCH")
            && let Some(id) = obj.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            return Some(SubscriptionCondition::TwitchChannel(id.to_string()));
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubscriptionKey {
    pub kind: SubscriptionType,
    pub condition: SubscriptionCondition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMessage {
    Hello {
        heartbeat_interval_ms: Option<u64>,
        session_id: String,
    },
    Heartbeat,
    Dispatch(Vec<SevenTvEvent>),
    Ack {
        command: String,
        subscribe_ack: Option<SubscriptionKey>,
        resume_success: Option<bool>,
    },
    Reconnect,
    Error,
    EndOfStream,
    Ignored,
}

fn str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> &'a str {
    obj.get(key).and_then(Value::as_str).unwrap_or("")
}

fn array_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> &'a [Value] {
    obj.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn extract_actor_name(body: &serde_json::Map<String, Value>) -> String {
    body.get("actor")
        .and_then(Value::as_object)
        .map(|actor| {
            let display = str_field(actor, "display_name");
            if !display.is_empty() {
                display.to_string()
            } else {
                str_field(actor, "username").to_string()
            }
        })
        .unwrap_or_default()
}

fn parse_active_emote(value: &Value) -> Option<SevenTvActiveEmote> {
    let obj = value.as_object()?;
    let id = str_field(obj, "id");
    let name = str_field(obj, "name");
    if id.is_empty() || name.is_empty() {
        return None;
    }
    serde_json::from_value::<SevenTvActiveEmote>(value.clone()).ok()
}

fn parse_emote_set_update(body: &serde_json::Map<String, Value>) -> Option<SevenTvEvent> {
    let emote_set_id = str_field(body, "id");
    if emote_set_id.is_empty() {
        return None;
    }

    let actor_name = extract_actor_name(body);
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut renamed = Vec::new();

    for entry in array_field(body, "pushed")
        .iter()
        .chain(array_field(body, "added").iter())
    {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let key = str_field(obj, "key");
        if !key.is_empty() && key != "emotes" {
            continue;
        }
        if let Some(val) = obj.get("value")
            && let Some(emote) = parse_active_emote(val)
        {
            added.push(emote);
        }
    }

    for entry in array_field(body, "pulled")
        .iter()
        .chain(array_field(body, "removed").iter())
    {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let key = str_field(obj, "key");
        if !key.is_empty() && key != "emotes" {
            continue;
        }
        let Some(old_val) = obj.get("old_value").and_then(Value::as_object) else {
            continue;
        };
        let id = str_field(old_val, "id");
        let name = str_field(old_val, "name");
        if !id.is_empty() && !name.is_empty() {
            removed.push(SevenTvRemovedEmote {
                id: id.to_string(),
                name: name.to_string(),
            });
        }
    }

    for entry in array_field(body, "updated") {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let key = str_field(obj, "key");
        if !key.is_empty() && key != "emotes" {
            continue;
        }
        let Some(old_val) = obj.get("old_value").and_then(Value::as_object) else {
            continue;
        };
        let Some(new_val) = obj.get("value").and_then(Value::as_object) else {
            continue;
        };
        let id = {
            let new_id = str_field(new_val, "id");
            if !new_id.is_empty() {
                new_id
            } else {
                str_field(old_val, "id")
            }
        };
        let old_name = str_field(old_val, "name");
        let new_name = str_field(new_val, "name");
        if id.is_empty() || old_name.is_empty() || new_name.is_empty() || old_name == new_name {
            continue;
        }
        renamed.push(SevenTvRenamedEmote {
            id: id.to_string(),
            old_name: old_name.to_string(),
            new_name: new_name.to_string(),
        });
    }

    if added.is_empty() && removed.is_empty() && renamed.is_empty() {
        return None;
    }

    Some(SevenTvEvent::EmoteSetUpdate(SevenTvEmoteSetUpdateEvent {
        emote_set_id: emote_set_id.to_string(),
        actor_name,
        added,
        removed,
        renamed,
    }))
}

fn parse_user_update(body: &serde_json::Map<String, Value>) -> Vec<SevenTvEvent> {
    let user_id = str_field(body, "id");
    if user_id.is_empty() {
        return Vec::new();
    }

    let actor_name = extract_actor_name(body);
    let mut events = Vec::new();

    for updated in array_field(body, "updated") {
        let Some(updated_obj) = updated.as_object() else {
            continue;
        };
        if str_field(updated_obj, "key") != "connections" {
            continue;
        }

        let connection_index = updated_obj
            .get("index")
            .and_then(Value::as_u64)
            .map(|idx| idx as usize);

        for field in array_field(updated_obj, "value") {
            let Some(field_obj) = field.as_object() else {
                continue;
            };
            if str_field(field_obj, "key") != "emote_set" {
                continue;
            }
            let old_emote_set_id = field_obj
                .get("old_value")
                .and_then(Value::as_object)
                .map(|o| str_field(o, "id"))
                .unwrap_or("");
            let emote_set_id = field_obj
                .get("value")
                .and_then(Value::as_object)
                .map(|o| str_field(o, "id"))
                .unwrap_or("");

            if old_emote_set_id == emote_set_id {
                continue;
            }

            events.push(SevenTvEvent::UserEmoteSetChange(
                SevenTvUserEmoteSetChangeEvent {
                    user_id: user_id.to_string(),
                    actor_name: actor_name.clone(),
                    old_emote_set_id: old_emote_set_id.to_string(),
                    emote_set_id: emote_set_id.to_string(),
                    connection_index,
                },
            ));
        }
    }

    events
}

pub fn parse_server_message(raw: &str) -> Option<ServerMessage> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let obj = parsed.as_object()?;
    let op = obj.get("op")?.as_u64()?;
    let data = obj.get("d");

    match op {
        opcode::HELLO => {
            let (heartbeat_interval_ms, session_id) = match data.and_then(Value::as_object) {
                Some(d) => {
                    let interval = d
                        .get("heartbeat_interval")
                        .and_then(Value::as_u64)
                        .filter(|&v| v > 0);
                    let sid = str_field(d, "session_id").to_string();
                    (interval, sid)
                }
                None => (None, String::new()),
            };
            Some(ServerMessage::Hello {
                heartbeat_interval_ms,
                session_id,
            })
        }
        opcode::HEARTBEAT => Some(ServerMessage::Heartbeat),
        opcode::RECONNECT => Some(ServerMessage::Reconnect),
        opcode::ERROR => Some(ServerMessage::Error),
        opcode::END_OF_STREAM => Some(ServerMessage::EndOfStream),
        opcode::ACK => {
            let Some(d) = data.and_then(Value::as_object) else {
                return Some(ServerMessage::Ignored);
            };
            let command = str_field(d, "command").to_string();
            let inner = d.get("data").and_then(Value::as_object);
            let subscribe_ack = if command == "SUBSCRIBE" {
                inner.and_then(|inner_obj| {
                    let kind = SubscriptionType::from_ack_str(str_field(inner_obj, "type"))?;
                    let condition = SubscriptionCondition::from_json(inner_obj.get("condition")?)?;
                    Some(SubscriptionKey { kind, condition })
                })
            } else {
                None
            };
            let resume_success = if command == "RESUME" {
                inner.and_then(|inner_obj| inner_obj.get("success").and_then(Value::as_bool))
            } else {
                None
            };
            Some(ServerMessage::Ack {
                command,
                subscribe_ack,
                resume_success,
            })
        }
        opcode::DISPATCH => {
            let Some(d) = data.and_then(Value::as_object) else {
                return Some(ServerMessage::Ignored);
            };
            let event_type = str_field(d, "type");
            let Some(body) = d.get("body").and_then(Value::as_object) else {
                return Some(ServerMessage::Ignored);
            };
            let events = match event_type {
                "emote_set.update" => parse_emote_set_update(body).into_iter().collect(),
                "user.update" => parse_user_update(body),
                _ => Vec::new(),
            };
            if events.is_empty() {
                Some(ServerMessage::Ignored)
            } else {
                Some(ServerMessage::Dispatch(events))
            }
        }
        _ => Some(ServerMessage::Ignored),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventClientOptions {
    pub url: String,
    pub hello_timeout: Duration,
    pub stable_connection: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    pub min_immediate_reconnect_gap: Duration,
}

impl Default for EventClientOptions {
    fn default() -> Self {
        Self {
            url: SEVENTV_EVENT_API_URL.to_string(),
            hello_timeout: Duration::from_millis(DEFAULT_HELLO_TIMEOUT_MS),
            stable_connection: Duration::from_millis(DEFAULT_STABLE_CONNECTION_MS),
            reconnect_min: Duration::from_millis(DEFAULT_RECONNECT_MIN_MS),
            reconnect_max: Duration::from_millis(DEFAULT_RECONNECT_MAX_MS),
            min_immediate_reconnect_gap: Duration::from_millis(
                DEFAULT_MIN_IMMEDIATE_RECONNECT_GAP_MS,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventApiAction {
    Connect { generation: u64 },
    Close { code: u16, generation: u64 },
    Send(String),
    Emit(SevenTvEvent),
    ScheduleReconnect { delay: Duration },
    CancelReconnect,
    ArmHelloTimeout { generation: u64, delay: Duration },
    CancelHelloTimeout,
    ArmStableConnection { generation: u64, delay: Duration },
    CancelStableConnection,
    StartHeartbeatMonitor { check_interval: Duration },
    CancelHeartbeatMonitor,
}

#[derive(Debug, Clone)]
struct DesiredSubscription {
    ref_count: usize,
    confirmed: bool,
    previously_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SocketState {
    Disconnected,
    Connecting,
    Open,
}

pub struct EventApiState {
    options: EventClientOptions,
    socket_state: SocketState,
    desired: BTreeMap<SubscriptionKey, DesiredSubscription>,
    heartbeat_interval_ms: u64,
    last_heartbeat_at_ms: u64,
    reconnect_attempt: u32,
    last_immediate_reconnect_at_ms: Option<u64>,
    should_reconnect: bool,
    connect_generation: u64,
    session_ready: bool,
    session_id: String,
    awaiting_resume_ack: bool,
}

impl EventApiState {
    pub fn new(options: EventClientOptions) -> Self {
        Self {
            options,
            socket_state: SocketState::Disconnected,
            desired: BTreeMap::new(),
            heartbeat_interval_ms: DEFAULT_HEARTBEAT_INTERVAL_MS,
            last_heartbeat_at_ms: 0,
            reconnect_attempt: 0,
            last_immediate_reconnect_at_ms: None,
            should_reconnect: false,
            connect_generation: 0,
            session_ready: false,
            session_id: String::new(),
            awaiting_resume_ack: false,
        }
    }

    pub fn is_session_ready(&self) -> bool {
        self.session_ready
    }

    pub fn should_reconnect(&self) -> bool {
        self.should_reconnect
    }

    pub fn desired_count(&self) -> usize {
        self.desired.len()
    }

    pub fn reconnect_attempt(&self) -> u32 {
        self.reconnect_attempt
    }

    pub fn subscribe_emote_set(&mut self, emote_set_id: &str, now_ms: u64) -> Vec<EventApiAction> {
        let id = emote_set_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.retain(
            SubscriptionKey {
                kind: SubscriptionType::EmoteSet,
                condition: SubscriptionCondition::ObjectId(id.to_string()),
            },
            now_ms,
        )
    }

    pub fn unsubscribe_emote_set(&mut self, emote_set_id: &str) -> Vec<EventApiAction> {
        let id = emote_set_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.release(SubscriptionKey {
            kind: SubscriptionType::EmoteSet,
            condition: SubscriptionCondition::ObjectId(id.to_string()),
        })
    }

    pub fn subscribe_user(&mut self, user_id: &str, now_ms: u64) -> Vec<EventApiAction> {
        let id = user_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.retain(
            SubscriptionKey {
                kind: SubscriptionType::User,
                condition: SubscriptionCondition::ObjectId(id.to_string()),
            },
            now_ms,
        )
    }

    pub fn unsubscribe_user(&mut self, user_id: &str) -> Vec<EventApiAction> {
        let id = user_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.release(SubscriptionKey {
            kind: SubscriptionType::User,
            condition: SubscriptionCondition::ObjectId(id.to_string()),
        })
    }

    pub fn subscribe_twitch_channel(
        &mut self,
        twitch_room_id: &str,
        now_ms: u64,
    ) -> Vec<EventApiAction> {
        let id = twitch_room_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.retain(
            SubscriptionKey {
                kind: SubscriptionType::EmoteSet,
                condition: SubscriptionCondition::TwitchChannel(id.to_string()),
            },
            now_ms,
        )
    }

    pub fn unsubscribe_twitch_channel(&mut self, twitch_room_id: &str) -> Vec<EventApiAction> {
        let id = twitch_room_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        self.release(SubscriptionKey {
            kind: SubscriptionType::EmoteSet,
            condition: SubscriptionCondition::TwitchChannel(id.to_string()),
        })
    }

    pub fn disconnect(&mut self) -> Vec<EventApiAction> {
        let mut actions = Vec::new();
        self.should_reconnect = false;
        self.reconnect_attempt = 0;
        self.last_immediate_reconnect_at_ms = None;
        let closing_generation = self.connect_generation;
        self.connect_generation += 1;
        self.session_ready = false;
        self.session_id.clear();
        self.awaiting_resume_ack = false;
        self.desired.clear();

        actions.push(EventApiAction::CancelReconnect);
        actions.push(EventApiAction::CancelHelloTimeout);
        actions.push(EventApiAction::CancelStableConnection);
        actions.push(EventApiAction::CancelHeartbeatMonitor);

        if self.socket_state != SocketState::Disconnected {
            self.socket_state = SocketState::Disconnected;
            actions.push(EventApiAction::Close {
                code: 1000,
                generation: closing_generation,
            });
        }

        actions
    }

    pub fn reconnect_if_needed(&mut self, now_ms: u64) -> Vec<EventApiAction> {
        if !self.should_reconnect || self.desired.is_empty() {
            return Vec::new();
        }
        if self.socket_state != SocketState::Disconnected {
            return Vec::new();
        }
        let gap_ms = self.options.min_immediate_reconnect_gap.as_millis() as u64;
        if let Some(last_at) = self.last_immediate_reconnect_at_ms
            && now_ms.saturating_sub(last_at) < gap_ms
        {
            return Vec::new();
        }
        self.last_immediate_reconnect_at_ms = Some(now_ms);
        self.open_socket(now_ms)
    }

    pub fn on_socket_opened(&mut self, generation: u64, now_ms: u64) -> Vec<EventApiAction> {
        if generation != self.connect_generation || self.socket_state != SocketState::Connecting {
            return Vec::new();
        }
        self.socket_state = SocketState::Open;
        self.last_heartbeat_at_ms = now_ms;
        vec![EventApiAction::ArmHelloTimeout {
            generation,
            delay: self.options.hello_timeout,
        }]
    }

    pub fn on_text_message(
        &mut self,
        generation: u64,
        raw: &str,
        now_ms: u64,
    ) -> Vec<EventApiAction> {
        if generation != self.connect_generation || self.socket_state != SocketState::Open {
            return Vec::new();
        }

        let Some(message) = parse_server_message(raw) else {
            return Vec::new();
        };

        self.last_heartbeat_at_ms = now_ms;

        match message {
            ServerMessage::Hello {
                heartbeat_interval_ms,
                session_id,
            } => self.on_hello(heartbeat_interval_ms, session_id, now_ms),
            ServerMessage::Heartbeat | ServerMessage::EndOfStream | ServerMessage::Ignored => {
                Vec::new()
            }
            ServerMessage::Dispatch(events) => {
                events.into_iter().map(EventApiAction::Emit).collect()
            }
            ServerMessage::Ack {
                command,
                subscribe_ack,
                resume_success,
            } => self.on_ack(&command, subscribe_ack, resume_success),
            ServerMessage::Error => {
                if self.awaiting_resume_ack {
                    self.awaiting_resume_ack = false;
                    self.resubscribe_after_gap()
                } else {
                    Vec::new()
                }
            }
            ServerMessage::Reconnect => {
                vec![EventApiAction::Close {
                    code: 1000,
                    generation: self.connect_generation,
                }]
            }
        }
    }

    pub fn on_socket_closed(
        &mut self,
        generation: u64,
        close_code: Option<u16>,
        random_unit: f64,
    ) -> Vec<EventApiAction> {
        if generation != self.connect_generation {
            return Vec::new();
        }

        let mut actions = vec![
            EventApiAction::CancelHelloTimeout,
            EventApiAction::CancelStableConnection,
            EventApiAction::CancelHeartbeatMonitor,
        ];

        self.socket_state = SocketState::Disconnected;
        self.session_ready = false;
        self.awaiting_resume_ack = false;

        if close_code == Some(CLOSE_CODE_ALREADY_SUBSCRIBED) {
            self.should_reconnect = false;
            return actions;
        }

        if self.should_reconnect && !self.desired.is_empty() {
            let attempt = self.reconnect_attempt;
            self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
            let delay_ms = compute_reconnect_delay_ms(
                attempt,
                self.options.reconnect_min.as_millis() as u64,
                self.options.reconnect_max.as_millis() as u64,
                0.25,
                6,
                random_unit,
            );
            actions.push(EventApiAction::ScheduleReconnect {
                delay: Duration::from_millis(delay_ms),
            });
        }

        actions
    }

    pub fn on_hello_timeout(&mut self, generation: u64) -> Vec<EventApiAction> {
        if generation != self.connect_generation
            || self.socket_state == SocketState::Disconnected
            || self.session_ready
        {
            return Vec::new();
        }
        vec![EventApiAction::Close {
            code: 1000,
            generation,
        }]
    }

    pub fn on_stable_connection(&mut self, generation: u64) {
        if generation == self.connect_generation && self.session_ready {
            self.reconnect_attempt = 0;
        }
    }

    pub fn on_heartbeat_tick(&mut self, now_ms: u64) -> Vec<EventApiAction> {
        if self.socket_state != SocketState::Open || !self.session_ready {
            return Vec::new();
        }
        let timeout_ms =
            ((self.heartbeat_interval_ms as f64) * HEARTBEAT_TIMEOUT_MULTIPLIER).round() as u64;
        let timeout_ms = timeout_ms.saturating_add(HEARTBEAT_TIMEOUT_GRACE_MS);
        if now_ms.saturating_sub(self.last_heartbeat_at_ms) > timeout_ms {
            return vec![EventApiAction::Close {
                code: 1000,
                generation: self.connect_generation,
            }];
        }
        Vec::new()
    }

    pub fn on_reconnect_timer(&mut self, now_ms: u64) -> Vec<EventApiAction> {
        if !self.should_reconnect || self.desired.is_empty() {
            return Vec::new();
        }
        self.open_socket(now_ms)
    }

    fn retain(&mut self, key: SubscriptionKey, now_ms: u64) -> Vec<EventApiAction> {
        if let Some(existing) = self.desired.get_mut(&key) {
            existing.ref_count += 1;
            return Vec::new();
        }

        self.desired.insert(
            key.clone(),
            DesiredSubscription {
                ref_count: 1,
                confirmed: false,
                previously_confirmed: false,
            },
        );

        let mut actions = self.ensure_connected(now_ms);
        if self.can_send() && !self.awaiting_resume_ack {
            actions.push(EventApiAction::Send(encode_subscribe(&key)));
        }
        actions
    }

    fn release(&mut self, key: SubscriptionKey) -> Vec<EventApiAction> {
        let should_remove = match self.desired.get_mut(&key) {
            Some(existing) => {
                existing.ref_count = existing.ref_count.saturating_sub(1);
                existing.ref_count == 0
            }
            None => return Vec::new(),
        };

        if !should_remove {
            return Vec::new();
        }

        self.desired.remove(&key);
        let mut actions = Vec::new();
        if self.can_send() && !self.awaiting_resume_ack {
            actions.push(EventApiAction::Send(encode_unsubscribe(&key)));
        }

        if self.desired.is_empty() {
            actions.extend(self.disconnect());
        }

        actions
    }

    fn ensure_connected(&mut self, now_ms: u64) -> Vec<EventApiAction> {
        self.should_reconnect = true;
        if self.socket_state != SocketState::Disconnected {
            return Vec::new();
        }
        self.open_socket(now_ms)
    }

    fn open_socket(&mut self, now_ms: u64) -> Vec<EventApiAction> {
        let mut actions = vec![
            EventApiAction::CancelReconnect,
            EventApiAction::CancelHelloTimeout,
            EventApiAction::CancelStableConnection,
            EventApiAction::CancelHeartbeatMonitor,
        ];

        self.session_ready = false;
        self.awaiting_resume_ack = false;

        if self.socket_state != SocketState::Disconnected {
            actions.push(EventApiAction::Close {
                code: 1000,
                generation: self.connect_generation,
            });
        }

        for sub in self.desired.values_mut() {
            if sub.confirmed {
                sub.previously_confirmed = true;
                sub.confirmed = false;
            }
        }

        self.connect_generation += 1;
        let generation = self.connect_generation;
        self.socket_state = SocketState::Connecting;
        self.last_heartbeat_at_ms = now_ms;

        actions.push(EventApiAction::Connect { generation });
        actions.push(EventApiAction::ArmHelloTimeout {
            generation,
            delay: self.options.hello_timeout,
        });
        actions
    }

    fn on_hello(
        &mut self,
        heartbeat_interval_ms: Option<u64>,
        new_session_id: String,
        now_ms: u64,
    ) -> Vec<EventApiAction> {
        let previous_session_id = self.session_id.clone();
        let is_reconnect = self.reconnect_attempt > 0;
        if let Some(interval) = heartbeat_interval_ms {
            self.heartbeat_interval_ms = interval;
        }
        self.session_id = new_session_id;

        self.session_ready = true;
        self.last_heartbeat_at_ms = now_ms;

        let check_interval_ms =
            (self.heartbeat_interval_ms / 5).clamp(1_000, HEARTBEAT_CHECK_MAX_INTERVAL_MS);

        let mut actions = vec![
            EventApiAction::CancelHelloTimeout,
            EventApiAction::StartHeartbeatMonitor {
                check_interval: Duration::from_millis(check_interval_ms),
            },
        ];

        if self.options.stable_connection.is_zero() {
            self.reconnect_attempt = 0;
        } else {
            actions.push(EventApiAction::ArmStableConnection {
                generation: self.connect_generation,
                delay: self.options.stable_connection,
            });
        }

        if !previous_session_id.is_empty() && previous_session_id != self.session_id {
            self.awaiting_resume_ack = true;
            actions.push(EventApiAction::Send(encode_resume(&previous_session_id)));
        } else if previous_session_id.is_empty() {
            actions.extend(if is_reconnect {
                self.resubscribe_after_gap()
            } else {
                self.resubscribe_all()
            });
        } else {
            actions.extend(self.sync_unconfirmed_subscriptions());
        }

        actions
    }

    fn on_ack(
        &mut self,
        command: &str,
        subscribe_ack: Option<SubscriptionKey>,
        resume_success: Option<bool>,
    ) -> Vec<EventApiAction> {
        if command == "RESUME" && self.awaiting_resume_ack {
            self.awaiting_resume_ack = false;
            if resume_success == Some(true) {
                for sub in self.desired.values_mut() {
                    if sub.previously_confirmed {
                        sub.confirmed = true;
                    }
                }
                return self.sync_unconfirmed_subscriptions();
            }
            return self.resubscribe_after_gap();
        }

        if command == "SUBSCRIBE"
            && let Some(key) = subscribe_ack
            && let Some(sub) = self.desired.get_mut(&key)
        {
            sub.confirmed = true;
        }

        Vec::new()
    }

    fn resubscribe_after_gap(&mut self) -> Vec<EventApiAction> {
        let mut actions = self.resubscribe_all();
        actions.push(EventApiAction::Emit(SevenTvEvent::UpdatesMissed));
        actions
    }

    fn resubscribe_all(&mut self) -> Vec<EventApiAction> {
        for sub in self.desired.values_mut() {
            sub.confirmed = false;
            sub.previously_confirmed = false;
        }
        self.sync_unconfirmed_subscriptions()
    }

    fn sync_unconfirmed_subscriptions(&self) -> Vec<EventApiAction> {
        if !self.can_send() {
            return Vec::new();
        }
        self.desired
            .iter()
            .filter(|(_, sub)| !sub.confirmed)
            .map(|(key, _)| EventApiAction::Send(encode_subscribe(key)))
            .collect()
    }

    fn can_send(&self) -> bool {
        self.socket_state == SocketState::Open && self.session_ready
    }
}

fn encode_subscribe(key: &SubscriptionKey) -> String {
    json!({
        "op": opcode::SUBSCRIBE,
        "d": {
            "type": key.kind.as_str(),
            "condition": key.condition.to_json(),
        }
    })
    .to_string()
}

fn encode_unsubscribe(key: &SubscriptionKey) -> String {
    json!({
        "op": opcode::UNSUBSCRIBE,
        "d": {
            "type": key.kind.as_str(),
            "condition": key.condition.to_json(),
        }
    })
    .to_string()
}

fn encode_resume(session_id: &str) -> String {
    json!({
        "op": opcode::RESUME,
        "d": {
            "session_id": session_id,
        }
    })
    .to_string()
}

enum ClientCommand {
    SubscribeEmoteSet(String),
    UnsubscribeEmoteSet(String),
    SubscribeUser(String),
    UnsubscribeUser(String),
    SubscribeTwitchChannel(String),
    UnsubscribeTwitchChannel(String),
    ReconnectIfNeeded,
    Disconnect,
    Shutdown,
}

#[derive(Clone)]
pub struct EventClient {
    cmd_tx: mpsc::UnboundedSender<ClientCommand>,
}

impl EventClient {
    pub fn spawn(options: EventClientOptions) -> (Self, async_channel::Receiver<SevenTvEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = async_channel::unbounded();

        tokio::spawn(run_event_client(options, cmd_rx, event_tx));

        (Self { cmd_tx }, event_rx)
    }

    pub fn subscribe_emote_set(&self, emote_set_id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::SubscribeEmoteSet(emote_set_id.into()));
    }

    pub fn unsubscribe_emote_set(&self, emote_set_id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::UnsubscribeEmoteSet(emote_set_id.into()));
    }

    pub fn subscribe_user(&self, user_id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::SubscribeUser(user_id.into()));
    }

    pub fn unsubscribe_user(&self, user_id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::UnsubscribeUser(user_id.into()));
    }

    pub fn subscribe_twitch_channel(&self, twitch_room_id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(ClientCommand::SubscribeTwitchChannel(twitch_room_id.into()));
    }

    pub fn unsubscribe_twitch_channel(&self, twitch_room_id: impl Into<String>) {
        let _ = self.cmd_tx.send(ClientCommand::UnsubscribeTwitchChannel(
            twitch_room_id.into(),
        ));
    }

    pub fn reconnect_if_needed(&self) {
        let _ = self.cmd_tx.send(ClientCommand::ReconnectIfNeeded);
    }

    pub fn disconnect(&self) {
        let _ = self.cmd_tx.send(ClientCommand::Disconnect);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(ClientCommand::Shutdown);
    }
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct ActiveConnection {
    generation: u64,
    stream: WsStream,
}

async fn run_event_client(
    options: EventClientOptions,
    mut cmd_rx: mpsc::UnboundedReceiver<ClientCommand>,
    event_tx: async_channel::Sender<SevenTvEvent>,
) {
    let url = options.url.clone();
    let origin = Instant::now();
    let now_ms = || Instant::now().saturating_duration_since(origin).as_millis() as u64;

    let mut state = EventApiState::new(options);
    let mut connection: Option<ActiveConnection> = None;

    let mut hello_timer: Option<(u64, Pin<Box<Sleep>>)> = None;
    let mut stable_timer: Option<(u64, Pin<Box<Sleep>>)> = None;
    let mut reconnect_timer: Option<Pin<Box<Sleep>>> = None;
    let mut heartbeat_interval: Option<tokio::time::Interval> = None;
    let mut connect_task: Option<tokio::task::JoinHandle<()>> = None;

    let (connect_tx, mut connect_rx) = mpsc::unbounded_channel::<(u64, Result<WsStream, String>)>();

    let mut pending_actions: Vec<EventApiAction> = Vec::new();

    loop {
        let batch = std::mem::take(&mut pending_actions);
        for action in batch {
            match action {
                EventApiAction::Connect { generation } => {
                    let target_url = url.clone();
                    let tx = connect_tx.clone();
                    if let Some(previous) = connect_task.take() {
                        previous.abort();
                    }
                    connect_task = Some(tokio::spawn(async move {
                        let result = tokio_tungstenite::connect_async(&target_url)
                            .await
                            .map(|(ws, _)| ws)
                            .map_err(|err| err.to_string());
                        let _ = tx.send((generation, result));
                    }));
                }
                EventApiAction::Close { code, generation } => {
                    if let Some(task) = connect_task.take() {
                        task.abort();
                    }
                    if let Some(mut conn) = connection.take() {
                        let _ = conn
                            .stream
                            .send(Message::Close(Some(CloseFrame {
                                code: CloseCode::from(code),
                                reason: Default::default(),
                            })))
                            .await;
                        let _ = conn.stream.close(None).await;
                    }
                    let r: f64 = rand::rng().random();
                    pending_actions.extend(state.on_socket_closed(generation, None, r));
                }
                EventApiAction::Send(text) => {
                    if let Some(conn) = connection.as_mut()
                        && let Err(err) = conn.stream.send(Message::Text(text.into())).await
                    {
                        tracing::debug!("7TV EventAPI send failed: {err}");
                        let generation = conn.generation;
                        connection = None;
                        let r: f64 = rand::rng().random();
                        let follow = state.on_socket_closed(generation, None, r);
                        pending_actions.extend(follow);
                    }
                }
                EventApiAction::Emit(event) => {
                    let _ = event_tx.send(event).await;
                }
                EventApiAction::ScheduleReconnect { delay } => {
                    reconnect_timer = Some(Box::pin(tokio::time::sleep(delay)));
                }
                EventApiAction::CancelReconnect => {
                    reconnect_timer = None;
                }
                EventApiAction::ArmHelloTimeout { generation, delay } => {
                    hello_timer = Some((generation, Box::pin(tokio::time::sleep(delay))));
                }
                EventApiAction::CancelHelloTimeout => {
                    hello_timer = None;
                }
                EventApiAction::ArmStableConnection { generation, delay } => {
                    stable_timer = Some((generation, Box::pin(tokio::time::sleep(delay))));
                }
                EventApiAction::CancelStableConnection => {
                    stable_timer = None;
                }
                EventApiAction::StartHeartbeatMonitor { check_interval } => {
                    let mut interval = tokio::time::interval(check_interval);
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    interval.reset();
                    heartbeat_interval = Some(interval);
                }
                EventApiAction::CancelHeartbeatMonitor => {
                    heartbeat_interval = None;
                }
            }
        }

        if !pending_actions.is_empty() {
            continue;
        }

        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(ClientCommand::SubscribeEmoteSet(id)) => {
                        pending_actions.extend(state.subscribe_emote_set(&id, now_ms()));
                    }
                    Some(ClientCommand::UnsubscribeEmoteSet(id)) => {
                        pending_actions.extend(state.unsubscribe_emote_set(&id));
                    }
                    Some(ClientCommand::SubscribeUser(id)) => {
                        pending_actions.extend(state.subscribe_user(&id, now_ms()));
                    }
                    Some(ClientCommand::UnsubscribeUser(id)) => {
                        pending_actions.extend(state.unsubscribe_user(&id));
                    }
                    Some(ClientCommand::SubscribeTwitchChannel(id)) => {
                        pending_actions.extend(state.subscribe_twitch_channel(&id, now_ms()));
                    }
                    Some(ClientCommand::UnsubscribeTwitchChannel(id)) => {
                        pending_actions.extend(state.unsubscribe_twitch_channel(&id));
                    }
                    Some(ClientCommand::ReconnectIfNeeded) => {
                        pending_actions.extend(state.reconnect_if_needed(now_ms()));
                    }
                    Some(ClientCommand::Disconnect) => {
                        pending_actions.extend(state.disconnect());
                    }
                    Some(ClientCommand::Shutdown) | None => {
                        if let Some(task) = connect_task.take() {
                            task.abort();
                        }
                        if let Some(mut conn) = connection.take() {
                            let _ = conn.stream.close(None).await;
                        }
                        break;
                    }
                }
            }

            Some((generation, connect_result)) = connect_rx.recv() => {
                match connect_result {
                    Ok(ws) => {
                        let actions = state.on_socket_opened(generation, now_ms());
                        if state.socket_state == SocketState::Open && state.connect_generation == generation {
                            connection = Some(ActiveConnection { generation, stream: ws });
                            pending_actions.extend(actions);
                        } else {
                            let mut ws = ws;
                            let _ = ws.close(None).await;
                        }
                    }
                    Err(err) => {
                        tracing::debug!("7TV EventAPI connect failed: {err}");
                        let r: f64 = rand::rng().random();
                        pending_actions.extend(state.on_socket_closed(generation, None, r));
                    }
                }
            }

            ws_msg = async {
                match connection.as_mut() {
                    Some(conn) => Some((conn.generation, conn.stream.next().await)),
                    None => std::future::pending().await,
                }
            } => {
                if let Some((generation, item)) = ws_msg {
                    match item {
                        Some(Ok(Message::Text(text))) => {
                            pending_actions.extend(state.on_text_message(generation, text.as_str(), now_ms()));
                        }
                        Some(Ok(Message::Ping(payload))) => {
                            if let Some(conn) = connection.as_mut() {
                                let _ = conn.stream.send(Message::Pong(payload)).await;
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let code = frame.map(|f| u16::from(f.code));
                            connection = None;
                            let r: f64 = rand::rng().random();
                            pending_actions.extend(state.on_socket_closed(generation, code, r));
                        }
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            tracing::debug!("7TV EventAPI stream error: {err}");
                            connection = None;
                            let r: f64 = rand::rng().random();
                            pending_actions.extend(state.on_socket_closed(generation, None, r));
                        }
                        None => {
                            connection = None;
                            let r: f64 = rand::rng().random();
                            pending_actions.extend(state.on_socket_closed(generation, None, r));
                        }
                    }
                }
            }

            _ = async {
                match hello_timer.as_mut() {
                    Some((_, sleep)) => sleep.as_mut().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some((generation, _)) = hello_timer.take() {
                    pending_actions.extend(state.on_hello_timeout(generation));
                }
            }

            _ = async {
                match stable_timer.as_mut() {
                    Some((_, sleep)) => sleep.as_mut().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some((generation, _)) = stable_timer.take() {
                    state.on_stable_connection(generation);
                }
            }

            _ = async {
                match reconnect_timer.as_mut() {
                    Some(sleep) => sleep.as_mut().await,
                    None => std::future::pending().await,
                }
            } => {
                reconnect_timer = None;
                pending_actions.extend(state.on_reconnect_timer(now_ms()));
            }

            _ = async {
                match heartbeat_interval.as_mut() {
                    Some(interval) => {
                        interval.tick().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {
                pending_actions.extend(state.on_heartbeat_tick(now_ms()));
            }
        }
    }
}

pub fn format_actor_label(actor_name: &str) -> &str {
    let trimmed = actor_name.trim();
    if trimmed.is_empty() {
        "Someone"
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SevenTvRoomSubscriptionDiff {
    pub subscribe_emote_sets: Vec<String>,
    pub unsubscribe_emote_sets: Vec<String>,
    pub subscribe_users: Vec<String>,
    pub unsubscribe_users: Vec<String>,
    pub should_disconnect: bool,
}

impl SevenTvRoomSubscriptionDiff {
    pub fn has_subscriptions(&self) -> bool {
        !self.subscribe_emote_sets.is_empty() || !self.subscribe_users.is_empty()
    }

    pub fn apply_to(&self, client: &EventClient) {
        for id in &self.subscribe_emote_sets {
            client.subscribe_emote_set(id);
        }
        for id in &self.subscribe_users {
            client.subscribe_user(id);
        }
        for id in &self.unsubscribe_emote_sets {
            client.unsubscribe_emote_set(id);
        }
        for id in &self.unsubscribe_users {
            client.unsubscribe_user(id);
        }
        if self.should_disconnect {
            client.disconnect();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RoomSubRecord {
    emote_set_id: String,
    seventv_user_id: String,
}

#[derive(Debug, Default)]
pub struct SevenTvRoomSubscriptionManager {
    enabled: bool,
    subscribed_rooms: HashMap<String, RoomSubRecord>,
}

impl SevenTvRoomSubscriptionManager {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            subscribed_rooms: HashMap::new(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn subscribed_room_count(&self) -> usize {
        self.subscribed_rooms.len()
    }

    pub fn set_enabled(
        &mut self,
        enabled: bool,
        active_rooms: &[(String, Option<SevenTvRoomBinding>)],
    ) -> SevenTvRoomSubscriptionDiff {
        self.enabled = enabled;
        self.sync_rooms(active_rooms)
    }

    pub fn sync_room(
        &mut self,
        room_id: &str,
        binding: Option<&SevenTvRoomBinding>,
    ) -> SevenTvRoomSubscriptionDiff {
        let mut diff = SevenTvRoomSubscriptionDiff::default();

        if !self.enabled {
            self.unsubscribe_room_into(room_id, &mut diff);
            diff.should_disconnect = true;
            return diff;
        }

        let Some(binding) = binding
            .filter(|b| !b.emote_set_id.trim().is_empty() || !b.seventv_user_id.trim().is_empty())
        else {
            self.unsubscribe_room_into(room_id, &mut diff);
            if self.subscribed_rooms.is_empty() {
                diff.should_disconnect = true;
            }
            return diff;
        };

        let next = RoomSubRecord {
            emote_set_id: binding.emote_set_id.trim().to_string(),
            seventv_user_id: binding.seventv_user_id.trim().to_string(),
        };

        if self.subscribed_rooms.get(room_id) == Some(&next) {
            return diff;
        }

        self.unsubscribe_room_into(room_id, &mut diff);

        if !next.emote_set_id.is_empty() {
            diff.subscribe_emote_sets.push(next.emote_set_id.clone());
        }
        if !next.seventv_user_id.is_empty() {
            diff.subscribe_users.push(next.seventv_user_id.clone());
        }
        self.subscribed_rooms.insert(room_id.to_string(), next);

        diff
    }

    pub fn remove_rooms(&mut self, room_ids: &[String]) -> SevenTvRoomSubscriptionDiff {
        let mut diff = SevenTvRoomSubscriptionDiff::default();
        for room_id in room_ids {
            self.unsubscribe_room_into(room_id, &mut diff);
        }
        if self.subscribed_rooms.is_empty() {
            diff.should_disconnect = true;
        }
        diff
    }

    pub fn sync_rooms(
        &mut self,
        active_rooms: &[(String, Option<SevenTvRoomBinding>)],
    ) -> SevenTvRoomSubscriptionDiff {
        let mut diff = SevenTvRoomSubscriptionDiff::default();
        let mut active_ids = HashSet::new();

        for (room_id, binding) in active_rooms {
            active_ids.insert(room_id.as_str());
            if self.enabled {
                let sub_diff = self.sync_room(room_id, binding.as_ref());
                merge_diff(&mut diff, sub_diff);
            }
        }

        let existing_ids: Vec<String> = self.subscribed_rooms.keys().cloned().collect();
        for room_id in existing_ids {
            if !self.enabled || !active_ids.contains(room_id.as_str()) {
                self.unsubscribe_room_into(&room_id, &mut diff);
            }
        }

        diff.should_disconnect = !self.enabled || self.subscribed_rooms.is_empty();
        diff
    }

    fn unsubscribe_room_into(&mut self, room_id: &str, diff: &mut SevenTvRoomSubscriptionDiff) {
        if let Some(prev) = self.subscribed_rooms.remove(room_id) {
            if !prev.emote_set_id.is_empty() {
                diff.unsubscribe_emote_sets.push(prev.emote_set_id);
            }
            if !prev.seventv_user_id.is_empty() {
                diff.unsubscribe_users.push(prev.seventv_user_id);
            }
        }
    }
}

fn merge_diff(target: &mut SevenTvRoomSubscriptionDiff, other: SevenTvRoomSubscriptionDiff) {
    target
        .subscribe_emote_sets
        .extend(other.subscribe_emote_sets);
    target
        .unsubscribe_emote_sets
        .extend(other.unsubscribe_emote_sets);
    target.subscribe_users.extend(other.subscribe_users);
    target.unsubscribe_users.extend(other.unsubscribe_users);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SevenTvLiveUpdateNotice {
    pub room_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SevenTvLiveUpdateResult {
    pub updated_rooms: Vec<String>,
    pub notices: Vec<SevenTvLiveUpdateNotice>,
}

pub fn apply_emote_set_update(
    service: &ThirdPartyEmoteService,
    event: &SevenTvEmoteSetUpdateEvent,
    show_unlisted_emotes: bool,
) -> SevenTvLiveUpdateResult {
    let mut result = SevenTvLiveUpdateResult::default();
    let actor = format_actor_label(&event.actor_name);
    let room_ids = service.room_ids_for_seventv_emote_set(&event.emote_set_id);

    for room_id in room_ids {
        let mut changed = false;

        for emote in &event.added {
            if let Some(added) =
                service.apply_seventv_channel_emote_add(&room_id, emote, show_unlisted_emotes)
            {
                changed = true;
                result.notices.push(SevenTvLiveUpdateNotice {
                    room_id: room_id.clone(),
                    text: format!("{actor} added 7TV emote {}", added.code),
                });
            }
        }

        for emote in &event.removed {
            if let Some(removed) = service
                .apply_seventv_channel_emote_remove(&room_id, &emote.id)
                .filter(|removed| show_unlisted_emotes || removed.listed)
            {
                changed = true;
                result.notices.push(SevenTvLiveUpdateNotice {
                    room_id: room_id.clone(),
                    text: format!("{actor} removed 7TV emote {}", removed.code),
                });
            }
        }

        for rename in &event.renamed {
            if let Some((previous, next)) = service
                .apply_seventv_channel_emote_rename(&room_id, &rename.id, &rename.new_name)
                .filter(|(_, next)| show_unlisted_emotes || next.listed)
            {
                changed = true;
                result.notices.push(SevenTvLiveUpdateNotice {
                    room_id: room_id.clone(),
                    text: format!(
                        "{actor} renamed 7TV emote {} to {}",
                        previous.code, next.code
                    ),
                });
            }
        }

        if changed {
            result.updated_rooms.push(room_id);
        }
    }

    result
}

pub async fn apply_user_emote_set_change(
    service: &ThirdPartyEmoteService,
    event: &SevenTvUserEmoteSetChangeEvent,
    show_unlisted_emotes: bool,
) -> SevenTvLiveUpdateResult {
    let mut result = SevenTvLiveUpdateResult::default();
    let actor = format_actor_label(&event.actor_name);
    let room_ids = service.room_ids_for_seventv_user(&event.user_id);

    for room_id in room_ids {
        if let Some(binding) = service.get_seventv_room_binding(&room_id)
            && let Some(conn_index) = event.connection_index
            && binding.twitch_connection_index != conn_index
        {
            continue;
        }

        let text = if event.emote_set_id.is_empty() {
            if !service.clear_seventv_channel_set(&room_id) {
                continue;
            }
            format!("{actor} disabled the 7TV emote set")
        } else {
            match service
                .replace_seventv_channel_emotes_from_set(
                    &room_id,
                    &event.emote_set_id,
                    show_unlisted_emotes,
                )
                .await
            {
                Ok(Some(replaced)) => {
                    format!("{actor} switched 7TV emote set to {}", replaced.set_name)
                }
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(%error, %room_id, "failed to load the new 7TV emote set");
                    if !refresh_room_with_retries(service, &room_id).await {
                        continue;
                    }
                    format!("{actor} switched the 7TV emote set")
                }
            }
        };
        result.updated_rooms.push(room_id.clone());
        result
            .notices
            .push(SevenTvLiveUpdateNotice { room_id, text });
    }

    result
}

async fn refresh_room_with_retries(service: &ThirdPartyEmoteService, room_id: &str) -> bool {
    let mut delays = ROOM_REFRESH_RETRY_DELAYS.iter();
    loop {
        match service.refresh_seventv_room(room_id).await {
            Ok(changed) => return changed,
            Err(error) => {
                let Some(delay) = delays.next() else {
                    tracing::warn!(%error, %room_id, "failed to refresh 7TV channel emotes");
                    return false;
                };
                tokio::time::sleep(*delay).await;
            }
        }
    }
}

pub async fn refresh_rooms(service: &ThirdPartyEmoteService, room_ids: Vec<String>) -> Vec<String> {
    futures::stream::iter(room_ids)
        .map(|room_id| async move {
            refresh_room_with_retries(service, &room_id)
                .await
                .then_some(room_id)
        })
        .buffer_unordered(ROOM_REFRESH_CONCURRENCY)
        .filter_map(std::future::ready)
        .collect()
        .await
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn compute_reconnect_delay_matches_ts_tests() {
        assert_eq!(
            compute_reconnect_delay_ms(0, 1_000, 60_000, 0.25, 6, 0.0),
            1_000
        );
        assert_eq!(
            compute_reconnect_delay_ms(0, 1_000, 60_000, 0.25, 6, 1.0),
            1_250
        );
        assert_eq!(
            compute_reconnect_delay_ms(2, 1_000, 60_000, 0.25, 6, 0.5),
            4_500
        );
        assert_eq!(
            compute_reconnect_delay_ms(10, 1_000, 10_000, 0.25, 6, 1.0),
            10_000
        );
    }

    #[test]
    fn parses_hello_heartbeat_reconnect_and_ack_messages() {
        assert_eq!(
            parse_server_message(
                r#"{"op":1,"d":{"heartbeat_interval":45000,"session_id":"sess-1"}}"#
            ),
            Some(ServerMessage::Hello {
                heartbeat_interval_ms: Some(45_000),
                session_id: "sess-1".to_string(),
            })
        );
        assert_eq!(
            parse_server_message(r#"{"op":2}"#),
            Some(ServerMessage::Heartbeat)
        );
        assert_eq!(
            parse_server_message(r#"{"op":4}"#),
            Some(ServerMessage::Reconnect)
        );
        assert_eq!(
            parse_server_message(
                r#"{"op":5,"d":{"command":"SUBSCRIBE","data":{"type":"emote_set.*","condition":{"object_id":"set-1"}}}}"#
            ),
            Some(ServerMessage::Ack {
                command: "SUBSCRIBE".to_string(),
                subscribe_ack: Some(SubscriptionKey {
                    kind: SubscriptionType::EmoteSet,
                    condition: SubscriptionCondition::ObjectId("set-1".to_string()),
                }),
                resume_success: None,
            })
        );
        assert_eq!(
            parse_server_message(r#"{"op":5,"d":{"command":"RESUME","data":{"success":true}}}"#),
            Some(ServerMessage::Ack {
                command: "RESUME".to_string(),
                subscribe_ack: None,
                resume_success: Some(true),
            })
        );
        assert_eq!(parse_server_message("not json"), None);
        assert_eq!(parse_server_message("{}"), None);
    }

    #[test]
    fn parses_emote_set_update_added_removed_renamed() {
        let raw = r#"{
            "op": 0,
            "d": {
                "type": "emote_set.update",
                "body": {
                    "id": "set-1",
                    "actor": { "display_name": "ModName", "username": "modname" },
                    "pushed": [
                        {
                            "key": "emotes",
                            "value": {
                                "id": "e1",
                                "name": "PeepoAdded",
                                "data": {
                                    "host": {
                                        "url": "//cdn.7tv.app/emote/e1",
                                        "files": [{ "name": "1x.webp" }]
                                    }
                                }
                            }
                        },
                        { "key": "other", "value": { "id": "skip", "name": "Skip" } }
                    ],
                    "pulled": [
                        {
                            "key": "emotes",
                            "old_value": { "id": "e2", "name": "PeepoOld" }
                        }
                    ],
                    "updated": [
                        {
                            "key": "emotes",
                            "old_value": { "id": "e3", "name": "OldCode" },
                            "value": { "id": "e3", "name": "NewCode" }
                        },
                        {
                            "key": "emotes",
                            "old_value": { "id": "e4", "name": "Same" },
                            "value": { "id": "e4", "name": "Same" }
                        }
                    ]
                }
            }
        }"#;

        let parsed = parse_server_message(raw).unwrap();
        let ServerMessage::Dispatch(events) = parsed else {
            panic!("expected Dispatch");
        };
        assert_eq!(events.len(), 1);
        let SevenTvEvent::EmoteSetUpdate(update) = &events[0] else {
            panic!("expected EmoteSetUpdate");
        };
        assert_eq!(update.emote_set_id, "set-1");
        assert_eq!(update.actor_name, "ModName");
        assert_eq!(update.added.len(), 1);
        assert_eq!(update.added[0].code_or_name(), "PeepoAdded");
        assert_eq!(
            update.removed,
            vec![SevenTvRemovedEmote {
                id: "e2".to_string(),
                name: "PeepoOld".to_string(),
            }]
        );
        assert_eq!(
            update.renamed,
            vec![SevenTvRenamedEmote {
                id: "e3".to_string(),
                old_name: "OldCode".to_string(),
                new_name: "NewCode".to_string(),
            }]
        );
    }

    #[test]
    fn parses_user_update_active_emote_set_change() {
        let raw = r#"{
            "op": 0,
            "d": {
                "type": "user.update",
                "body": {
                    "id": "u7",
                    "actor": { "username": "broadcaster" },
                    "updated": [
                        {
                            "key": "connections",
                            "index": 1,
                            "value": [
                                {
                                    "key": "emote_set",
                                    "old_value": { "id": "set-old" },
                                    "value": { "id": "set-new" }
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let ServerMessage::Dispatch(events) = parse_server_message(raw).unwrap() else {
            panic!("expected Dispatch");
        };
        assert_eq!(
            events,
            vec![SevenTvEvent::UserEmoteSetChange(
                SevenTvUserEmoteSetChangeEvent {
                    user_id: "u7".to_string(),
                    actor_name: "broadcaster".to_string(),
                    old_emote_set_id: "set-old".to_string(),
                    emote_set_id: "set-new".to_string(),
                    connection_index: Some(1),
                }
            )]
        );
    }

    fn user_set_change(old: &str, new: &str) -> Vec<SevenTvEvent> {
        let raw = format!(
            r#"{{"op":0,"d":{{"type":"user.update","body":{{"id":"u7","kind":1,"actor":{{"display_name":"Mod"}},"updated":[{{"key":"connections","index":0,"nested":true,"type":"","value":[{{"key":"emote_set","index":null,"type":"object"{old},"value":{new}}},{{"key":"emote_set_id","index":null,"type":"string","value":null}}]}}]}}}}}}"#
        );
        match parse_server_message(&raw) {
            Some(ServerMessage::Dispatch(events)) => events,
            _ => Vec::new(),
        }
    }

    #[test]
    fn parses_activating_a_first_set_and_disabling_the_active_set() {
        let change = |old: &str, new: &str| {
            vec![SevenTvEvent::UserEmoteSetChange(
                SevenTvUserEmoteSetChangeEvent {
                    user_id: "u7".to_string(),
                    actor_name: "Mod".to_string(),
                    old_emote_set_id: old.to_string(),
                    emote_set_id: new.to_string(),
                    connection_index: Some(0),
                },
            )]
        };
        assert_eq!(
            user_set_change("", r#"{"id":"set-new"}"#),
            change("", "set-new")
        );
        assert_eq!(
            user_set_change(r#","old_value":{"id":"set-old"}"#, "null"),
            change("set-old", "")
        );
        assert!(user_set_change(r#","old_value":{"id":"same"}"#, r#"{"id":"same"}"#).is_empty());
    }

    #[test]
    fn releasing_during_a_pending_resume_does_not_send_an_unsubscribe() {
        let hello = |id: &str| {
            format!(r#"{{"op":1,"d":{{"heartbeat_interval":20000,"session_id":"{id}"}}}}"#)
        };
        let mut state = EventApiState::new(EventClientOptions::default());
        state.subscribe_emote_set("set-1", 0);
        state.subscribe_user("u1", 0);
        state.on_socket_opened(1, 0);
        let first = state.on_text_message(1, &hello("s1"), 0);
        assert!(!first.contains(&EventApiAction::Emit(SevenTvEvent::UpdatesMissed)));
        state.on_socket_closed(1, None, 0.0);
        state.on_reconnect_timer(10);
        state.on_socket_opened(2, 10);
        state.on_text_message(2, &hello("s2"), 10);

        assert!(state.unsubscribe_emote_set("set-1").is_empty());

        let resumed = state.on_text_message(
            2,
            r#"{"op":5,"d":{"command":"RESUME","data":{"success":false}}}"#,
            20,
        );
        assert!(resumed.contains(&EventApiAction::Emit(SevenTvEvent::UpdatesMissed)));
        assert_eq!(
            resumed
                .iter()
                .filter(|action| matches!(action, EventApiAction::Send(_)))
                .count(),
            1
        );
    }

    #[test]
    fn a_late_first_connection_reports_missed_updates() {
        let mut state = EventApiState::new(EventClientOptions::default());
        state.subscribe_emote_set("set-1", 0);
        state.on_socket_closed(1, None, 0.0);
        state.on_reconnect_timer(10);
        state.on_socket_opened(2, 10);
        let hello = state.on_text_message(
            2,
            r#"{"op":1,"d":{"heartbeat_interval":20000,"session_id":"s1"}}"#,
            10,
        );
        assert!(hello.contains(&EventApiAction::Emit(SevenTvEvent::UpdatesMissed)));
    }

    #[tokio::test]
    async fn client_receives_updates_and_recovers_after_the_server_drops_it() {
        use tokio::net::{TcpListener, TcpStream};
        use tokio_tungstenite::WebSocketStream;

        async fn accept(listener: &TcpListener, session: &str) -> WebSocketStream<TcpStream> {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            send(
                &mut ws,
                json!({"op": 1, "d": {"heartbeat_interval": 25000, "session_id": session}}),
            )
            .await;
            ws
        }

        async fn send(ws: &mut WebSocketStream<TcpStream>, value: Value) {
            ws.send(Message::Text(value.to_string().into()))
                .await
                .unwrap();
        }

        async fn receive(ws: &mut WebSocketStream<TcpStream>) -> Value {
            loop {
                if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
                    return serde_json::from_str(&text).unwrap();
                }
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut ws = accept(&listener, "s1").await;
            let subscribe = receive(&mut ws).await;
            assert_eq!(subscribe["op"], 35);
            assert_eq!(subscribe["d"]["condition"]["object_id"], "set-1");
            send(
                &mut ws,
                json!({"op": 0, "d": {"type": "emote_set.update", "body": {
                    "id": "set-1",
                    "actor": {"display_name": "Mod"},
                    "pulled": [{"key": "emotes", "index": 0, "old_value": {"id": "e1", "name": "Gone"}}],
                }}}),
            )
            .await;
            send(&mut ws, json!({"op": 4, "d": {"reason": "restart"}})).await;

            let mut ws = accept(&listener, "s2").await;
            assert_eq!(receive(&mut ws).await["op"], 34);
            send(
                &mut ws,
                json!({"op": 5, "d": {"command": "RESUME", "data": {"success": false}}}),
            )
            .await;
            assert_eq!(receive(&mut ws).await["op"], 35);
            ws
        });

        let (client, events) = EventClient::spawn(EventClientOptions {
            url,
            reconnect_min: Duration::from_millis(1),
            ..Default::default()
        });
        client.subscribe_emote_set("set-1");

        let next = || async {
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap()
        };
        let SevenTvEvent::EmoteSetUpdate(update) = next().await else {
            panic!("expected EmoteSetUpdate");
        };
        assert_eq!(update.removed[0].name, "Gone");
        assert_eq!(next().await, SevenTvEvent::UpdatesMissed);
        server.await.unwrap();
        client.shutdown();
    }

    #[test]
    fn state_machine_connects_subscribes_acks_and_refcounts() {
        let mut state = EventApiState::new(EventClientOptions::default());

        let actions = state.subscribe_emote_set("set-1", 0);
        assert!(actions.contains(&EventApiAction::Connect { generation: 1 }));
        assert_eq!(state.desired_count(), 1);

        let dup_actions = state.subscribe_emote_set("set-1", 10);
        assert!(dup_actions.is_empty());

        let opened = state.on_socket_opened(1, 50);
        assert!(matches!(
            opened.as_slice(),
            [EventApiAction::ArmHelloTimeout { generation: 1, .. }]
        ));

        let hello = state.on_text_message(
            1,
            r#"{"op":1,"d":{"heartbeat_interval":25000,"session_id":"s1"}}"#,
            100,
        );
        assert!(state.is_session_ready());
        let sends: Vec<&String> = hello
            .iter()
            .filter_map(|a| match a {
                EventApiAction::Send(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(sends.len(), 1);
        assert!(sends[0].contains(r#""op":35"#));
        assert!(sends[0].contains(r#""object_id":"set-1""#));

        state.on_text_message(
            1,
            r#"{"op":5,"d":{"command":"SUBSCRIBE","data":{"type":"emote_set.*","condition":{"object_id":"set-1"}}}}"#,
            150,
        );

        let first_unsub = state.unsubscribe_emote_set("set-1");
        assert!(first_unsub.is_empty());
        assert_eq!(state.desired_count(), 1);

        let second_unsub = state.unsubscribe_emote_set("set-1");
        assert!(
            second_unsub
                .iter()
                .any(|a| matches!(a, EventApiAction::Send(s) if s.contains(r#""op":36"#)))
        );
        assert!(second_unsub.contains(&EventApiAction::Close {
            code: 1000,
            generation: 1
        }));
        assert_eq!(state.desired_count(), 0);
    }

    #[test]
    fn state_machine_handles_heartbeat_timeout_reconnect_resume_and_4009() {
        let mut state = EventApiState::new(EventClientOptions::default());
        state.subscribe_emote_set("set-1", 0);
        state.on_socket_opened(1, 10);
        state.on_text_message(
            1,
            r#"{"op":1,"d":{"heartbeat_interval":20000,"session_id":"s1"}}"#,
            100,
        );
        state.on_text_message(
            1,
            r#"{"op":5,"d":{"command":"SUBSCRIBE","data":{"type":"emote_set.*","condition":{"object_id":"set-1"}}}}"#,
            150,
        );

        assert!(state.on_heartbeat_tick(35_150).is_empty());
        assert_eq!(
            state.on_heartbeat_tick(35_200),
            vec![EventApiAction::Close {
                code: 1000,
                generation: 1
            }]
        );

        let closed = state.on_socket_closed(1, Some(1006), 0.0);
        assert!(closed.contains(&EventApiAction::ScheduleReconnect {
            delay: Duration::from_millis(1_000),
        }));
        assert_eq!(state.reconnect_attempt(), 1);

        let reconnecting = state.on_reconnect_timer(36_200);
        assert!(reconnecting.contains(&EventApiAction::Connect { generation: 2 }));
        state.on_socket_opened(2, 36_250);

        let hello2 = state.on_text_message(
            2,
            r#"{"op":1,"d":{"heartbeat_interval":20000,"session_id":"s2"}}"#,
            36_300,
        );
        assert!(hello2.iter().any(|a| matches!(a, EventApiAction::Send(s) if s.contains(r#""op":34"#) && s.contains(r#""session_id":"s1""#))));

        let failed_resume = state.on_text_message(
            2,
            r#"{"op":5,"d":{"command":"RESUME","data":{"success":false}}}"#,
            36_350,
        );
        assert!(
            failed_resume
                .iter()
                .any(|a| matches!(a, EventApiAction::Send(s) if s.contains(r#""op":35"#)))
        );

        state.on_stable_connection(2);
        assert_eq!(state.reconnect_attempt(), 0);

        let closed_4009 = state.on_socket_closed(2, Some(4009), 0.0);
        assert!(!state.should_reconnect());
        assert!(
            !closed_4009
                .iter()
                .any(|a| matches!(a, EventApiAction::ScheduleReconnect { .. }))
        );
    }

    #[test]
    fn room_subscription_manager_computes_diffs_cleanly() {
        let mut mgr = SevenTvRoomSubscriptionManager::new(true);
        let binding1 = SevenTvRoomBinding {
            emote_set_id: "set-1".to_string(),
            seventv_user_id: "u1".to_string(),
            twitch_connection_index: 0,
        };

        let d1 = mgr.sync_room("100", Some(&binding1));
        assert_eq!(d1.subscribe_emote_sets, vec!["set-1"]);
        assert_eq!(d1.subscribe_users, vec!["u1"]);
        assert!(!d1.should_disconnect);

        let d_same = mgr.sync_room("100", Some(&binding1));
        assert_eq!(d_same, SevenTvRoomSubscriptionDiff::default());

        let binding2 = SevenTvRoomBinding {
            emote_set_id: "set-2".to_string(),
            seventv_user_id: "u1".to_string(),
            twitch_connection_index: 0,
        };
        let d2 = mgr.sync_room("100", Some(&binding2));
        assert_eq!(d2.unsubscribe_emote_sets, vec!["set-1"]);
        assert_eq!(d2.subscribe_emote_sets, vec!["set-2"]);

        let d_disable = mgr.set_enabled(false, &[("100".to_string(), Some(binding2))]);
        assert!(d_disable.should_disconnect);
        assert_eq!(d_disable.unsubscribe_emote_sets, vec!["set-2"]);
        assert_eq!(mgr.subscribed_room_count(), 0);
    }

    #[test]
    fn state_machine_handles_resume_success_hello_timeout_reconnect_op_and_rate_limit() {
        let mut state = EventApiState::new(EventClientOptions::default());
        state.subscribe_emote_set("set-1", 0);
        state.on_socket_opened(1, 10);

        assert_eq!(
            state.on_hello_timeout(1),
            vec![EventApiAction::Close {
                code: 1000,
                generation: 1
            }]
        );

        state.on_text_message(
            1,
            r#"{"op":1,"d":{"heartbeat_interval":25000,"session_id":"s1"}}"#,
            50,
        );
        state.on_text_message(
            1,
            r#"{"op":5,"d":{"command":"SUBSCRIBE","data":{"type":"emote_set.*","condition":{"object_id":"set-1"}}}}"#,
            60,
        );

        assert_eq!(
            state.on_text_message(1, r#"{"op":4}"#, 100),
            vec![EventApiAction::Close {
                code: 1000,
                generation: 1
            }]
        );
        state.on_socket_closed(1, Some(1000), 0.0);

        let immediate = state.reconnect_if_needed(200);
        assert!(immediate.contains(&EventApiAction::Connect { generation: 2 }));
        state.on_socket_closed(2, Some(1006), 0.0);
        assert!(state.reconnect_if_needed(500).is_empty());

        let allowed = state.reconnect_if_needed(1_300);
        assert!(allowed.contains(&EventApiAction::Connect { generation: 3 }));
        state.on_socket_opened(3, 1_310);

        state.subscribe_user("u1", 1_320);

        let hello3 = state.on_text_message(
            3,
            r#"{"op":1,"d":{"heartbeat_interval":25000,"session_id":"s3"}}"#,
            1_350,
        );
        assert!(
            hello3
                .iter()
                .any(|a| matches!(a, EventApiAction::Send(s) if s.contains(r#""op":34"#)))
        );

        let resume_ok = state.on_text_message(
            3,
            r#"{"op":5,"d":{"command":"RESUME","data":{"success":true}}}"#,
            1_400,
        );
        let sends: Vec<&String> = resume_ok
            .iter()
            .filter_map(|a| match a {
                EventApiAction::Send(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(sends.len(), 1);
        assert!(sends[0].contains(r#""type":"user.*""#));
        assert!(sends[0].contains(r#""object_id":"u1""#));
    }

    #[tokio::test]
    async fn live_update_helpers_apply_set_mutations_and_user_set_switch() {
        use std::future::Future;
        use std::sync::Arc;

        use crate::providers::{
            BoxFuture, HttpResponse, HttpTransport, ProviderError, ThirdPartyEmoteFetchOptions,
        };

        struct StubTransport;
        impl HttpTransport for StubTransport {
            fn get(&self, url: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
                Box::pin(async move {
                    if url.contains("7tv.io/v3/users/twitch/100") {
                        return Ok(HttpResponse {
                            status: 200,
                            body: r#"{"user":{"id":"u7","connections":[{"platform":"YOUTUBE","id":"y"},{"platform":"TWITCH","id":"100"}]},"emote_set":{"id":"set-1","emotes":[]}}"#.to_string(),
                        });
                    }
                    if url.contains("7tv.io/v3/emote-sets/set-2") {
                        return Ok(HttpResponse {
                            status: 200,
                            body: r#"{"id":"set-2","name":"Holiday Set","emotes":[{"id":"e9","name":"SnowPeepo","data":{"host":{"url":"//cdn.7tv.app/emote/e9","files":[{"name":"1x.webp"}]}}}]}"#.to_string(),
                        });
                    }
                    Ok(HttpResponse {
                        status: 404,
                        body: String::new(),
                    })
                })
                    as Pin<Box<dyn Future<Output = Result<HttpResponse, ProviderError>> + Send>>
            }
        }

        let service = ThirdPartyEmoteService::with_transport(Arc::new(StubTransport));
        let options = ThirdPartyEmoteFetchOptions {
            bttv_enabled: false,
            ffz_enabled: false,
            seventv_enabled: true,
            show_unlisted_emotes: true,
        };
        service.load_room("100", &options).await;

        let add_event = SevenTvEmoteSetUpdateEvent {
            emote_set_id: "set-1".to_string(),
            actor_name: "".to_string(),
            added: vec![SevenTvActiveEmote {
                id: "e1".to_string(),
                name: "AddedOne".to_string(),
                data: Some(SevenTvEmoteData {
                    host: Some(SevenTvHost {
                        url: "//cdn.7tv.app/emote/e1".to_string(),
                        files: vec![SevenTvFile {
                            name: "1x.webp".to_string(),
                            format: None,
                            width: None,
                            height: None,
                        }],
                    }),
                    listed: Some(true),
                    ..Default::default()
                }),
            }],
            removed: vec![],
            renamed: vec![],
        };
        let res = apply_emote_set_update(&service, &add_event, true);
        assert_eq!(res.updated_rooms, vec!["100"]);
        assert_eq!(
            res.notices,
            vec![SevenTvLiveUpdateNotice {
                room_id: "100".to_string(),
                text: "Someone added 7TV emote AddedOne".to_string(),
            }]
        );

        let wrong_conn_switch = SevenTvUserEmoteSetChangeEvent {
            user_id: "u7".to_string(),
            actor_name: "Broadcaster".to_string(),
            old_emote_set_id: "set-1".to_string(),
            emote_set_id: "set-2".to_string(),
            connection_index: Some(0),
        };
        let ignored = apply_user_emote_set_change(&service, &wrong_conn_switch, true).await;
        assert!(ignored.updated_rooms.is_empty());

        let right_conn_switch = SevenTvUserEmoteSetChangeEvent {
            user_id: "u7".to_string(),
            actor_name: "Broadcaster".to_string(),
            old_emote_set_id: "set-1".to_string(),
            emote_set_id: "set-2".to_string(),
            connection_index: Some(1),
        };
        let switched = apply_user_emote_set_change(&service, &right_conn_switch, true).await;
        assert_eq!(switched.updated_rooms, vec!["100"]);
        assert_eq!(
            switched.notices,
            vec![SevenTvLiveUpdateNotice {
                room_id: "100".to_string(),
                text: "Broadcaster switched 7TV emote set to Holiday Set".to_string(),
            }]
        );
        assert_eq!(service.room_seventv_emotes("100", true).unwrap().len(), 1);

        let disable = SevenTvUserEmoteSetChangeEvent {
            old_emote_set_id: "set-2".to_string(),
            emote_set_id: String::new(),
            ..right_conn_switch.clone()
        };
        let disabled = apply_user_emote_set_change(&service, &disable, true).await;
        assert_eq!(
            disabled.notices[0].text,
            "Broadcaster disabled the 7TV emote set"
        );
        assert!(service.room_seventv_emotes("100", true).unwrap().is_empty());

        let enable = SevenTvUserEmoteSetChangeEvent {
            old_emote_set_id: String::new(),
            ..right_conn_switch
        };
        let enabled = apply_user_emote_set_change(&service, &enable, true).await;
        assert_eq!(enabled.updated_rooms, vec!["100"]);
        assert_eq!(service.room_ids_for_seventv_emote_set("set-2"), vec!["100"]);
    }

    trait ActiveEmoteExt {
        fn code_or_name(&self) -> &str;
    }
    impl ActiveEmoteExt for SevenTvActiveEmote {
        fn code_or_name(&self) -> &str {
            &self.name
        }
    }
}
