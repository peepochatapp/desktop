mod auth;
mod blocked;
mod cards;
mod eventsub;
mod notices;
mod picker;
pub mod pings;
mod room;
mod roster;
mod secrets;
mod seventv;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Task, WeakEntity};
use indexmap::IndexMap;
use peepochat_config::{AppConfig, ConfigStore, TwitchAccount, TwitchChannel};
use peepochat_config::{
    find_split_containing_channel, is_unread_indicator_enabled_for_channel,
    is_unread_indicator_enabled_for_split,
};
use peepochat_emotes::catalog::{EmoteCatalog, ThirdPartyEmoteSets};
use peepochat_emotes::picker::{EmotePickerPlatform, PickerBuildInput, build_picker_platforms};
use peepochat_emotes::providers::{
    GlobalEmotes, RoomEmotes, ThirdPartyEmoteFetchOptions, ThirdPartyEmoteService,
};
use peepochat_irc::client::{
    Credentials, IrcClient, IrcClientOptions, IrcHandle, IrcTimings, IrcTransportFactory,
    SendError, WebSocketTransport,
};
use peepochat_irc::recent::{
    RECENT_MESSAGES_ERROR_TEXT, RECENT_MESSAGES_UNAVAILABLE_TEXT, RecentMessagesError,
    create_recent_messages_status_message, fetch_recent_messages,
};
use peepochat_irc::send::{
    CHAT_RATE_LIMIT_TOO_FAST_MESSAGE, CHAT_RATE_LIMIT_TOO_MANY_MESSAGE, ChatRateLimitResult,
    ChatRateLimiter, ChatSenderPrivileges, SendBlockKind, classify_send_notice,
    format_slow_mode_hint, is_automod_hold_notice_text, is_persistent_send_block_text,
    is_privileged_channel_sender, is_send_rejection_notice, is_timeout_composer_notice_text,
    slow_mode_remaining_seconds, timeout_composer_notice_id,
};
use peepochat_model::{
    AutomodHeldMessage, AutomodHeldStatus, BlockedUsers, CatalogEmote, ChatEvent, ConnectionRole,
    SystemMessage, TimelineItem, TwitchUser, normalize_login,
};
use peepochat_twitch::badges::{
    BadgeCatalog, fetch_channel_badge_catalog, fetch_global_badge_catalog,
};
use peepochat_twitch::commands::scopes::SCOPE_CHAT_SETTINGS;
use peepochat_twitch::commands::{
    ChatCommandContext, ChatCommandResult, CommandFeedbackLevel, execute_chat_command,
};
use peepochat_twitch::eventsub::{DesiredSubscription, EventSubHandle};
use peepochat_twitch::helix::{ChannelInformation, ChatSettingsUpdate, HelixClient, TwitchEmote};
use peepochat_twitch::moderation::permissions::{
    AccountContext, actor_can_moderate, has_moderation_scope,
};
use peepochat_twitch::rcw::{
    ResolvedMemberBadge, build_member_badge_catalog, build_member_badge_index,
    fetch_member_assignments, fetch_member_badge_definitions,
};

pub use auth::{AuthState, fetch_login_user};
pub(crate) use cards::FollowKey;
pub use notices::{ComposerNotice, ComposerNoticeKind, PendingSend, SendBlock};
pub use room::{Room, RoomEvent, RoomStatus};
pub use roster::SavedAccount;
pub(crate) use secrets::write_private_atomic;

use auth::revoke_account_tokens;
use roster::{AccountRoster, AccountRosterStore, AccountRosterWriter, StoredAccount};
use secrets::{SecretStore, default_keychain, remove_legacy_credentials};

use crate::runtime;

const SCOPE_MANAGE_AUTOMOD: &str = "moderator:manage:automod";
const SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const LIVE_POLL_INTERVAL: Duration = Duration::from_secs(60);
const EVENT_BATCH_LIMIT: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Alert(crate::alerts::Alert),
    ConfigChanged,
    AuthChanged,
    Notice { level: NoticeLevel, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Success,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModerationAction {
    Ban,
    Timeout(u64),
    Pardon,
}

pub enum SendOutcome {
    Sent { sent_text: String, is_action: bool },
    Done,
    OpenUserCard(peepochat_twitch::user_card::UserCardTarget),
    Hint { message: String },
    Feedback { level: NoticeLevel, message: String },
}

#[derive(Default)]
struct RoomAssets {
    third_party: Option<Arc<RoomEmotes>>,
    channel_badges: Option<BadgeCatalog>,
    twitch_channel_emotes: Vec<TwitchEmote>,
    twitch_user_emotes: Vec<TwitchEmote>,
    loading_room_id: Option<String>,
}

pub(super) struct ConfigWriter {
    store: ConfigStore,
    pending: parking_lot::Mutex<Option<AppConfig>>,
    write_lock: parking_lot::Mutex<()>,
}

impl ConfigWriter {
    fn new(store: ConfigStore) -> Self {
        Self {
            store,
            pending: parking_lot::Mutex::new(None),
            write_lock: parking_lot::Mutex::new(()),
        }
    }

    fn stage(&self, config: AppConfig) {
        *self.pending.lock() = Some(config);
    }

    fn flush(&self) -> std::io::Result<()> {
        let _guard = self.write_lock.lock();
        let Some(config) = self.pending.lock().take() else {
            return Ok(());
        };
        save_stripped_config(&self.store, &config)
    }

    pub(super) fn strip_token_on_disk(&self, fallback: &AppConfig) -> std::io::Result<()> {
        let _guard = self.write_lock.lock();
        let config = self
            .pending
            .lock()
            .take()
            .unwrap_or_else(|| fallback.clone());
        save_stripped_config(&self.store, &config)?;
        let _ = std::fs::remove_file(self.store.backup_path());
        Ok(())
    }
}

fn save_stripped_config(store: &ConfigStore, config: &AppConfig) -> std::io::Result<()> {
    let mut stripped = config.clone();
    if let Some(account) = stripped.twitch.account.as_mut() {
        account.access_token.clear();
    }
    store.save(&stripped)
}

struct SessionFlush {
    pings: futures::channel::oneshot::Receiver<()>,
    config: Option<Arc<ConfigWriter>>,
    roster: Arc<AccountRosterWriter>,
    secrets: Arc<SecretStore>,
}

impl SessionFlush {
    async fn run(self) {
        if let Some(writer) = self.config
            && let Err(error) = writer.flush()
        {
            tracing::error!(%error, "failed to save config on quit");
        }
        if let Err(error) = self.roster.flush() {
            tracing::error!(%error, "failed to save account roster on quit");
        }
        self.secrets.flush().await;
        let _ = self.pings.await;
    }
}

fn channel_from_user(user: &TwitchUser) -> TwitchChannel {
    peepochat_config::create_twitch_channel(
        &user.login,
        Some(user.display_name.clone()).filter(|name| !name.is_empty()),
        Some(user.profile_image_url.clone()).filter(|url| !url.is_empty()),
    )
}

fn apply_channel_profile(channel: &mut TwitchChannel, user: &TwitchUser) {
    if !user.display_name.is_empty() {
        channel.display_name = Some(user.display_name.clone());
    }
    if !user.profile_image_url.is_empty() {
        channel.profile_image_url = Some(user.profile_image_url.clone());
    }
}

pub struct Session {
    pub pings: pings::Center,
    dir: std::path::PathBuf,
    writer: Arc<ConfigWriter>,
    roster: AccountRoster,
    roster_writer: Arc<AccountRosterWriter>,
    secrets: Arc<SecretStore>,
    #[cfg(test)]
    offline_mode: bool,
    config: AppConfig,
    save_task: Option<Task<()>>,
    save_generation: u64,
    _read_task: Task<()>,
    rooms: IndexMap<String, Entity<Room>>,
    watched_channels: IndexMap<String, TwitchChannel>,
    room_assets: HashMap<String, RoomAssets>,
    read: IrcHandle,
    send: Option<IrcHandle>,
    send_generation: u64,
    auth_generation: u64,
    helix: Option<HelixClient>,
    auth: AuthState,
    emote_service: ThirdPartyEmoteService,
    global_emotes: Option<Arc<GlobalEmotes>>,
    empty_badges: Arc<BadgeCatalog>,
    global_badges: Arc<BadgeCatalog>,
    user_emotes: Vec<TwitchEmote>,
    user_emote_catalog: Vec<Arc<CatalogEmote>>,
    global_twitch_emotes: Vec<TwitchEmote>,
    global_twitch_catalog: Vec<Arc<CatalogEmote>>,
    broadcaster_profiles: HashMap<String, TwitchUser>,
    resolved_profile_ids: HashSet<String>,
    inflight_profile_ids: HashSet<String>,
    member_badges: Arc<HashMap<String, ResolvedMemberBadge>>,
    rate_limiter: ChatRateLimiter,
    read_connected: bool,
    send_connected: bool,
    _poll_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    token_request: Option<Task<()>>,
    token_check: Option<Task<()>>,
    auth_watch_task: Option<Task<()>>,
    user_cache: HashMap<String, Arc<TwitchUser>>,
    card_cache: Option<cards::CardCache>,
    visible_rooms: HashSet<String>,
    last_sent_at: HashMap<String, chrono::DateTime<Utc>>,
    send_block_tasks: HashMap<String, Task<()>>,
    eventsub: Option<EventSubHandle>,
    eventsub_generation: u64,
    eventsub_desired: Option<Vec<DesiredSubscription>>,
    seventv_live: seventv::SevenTvLive,
    blocked_users: Arc<BlockedUsers>,
    blocked_users_load: Option<Task<()>>,
}

impl EventEmitter<SessionEvent> for Session {}

impl Session {
    pub fn init(cx: &mut App) -> Entity<Session> {
        Self::init_in(runtime::config_dir(), cx)
    }

    pub fn init_in(dir: std::path::PathBuf, cx: &mut App) -> Entity<Session> {
        let store = ConfigStore::new(dir.clone());
        let roster_store = AccountRosterStore::new(dir.clone());
        let config = store.load();
        let mut roster = roster_store.load();
        let mut roster_needs_save = false;
        if let Some(account) = config.twitch.account.as_ref()
            && !account.id.trim().is_empty()
            && !account.login.trim().is_empty()
        {
            if !roster.contains(&account.id) {
                roster.upsert(StoredAccount::from_twitch_account(account, false));
                roster_needs_save = true;
            } else if !roster_store.exists() {
                roster_needs_save = true;
            }
        }
        let writer = Arc::new(ConfigWriter::new(store));
        let roster_writer = Arc::new(AccountRosterWriter::new(roster_store));
        let secrets = Arc::new(SecretStore::new(default_keychain(), dir.clone()));
        let session = cx.new(|cx| {
            Session::new(
                dir,
                writer,
                roster,
                roster_writer,
                secrets,
                config,
                IrcTimings::default(),
                WebSocketTransport,
                #[cfg(test)]
                false,
                cx,
            )
        });
        session.update(cx, |session, cx| session.start(roster_needs_save, cx));
        cx.on_app_quit({
            let session = session.clone();
            move |cx| {
                session
                    .update(cx, |session, _| session.prepare_flush())
                    .run()
            }
        })
        .detach();
        session
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        dir: std::path::PathBuf,
        writer: Arc<ConfigWriter>,
        roster: AccountRoster,
        roster_writer: Arc<AccountRosterWriter>,
        secrets: Arc<SecretStore>,
        config: AppConfig,
        timings: IrcTimings,
        transport: impl IrcTransportFactory,
        #[cfg(test)] offline_mode: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (read, events) = {
            let _guard = runtime::handle().enter();
            IrcClient::spawn_with_transport(
                IrcClientOptions {
                    role: ConnectionRole::Read,
                    credentials: None,
                },
                timings,
                transport,
            )
        };
        let read_task = cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while batch.len() < EVENT_BATCH_LIMIT {
                    match events.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                if this
                    .update(cx, |session, cx| session.handle_read_events(batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let auth = if config.twitch.account.is_some() {
            AuthState::Validating
        } else {
            AuthState::LoggedOut
        };
        Self {
            pings: pings::Center::new(dir.clone(), &config, cx),
            dir,
            writer,
            roster,
            roster_writer,
            secrets,
            #[cfg(test)]
            offline_mode,
            config,
            save_task: None,
            save_generation: 0,
            rooms: IndexMap::new(),
            watched_channels: IndexMap::new(),
            room_assets: HashMap::new(),
            read,
            send: None,
            send_generation: 0,
            auth_generation: 0,
            helix: None,
            auth,
            emote_service: ThirdPartyEmoteService::with_client(runtime::http()),
            global_emotes: None,
            empty_badges: Arc::new(BadgeCatalog::default()),
            global_badges: Arc::new(BadgeCatalog::default()),
            user_emotes: Vec::new(),
            user_emote_catalog: Vec::new(),
            global_twitch_emotes: Vec::new(),
            global_twitch_catalog: Vec::new(),
            broadcaster_profiles: HashMap::new(),
            resolved_profile_ids: HashSet::new(),
            inflight_profile_ids: HashSet::new(),
            member_badges: Arc::new(HashMap::new()),
            rate_limiter: ChatRateLimiter::new(),
            read_connected: false,
            send_connected: false,
            _read_task: read_task,
            _poll_task: None,
            refresh_task: None,
            token_request: None,
            token_check: None,
            auth_watch_task: None,
            user_cache: HashMap::new(),
            card_cache: None,
            visible_rooms: HashSet::new(),
            last_sent_at: HashMap::new(),
            send_block_tasks: HashMap::new(),
            eventsub: None,
            eventsub_generation: 0,
            eventsub_desired: None,
            seventv_live: seventv::SevenTvLive::default(),
            blocked_users: Arc::new(BlockedUsers::new()),
            blocked_users_load: None,
        }
    }

    #[cfg(test)]
    fn offline_timings() -> IrcTimings {
        const NEVER: Duration = Duration::from_secs(24 * 60 * 60);
        IrcTimings {
            handshake_timeout: NEVER,
            heartbeat_interval: NEVER,
            heartbeat_pong_timeout: NEVER,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn offline(
        dir: std::path::PathBuf,
        config: AppConfig,
        cx: &mut App,
    ) -> Entity<Self> {
        use peepochat_irc::client::{BoxFuture, ConnectResult, WsSink, WsStream};

        struct Offline;
        impl IrcTransportFactory for Offline {
            type Sink = WsSink;
            type Stream = WsStream;

            fn connect(&self, _: String) -> BoxFuture<'_, ConnectResult<WsSink, WsStream>> {
                Box::pin(std::future::pending())
            }
        }

        cx.new(|cx| {
            let writer = Arc::new(ConfigWriter::new(ConfigStore::new(dir.clone())));
            let roster_store = AccountRosterStore::new(dir.clone());
            let mut roster = roster_store.load();
            if let Some(account) = config.twitch.account.as_ref()
                && !account.id.trim().is_empty()
                && !account.login.trim().is_empty()
                && !roster.contains(&account.id)
            {
                roster.upsert(StoredAccount::from_twitch_account(account, false));
            }
            let roster_writer = Arc::new(AccountRosterWriter::new(roster_store));
            let secrets = Arc::new(SecretStore::new(default_keychain(), dir.clone()));
            let mut session = Self::new(
                dir,
                writer,
                roster,
                roster_writer,
                secrets,
                config,
                Self::offline_timings(),
                Offline,
                true,
                cx,
            );
            for channel in &session.config.twitch.channels {
                let login = channel.login.clone();
                session
                    .rooms
                    .insert(login.clone(), cx.new(|_| Room::new(login, 100)));
            }
            session
        })
    }

    #[cfg(test)]
    pub(crate) fn mock_connection(
        &mut self,
        cx: &mut Context<Self>,
    ) -> async_channel::Receiver<String> {
        use futures::StreamExt;
        use futures::stream::BoxStream;
        use peepochat_irc::client::{BoxFuture, ConnectResult, IrcSink, TransportIncoming};

        struct Sink(async_channel::Sender<String>);
        impl IrcSink for Sink {
            fn send_line(&mut self, line: String) -> BoxFuture<'_, Result<(), String>> {
                if line.contains("PRIVMSG") {
                    let _ = self.0.try_send(line);
                }
                Box::pin(std::future::ready(Ok(())))
            }

            fn close(&mut self, _: Option<String>) -> BoxFuture<'_, ()> {
                Box::pin(std::future::ready(()))
            }
        }

        struct Transport(async_channel::Sender<String>);
        impl IrcTransportFactory for Transport {
            type Sink = Sink;
            type Stream = BoxStream<'static, TransportIncoming>;

            fn connect(&self, _: String) -> BoxFuture<'_, ConnectResult<Sink, Self::Stream>> {
                let welcome = TransportIncoming::Text(":tmi.twitch.tv 001 me :Welcome".into());
                let stream = futures::stream::iter([welcome])
                    .chain(futures::stream::pending())
                    .boxed();
                let sink = Sink(self.0.clone());
                Box::pin(std::future::ready(Ok((sink, stream))))
            }
        }

        let (lines, sent) = async_channel::unbounded();
        let (send, events) = {
            let _guard = runtime::handle().enter();
            IrcClient::spawn_with_transport(
                IrcClientOptions {
                    role: ConnectionRole::Send,
                    credentials: Some(Credentials {
                        login: "me".into(),
                        access_token: "token".into(),
                    }),
                },
                Self::offline_timings(),
                Transport(lines),
            )
        };
        assert!(matches!(events.recv_blocking(), Ok(ChatEvent::Connected)));
        cx.on_release(move |_, _| drop(events)).detach();
        self.send = Some(send);
        self.send_connected = true;
        self.auth = AuthState::Active;
        cx.notify();
        sent
    }

    #[cfg(test)]
    pub(crate) fn mock_broadcaster(&mut self, login: &str, cx: &mut Context<Self>) {
        let room = self.room(login).expect("fixture room");
        let id = room.update(cx, |room, cx| {
            cx.notify();
            room.room_id.get_or_insert_with(|| "1".into()).clone()
        });
        let account = TwitchAccount {
            id,
            login: login.into(),
            display_name: login.into(),
            profile_image_url: String::new(),
            banner_image_url: String::new(),
            client_id: String::new(),
            access_token: String::new(),
            access_token_expires_at: None,
            scopes: vec![
                peepochat_twitch::commands::scopes::SCOPE_BANNED_USERS.into(),
                peepochat_twitch::commands::scopes::SCOPE_CHAT_MESSAGES.into(),
            ],
        };
        self.roster
            .upsert(StoredAccount::from_twitch_account(&account, false));
        self.config.twitch.account = Some(account);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn mock_saved_accounts(&mut self, logins: &[&str], cx: &mut Context<Self>) {
        for (index, login) in logins.iter().enumerate() {
            let account = TwitchAccount {
                id: format!("mock-{index}"),
                login: (*login).into(),
                display_name: (*login).into(),
                profile_image_url: String::new(),
                banner_image_url: String::new(),
                client_id: String::new(),
                access_token: String::new(),
                access_token_expires_at: None,
                scopes: Vec::new(),
            };
            self.roster
                .upsert(StoredAccount::from_twitch_account(&account, index == 2));
            if index == 0 {
                self.config.twitch.account = Some(account);
            }
        }
        cx.notify();
    }

    fn start(&mut self, roster_needs_save: bool, cx: &mut Context<Self>) {
        self.card_cache = Some(cards::CardCache::default());
        self.sync_rooms(true, cx);
        self.load_global_emotes(cx);
        self.load_member_badges(cx);
        self.bootstrap_auth(roster_needs_save, cx);
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn auth(&self) -> &AuthState {
        &self.auth
    }

    pub fn account(&self) -> Option<&TwitchAccount> {
        self.config.twitch.account.as_ref()
    }

    pub fn account_label(&self) -> Option<&str> {
        self.account().map(|account| {
            if account.display_name.is_empty() {
                account.login.as_str()
            } else {
                account.display_name.as_str()
            }
        })
    }

    pub fn self_login(&self) -> Option<&str> {
        self.account().map(|account| account.login.as_str())
    }

    pub fn account_context(&self) -> Option<AccountContext> {
        self.account().map(|account| AccountContext {
            id: account.id.clone(),
            login: account.login.clone(),
            scopes: account.scopes.clone(),
        })
    }

    pub fn can_manage_chat_modes(&self, login: &str, cx: &App) -> bool {
        let Some(room) = self.rooms.get(login).map(|room| room.read(cx)) else {
            return false;
        };
        actor_can_moderate(
            self.account_context().as_ref(),
            room.room_id.as_deref(),
            room.self_state.as_ref(),
            Some(login),
        )
    }

    pub fn can_send(&self) -> bool {
        self.send.is_some() && self.send_connected && matches!(self.auth, AuthState::Active)
    }

    pub fn room(&self, login: &str) -> Option<Entity<Room>> {
        self.rooms.get(login).cloned()
    }

    pub fn saved_channel(&self, login: &str) -> Option<&TwitchChannel> {
        self.config
            .twitch
            .channels
            .iter()
            .find(|channel| channel.login == login)
    }

    pub fn channel(&self, login: &str) -> Option<&TwitchChannel> {
        self.saved_channel(login)
            .or_else(|| self.watched_channels.get(login))
    }

    pub fn channels(&self) -> impl Iterator<Item = &TwitchChannel> {
        self.config.twitch.channels.iter().chain(
            self.watched_channels
                .values()
                .filter(|channel| self.saved_channel(&channel.login).is_none()),
        )
    }

    fn channel_logins(&self) -> Vec<String> {
        self.channels()
            .map(|channel| channel.login.clone())
            .collect()
    }

    pub fn set_watched_channels(&mut self, logins: &[String], cx: &mut Context<Self>) {
        if self.watched_channels.keys().eq(logins) {
            return;
        }
        let previous = self.channel_logins();
        self.watched_channels = logins
            .iter()
            .map(|login| {
                let channel = self
                    .channel(login)
                    .cloned()
                    .or_else(|| {
                        self.user_cache
                            .get(login)
                            .map(|user| channel_from_user(user))
                    })
                    .unwrap_or_else(|| peepochat_config::create_twitch_channel(login, None, None));
                (login.clone(), channel)
            })
            .collect();
        if self.channel_logins() != previous {
            self.sync_rooms(false, cx);
        }
        cx.notify();
    }

    pub fn release_watched_channel(&mut self, login: &str, cx: &mut Context<Self>) {
        let remaining: Vec<String> = self
            .watched_channels
            .keys()
            .filter(|watched| *watched != login)
            .cloned()
            .collect();
        self.set_watched_channels(&remaining, cx);
    }

    pub fn member_badges(&self) -> Arc<HashMap<String, ResolvedMemberBadge>> {
        self.member_badges.clone()
    }

    pub fn update_config(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&AppConfig) -> AppConfig,
    ) {
        let next = peepochat_config::normalize_config(update(&self.config));
        if next == self.config {
            return;
        }
        let previous = std::mem::replace(&mut self.config, next);
        self.after_config_change(&previous, cx);
        self.schedule_save(cx);
        cx.emit(SessionEvent::ConfigChanged);
        cx.notify();
    }

    pub fn replace_config(&mut self, config: AppConfig, cx: &mut Context<Self>) {
        self.update_config(cx, |_| config);
    }

    pub fn restore_config(&mut self, mut restored: AppConfig, cx: &mut Context<Self>) {
        restored.twitch.account = self.config.twitch.account.clone();
        self.replace_config(restored, cx);
    }

    pub fn delete_all_data(&mut self, cx: &mut Context<Self>) {
        let mut client_ids: HashMap<String, String> = HashMap::new();
        let mut ids: Vec<String> = Vec::new();
        for account in &self.roster.accounts {
            if !client_ids.contains_key(&account.id) {
                ids.push(account.id.clone());
                client_ids.insert(account.id.clone(), account.client_id.clone());
            }
        }
        let active_in_memory = self.account().cloned();
        if let Some(account) = active_in_memory.as_ref()
            && !client_ids.contains_key(&account.id)
        {
            ids.push(account.id.clone());
            client_ids.insert(account.id.clone(), account.client_id.clone());
        }
        let fallback_client_id = runtime::twitch_client_id();

        self.deactivate_active_account(cx);
        self.auth = AuthState::LoggedOut;
        self.roster.accounts.clear();
        self.clear_roster(cx);
        let legacy_dir = self.dir.clone();
        cx.background_executor()
            .spawn(async move { remove_legacy_credentials(&legacy_dir) })
            .detach();
        let taken_rx = self.secrets.take_all_and_clear_queued(ids);
        #[cfg(test)]
        let offline = self.offline_mode;
        #[cfg(not(test))]
        let offline = false;
        if !offline {
            runtime::spawn(async move {
                let mut taken: HashMap<String, secrets::AccountSecrets> =
                    taken_rx.await.unwrap_or_default().into_iter().collect();
                for (id, client_id) in client_ids {
                    let stored = taken.remove(&id);
                    let in_memory = active_in_memory
                        .as_ref()
                        .filter(|account| account.id == id)
                        .map(|account| account.access_token.as_str());
                    let effective_client_id = if client_id.trim().is_empty() {
                        fallback_client_id.as_str()
                    } else {
                        client_id.as_str()
                    };
                    revoke_account_tokens(effective_client_id, stored.as_ref(), in_memory).await;
                }
                for (_, stored) in taken {
                    revoke_account_tokens(&fallback_client_id, Some(&stored), None).await;
                }
            });
        }
        self.user_cache.clear();
        if let Some(cache) = self.card_cache.as_mut() {
            *cache = cards::CardCache::default();
        }
        self.broadcaster_profiles.clear();
        self.resolved_profile_ids.clear();
        self.inflight_profile_ids.clear();
        self.pings.edit(pings::Action::Reset);
        self.replace_config(AppConfig::default(), cx);
        cx.emit(SessionEvent::AuthChanged);
        cx.notify();
    }

    fn after_config_change(&mut self, previous: &AppConfig, cx: &mut Context<Self>) {
        self.pings.configure(previous, &self.config);
        let channels_changed = previous
            .twitch
            .channels
            .iter()
            .map(|channel| &channel.login)
            .ne(self
                .config
                .twitch
                .channels
                .iter()
                .map(|channel| &channel.login));
        if channels_changed {
            self.sync_rooms(false, cx);
        }
        let profile_changed_logins: Vec<String> = self
            .config
            .twitch
            .channels
            .iter()
            .filter(|channel| {
                previous
                    .twitch
                    .channels
                    .iter()
                    .find(|prev| prev.login == channel.login)
                    .is_some_and(|prev| {
                        prev.display_name != channel.display_name
                            || prev.profile_image_url != channel.profile_image_url
                    })
            })
            .map(|channel| channel.login.clone())
            .collect();
        for login in profile_changed_logins {
            self.bump_room_picker_revision(&login, cx);
        }
        if previous.chat.max_live_messages_per_channel
            != self.config.chat.max_live_messages_per_channel
        {
            let limit = self.config.chat.max_live_messages_per_channel as usize;
            for room in self.rooms.values() {
                room.update(cx, |room, cx| {
                    room.timeline.set_limit(limit);
                    cx.notify();
                });
            }
        }
        if previous.chat.show_suspicious_activity != self.config.chat.show_suspicious_activity {
            self.sync_eventsub(cx);
        }
        if previous.chat.emotes != self.config.chat.emotes {
            self.emote_service.clear_all_cache();
            self.global_emotes = None;
            self.load_global_emotes(cx);
            let logins: Vec<String> = self.rooms.keys().cloned().collect();
            for login in logins {
                if let Some(assets) = self.room_assets.get_mut(&login) {
                    assets.third_party = None;
                    assets.loading_room_id = None;
                }
                self.load_room_assets(&login, cx);
            }
            self.sync_seventv_live(cx);
        }
        if previous.chat.badges != self.config.chat.badges {
            let logins: Vec<String> = self.rooms.keys().cloned().collect();
            for login in logins {
                self.rebuild_room_badges(&login, cx);
            }
        }
        if previous.twitch.account.as_ref().map(|account| &account.id)
            != self
                .config
                .twitch
                .account
                .as_ref()
                .map(|account| &account.id)
        {
            cx.emit(SessionEvent::AuthChanged);
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_generation = self.save_generation.wrapping_add(1);
        let generation = self.save_generation;
        self.save_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                cx.background_executor().timer(SAVE_DEBOUNCE).await;
                let Ok(writer) = this.update(cx, |session, _| session.stage_save()) else {
                    return;
                };
                let result = cx
                    .background_executor()
                    .spawn(async move { writer.flush() })
                    .await;
                match result {
                    Ok(()) => {
                        let _ = this.update(cx, |session, _| {
                            if session.save_generation == generation {
                                session.save_task = None;
                            }
                        });
                    }
                    Err(error) => tracing::error!(%error, "failed to save config"),
                }
            },
        ));
    }

    fn stage_save(&self) -> Arc<ConfigWriter> {
        self.writer.stage(self.config.clone());
        self.writer.clone()
    }

    fn prepare_flush(&mut self) -> SessionFlush {
        let config = self.save_task.take().map(|task| {
            drop(task);
            self.stage_save()
        });
        SessionFlush {
            pings: self.pings.quit(),
            config,
            roster: self.roster_writer.clone(),
            secrets: self.secrets.clone(),
        }
    }

    pub(super) fn save_roster(&self, cx: &mut Context<Self>) {
        self.roster_writer.stage_save(self.roster.clone());
        let writer = self.roster_writer.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = writer.flush() {
                    tracing::error!(%error, "failed to save account roster");
                }
            })
            .detach();
    }

    fn clear_roster(&self, cx: &mut Context<Self>) {
        self.roster_writer.stage_clear();
        let writer = self.roster_writer.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = writer.flush() {
                    tracing::error!(%error, "failed to clear account roster");
                }
            })
            .detach();
    }

    pub fn notice(&self, level: NoticeLevel, message: impl Into<String>, cx: &mut Context<Self>) {
        self.emit_notice(level, message, cx);
    }

    fn emit_notice(&self, level: NoticeLevel, message: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(SessionEvent::Notice {
            level,
            message: message.into(),
        });
    }

    fn sync_rooms(&mut self, startup: bool, cx: &mut Context<Self>) {
        let desired = self.channel_logins();
        let desired_set: HashSet<&String> = desired.iter().collect();
        let departed_room_ids: Vec<String> = self
            .rooms
            .iter()
            .filter(|(login, _)| !desired_set.contains(login))
            .filter_map(|(_, room)| room.read(cx).room_id.clone())
            .collect();
        self.rooms.retain(|login, _| desired_set.contains(login));
        for room_id in &departed_room_ids {
            self.release_room_emotes(room_id, cx);
        }
        self.room_assets
            .retain(|login, _| desired_set.contains(login));
        self.last_sent_at
            .retain(|login, _| desired_set.contains(login));
        self.send_block_tasks
            .retain(|login, _| desired_set.contains(login));
        let limit = self.config.chat.max_live_messages_per_channel as usize;
        let mut added = Vec::new();
        for login in &desired {
            if !self.rooms.contains_key(login) {
                let room = cx.new(|_| Room::new(login.clone(), limit));
                let room_login = login.clone();
                cx.subscribe(&room, move |session, _, event: &RoomEvent, cx| {
                    session.handle_room_event(&room_login, event, cx);
                })
                .detach();
                self.rooms.insert(login.clone(), room);
                self.room_assets
                    .insert(login.clone(), RoomAssets::default());
                added.push(login.clone());
            }
        }
        self.rooms
            .sort_by_cached_key(|login, _| desired.iter().position(|entry| entry == login));
        self.read.set_channels(desired.clone());
        if let Some(send) = &self.send
            && !added.is_empty()
        {
            send.probe_send_status(added.clone());
        }
        for login in &added {
            self.rebuild_room_catalog(login, cx);
            self.rebuild_room_badges(login, cx);
            self.request_recent_messages(login, startup, cx);
        }
        self.poll_added_rooms(added, cx);
        self.sync_eventsub(cx);
        self.sync_seventv_live(cx);
    }

    fn release_room_emotes(&self, room_id: &str, cx: &App) {
        let in_use = self
            .rooms
            .values()
            .any(|room| room.read(cx).room_id.as_deref() == Some(room_id));
        if !in_use {
            self.emote_service.clear_room_cache(room_id);
        }
    }

    fn handle_room_event(&mut self, login: &str, event: &RoomEvent, cx: &mut Context<Self>) {
        match event {
            RoomEvent::RoomIdResolved => {
                self.load_room_assets(login, cx);
                self.sync_eventsub(cx);
            }
            RoomEvent::ComposerChanged => self.sync_eventsub(cx),
            RoomEvent::SendRejected { .. } => {}
        }
    }

    pub(crate) fn handle_read_events(&mut self, events: Vec<ChatEvent>, cx: &mut Context<Self>) {
        let self_login = self.self_login().map(str::to_owned);
        for event in events {
            match event {
                ChatEvent::Connected => {
                    self.read_connected = true;
                    cx.notify();
                }
                ChatEvent::ConnectionLost { .. } | ChatEvent::Disconnected { .. } => {
                    self.read_connected = false;
                    for room in self.rooms.values() {
                        room.update(cx, |room, cx| room.handle_disconnect(cx));
                    }
                    cx.notify();
                }
                ChatEvent::ChannelJoined { channel } => {
                    let login = normalize_login(&channel);
                    if let Some(room) = self.rooms.get(&login).cloned() {
                        let anchor = room.update(cx, |room, cx| {
                            room.set_status(RoomStatus::Joined, cx);
                            room.disconnect_anchor.take()
                        });
                        if anchor.is_some() {
                            self.merge_reconnect_gap(&login, anchor, cx);
                        }
                    }
                }
                ChatEvent::ChannelJoinFailed { channel } => {
                    if let Some(room) = self.rooms.get(&normalize_login(&channel)) {
                        room.update(cx, |room, cx| room.set_status(RoomStatus::Failed, cx));
                    }
                }
                ChatEvent::ChannelParted { channel } => {
                    if let Some(room) = self.rooms.get(&normalize_login(&channel)) {
                        room.update(cx, |room, cx| room.set_status(RoomStatus::Connecting, cx));
                    }
                }
                ChatEvent::RoomState(update) => {
                    if let Some(room) = self.rooms.get(&normalize_login(&update.channel)) {
                        room.update(cx, |room, cx| room.apply_room_state(&update, cx));
                    }
                }
                ChatEvent::Message(message) => {
                    let login = normalize_login(&message.channel);
                    if let Some(room) = self.rooms.get(&login) {
                        let message = Arc::from(message);
                        let added = room.update(cx, |room, cx| {
                            room.push_message(Arc::clone(&message), self_login.as_deref(), cx)
                        });
                        if !added
                            || self
                                .hidden_users()
                                .is_some_and(|users| users.matches_message(&message))
                        {
                            continue;
                        }
                        self.incoming_ping(&login, &message, cx);
                        if !self.visible_rooms.contains(&login)
                            && (is_unread_indicator_enabled_for_channel(&self.config, &login)
                                || find_split_containing_channel(
                                    &self.config.layout.splits,
                                    &login,
                                )
                                .is_some_and(|split| {
                                    is_unread_indicator_enabled_for_split(&self.config, &split.id)
                                }))
                        {
                            room.update(cx, |room, cx| room.set_unread(true, cx));
                        }
                    }
                }
                ChatEvent::ClearMessage(event) => {
                    if let Some(room) = self.rooms.get(&normalize_login(&event.channel)) {
                        let config = &self.config;
                        room.update(cx, |room, cx| room.apply_clear_message(&event, config, cx));
                    }
                }
                ChatEvent::ClearChat(event) => {
                    if let Some(room) = self.rooms.get(&normalize_login(&event.channel)) {
                        let config = &self.config;
                        room.update(cx, |room, cx| room.apply_clear_chat(&event, config, cx));
                    }
                }
                ChatEvent::System(message) => {
                    let target = message.channel.as_deref().map(normalize_login);
                    if let Some(room) = target.and_then(|login| self.rooms.get(&login)) {
                        room.update(cx, |room, cx| room.push_system(*message, cx));
                    }
                }
                ChatEvent::SelfState(_) | ChatEvent::AuthFailure | ChatEvent::Error { .. } => {}
            }
        }
    }

    fn handle_send_events(
        &mut self,
        generation: u64,
        events: Vec<ChatEvent>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.send_generation {
            return;
        }
        for event in events {
            match event {
                ChatEvent::Connected => {
                    self.send_connected = true;
                    let channels: Vec<String> = self.rooms.keys().cloned().collect();
                    if let Some(send) = &self.send {
                        send.probe_send_status(channels);
                    }
                    cx.notify();
                }
                ChatEvent::ConnectionLost { .. } | ChatEvent::Disconnected { .. } => {
                    self.send_connected = false;
                    cx.notify();
                }
                ChatEvent::SelfState(state) => {
                    if let Some(room) = self.rooms.get(&normalize_login(&state.channel)) {
                        room.update(cx, |room, cx| room.apply_self_state(state, cx));
                    }
                }
                ChatEvent::System(message) => self.handle_send_notice(*message, cx),
                ChatEvent::AuthFailure => {
                    self.send_connected = false;
                    self.refresh_access_token(cx);
                }
                _ => {}
            }
        }
    }

    fn handle_send_notice(&mut self, message: SystemMessage, cx: &mut Context<Self>) {
        let Some(login) = message.channel.as_deref().map(normalize_login) else {
            return;
        };
        let Some(room) = self.rooms.get(&login).cloned() else {
            return;
        };
        let now = Utc::now();
        let instant = Instant::now();
        if let Some(block) = classify_send_notice(&message, now) {
            let block = SendBlock::from(block);
            let is_timeout = block.kind == SendBlockKind::Timeout;
            let notice = block.message.clone();
            self.set_send_block(&login, block, cx);
            let has_recent_pending = room
                .read(cx)
                .pending_send
                .as_ref()
                .is_some_and(|pending| pending.is_recent(instant));
            if is_timeout
                && !has_recent_pending
                && let Some(id) = timeout_composer_notice_id(&login)
            {
                room.update(cx, |room, cx| {
                    room.push_composer_notice(
                        ComposerNotice::new(id, notice).kind(ComposerNoticeKind::Timeout),
                        cx,
                    )
                });
            }
        }
        if !is_send_rejection_notice(&message) {
            room.update(cx, |room, cx| room.push_system(message, cx));
            return;
        }
        let pending = room.update(cx, |room, _| room.take_recent_pending_send(instant));
        if pending.is_some() {
            self.forget_last_send(&login, now);
        }
        let text = message.text;
        room.update(cx, |room, cx| {
            let had_pending = pending.is_some();
            if let Some(pending) = pending {
                room.reject_pending_send(pending, cx);
            }
            if is_timeout_composer_notice_text(&text) {
                if had_pending {
                    room.push_local_composer_notice(
                        "rejected-timeout",
                        text,
                        ComposerNoticeKind::Timeout,
                        cx,
                    );
                }
                return;
            }
            if is_persistent_send_block_text(&text) {
                return;
            }
            if is_automod_hold_notice_text(&text) {
                let id = room.composer_notices.next_local_id("rejected-automod");
                room.push_composer_notice_unless_kind_present(
                    ComposerNotice::new(id, text).kind(ComposerNoticeKind::AutomodHold),
                    cx,
                );
                return;
            }
            room.push_local_composer_notice("rejected", text, ComposerNoticeKind::General, cx);
        });
    }

    fn forget_last_send(&mut self, login: &str, now: chrono::DateTime<Utc>) {
        self.rate_limiter.unrecord_last(login, now);
        self.last_sent_at.remove(login);
    }

    fn set_send_block(&mut self, login: &str, block: SendBlock, cx: &mut Context<Self>) {
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        let expires_at = block.expires_at;
        room.update(cx, |room, cx| room.set_send_block(Some(block), cx));
        let Some(expires_at) = expires_at else {
            self.send_block_tasks.remove(login);
            return;
        };
        let delay = (expires_at - Utc::now()).to_std().unwrap_or_default();
        let login = login.to_owned();
        let task_login = login.clone();
        let generation = self.auth_generation;
        let task = cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                session.send_block_tasks.remove(&task_login);
                let Some(room) = session.rooms.get(&task_login).cloned() else {
                    return;
                };
                room.update(cx, |room, cx| {
                    if room
                        .send_block
                        .as_ref()
                        .is_some_and(|block| block.expires_at == Some(expires_at))
                    {
                        room.set_send_block(None, cx);
                        room.dismiss_composer_notice_kind(ComposerNoticeKind::Timeout, cx);
                    }
                });
            });
        });
        self.send_block_tasks.insert(login, task);
    }

    fn start_send_connection(&mut self, cx: &mut Context<Self>) {
        self.stop_send_connection();
        let Some(account) = self.account() else {
            return;
        };
        let credentials = Credentials {
            login: account.login.clone(),
            access_token: account.access_token.clone(),
        };
        let (send, events) = {
            let _guard = runtime::handle().enter();
            IrcClient::spawn(IrcClientOptions {
                role: ConnectionRole::Send,
                credentials: Some(credentials),
            })
        };
        self.send_generation = self.send_generation.wrapping_add(1);
        let generation = self.send_generation;
        self.send = Some(send);
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                if this
                    .update(cx, |session, cx| {
                        session.handle_send_events(generation, batch, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_send_connection(&mut self) {
        if let Some(send) = self.send.take() {
            send.shutdown();
        }
        self.send_connected = false;
        self.send_generation = self.send_generation.wrapping_add(1);
    }

    fn update_send_credentials(&self) {
        if let (Some(send), Some(account)) = (&self.send, self.account()) {
            send.set_credentials(Some(Credentials {
                login: account.login.clone(),
                access_token: account.access_token.clone(),
            }));
        }
    }

    fn third_party_options(&self) -> ThirdPartyEmoteFetchOptions {
        let emotes = &self.config.chat.emotes;
        ThirdPartyEmoteFetchOptions {
            bttv_enabled: emotes.bttv_enabled,
            ffz_enabled: emotes.ffz_enabled,
            seventv_enabled: emotes.seventv_enabled,
            show_unlisted_emotes: emotes.show_unlisted_emotes,
        }
    }

    fn load_global_emotes(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        let service = self.emote_service.clone();
        let options = self.third_party_options();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let Ok(global) =
                runtime::spawn(async move { service.load_global(&options).await }).await
            else {
                return;
            };
            let _ = this.update(cx, |session, cx| {
                session.global_emotes = Some(Arc::new(global));
                let logins: Vec<String> = session.rooms.keys().cloned().collect();
                for login in logins {
                    session.rebuild_room_catalog(&login, cx);
                }
            });
        })
        .detach();
    }

    fn load_member_badges(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let http = runtime::http();
            let result = runtime::spawn(async move {
                let definitions = fetch_member_badge_definitions(&http).await?;
                let assignments = fetch_member_assignments(&http).await?;
                let catalog = build_member_badge_catalog(&definitions);
                Ok::<_, peepochat_twitch::rcw::RcwError>(build_member_badge_index(
                    &assignments,
                    &catalog,
                ))
            })
            .await;
            match result {
                Ok(Ok(index)) => {
                    let _ = this.update(cx, |session, cx| {
                        session.member_badges = Arc::new(index);
                        for room in session.rooms.values() {
                            room.update(cx, |_, cx| cx.notify());
                        }
                    });
                }
                Ok(Err(error)) => tracing::warn!(%error, "failed to load member badges"),
                Err(error) => tracing::warn!(%error, "member badge task failed"),
            }
        })
        .detach();
    }

    fn request_recent_messages(&mut self, login: &str, startup: bool, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        if !self.config.chat.recent_messages_enabled {
            return;
        }
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        if room.read(cx).recent_requested {
            return;
        }
        room.update(cx, |room, cx| {
            room.recent_requested = true;
            room.recent_loading = true;
            cx.notify();
        });
        let login = login.to_owned();
        let limit = self.config.chat.max_live_messages_per_channel as usize;
        let account = self.active_account_id().map(str::to_owned);
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let http = runtime::http();
            let fetch_login = login.clone();
            let result =
                runtime::spawn(
                    async move { fetch_recent_messages(&http, &fetch_login, limit).await },
                )
                .await;
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(%error, "recent messages task failed");
                    room.update(cx, |room, cx| {
                        room.recent_loading = false;
                        cx.notify();
                    });
                    return;
                }
            };
            if startup && let Ok(items) = &outcome {
                let _ = this.update(cx, |session, _| {
                    if session.active_account_id() == account.as_deref()
                        && session.rooms.get(&login) == Some(&room)
                    {
                        session.recover_pings(&login, items, true);
                    }
                });
            }
            room.update(cx, |room, cx| {
                room.recent_loading = false;
                match outcome {
                    Ok(items) => {
                        room.note_historical_chatters(&items);
                        room.timeline.prepend_historical(items);
                    }
                    Err(RecentMessagesError::Unavailable) => {
                        room.timeline.push_live(TimelineItem::system(
                            create_recent_messages_status_message(
                                &login,
                                RECENT_MESSAGES_UNAVAILABLE_TEXT,
                                Utc::now(),
                            ),
                            false,
                        ));
                    }
                    Err(error) => {
                        tracing::warn!(%error, channel = %login, "failed to load recent messages");
                        room.timeline.push_live(TimelineItem::system(
                            create_recent_messages_status_message(
                                &login,
                                RECENT_MESSAGES_ERROR_TEXT,
                                Utc::now(),
                            ),
                            false,
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn merge_reconnect_gap(
        &mut self,
        login: &str,
        anchor: Option<peepochat_irc::timeline::DisconnectTimelineAnchor>,
        cx: &mut Context<Self>,
    ) {
        let (Some(anchor), Some(room)) = (anchor, self.rooms.get(login).cloned()) else {
            return;
        };
        if !self.config.chat.recent_messages_enabled {
            return;
        }
        let login = login.to_owned();
        let limit = self.config.chat.max_live_messages_per_channel as usize;
        let account = self.active_account_id().map(str::to_owned);
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let http = runtime::http();
            let fetch_login = login.clone();
            let fetched =
                runtime::spawn(
                    async move { fetch_recent_messages(&http, &fetch_login, limit).await },
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let inserted = room.update(cx, |room, cx| {
                let result = room.timeline.merge_reconnect_gap(
                    fetched,
                    &anchor,
                    None::<fn() -> TimelineItem>,
                );
                if !result.inserted_items.is_empty() || result.missing_messages_possible {
                    cx.notify();
                }
                result.inserted_items
            });
            let _ = this.update(cx, |session, _| {
                if session.active_account_id() == account.as_deref()
                    && session.rooms.get(&login) == Some(&room)
                {
                    session.recover_pings(&login, &inserted, false);
                }
            });
        })
        .detach();
    }

    fn load_room_assets(&mut self, login: &str, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        let Some(room_id) = room.read(cx).room_id.clone() else {
            return;
        };
        let assets = self.room_assets.entry(login.to_owned()).or_default();
        if assets.loading_room_id.as_deref() == Some(room_id.as_str()) {
            return;
        }
        assets.loading_room_id = Some(room_id.clone());

        let service = self.emote_service.clone();
        let options = self.third_party_options();
        let helix = self.helix.clone();
        let user_id = self.account().map(|account| account.id.clone());
        let generation = self.auth_generation;
        let login = login.to_owned();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let room_login = login.clone();
            let fetch_room_id = room_id.clone();
            let third_party = runtime::spawn(async move {
                service
                    .load_room_with_login(&fetch_room_id, Some(&room_login), &options)
                    .await
            });
            let helix_assets = helix.map(|helix| {
                let room_id = room_id.clone();
                runtime::spawn(async move {
                    let badges_fut = fetch_channel_badge_catalog(&helix, &room_id);
                    let channel_emotes_fut = helix.get_channel_chat_emotes(&room_id);
                    let user_emotes_fut = async {
                        match user_id {
                            Some(user_id) => {
                                helix.get_user_chat_emotes(&user_id, Some(&room_id)).await
                            }
                            None => Ok(Vec::new()),
                        }
                    };
                    tokio::join!(badges_fut, channel_emotes_fut, user_emotes_fut)
                })
            });
            if let Ok(room_emotes) = third_party.await {
                let _ = this.update(cx, |session, cx| {
                    if let Some(assets) = session.room_assets.get_mut(&login) {
                        assets.third_party = Some(Arc::new(room_emotes));
                    }
                    session.pull_seventv_room_emotes(&login, cx);
                    session.rebuild_room_catalog(&login, cx);
                    session.release_room_emotes(&room_id, cx);
                    session.sync_seventv_live(cx);
                });
            }
            if let Some(task) = helix_assets
                && let Ok((badges, channel_emotes, user_emotes)) = task.await
            {
                let _ = this.update(cx, |session, cx| {
                    if session.auth_generation != generation {
                        return;
                    }
                    let mut missing_owner_ids = Vec::new();
                    if let Some(assets) = session.room_assets.get_mut(&login) {
                        match badges {
                            Ok(badges) => assets.channel_badges = Some(badges),
                            Err(error) => tracing::warn!(%error, channel = %login, "failed to load channel badges"),
                        }
                        match channel_emotes {
                            Ok(emotes) => assets.twitch_channel_emotes = emotes,
                            Err(error) => tracing::warn!(%error, channel = %login, "failed to load channel twitch emotes"),
                        }
                        match user_emotes {
                            Ok(emotes) => assets.twitch_user_emotes = emotes,
                            Err(error) => tracing::warn!(%error, channel = %login, "failed to load twitch emotes"),
                        }
                        missing_owner_ids = picker::collect_missing_owner_ids(
                            assets
                                .twitch_channel_emotes
                                .iter()
                                .chain(assets.twitch_user_emotes.iter()),
                            [room_id.as_str()],
                            &session.broadcaster_profiles,
                            &session.resolved_profile_ids,
                            &session.inflight_profile_ids,
                        );
                    }
                    session.fetch_owner_profiles(missing_owner_ids, cx);
                    session.rebuild_room_badges(&login, cx);
                    session.rebuild_room_catalog(&login, cx);
                });
            }
        })
        .detach();
    }

    fn fetch_owner_profiles(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(helix) = self.helix.clone() else {
            return;
        };
        let mut to_fetch = Vec::new();
        for id in ids {
            let trimmed = id.trim();
            if !picker::is_valid_twitch_user_id(trimmed)
                || self.broadcaster_profiles.contains_key(trimmed)
                || self.resolved_profile_ids.contains(trimmed)
                || !self.inflight_profile_ids.insert(trimmed.to_string())
            {
                continue;
            }
            to_fetch.push(trimmed.to_string());
        }
        if to_fetch.is_empty() {
            return;
        }
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let requested_ids = to_fetch.clone();
            let result = runtime::spawn(async move {
                let mut succeeded_ids = Vec::new();
                let mut users = Vec::new();
                for chunk in to_fetch.chunks(100) {
                    let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
                    match helix.get_users_by_id(&refs).await {
                        Ok(found) => {
                            succeeded_ids.extend(chunk.iter().cloned());
                            users.extend(found);
                        }
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                count = refs.len(),
                                "failed to load twitch owner profiles"
                            );
                        }
                    }
                }
                (succeeded_ids, users)
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                for id in requested_ids {
                    session.inflight_profile_ids.remove(&id);
                }
                let Ok((succeeded_ids, users)) = result else {
                    tracing::warn!("twitch owner profile task failed");
                    return;
                };
                for id in succeeded_ids {
                    session.resolved_profile_ids.insert(id);
                }
                let mut updated_ids = HashSet::new();
                let mut updated_logins = HashSet::new();
                for user in users {
                    let changed = session
                        .broadcaster_profiles
                        .get(&user.id)
                        .is_none_or(|existing| existing != &user);
                    if changed {
                        updated_ids.insert(user.id.clone());
                        updated_logins.insert(normalize_login(&user.login));
                        session.broadcaster_profiles.insert(user.id.clone(), user);
                    }
                }
                if !updated_ids.is_empty() {
                    session.rebuild_affected_room_pickers(&updated_ids, &updated_logins, cx);
                }
            });
        })
        .detach();
    }

    fn set_user_emotes(&mut self, emotes: Vec<TwitchEmote>) {
        self.user_emote_catalog = emotes
            .iter()
            .map(|emote| Arc::new(emote.to_catalog_emote()))
            .collect();
        self.user_emotes = emotes;
    }

    fn set_global_twitch_emotes(&mut self, emotes: Vec<TwitchEmote>) {
        self.global_twitch_catalog = emotes
            .iter()
            .map(|emote| Arc::new(emote.to_catalog_emote()))
            .collect();
        self.global_twitch_emotes = emotes;
    }

    pub fn picker_platforms(&self, login: &str, cx: &App) -> Vec<EmotePickerPlatform> {
        let Some(room) = self.rooms.get(login) else {
            return Vec::new();
        };
        let empty_global = GlobalEmotes::default();
        let empty_room = RoomEmotes::default();
        let global = self.global_emotes.as_deref().unwrap_or(&empty_global);
        let room_emotes = self
            .room_assets
            .get(login)
            .and_then(|assets| assets.third_party.as_deref())
            .unwrap_or(&empty_room);
        let options = self.third_party_options();
        let room_id = room.read(cx).room_id.clone();
        self.build_room_picker(login, room_id.as_deref(), global, room_emotes, &options)
    }

    fn build_room_picker(
        &self,
        login: &str,
        room_id: Option<&str>,
        global: &GlobalEmotes,
        room_emotes: &RoomEmotes,
        options: &ThirdPartyEmoteFetchOptions,
    ) -> Vec<EmotePickerPlatform> {
        let assets = self.room_assets.get(login);
        let channel_emotes = assets
            .map(|assets| assets.twitch_channel_emotes.as_slice())
            .unwrap_or(&[]);
        let room_user_emotes = assets
            .map(|assets| assets.twitch_user_emotes.as_slice())
            .unwrap_or(&[]);
        let twitch = picker::build_twitch_picker_sources(
            room_id,
            channel_emotes,
            room_user_emotes,
            &self.user_emotes,
            &self.global_twitch_emotes,
        );
        let third_party =
            ThirdPartyEmoteSets::from_global_and_room(global, room_emotes).filtered(options);
        let current_channel_profile = picker::resolve_current_channel_profile(
            room_id,
            login,
            &self.broadcaster_profiles,
            &self.user_cache,
            &self.config.twitch.channels,
        );
        let input = PickerBuildInput {
            room_id: room_id.unwrap_or(""),
            channel_login: login,
            twitch: &twitch,
            third_party: &third_party,
            profiles: &self.broadcaster_profiles,
            current_channel_profile: current_channel_profile.as_ref(),
        };
        build_picker_platforms(&input)
    }

    fn bump_room_picker_revision(&self, login: &str, cx: &mut Context<Self>) {
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        room.update(cx, |room, cx| {
            room.picker_revision = room.picker_revision.wrapping_add(1);
            cx.notify();
        });
    }

    fn rebuild_affected_room_pickers(
        &mut self,
        updated_ids: &HashSet<String>,
        updated_logins: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let affected: Vec<String> = self
            .rooms
            .iter()
            .filter_map(|(login, room)| {
                let room_id = room.read(cx).room_id.clone();
                let assets = self.room_assets.get(login);
                let channel_emotes = assets
                    .map(|assets| assets.twitch_channel_emotes.as_slice())
                    .unwrap_or(&[]);
                let room_user_emotes = assets
                    .map(|assets| assets.twitch_user_emotes.as_slice())
                    .unwrap_or(&[]);
                picker::room_affected_by_profiles(
                    room_id.as_deref(),
                    login,
                    channel_emotes,
                    room_user_emotes,
                    &self.user_emotes,
                    updated_ids,
                    updated_logins,
                )
                .then(|| login.clone())
            })
            .collect();
        for login in affected {
            self.bump_room_picker_revision(&login, cx);
        }
    }

    fn rebuild_room_catalog(&mut self, login: &str, cx: &mut Context<Self>) {
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        let assets = self.room_assets.get(login);
        let empty_global = GlobalEmotes::default();
        let empty_room = RoomEmotes::default();
        let global = self.global_emotes.as_deref().unwrap_or(&empty_global);
        let room_emotes = assets
            .and_then(|assets| assets.third_party.as_deref())
            .unwrap_or(&empty_room);
        let options = self.third_party_options();
        let twitch_emotes = picker::build_twitch_catalog_emotes(
            &self.user_emote_catalog,
            assets
                .map(|assets| assets.twitch_user_emotes.as_slice())
                .unwrap_or(&[]),
            &self.global_twitch_catalog,
        );
        let sets = ThirdPartyEmoteSets::from_global_and_room(global, room_emotes);
        let catalog = EmoteCatalog::from_sets_and_twitch(&sets, &twitch_emotes, &options);
        room.update(cx, |room, cx| {
            if *room.catalog != catalog {
                room.catalog = Arc::new(catalog);
            }
            room.picker_revision = room.picker_revision.wrapping_add(1);
            cx.notify();
        });
    }

    fn rebuild_room_badges(&mut self, login: &str, cx: &mut Context<Self>) {
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        let next = if !self.config.chat.badges.twitch_enabled {
            self.empty_badges.clone()
        } else if let Some(channel) = self
            .room_assets
            .get(login)
            .and_then(|assets| assets.channel_badges.as_ref())
            .filter(|badges| !badges.is_empty())
        {
            let mut catalog = (*self.global_badges).clone();
            catalog.extend(
                channel
                    .iter()
                    .map(|(key, badge)| (key.clone(), badge.clone())),
            );
            Arc::new(catalog)
        } else {
            self.global_badges.clone()
        };
        room.update(cx, |room, cx| {
            if Arc::ptr_eq(&room.badges, &next) || *room.badges == *next {
                return;
            }
            room.badges = next;
            cx.notify();
        });
    }

    fn on_authenticated(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account().cloned() else {
            return;
        };
        let helix = HelixClient::new(
            runtime::http(),
            account.client_id.clone(),
            Some(account.access_token.clone()),
        );
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        self.user_emotes.clear();
        self.user_emote_catalog.clear();
        self.global_twitch_emotes.clear();
        self.global_twitch_catalog.clear();
        self.inflight_profile_ids.clear();
        for assets in self.room_assets.values_mut() {
            assets.twitch_channel_emotes.clear();
            assets.twitch_user_emotes.clear();
        }
        self.helix = Some(helix.clone());
        self.auth = AuthState::Active;
        self.clear_blocked_users();
        #[cfg(test)]
        if self.offline_mode {
            cx.emit(SessionEvent::AuthChanged);
            cx.notify();
            return;
        }
        self.watch_auth_invalidation(&helix, cx);
        self.load_blocked_users(cx);
        self.start_send_connection(cx);
        self.start_eventsub(cx);
        self.schedule_token_refresh(cx);
        self.start_polling(cx);
        self.refresh_active_profile(helix.clone(), generation, cx);
        cx.emit(SessionEvent::AuthChanged);
        cx.notify();

        let user_id = account.id.clone();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let fetch = helix.clone();
            let result = runtime::spawn(async move {
                tokio::join!(
                    fetch_global_badge_catalog(&fetch),
                    fetch.get_user_chat_emotes(&user_id, None),
                    fetch.get_global_chat_emotes(),
                )
            })
            .await;
            let Ok((badges, emotes, global_emotes)) = result else {
                return;
            };
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match badges {
                    Ok(badges) => session.global_badges = Arc::new(badges),
                    Err(error) => tracing::warn!(%error, "failed to load global badges"),
                }
                match emotes {
                    Ok(emotes) => session.set_user_emotes(emotes),
                    Err(error) => tracing::warn!(%error, "failed to load user emotes"),
                }
                match global_emotes {
                    Ok(emotes) => session.set_global_twitch_emotes(emotes),
                    Err(error) => tracing::warn!(%error, "failed to load global twitch emotes"),
                }
                let known_room_ids: Vec<String> = session
                    .rooms
                    .values()
                    .filter_map(|room| room.read(cx).room_id.clone())
                    .collect();
                let missing_owner_ids = picker::collect_missing_owner_ids(
                    &session.user_emotes,
                    known_room_ids.iter().map(String::as_str),
                    &session.broadcaster_profiles,
                    &session.resolved_profile_ids,
                    &session.inflight_profile_ids,
                );
                session.fetch_owner_profiles(missing_owner_ids, cx);
                let logins: Vec<String> = session.rooms.keys().cloned().collect();
                for login in logins {
                    if let Some(assets) = session.room_assets.get_mut(&login) {
                        assets.loading_room_id = None;
                    }
                    session.rebuild_room_badges(&login, cx);
                    session.load_room_assets(&login, cx);
                    session.rebuild_room_catalog(&login, cx);
                }
            });
        })
        .detach();
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let generation = self.auth_generation;
        self._poll_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                loop {
                    let request = this.update(cx, |session, _| {
                        if session.auth_generation != generation {
                            return None;
                        }
                        let helix = session.helix.clone()?;
                        let logins: Vec<String> = session.rooms.keys().cloned().collect();
                        Some((helix, logins))
                    });
                    let Ok(request) = request else {
                        break;
                    };
                    if let Some((helix, logins)) = request
                        && !logins.is_empty()
                    {
                        let result =
                            runtime::spawn(async move { poll_channels(&helix, &logins).await })
                                .await;
                        if let Ok(poll) = result {
                            let _ = this.update(cx, |session, cx| {
                                if session.auth_generation == generation {
                                    session.apply_poll(poll, cx);
                                }
                            });
                        }
                    }
                    cx.background_executor().timer(LIVE_POLL_INTERVAL).await;
                }
            },
        ));
    }

    fn poll_added_rooms(&self, logins: Vec<String>, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.offline_mode {
            return;
        }
        let Some(helix) = self.helix.clone().filter(|_| !logins.is_empty()) else {
            return;
        };
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let Ok(poll) =
                runtime::spawn(async move { poll_channels(&helix, &logins).await }).await
            else {
                return;
            };
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation == generation {
                    session.apply_poll(poll, cx);
                }
            });
        })
        .detach();
    }

    fn apply_poll(&mut self, mut poll: ChannelPoll, cx: &mut Context<Self>) {
        if let Some(streams) = poll.streams {
            for (login, room) in &self.rooms {
                let stream = streams
                    .iter()
                    .find(|stream| stream.user_login.eq_ignore_ascii_case(login))
                    .cloned();
                if !poll.logins.contains(login) {
                    continue;
                }
                if let Some(stream) = &stream
                    && let Some(previous) = room.read(cx).last_stream_start
                    && previous.is_none_or(|at| stream.started_at > at)
                {
                    self.went_live(login, stream, cx);
                }
                room.update(cx, |room, cx| {
                    let previous = room.last_stream_start.flatten();
                    room.last_stream_start =
                        Some(previous.max(stream.as_ref().map(|s| s.started_at)));
                    let info = poll.offline_info.remove(login);
                    let info_changed = if stream.is_some() {
                        room.offline_info.take().is_some()
                    } else if info.is_some() && room.offline_info != info {
                        room.offline_info = info;
                        true
                    } else {
                        false
                    };
                    if info_changed || room.stream != stream {
                        room.stream = stream;
                        cx.notify();
                    }
                });
            }
        }
        if let Some(users) = poll.users {
            let mut updated_ids = HashSet::new();
            let mut updated_logins = HashSet::new();
            for user in &users {
                self.resolved_profile_ids.insert(user.id.clone());
                let changed = self
                    .broadcaster_profiles
                    .get(&user.id)
                    .is_none_or(|existing| existing != user);
                if changed {
                    updated_ids.insert(user.id.clone());
                    updated_logins.insert(normalize_login(&user.login));
                    self.broadcaster_profiles
                        .insert(user.id.clone(), user.clone());
                }
            }
            self.update_config(cx, |config| {
                let mut next = config.clone();
                for channel in &mut next.twitch.channels {
                    if let Some(user) = users
                        .iter()
                        .find(|user| user.login.eq_ignore_ascii_case(&channel.login))
                    {
                        apply_channel_profile(channel, user);
                    }
                }
                next
            });
            for user in &users {
                let login = normalize_login(&user.login);
                let Some(channel) = self.watched_channels.get_mut(&login) else {
                    continue;
                };
                let previous = channel.clone();
                apply_channel_profile(channel, user);
                if *channel != previous {
                    self.bump_room_picker_revision(&login, cx);
                    cx.notify();
                }
            }
            if !updated_ids.is_empty() {
                self.rebuild_affected_room_pickers(&updated_ids, &updated_logins, cx);
            }
        }
    }

    pub fn send_message(
        &mut self,
        login: &str,
        text: &str,
        reply_parent_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<SendOutcome> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return Task::ready(SendOutcome::Feedback {
                level: NoticeLevel::Error,
                message: "Message is empty.".into(),
            });
        }
        if text.starts_with('/') && !text.starts_with("//") {
            return self.run_command(login, text, cx);
        }
        let text = peepochat_config::nicknames::apply_nickname_mentions(
            &text,
            &peepochat_config::nicknames::create_nickname_mention_map(
                &self.config.nicknames.entries,
            ),
        );
        Task::ready(self.send_privmsg(login, &text, reply_parent_id, false, cx))
    }

    fn send_privmsg(
        &mut self,
        login: &str,
        text: &str,
        reply: Option<String>,
        action: bool,
        cx: &App,
    ) -> SendOutcome {
        let Some(send) = self.send.as_ref().filter(|_| self.send_connected) else {
            return SendOutcome::Feedback {
                level: NoticeLevel::Error,
                message: "Not connected to chat.".into(),
            };
        };
        let room = self.rooms.get(login).map(|room| room.read(cx));
        if let Some(block) = room
            .and_then(Room::active_send_block)
            .filter(|block| block.kind == SendBlockKind::Ban)
        {
            return SendOutcome::Feedback {
                level: NoticeLevel::Error,
                message: block.message.clone(),
            };
        }
        let self_state =
            room.and_then(|room| room.self_state.as_ref().map(ChatSenderPrivileges::from));
        let privileged = is_privileged_channel_sender(login, self.self_login(), self_state);
        let now = Utc::now();
        if !privileged
            && let Some(room) = room
            && room.modes.slow_mode
            && let Some(last_sent_at) = self.last_sent_at.get(login)
            && let Some(remaining) =
                slow_mode_remaining_seconds(*last_sent_at, room.modes.slow_mode_seconds, now)
        {
            return SendOutcome::Hint {
                message: format_slow_mode_hint(remaining),
            };
        }
        let message = match self.rate_limiter.check(login, privileged, now) {
            ChatRateLimitResult::Ok => None,
            ChatRateLimitResult::TooFast => Some(CHAT_RATE_LIMIT_TOO_FAST_MESSAGE),
            ChatRateLimitResult::TooMany => Some(CHAT_RATE_LIMIT_TOO_MANY_MESSAGE),
        };
        if let Some(message) = message {
            return SendOutcome::Hint {
                message: message.into(),
            };
        }
        let result = if action {
            send.send_action(login.to_owned(), text.to_owned(), reply)
        } else {
            send.send_privmsg(login.to_owned(), text.to_owned(), reply)
        };
        match result {
            Ok(()) => {
                self.rate_limiter.record(login, now);
                self.last_sent_at.insert(login.to_owned(), now);
                SendOutcome::Sent {
                    sent_text: text.trim().to_owned(),
                    is_action: action,
                }
            }
            Err(SendError::EmptyMessage) => SendOutcome::Feedback {
                level: NoticeLevel::Error,
                message: "Message is empty.".into(),
            },
            Err(_) => SendOutcome::Feedback {
                level: NoticeLevel::Error,
                message: "Not connected to chat.".into(),
            },
        }
    }

    fn run_command(
        &mut self,
        login: &str,
        input: String,
        cx: &mut Context<Self>,
    ) -> Task<SendOutcome> {
        let account = self.account_context();
        let room = self.rooms.get(login).map(|room| room.read(cx));
        let broadcaster_id = room.and_then(|room| room.room_id.clone());
        let self_state = room.and_then(|room| room.self_state.clone());
        let helix = self.helix.clone();
        let generation = self.auth_generation;
        let login = login.to_owned();
        let raw_input = input.clone();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let Some(helix) = helix else {
                return SendOutcome::Feedback {
                    level: NoticeLevel::Error,
                    message: "Sign in with Twitch to use chat commands.".into(),
                };
            };
            let command_login = login.clone();
            let result = runtime::spawn(async move {
                let context = ChatCommandContext {
                    account: account.as_ref(),
                    channel_login: &command_login,
                    broadcaster_id: broadcaster_id.as_deref(),
                    self_state: self_state.as_ref(),
                };
                execute_chat_command(&input, &context, &helix, &runtime::http()).await
            })
            .await;
            let same_generation = this
                .read_with(cx, |session, _| session.auth_generation == generation)
                .unwrap_or(false);
            if !same_generation {
                return SendOutcome::Done;
            }
            let Ok(result) = result else {
                return SendOutcome::Feedback {
                    level: NoticeLevel::Error,
                    message: "Command failed.".into(),
                };
            };
            match result {
                ChatCommandResult::NotHandled => this
                    .update(cx, |session, cx| {
                        if session.auth_generation != generation {
                            return SendOutcome::Done;
                        }
                        session.send_privmsg(&login, &raw_input, None, false, cx)
                    })
                    .unwrap_or(SendOutcome::Done),
                ChatCommandResult::Feedback { level, message } => SendOutcome::Feedback {
                    level: match level {
                        CommandFeedbackLevel::Info => NoticeLevel::Success,
                        CommandFeedbackLevel::Error => NoticeLevel::Error,
                    },
                    message,
                },
                ChatCommandResult::Me { text } => this
                    .update(cx, |session, cx| {
                        if session.auth_generation != generation {
                            return SendOutcome::Done;
                        }
                        session.send_privmsg(&login, &text, None, true, cx)
                    })
                    .unwrap_or(SendOutcome::Done),
                ChatCommandResult::OpenUserCard { target } => SendOutcome::OpenUserCard(target),
                ChatCommandResult::BlockedUserChanged {
                    user_id,
                    login,
                    blocked,
                    message,
                } => {
                    let applied = this
                        .update(cx, |session, cx| {
                            if session.auth_generation != generation {
                                return false;
                            }
                            session.apply_blocked_change(&user_id, &login, blocked, cx);
                            true
                        })
                        .unwrap_or(false);
                    if !applied {
                        return SendOutcome::Done;
                    }
                    SendOutcome::Feedback {
                        level: NoticeLevel::Success,
                        message,
                    }
                }
            }
        })
    }

    pub fn delete_message(&mut self, login: &str, message_id: &str, cx: &mut Context<Self>) {
        let (Some(helix), Some(account)) = (self.helix.clone(), self.account().cloned()) else {
            return;
        };
        let Some(room) = self.rooms.get(login).cloned() else {
            return;
        };
        let Some(room_id) = room.read(cx).room_id.clone() else {
            return;
        };
        let generation = self.auth_generation;
        let message_id = message_id.to_owned();
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let id = message_id.clone();
            let result = runtime::spawn(async move {
                helix.delete_chat_message(&room_id, &account.id, &id).await
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(())) => {
                        let config = session.config.clone();
                        room.update(cx, |room, cx| room.mark_deleted(&message_id, &config, cx));
                        session.emit_notice(NoticeLevel::Success, "Message deleted.", cx);
                    }
                    Ok(Err(error)) => {
                        session.emit_notice(NoticeLevel::Error, error.to_string(), cx)
                    }
                    Err(_) => {
                        session.emit_notice(NoticeLevel::Error, "Moderation action failed.", cx)
                    }
                }
            });
        })
        .detach();
    }

    pub fn moderate_user(
        &mut self,
        login: &str,
        user_id: &str,
        display_name: &str,
        action: ModerationAction,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (Some(helix), Some(account)) = (self.helix.clone(), self.account_context()) else {
            self.emit_notice(
                NoticeLevel::Error,
                "Sign in with Twitch to moderate users.",
                cx,
            );
            return Task::ready(());
        };
        let Some(room_id) = self
            .rooms
            .get(login)
            .and_then(|room| room.read(cx).room_id.clone())
        else {
            self.emit_notice(NoticeLevel::Error, "Channel is still connecting.", cx);
            return Task::ready(());
        };
        let generation = self.auth_generation;
        let user_id = user_id.to_owned();
        let success = match action {
            ModerationAction::Timeout(_) => format!("Timed out {display_name}."),
            ModerationAction::Ban => format!("Banned {display_name}."),
            ModerationAction::Pardon => format!("Pardoned {display_name}."),
        };
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                match action {
                    ModerationAction::Pardon => {
                        helix.unban_user(&room_id, &account.id, &user_id).await
                    }
                    ModerationAction::Ban => {
                        helix
                            .ban_user(&room_id, &account.id, &user_id, None, None)
                            .await
                    }
                    ModerationAction::Timeout(seconds) => {
                        helix
                            .ban_user(&room_id, &account.id, &user_id, Some(seconds), None)
                            .await
                    }
                }
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(())) => session.emit_notice(NoticeLevel::Success, success, cx),
                    Ok(Err(error)) => {
                        session.emit_notice(NoticeLevel::Error, error.to_string(), cx)
                    }
                    Err(_) => {
                        session.emit_notice(NoticeLevel::Error, "Moderation action failed.", cx)
                    }
                }
            });
        })
    }

    pub fn update_chat_settings(
        &mut self,
        login: &str,
        settings: ChatSettingsUpdate,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let account = self.account_context();
        let room_id = self
            .rooms
            .get(login)
            .and_then(|room| room.read(cx).room_id.clone());
        let (Some(helix), Some(account), Some(room_id)) = (self.helix.clone(), account, room_id)
        else {
            self.emit_notice(NoticeLevel::Error, "Channel is still connecting.", cx);
            return Task::ready(());
        };
        if !has_moderation_scope(Some(&account), SCOPE_CHAT_SETTINGS) {
            self.emit_notice(
                NoticeLevel::Error,
                format!(
                    "Missing permission ({SCOPE_CHAT_SETTINGS}). Sign out and sign back in to grant updated scopes."
                ),
                cx,
            );
            return Task::ready(());
        }
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                helix
                    .update_chat_settings(&room_id, &account.id, &settings)
                    .await
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        session.emit_notice(NoticeLevel::Error, error.to_string(), cx)
                    }
                    Err(_) => session.emit_notice(
                        NoticeLevel::Error,
                        "Could not update chat settings.",
                        cx,
                    ),
                }
            });
        })
    }

    pub fn manage_automod(
        &mut self,
        login: &str,
        held: &AutomodHeldMessage,
        allow: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (Some(helix), Some(account), Some(room)) = (
            self.helix.clone(),
            self.account_context(),
            self.rooms.get(login).cloned(),
        ) else {
            return Task::ready(());
        };
        if !has_moderation_scope(Some(&account), SCOPE_MANAGE_AUTOMOD) {
            self.emit_notice(
                NoticeLevel::Error,
                format!(
                    "Missing permission ({SCOPE_MANAGE_AUTOMOD}). Sign out and sign back in to grant updated scopes."
                ),
                cx,
            );
            return Task::ready(());
        }
        let generation = self.auth_generation;
        let id = held.id.clone();
        let message_id = held.message.id.clone();
        let fallback = if allow {
            "Could not approve AutoMod message."
        } else {
            "Could not deny AutoMod message."
        };
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                helix
                    .manage_held_automod_message(&account.id, &message_id, allow)
                    .await
            })
            .await;
            let _ = this.update(cx, |session, cx| {
                if session.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(())) => {
                        let status = if allow {
                            AutomodHeldStatus::Approved
                        } else {
                            AutomodHeldStatus::Denied
                        };
                        room.update(cx, |room, cx| room.resolve_automod(&id, status, cx));
                    }
                    Ok(Err(error)) => {
                        session.emit_notice(NoticeLevel::Error, error.to_string(), cx)
                    }
                    Err(_) => session.emit_notice(NoticeLevel::Error, fallback, cx),
                }
            });
        })
    }

    #[cfg(test)]
    pub fn cache_user(&mut self, user: TwitchUser) {
        self.user_cache.insert(user.login.clone(), Arc::new(user));
    }

    pub fn fetch_user(
        &mut self,
        login: &str,
        cx: &mut Context<Self>,
    ) -> Task<Option<Arc<TwitchUser>>> {
        let login = normalize_login(login);
        if let Some(user) = self.user_cache.get(&login) {
            return Task::ready(Some(user.clone()));
        }
        let Some(helix) = self.helix.clone() else {
            return Task::ready(None);
        };
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let lookup = login.clone();
            let result =
                runtime::spawn(async move { helix.get_users_by_login(&[lookup.as_str()]).await })
                    .await;
            let user = match result {
                Ok(Ok(users)) => users.into_iter().next().map(Arc::new)?,
                Ok(Err(error)) => {
                    tracing::debug!(%error, %login, "failed to fetch user");
                    return None;
                }
                Err(_) => return None,
            };
            let _ = this.update(cx, |session, _| {
                session.user_cache.insert(login, user.clone());
                if session.auth_generation == generation {
                    session.resolved_profile_ids.insert(user.id.clone());
                    session
                        .broadcaster_profiles
                        .insert(user.id.clone(), (*user).clone());
                }
            });
            Some(user)
        })
    }

    pub fn add_channel(&mut self, login: &str, cx: &mut Context<Self>) -> Task<()> {
        let login = normalize_login(login);
        if login.is_empty() {
            return Task::ready(());
        }
        let lookup = self.fetch_user(&login, cx);
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let user = lookup.await;
            let _ = this.update(cx, |session, cx| {
                let profile = match user {
                    Some(user) => channel_from_user(&user),
                    None => peepochat_config::create_twitch_channel(&login, None, None),
                };
                session.update_config(cx, |config| {
                    peepochat_config::ops::add_channel(config, profile)
                });
            });
        })
    }

    pub fn load_follows(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<peepochat_twitch::channel::FollowedChannelRow>, String>> {
        let (Some(helix), Some(account)) = (self.helix.clone(), self.account().cloned()) else {
            return Task::ready(Err("Sign in to search channels you follow.".into()));
        };
        if self.auth == AuthState::Expired {
            return Task::ready(Err("Sign in again to search channels you follow.".into()));
        }
        if !account
            .scopes
            .iter()
            .any(|scope| scope == "user:read:follows")
        {
            return Task::ready(Err("Sign in again to search channels you follow.".into()));
        }
        let generation = self.auth_generation;
        cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                let channels = helix.get_followed_channels(&account.id, None).await?;
                let streams = helix
                    .get_followed_live_streams(&account.id, None)
                    .await
                    .unwrap_or_default();
                let rows =
                    peepochat_twitch::channel::build_followed_channel_rows(&channels, &streams);
                let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
                let mut users = Vec::new();
                for chunk in ids.chunks(100) {
                    if let Ok(found) = helix.get_users_by_id(chunk).await {
                        users.extend(found);
                    }
                }
                Ok::<_, peepochat_twitch::helix::HelixError>((rows, users))
            })
            .await;
            this.update(cx, |session, _| {
                if session.auth_generation != generation {
                    return Err("Account changed.".into());
                }
                match result {
                    Ok(Ok((rows, users))) => {
                        for user in users {
                            session
                                .user_cache
                                .insert(normalize_login(&user.login), Arc::new(user));
                        }
                        Ok(rows)
                    }
                    Ok(Err(peepochat_twitch::helix::HelixError::Unauthorized { message })) => {
                        tracing::warn!(%message, "followed channels request was rejected");
                        Err("Could not load followed channels. Reconnecting to Twitch…".into())
                    }
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(_) => Err("Could not load followed channels.".into()),
                }
            })
            .unwrap_or_else(|_| Err("Account changed.".into()))
        })
    }

    pub fn mark_channel_read(&self, login: &str, cx: &mut App) {
        self.pings.edit(pings::Action::Read(login.to_owned()));
        if let Some(room) = self.rooms.get(login) {
            room.update(cx, |room, cx| room.set_unread(false, cx));
        }
    }

    pub fn set_visible_rooms(&mut self, logins: HashSet<String>, cx: &mut Context<Self>) {
        if logins == self.visible_rooms {
            return;
        }
        for login in logins.difference(&self.visible_rooms) {
            self.mark_channel_read(login, cx);
        }
        self.visible_rooms = logins;
    }

    pub fn reload_room_emotes(&mut self, login: &str, cx: &mut Context<Self>) {
        if let Some(room_id) = self
            .rooms
            .get(login)
            .and_then(|room| room.read(cx).room_id.clone())
        {
            self.emote_service.clear_room_cache(&room_id);
        }
        if let Some(assets) = self.room_assets.get_mut(login) {
            assets.loading_room_id = None;
        }
        self.load_room_assets(login, cx);
    }
}

pub struct ChannelPoll {
    offline_info: HashMap<String, ChannelInformation>,
    logins: HashSet<String>,
    streams: Option<Vec<peepochat_model::LiveStream>>,
    users: Option<Vec<peepochat_model::TwitchUser>>,
}

async fn poll_channels(helix: &HelixClient, logins: &[String]) -> ChannelPoll {
    let mut streams = Some(Vec::new());
    let mut users = Some(Vec::new());
    for chunk in logins.chunks(100) {
        let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
        match helix.get_live_streams_by_login(&refs).await {
            Ok(found) => {
                if let Some(streams) = streams.as_mut() {
                    streams.extend(found);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to poll live streams");
                streams = None;
            }
        }
        match helix.get_users_by_login(&refs).await {
            Ok(found) => {
                if let Some(users) = users.as_mut() {
                    users.extend(found);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to refresh channel profiles");
                users = None;
            }
        }
    }
    let mut offline_info = HashMap::new();
    if let (Some(streams), Some(users)) = (&streams, &users) {
        let live_ids: HashSet<_> = streams
            .iter()
            .map(|stream| stream.user_id.as_str())
            .collect();
        let ids: Vec<_> = users
            .iter()
            .map(|user| user.id.as_str())
            .filter(|id| !live_ids.contains(id))
            .collect();
        match helix.get_channels_by_broadcaster_id(&ids).await {
            Ok(channels) => {
                for channel in channels {
                    offline_info.insert(normalize_login(&channel.broadcaster_login), channel);
                }
            }
            Err(error) => tracing::warn!(%error, "failed to refresh offline channel information"),
        }
    }
    ChannelPoll {
        offline_info,
        logins: logins.iter().cloned().collect(),
        streams,
        users,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use gpui_kit::TestAppContext;
    use peepochat_config::{ConfigStore, TwitchAccount, create_default_config, ops};
    use peepochat_irc::send::SendBlockKind;
    use peepochat_model::{EmoteImage, ResolvedBadge, SelfChatState, TwitchUser};
    use peepochat_twitch::auth::{TokenSet, ValidatedToken};
    use peepochat_twitch::badges::BadgeCatalog;

    use super::roster::AccountRosterStore;
    use super::secrets::AccountSecrets;
    use super::{
        AuthState, ComposerNotice, ComposerNoticeKind, ConfigWriter, PendingSend, SavedAccount,
        SendBlock, Session,
    };
    use crate::runtime;

    fn login_fixture(
        id: &str,
        login: &str,
        display_name: &str,
        access_token: &str,
        refresh_token: Option<&str>,
    ) -> (TokenSet, ValidatedToken, Option<TwitchUser>) {
        (
            TokenSet {
                access_token: access_token.into(),
                refresh_token: refresh_token.map(str::to_owned),
                expires_in: Some(3600),
                scopes: vec!["chat:read".into(), "chat:edit".into()],
            },
            ValidatedToken {
                client_id: "client-id".into(),
                login: login.into(),
                user_id: id.into(),
                expires_in: 3600,
                scopes: vec!["chat:read".into(), "chat:edit".into()],
            },
            Some(TwitchUser {
                id: id.into(),
                login: login.into(),
                display_name: display_name.into(),
                profile_image_url: format!("https://example.com/{login}.png"),
                offline_image_url: String::new(),
                description: String::new(),
                broadcaster_type: String::new(),
                created_at: None,
            }),
        )
    }

    #[gpui_kit::test]
    fn offline_channel_info_survives_missing_results_and_refreshes(cx: &mut TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = ops::set_active_channel(&create_default_config(), "one");
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        session.update(cx, |session, cx| {
            let room = session.room("one").unwrap();
            for (title, expected) in [
                (Some("First"), "First"),
                (None, "First"),
                (Some("Next"), "Next"),
            ] {
                let offline_info = title
                    .map(|title| {
                        (
                            "one".into(),
                            super::ChannelInformation {
                                broadcaster_id: "1".into(),
                                broadcaster_login: "one".into(),
                                title: title.into(),
                                game_name: "Chess".into(),
                                game_id: "2".into(),
                            },
                        )
                    })
                    .into_iter()
                    .collect();
                session.apply_poll(
                    super::ChannelPoll {
                        logins: ["one".to_owned()].into(),
                        streams: Some(vec![]),
                        users: None,
                        offline_info,
                    },
                    cx,
                );
                let room = room.read(cx);
                assert!(room.stream.is_none());
                assert_eq!(room.offline_info.as_ref().unwrap().title, expected);
            }
        });
    }

    #[test]
    fn config_writer_flushes_only_the_latest_staged_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let writer = ConfigWriter::new(ConfigStore::new(dir.path().to_path_buf()));

        let mut first = create_default_config();
        first.twitch.active_channel_login = "first".into();
        let mut second = create_default_config();
        second.twitch.active_channel_login = "second".into();

        writer.stage(first);
        writer.stage(second);
        writer.flush().expect("flush");
        writer.flush().expect("second flush is a no-op");

        let loaded = ConfigStore::new(dir.path().to_path_buf()).load();
        assert_eq!(loaded.twitch.active_channel_login, "second");
    }

    #[test]
    fn config_writer_persists_account_without_access_token() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = ConfigStore::new(dir.path().to_path_buf());
        let writer = ConfigWriter::new(store.clone());

        let mut config = create_default_config();
        config.twitch.account = Some(TwitchAccount {
            id: "1".into(),
            login: "alice".into(),
            display_name: "Alice".into(),
            profile_image_url: "https://example.com/alice.png".into(),
            banner_image_url: String::new(),
            access_token: "super-secret-token".into(),
            client_id: "cid".into(),
            scopes: vec!["chat:read".into()],
            access_token_expires_at: Some(1_800_000_000_000.0),
        });

        writer.stage(config);
        writer.flush().expect("flush");

        let raw = std::fs::read_to_string(store.primary_path()).unwrap();
        assert!(!raw.contains("super-secret-token"));
        let loaded = store.load();
        let account = loaded.twitch.account.expect("account preserved");
        assert_eq!(account.id, "1");
        assert_eq!(account.access_token, "");
    }

    #[gpui_kit::test]
    fn complete_login_upserts_and_relogin_keeps_position_and_clears_expired(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let session =
            cx.update(|cx| Session::offline(dir.path().into(), create_default_config(), cx));

        session.update(cx, |session, cx| {
            let (t, v, u) = login_fixture("1", "alice", "Alice", "tok-a", Some("ref-a"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("2", "bob", "Bob", "tok-b", Some("ref-b"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("3", "charlie", "Charlie", "tok-c", Some("ref-c"));
            session.complete_login(t, v, u, cx);

            assert_eq!(session.active_account_id(), Some("3"));
            assert!(session.roster.set_expired("2", true));
            assert!(session.saved_accounts()[1].expired);

            let (t, v, u) = login_fixture("2", "bob", "Bobby", "tok-b2", Some("ref-b2"));
            session.complete_login(t, v, u, cx);

            assert_eq!(session.active_account_id(), Some("2"));
            assert_eq!(session.auth(), &AuthState::Active);
            assert_eq!(
                session.saved_accounts(),
                vec![
                    SavedAccount {
                        id: "1".into(),
                        login: "alice".into(),
                        display_name: "Alice".into(),
                        profile_image_url: "https://example.com/alice.png".into(),
                        expired: false,
                    },
                    SavedAccount {
                        id: "2".into(),
                        login: "bob".into(),
                        display_name: "Bobby".into(),
                        profile_image_url: "https://example.com/bob.png".into(),
                        expired: false,
                    },
                    SavedAccount {
                        id: "3".into(),
                        login: "charlie".into(),
                        display_name: "Charlie".into(),
                        profile_image_url: "https://example.com/charlie.png".into(),
                        expired: false,
                    },
                ]
            );
        });

        let secrets = session.read_with(cx, |session, _| session.secrets.clone());
        assert_eq!(
            futures::executor::block_on(secrets.get("1".into())).unwrap(),
            Some(AccountSecrets {
                access_token: "tok-a".into(),
                refresh_token: Some("ref-a".into()),
            })
        );
        assert_eq!(
            futures::executor::block_on(secrets.get("2".into())).unwrap(),
            Some(AccountSecrets {
                access_token: "tok-b2".into(),
                refresh_token: Some("ref-b2".into()),
            })
        );
        assert_eq!(
            futures::executor::block_on(secrets.get("3".into())).unwrap(),
            Some(AccountSecrets {
                access_token: "tok-c".into(),
                refresh_token: Some("ref-c".into()),
            })
        );
    }

    #[gpui_kit::test]
    fn switch_account_clears_per_room_account_state_and_handles_noop_and_rapid_switches(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = ops::set_active_channel(&create_default_config(), "channel");
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));

        session.update(cx, |session, cx| {
            let (t, v, u) = login_fixture("1", "alice", "Alice", "tok-a", Some("ref-a"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("2", "bob", "Bob", "tok-b", Some("ref-b"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("3", "charlie", "Charlie", "tok-c", Some("ref-c"));
            session.complete_login(t, v, u, cx);

            let room = session.room("channel").unwrap();
            room.update(cx, |room, cx| {
                room.apply_self_state(
                    SelfChatState {
                        channel: "channel".into(),
                        room_id: Some("10".into()),
                        display_name: "Charlie".into(),
                        badges: Vec::new(),
                        color: None,
                        is_moderator: true,
                        is_broadcaster: false,
                        is_subscriber: false,
                        is_vip: false,
                    },
                    cx,
                );
                room.set_pending_send(Some(PendingSend {
                    composed: "hi".into(),
                    sent_text: "hi".into(),
                    is_action: false,
                    reply: None,
                    sent_at: Instant::now(),
                }));
                room.set_send_block(
                    Some(SendBlock {
                        kind: SendBlockKind::Ban,
                        message: "banned".into(),
                        expires_at: None,
                    }),
                    cx,
                );
                room.push_composer_notice(
                    ComposerNotice::new("channel:modes:Slow mode", "Slow mode"),
                    cx,
                );
                room.push_composer_notice(
                    ComposerNotice::new("timeout-1", "Timed out").kind(ComposerNoticeKind::Timeout),
                    cx,
                );
                room.push_composer_notice(
                    ComposerNotice::new("automod-1", "Held").kind(ComposerNoticeKind::AutomodHold),
                    cx,
                );
                room.push_local_composer_notice(
                    "rejected",
                    "Rejected",
                    ComposerNoticeKind::General,
                    cx,
                );
            });

            let gen_before = session.auth_generation;
            session.switch_account("3", cx);
            assert_eq!(session.auth_generation, gen_before);
            session.switch_account("unknown", cx);
            assert_eq!(session.auth_generation, gen_before);

            session.switch_account("1", cx);
            let gen_after_first = session.auth_generation;
            assert!(gen_after_first > gen_before);
            assert_eq!(session.active_account_id(), Some("1"));
            assert_eq!(session.auth(), &AuthState::Validating);

            let room_ref = room.read(cx);
            assert!(room_ref.self_state.is_none());
            assert!(room_ref.pending_send.is_none());
            assert!(room_ref.send_block.is_none());
            assert_eq!(room_ref.composer_notices.len(), 1);
            assert_eq!(
                room_ref.composer_notices.front().unwrap().id,
                "channel:modes:Slow mode"
            );

            session.switch_account("2", cx);
            assert!(session.auth_generation > gen_after_first);
            assert_eq!(session.active_account_id(), Some("2"));
            assert_eq!(session.auth(), &AuthState::Validating);
        });
    }

    #[gpui_kit::test]
    fn remove_active_picks_next_then_previous_then_logged_out(cx: &mut gpui_kit::TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let session =
            cx.update(|cx| Session::offline(dir.path().into(), create_default_config(), cx));

        session.update(cx, |session, cx| {
            let (t, v, u) = login_fixture("1", "alice", "Alice", "tok-a", Some("ref-a"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("2", "bob", "Bob", "tok-b", Some("ref-b"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("3", "charlie", "Charlie", "tok-c", Some("ref-c"));
            session.complete_login(t, v, u, cx);

            session.switch_account("1", cx);
            assert_eq!(session.active_account_id(), Some("1"));

            session.remove_account("2", cx);
            assert_eq!(session.active_account_id(), Some("1"));
            let ids: Vec<String> = session.saved_accounts().into_iter().map(|a| a.id).collect();
            assert_eq!(ids, vec!["1", "3"]);

            let (t, v, u) = login_fixture("4", "dana", "Dana", "tok-d", Some("ref-d"));
            session.complete_login(t, v, u, cx);
            session.switch_account("1", cx);

            session.remove_account("1", cx);
            assert_eq!(session.active_account_id(), Some("3"));
            assert_eq!(session.auth(), &AuthState::Validating);

            session.switch_account("4", cx);
            session.logout(cx);
            assert_eq!(session.active_account_id(), Some("3"));
            assert_eq!(session.auth(), &AuthState::Validating);

            session.logout(cx);
            assert_eq!(session.active_account_id(), None);
            assert_eq!(session.auth(), &AuthState::LoggedOut);
            assert!(session.saved_accounts().is_empty());
        });

        let secrets = session.read_with(cx, |session, _| session.secrets.clone());
        for id in ["1", "2", "3", "4"] {
            assert_eq!(
                futures::executor::block_on(secrets.get(id.into())).unwrap(),
                None
            );
        }
    }

    #[gpui_kit::test]
    fn restore_config_keeps_current_account_and_delete_all_data_clears_all_accounts(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let session =
            cx.update(|cx| Session::offline(dir.path().into(), create_default_config(), cx));

        session.update(cx, |session, cx| {
            let (t, v, u) = login_fixture("1", "alice", "Alice", "tok-a", Some("ref-a"));
            session.complete_login(t, v, u, cx);
            let (t, v, u) = login_fixture("2", "bob", "Bob", "tok-b", Some("ref-b"));
            session.complete_login(t, v, u, cx);

            let mut backup = ops::set_active_channel(&create_default_config(), "restored_chan");
            backup.twitch.account = Some(TwitchAccount {
                id: "999".into(),
                login: "stranger".into(),
                display_name: "Stranger".into(),
                profile_image_url: String::new(),
                banner_image_url: String::new(),
                access_token: String::new(),
                client_id: String::new(),
                scopes: Vec::new(),
                access_token_expires_at: None,
            });
            session.restore_config(backup, cx);

            assert_eq!(session.active_account_id(), Some("2"));
            assert_eq!(
                session.account().map(|a| a.access_token.as_str()),
                Some("tok-b")
            );
            assert_eq!(session.auth(), &AuthState::Active);
            assert_eq!(
                session.config().twitch.active_channel_login,
                "restored_chan"
            );

            session.delete_all_data(cx);
            assert_eq!(session.active_account_id(), None);
            assert_eq!(session.auth(), &AuthState::LoggedOut);
            assert!(session.saved_accounts().is_empty());

            let mut backup_while_logged_out = create_default_config();
            backup_while_logged_out.twitch.account = Some(TwitchAccount {
                id: "999".into(),
                login: "stranger".into(),
                display_name: "Stranger".into(),
                profile_image_url: String::new(),
                banner_image_url: String::new(),
                access_token: "ignored".into(),
                client_id: String::new(),
                scopes: Vec::new(),
                access_token_expires_at: None,
            });
            session.restore_config(backup_while_logged_out, cx);
            assert_eq!(session.active_account_id(), None);
            assert_eq!(session.auth(), &AuthState::LoggedOut);
        });

        cx.run_until_parked();
        let secrets = session.read_with(cx, |session, _| session.secrets.clone());
        assert_eq!(
            futures::executor::block_on(secrets.get("1".into())).unwrap(),
            None
        );
        assert_eq!(
            futures::executor::block_on(secrets.get("2".into())).unwrap(),
            None
        );
        assert!(!AccountRosterStore::new(dir.path().to_path_buf()).exists());
    }

    #[gpui_kit::test]
    fn temporary_channels_load_profiles_and_stay_out_of_the_config(cx: &mut TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = ops::set_active_channel(&create_default_config(), "saved");
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        session.update(cx, |session, cx| {
            let before = session.config.twitch.clone();
            session.set_watched_channels(&["saved".into(), "guest".into()], cx);
            let logins: Vec<_> = session.channels().map(|c| c.login.clone()).collect();
            assert_eq!(logins, ["saved", "guest"]);
            assert_eq!(session.rooms.len(), 2);

            let user = login_fixture("7", "guest", "Guest", "token", None)
                .2
                .unwrap();
            session.apply_poll(
                super::ChannelPoll {
                    offline_info: Default::default(),
                    logins: ["guest".to_owned()].into(),
                    streams: Some(Vec::new()),
                    users: Some(vec![user]),
                },
                cx,
            );
            let guest = session.channel("guest").unwrap();
            assert_eq!(guest.display_name.as_deref(), Some("Guest"));
            assert_eq!(
                guest.profile_image_url.as_deref(),
                Some("https://example.com/guest.png")
            );
            assert_eq!(session.config.twitch, before);

            session.set_watched_channels(&[], cx);
            assert!(session.room("guest").is_none());
            assert!(session.room("saved").is_some());
        });
    }

    #[gpui_kit::test]
    fn rooms_share_global_badge_catalog_and_bump_picker_revision_lazily(cx: &mut TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut config = create_default_config();
        config.twitch.channels = vec![
            peepochat_config::create_twitch_channel("alpha", None, None),
            peepochat_config::create_twitch_channel("beta", None, None),
        ];
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));

        session.update(cx, |session, cx| {
            let mut global = BadgeCatalog::default();
            global.insert(
                "staff/1".into(),
                Arc::new(ResolvedBadge {
                    set: "staff".into(),
                    version: "1".into(),
                    title: "Staff".into(),
                    description: None,
                    image: EmoteImage::single("https://cdn.example/staff.png"),
                    click_url: None,
                }),
            );
            session.global_badges = Arc::new(global);
            session.rebuild_room_badges("alpha", cx);
            session.rebuild_room_badges("beta", cx);

            let alpha_badges = session.room("alpha").unwrap().read(cx).badges.clone();
            let beta_badges = session.room("beta").unwrap().read(cx).badges.clone();
            assert!(Arc::ptr_eq(&alpha_badges, &beta_badges));
            assert!(Arc::ptr_eq(&alpha_badges, &session.global_badges));

            let before = session.room("alpha").unwrap().read(cx).picker_revision;
            session.rebuild_room_catalog("alpha", cx);
            let after = session.room("alpha").unwrap().read(cx).picker_revision;
            assert!(after > before);
        });
    }

    #[gpui_kit::test]
    fn removing_a_channel_releases_its_third_party_emote_cache(cx: &mut TestAppContext) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use peepochat_emotes::providers::{
            BoxFuture, HttpResponse, HttpTransport, ProviderError, ThirdPartyEmoteFetchOptions,
            ThirdPartyEmoteService,
        };

        struct Counting(Arc<AtomicUsize>);

        impl HttpTransport for Counting {
            fn get(&self, _: String) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    Ok(HttpResponse {
                        status: 404,
                        body: String::new(),
                    })
                })
            }
        }

        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut config = create_default_config();
        config.twitch.channels = vec![
            peepochat_config::create_twitch_channel("alpha", None, None),
            peepochat_config::create_twitch_channel("beta", None, None),
        ];
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        let requests = Arc::new(AtomicUsize::new(0));
        let service = ThirdPartyEmoteService::with_transport(Arc::new(Counting(requests.clone())));
        session.update(cx, |session, cx| {
            session.emote_service = service.clone();
            for (login, room_id) in [("alpha", "100"), ("beta", "200")] {
                session
                    .room(login)
                    .unwrap()
                    .update(cx, |room, _| room.room_id = Some(room_id.into()));
            }
        });
        let load = |room_id: &'static str| {
            let service = service.clone();
            futures::executor::block_on(runtime::spawn(async move {
                service
                    .load_room(room_id, &ThirdPartyEmoteFetchOptions::default())
                    .await
            }))
            .unwrap();
        };

        load("100");
        load("200");
        let warmed = requests.load(Ordering::SeqCst);
        assert!(warmed > 0);
        load("100");
        load("200");
        assert_eq!(requests.load(Ordering::SeqCst), warmed);

        session.update(cx, |session, cx| {
            session.update_config(cx, |config| {
                let mut next = config.clone();
                next.twitch
                    .channels
                    .retain(|channel| channel.login != "alpha");
                next
            })
        });
        load("200");
        assert_eq!(requests.load(Ordering::SeqCst), warmed);
        load("100");
        assert!(requests.load(Ordering::SeqCst) > warmed);
    }
}
