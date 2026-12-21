use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
};

use chrono::{DateTime, Utc};
use gpui_kit::{AsyncApp, Context, Task, WeakEntity};
use peepochat_config::AppConfig;
use peepochat_model::{ChatMessage, LiveStream, TimelineItem};
use rusqlite::{Connection, OptionalExtension, params};

use super::{NoticeLevel, Session};
use crate::chat::highlights::PingMatcher;

const PAGE: usize = 50;

#[derive(Debug)]
pub struct Ping {
    pub id: i64,
    pub message_id: String,
    pub channel: String,
    pub login: String,
    pub name: String,
    pub text: String,
    pub range: Option<Range<usize>>,
    pub at: DateTime<Utc>,
    pub unread: bool,
    pub missed: bool,
}

#[derive(Default)]
pub struct History {
    pub rows: std::sync::Arc<[Ping]>,
    pub more: bool,
    pub total: usize,
    newest_id: i64,
    pub unread: HashMap<String, usize>,
}

#[derive(Default)]
pub struct Selection {
    through: i64,
    count: usize,
    toggled: HashSet<i64>,
}

impl Selection {
    pub fn all(history: &History) -> Self {
        Self {
            through: history.newest_id,
            count: history.total,
            toggled: HashSet::new(),
        }
    }

    pub fn contains(&self, id: i64) -> bool {
        (id <= self.through) != self.toggled.contains(&id)
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn toggle(&mut self, id: i64) {
        if !self.toggled.insert(id) {
            self.toggled.remove(&id);
        }
        if self.contains(id) {
            self.count += 1;
        } else {
            self.count -= 1;
        }
    }
}

pub enum Action {
    Read(String),
    Toggle(i64),
    Remove(i64),
    ReadAll(bool),
    Delete(bool, Selection),
    More(bool),
    Collapse,
    Reset,
}

enum Command {
    Account(String),
    Add(Vec<Ping>),
    Scan(String, Vec<Ping>),
    Live(Ping),
    Edit(Action),
    Quit(i64, futures::channel::oneshot::Sender<()>),
}

pub struct Center {
    tx: async_channel::Sender<Command>,
    _updates: Task<()>,
    pub history: History,
    pub live: History,
    matcher: PingMatcher,
    open: bool,
    avatars: HashMap<String, Option<String>>,
    avatar_task: Option<Task<()>>,
}

fn owner(config: &AppConfig) -> String {
    config
        .twitch
        .account
        .as_ref()
        .map(|a| a.id.clone())
        .unwrap_or_default()
}

impl Center {
    pub(super) fn new(dir: PathBuf, config: &AppConfig, cx: &mut Context<Session>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let (updates, results) = async_channel::unbounded();
        let started = Utc::now().timestamp_millis();
        cx.background_executor()
            .spawn(async move {
                let mut db = match Store::open(dir, started) {
                    Ok(db) => db,
                    Err(error) => {
                        let _ = updates.try_send(Err(error));
                        return;
                    }
                };
                while let Ok(first) = rx.recv().await {
                    let mut commands = Vec::new();
                    for command in std::iter::once(first).chain(
                        std::iter::from_fn(|| rx.try_recv().ok())
                            .take(super::EVENT_BATCH_LIMIT - 1),
                    ) {
                        match (commands.last_mut(), command) {
                            (Some(Command::Add(batch)), Command::Add(rows)) => batch.extend(rows),
                            (_, command) => commands.push(command),
                        }
                    }
                    for command in commands {
                        if let Command::Quit(at, done) = command {
                            if let Err(error) = db.checkpoint(at) {
                                tracing::error!(%error, "failed to checkpoint ping history");
                            }
                            let _ = done.send(());
                            return;
                        }
                        if let Err(error) = db.apply(command) {
                            let _ = updates.try_send(Err(error));
                        }
                    }
                    let result = db
                        .snapshot(false)
                        .and_then(|history| Ok((db.owner.clone(), history, db.snapshot(true)?)));
                    if updates.try_send(result).is_err() {
                        break;
                    }
                }
            })
            .detach();
        let _ = tx.try_send(Command::Account(owner(config)));
        let task = cx.spawn(async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
            while let Ok(result) = results.recv().await {
                if this
                    .update(cx, |session, cx| match result {
                        Ok((account, history, live)) if account == owner(&session.config) => {
                            session.pings.history = history;
                            session.pings.live = live;
                            session.load_ping_avatars(cx);
                            cx.notify();
                        }
                        Ok(_) => {}
                        Err(error) => {
                            tracing::error!(%error, "ping history unavailable");
                            session.notice(NoticeLevel::Error, "Could not update ping history", cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            tx,
            _updates: task,
            history: History::default(),
            live: History::default(),
            matcher: PingMatcher::from_config(config),
            open: false,
            avatars: HashMap::new(),
            avatar_task: None,
        }
    }

    pub(super) fn configure(&mut self, previous: &AppConfig, config: &AppConfig) {
        if previous.highlights != config.highlights
            || previous.twitch.account != config.twitch.account
        {
            self.matcher = PingMatcher::from_config(config);
        }
        if owner(previous) != owner(config) {
            self.history = History::default();
            self.live = History::default();
            self.avatars.clear();
            self.avatar_task = None;
            let _ = self.tx.try_send(Command::Account(owner(config)));
        }
    }

    pub fn entries(&self, live: bool) -> &History {
        if live { &self.live } else { &self.history }
    }

    pub fn unread(&self) -> usize {
        self.history
            .unread
            .values()
            .chain(self.live.unread.values())
            .sum()
    }

    pub fn edit(&self, action: Action) {
        let _ = self.tx.try_send(Command::Edit(action));
    }

    pub(super) fn quit(&self) -> futures::channel::oneshot::Receiver<()> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = self
            .tx
            .try_send(Command::Quit(Utc::now().timestamp_millis(), tx));
        rx
    }
}

impl Session {
    pub fn set_notifications_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.pings.open = open;
        if open {
            self.load_ping_avatars(cx);
        } else {
            self.pings.avatar_task = None;
            self.pings.avatars.clear();
            if self.pings.history.rows.len() > PAGE || self.pings.live.rows.len() > PAGE {
                self.pings.edit(Action::Collapse);
            }
        }
    }

    pub fn ping_avatar(&self, login: &str) -> Option<&str> {
        self.user_cache
            .get(login)
            .map(|user| user.profile_image_url.as_str())
            .filter(|url| !url.is_empty())
            .or_else(|| self.pings.avatars.get(login)?.as_deref())
            .or_else(|| {
                self.config
                    .twitch
                    .channels
                    .iter()
                    .find(|channel| channel.login == login)?
                    .profile_image_url
                    .as_deref()
                    .filter(|url| !url.is_empty())
            })
    }

    fn load_ping_avatars(&mut self, cx: &mut Context<Self>) {
        if !self.pings.open || self.pings.avatar_task.is_some() {
            return;
        }
        let Some(helix) = self.helix.clone() else {
            return;
        };
        let logins: std::collections::HashSet<_> = self
            .pings
            .history
            .rows
            .iter()
            .map(|row| &row.login)
            .filter(|login| {
                !login.is_empty()
                    && !self.user_cache.contains_key(*login)
                    && !self.pings.avatars.contains_key(*login)
            })
            .take(100)
            .cloned()
            .collect();
        if logins.is_empty() {
            return;
        }
        for login in &logins {
            self.pings.avatars.insert(login.clone(), None);
        }
        self.pings.avatar_task = Some(cx.spawn(
            async move |this: WeakEntity<Session>, cx: &mut AsyncApp| {
                let result = crate::runtime::spawn(async move {
                    let refs: Vec<_> = logins.iter().map(String::as_str).collect();
                    peepochat_twitch::channel::fetch_user_avatar_urls(&helix, &refs).await
                })
                .await;
                let _ = this.update(cx, |session, cx| {
                    session.pings.avatar_task = None;
                    if let Ok(Ok(avatars)) = result {
                        session.pings.avatars.extend(avatars);
                        session.load_ping_avatars(cx);
                        cx.notify();
                    }
                });
            },
        ));
    }

    pub(super) fn incoming_ping(
        &self,
        channel: &str,
        message: &ChatMessage,
        cx: &mut Context<Self>,
    ) {
        self.record_pings(
            channel,
            std::iter::once(message),
            false,
            |message, notify| {
                if !self.config.highlights.do_not_disturb_enabled {
                    cx.emit(super::SessionEvent::Alert(crate::alerts::Alert {
                        kind: crate::alerts::Kind::Ping,
                        message_id: Some(message.id.clone()),
                        sender: message.user_name.to_ascii_lowercase(),
                        channel: channel.to_owned(),
                        title: format!("{} pinged you in #{channel}", message.display_name),
                        body: message.text.clone(),
                        desktop: notify && self.config.highlights.ping_push_notifications_enabled,
                    }));
                }
            },
        );
    }

    pub(super) fn went_live(&self, channel: &str, stream: &LiveStream, cx: &mut Context<Self>) {
        if !self.config.highlights.live_indicators_enabled
            || !peepochat_config::is_live_notifications_enabled_for_channel(&self.config, channel)
        {
            return;
        }
        let text = match (stream.game_name.trim(), stream.title.trim()) {
            ("", "") => "Live now".to_owned(),
            ("", title) => title.to_owned(),
            (game, "") => format!("Playing {game}"),
            (game, title) => format!("Playing {game} — {title}"),
        };
        let row = Ping {
            message_id: format!("live:{}", stream.started_at.timestamp_millis()),
            id: 0,
            channel: channel.to_owned(),
            login: channel.to_owned(),
            name: stream.user_name.clone(),
            text: text.clone(),
            range: None,
            at: stream.started_at,
            unread: !self.visible_rooms.contains(channel),
            missed: false,
        };
        let _ = self.pings.tx.try_send(Command::Live(row));
        if !self.config.highlights.do_not_disturb_enabled {
            cx.emit(super::SessionEvent::Alert(crate::alerts::Alert {
                kind: crate::alerts::Kind::Live,
                message_id: None,
                sender: channel.to_owned(),
                channel: channel.to_owned(),
                title: format!("{} just went live!", stream.user_name),
                body: text,
                desktop: true,
            }));
        }
    }

    pub(crate) fn record_pings<'a>(
        &self,
        channel: &str,
        messages: impl Iterator<Item = &'a ChatMessage>,
        missed: bool,
        mut on_match: impl FnMut(&ChatMessage, bool),
    ) {
        if self.pings.matcher.is_empty() {
            return;
        }
        let hidden = self.hidden_users();
        let unread = !self.visible_rooms.contains(channel);
        let rows: Vec<_> = messages
            .filter_map(|message| {
                if message.deleted_at.is_some()
                    || hidden
                        .as_ref()
                        .is_some_and(|users| users.matches_message(message))
                {
                    return None;
                }
                let matched = self.pings.matcher.match_message(message)?;
                on_match(message, matched.notify);
                Some(Ping {
                    message_id: message.id.clone(),
                    id: 0,
                    channel: channel.to_owned(),
                    login: message.user_name.to_ascii_lowercase(),
                    name: message.display_name.clone(),
                    text: message.text.clone(),
                    range: matched.range,
                    at: message.received_at,
                    unread,
                    missed,
                })
            })
            .collect();
        if missed {
            let _ = self.pings.tx.try_send(Command::Scan(channel.into(), rows));
        } else if !rows.is_empty() {
            let _ = self.pings.tx.try_send(Command::Add(rows));
        }
    }

    pub(super) fn recover_pings(&self, channel: &str, items: &[TimelineItem], startup: bool) {
        self.record_pings(
            channel,
            items.iter().filter_map(TimelineItem::chat_like),
            startup,
            |_, _| {},
        );
    }
}

struct Store {
    db: Connection,
    owner: String,
    cutoff: i64,
    limit: [usize; 2],
}

impl Store {
    fn open(dir: PathBuf, started: i64) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let db = Connection::open(dir.join("pings.sqlite3"))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS checkpoint (id INTEGER PRIMARY KEY, at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS scanned (owner TEXT NOT NULL, channel TEXT NOT NULL, PRIMARY KEY(owner,channel));
            CREATE TABLE IF NOT EXISTS pings (
                id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT NOT NULL, channel TEXT NOT NULL,
                message TEXT NOT NULL, login TEXT NOT NULL, name TEXT NOT NULL, body TEXT NOT NULL,
                start INTEGER, end INTEGER, at INTEGER NOT NULL, unread INTEGER NOT NULL, missed INTEGER NOT NULL,
                UNIQUE(owner,channel,message));
            DROP INDEX IF EXISTS chronological;
            CREATE INDEX IF NOT EXISTS pending ON pings(owner,channel) WHERE unread = 1;
            UPDATE pings SET unread=0 WHERE unread=1;")?;
        if !db
            .prepare("SELECT * FROM pings LIMIT 0")?
            .column_names()
            .any(|name| name == "live")
        {
            db.execute_batch("ALTER TABLE pings ADD COLUMN live INTEGER NOT NULL DEFAULT 0;")?;
        }
        db.execute_batch(
            "CREATE INDEX IF NOT EXISTS history_by_kind ON pings(owner,live,at DESC,id DESC);",
        )?;
        let cutoff = db
            .query_row("SELECT at FROM checkpoint WHERE id=1", [], |row| row.get(0))
            .optional()?
            .unwrap_or(started);
        let store = Self {
            db,
            owner: String::new(),
            cutoff,
            limit: [PAGE; 2],
        };
        store.checkpoint(started)?;
        Ok(store)
    }

    fn checkpoint(&self, at: i64) -> anyhow::Result<()> {
        self.db
            .execute("INSERT OR REPLACE INTO checkpoint VALUES(1,?)", [at])?;
        Ok(())
    }

    fn insert(&mut self, rows: Vec<Ping>, scan: Option<String>, live: bool) -> anyhow::Result<()> {
        let tx = self.db.transaction()?;
        let cutoff = if let Some(channel) = scan
            && tx.execute(
                "INSERT OR IGNORE INTO scanned(owner,channel) VALUES(?,?)",
                params![self.owner, channel],
            )? == 0
        {
            self.cutoff
        } else {
            i64::MIN
        };
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO pings(owner,channel,message,login,name,body,start,end,at,unread,missed,live)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(owner,channel,message) DO NOTHING"
            )?;
            for ping in rows {
                let at = ping.at.timestamp_millis();
                if at <= cutoff {
                    continue;
                }
                insert.execute(params![
                    self.owner,
                    ping.channel,
                    ping.message_id,
                    ping.login,
                    ping.name,
                    ping.text,
                    ping.range.as_ref().map(|r| r.start as i64),
                    ping.range.map(|r| r.end as i64),
                    at,
                    ping.unread,
                    ping.missed,
                    live
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn apply(&mut self, command: Command) -> anyhow::Result<()> {
        let owner = &self.owner;
        match command {
            Command::Account(account) => {
                self.owner = account;
                self.limit = [PAGE; 2];
            }
            Command::Add(rows) => self.insert(rows, None, false)?,
            Command::Scan(channel, rows) => self.insert(rows, Some(channel), false)?,
            Command::Live(row) => self.insert(vec![row], None, true)?,
            Command::Edit(action) => match action {
                Action::Read(channel) => {
                    self.db.execute(
                        "UPDATE pings SET unread=0 WHERE owner=? AND channel=? AND unread=1",
                        params![owner, channel],
                    )?;
                }
                Action::Toggle(id) => {
                    self.db.execute(
                        "UPDATE pings SET unread=1-unread WHERE owner=? AND id=?",
                        params![owner, id],
                    )?;
                }
                Action::Remove(id) => {
                    self.db.execute(
                        "DELETE FROM pings WHERE owner=? AND id=?",
                        params![owner, id],
                    )?;
                }
                Action::ReadAll(live) => {
                    self.db.execute(
                        "UPDATE pings SET unread=0 WHERE owner=? AND unread=1 AND live=?",
                        params![owner, live],
                    )?;
                }
                Action::Delete(live, selection) => {
                    let ids = serde_json::to_string(&selection.toggled)?;
                    self.db.execute(
                        "DELETE FROM pings WHERE owner=? AND live=? AND
                         ((id <= ?) != (id IN (SELECT value FROM json_each(?))))",
                        params![owner, live, selection.through, ids],
                    )?;
                }
                Action::Reset => {
                    let tx = self.db.transaction()?;
                    tx.execute_batch("DELETE FROM pings; DELETE FROM scanned;")?;
                    tx.commit()?;
                    self.limit = [PAGE; 2];
                }
                Action::More(live) => self.limit[live as usize] += PAGE,
                Action::Collapse => self.limit = [PAGE; 2],
            },
            Command::Quit(..) => unreachable!(),
        }
        Ok(())
    }

    fn snapshot(&self, live: bool) -> anyhow::Result<History> {
        let limit = self.limit[live as usize];
        let unread = self
            .db
            .prepare_cached(
                "SELECT channel,count(*) FROM pings WHERE owner=? AND live=? AND unread=1 GROUP BY channel",
            )?
            .query_map(params![self.owner, live], |row| {
                Ok((row.get(0)?, row.get::<_, u32>(1)? as usize))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut query = self.db.prepare_cached(
            "SELECT id,channel,login,name,body,start,end,at,unread,missed,message
             FROM pings WHERE owner=? AND live=? ORDER BY at DESC,id DESC LIMIT ?",
        )?;
        let mut rows = query
            .query_map(params![self.owner, live, (limit + 1) as i64], |row| {
                let start: Option<u32> = row.get(5)?;
                let end: Option<u32> = row.get(6)?;
                let text: String = row.get(4)?;
                Ok(Ping {
                    id: row.get(0)?,
                    channel: row.get(1)?,
                    login: row.get(2)?,
                    name: row.get(3)?,
                    range: start
                        .zip(end)
                        .map(|(s, e)| s as usize..e as usize)
                        .filter(|r| text.get(r.clone()).is_some()),
                    text,
                    at: DateTime::from_timestamp_millis(row.get(7)?).unwrap_or_default(),
                    unread: row.get(8)?,
                    missed: row.get(9)?,
                    message_id: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let (total, newest_id) = if more {
            self.db.query_row(
                "SELECT count(*),coalesce(max(id),0) FROM pings WHERE owner=? AND live=?",
                params![self.owner, live],
                |row| Ok((row.get::<_, i64>(0)? as usize, row.get(1)?)),
            )?
        } else {
            (
                rows.len(),
                rows.iter().map(|row| row.id).max().unwrap_or_default(),
            )
        };
        Ok(History {
            rows: rows.into(),
            more,
            unread,
            total,
            newest_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use peepochat_config::{HighlightPingRule, ops};
    use peepochat_irc::recent::parse_recent_chat_messages;
    use peepochat_model::ChatEvent;

    fn ping(channel: &str, id: &str, at: i64, missed: bool) -> Ping {
        Ping {
            message_id: id.into(),
            id: 0,
            channel: channel.into(),
            login: "alice".into(),
            name: "Alice".into(),
            text: "🦀 hey".into(),
            range: Some(5..8),
            at: DateTime::from_timestamp_millis(at).unwrap(),
            unread: true,
            missed,
        }
    }

    #[gpui_kit::test]
    fn stream_transitions_ignore_initial_status_and_repeated_poll_results(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        crate::runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut config = ops::set_active_channel(&AppConfig::default(), "one");
        config.highlights.live_push_notifications_enabled = true;
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        let stream = |time| LiveStream {
            user_login: "one".into(),
            user_name: "One".into(),
            user_id: "1".into(),
            started_at: DateTime::from_timestamp_millis(time).unwrap(),
            game_name: "Chess".into(),
            title: "Blitz".into(),
            viewer_count: 12,
            thumbnail_url: String::new(),
        };
        let poll = |streams| super::super::ChannelPoll {
            offline_info: Default::default(),
            logins: ["one".to_owned()].into(),
            streams,
            users: None,
        };
        session.update(cx, |session, cx| {
            for streams in [
                Some(vec![stream(100)]),
                None,
                Some(vec![]),
                Some(vec![stream(100)]),
            ] {
                session.apply_poll(poll(streams), cx);
            }
        });
        cx.run_until_parked();
        session.update(cx, |session, cx| {
            assert!(session.pings.live.rows.is_empty());
            for time in [200, 200, 100, 200] {
                session.apply_poll(poll(Some(vec![stream(time)])), cx);
            }
        });
        cx.run_until_parked();
        session.update(cx, |session, cx| {
            assert_eq!(session.pings.live.rows.len(), 1);
            assert_eq!(session.pings.live.rows[0].text, "Playing Chess — Blitz");
            assert_eq!(session.pings.live.unread["one"], 1);
            session.pings.edit(Action::Delete(
                false,
                Selection::all(&session.pings.history),
            ));
            session.mark_channel_read("one", cx);
            session.config.twitch.channels[0].live_notifications_enabled = Some(false);
            session.apply_poll(poll(Some(vec![stream(300)])), cx);
        });
        cx.run_until_parked();
        session.read_with(cx, |session, _| {
            assert_eq!(session.pings.live.rows.len(), 1);
            assert!(session.pings.live.unread.is_empty());
        });
    }

    #[test]
    fn upgrade_scans_each_channel_once_even_with_an_existing_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pings.sqlite3");
        let db = Connection::open(path).unwrap();
        db.execute_batch("CREATE TABLE checkpoint (id INTEGER PRIMARY KEY,at INTEGER NOT NULL);
        INSERT INTO checkpoint VALUES (1,500);
        CREATE TABLE pings (id INTEGER PRIMARY KEY,owner TEXT,channel TEXT,message TEXT,login TEXT,name TEXT,body TEXT,
        start INTEGER,end INTEGER,at INTEGER,unread INTEGER,missed INTEGER,UNIQUE(owner,channel,message));").unwrap();
        drop(db);
        let mut store = Store::open(dir.path().into(), 600).unwrap();
        for channel in ["one", "two"] {
            store
                .apply(Command::Scan(
                    channel.to_owned(),
                    vec![ping(channel, "old", 10, true)],
                ))
                .unwrap();
        }
        assert_eq!(store.snapshot(false).unwrap().rows.len(), 2);
        let selection = Selection::all(&store.snapshot(false).unwrap());
        store
            .apply(Command::Edit(Action::Delete(false, selection)))
            .unwrap();
        store
            .apply(Command::Scan(
                "one".into(),
                vec![ping("one", "old", 10, true)],
            ))
            .unwrap();
        assert!(store.snapshot(false).unwrap().rows.is_empty());
        store.apply(Command::Account("another".into())).unwrap();
        store
            .apply(Command::Scan(
                "one".into(),
                vec![ping("one", "old", 10, true)],
            ))
            .unwrap();
        assert_eq!(store.snapshot(false).unwrap().rows.len(), 1);
    }

    #[test]
    fn restart_reads_previous_pings_and_recovers_only_new_history() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut store = Store::open(dir.path().into(), 100).unwrap();
            store
                .apply(Command::Scan(
                    "one".into(),
                    vec![
                        ping("one", "old", 99, true),
                        ping("one", "live", 120, false),
                    ],
                ))
                .unwrap();
            assert_eq!(store.snapshot(false).unwrap().rows.len(), 2);
            store.checkpoint(130).unwrap();
        }
        let mut store = Store::open(dir.path().into(), 200).unwrap();
        assert!(store.snapshot(false).unwrap().unread.is_empty());
        store
            .apply(Command::Scan(
                "one".into(),
                vec![
                    ping("one", "before", 130, true),
                    ping("one", "new", 160, true),
                    ping("one", "live", 140, true),
                ],
            ))
            .unwrap();
        store
            .apply(Command::Scan(
                "two".into(),
                vec![ping("two", "new", 150, true)],
            ))
            .unwrap();
        let history = store.snapshot(false).unwrap();
        assert_eq!(history.rows.len(), 4);
        assert_eq!(history.unread.len(), 2);
        assert_eq!(history.rows[0].channel, "one");
        assert!(history.rows[0].missed);
        assert_eq!(
            &history.rows[0].text[history.rows[0].range.clone().unwrap()],
            "hey"
        );
        assert!(!history.rows[2].unread);
        store
            .apply(Command::Edit(Action::Read("one".into())))
            .unwrap();
        assert_eq!(
            store.snapshot(false).unwrap().unread,
            HashMap::from([("two".into(), 1)])
        );
        let id = history.rows[0].id;
        store.apply(Command::Edit(Action::Toggle(id))).unwrap();
        assert!(store.snapshot(false).unwrap().rows[0].unread);
        store.apply(Command::Edit(Action::Remove(id))).unwrap();
        assert_eq!(store.snapshot(false).unwrap().rows.len(), 3);
    }

    #[test]
    fn selection_covers_unloaded_rows_and_preserves_exclusions_and_new_arrivals() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().into(), 100).unwrap();
        let live = ping("one", "live", 101, false);
        store.apply(Command::Live(live)).unwrap();
        store
            .apply(Command::Add(
                (0..=PAGE)
                    .map(|i| ping("one", &i.to_string(), 200 - i as i64, false))
                    .collect(),
            ))
            .unwrap();
        let history = store.snapshot(false).unwrap();
        let mut selected = Selection::all(&history);
        assert_eq!(selected.count(), PAGE + 1);
        let keep = history.rows[1].id;
        selected.toggle(keep);
        assert!(!selected.contains(keep));
        assert_eq!(selected.count(), PAGE);
        store
            .apply(Command::Add(vec![ping("one", "new", 300, false)]))
            .unwrap();
        store
            .apply(Command::Edit(Action::Delete(false, selected)))
            .unwrap();
        let history = store.snapshot(false).unwrap();
        assert_eq!(history.total, 2);
        assert_eq!(history.rows[1].id, keep);
        assert_eq!(store.snapshot(true).unwrap().total, 1);
        let mut single = Selection::default();
        single.toggle(keep);
        store
            .apply(Command::Edit(Action::Delete(false, single)))
            .unwrap();
        assert_eq!(store.snapshot(false).unwrap().total, 1);
    }

    #[test]
    fn bulk_actions_cover_older_pages_and_are_scoped_to_the_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().into(), 100).unwrap();
        store.apply(Command::Account("first".into())).unwrap();
        store
            .apply(Command::Add(
                (0..=PAGE)
                    .map(|i| ping("one", &i.to_string(), 120, false))
                    .collect(),
            ))
            .unwrap();
        let history = store.snapshot(false).unwrap();
        assert_eq!(history.rows.len(), PAGE);
        assert!(history.more);
        assert_eq!(history.unread["one"], PAGE + 1);
        store.apply(Command::Edit(Action::ReadAll(false))).unwrap();
        store.apply(Command::Edit(Action::More(false))).unwrap();
        let history = store.snapshot(false).unwrap();
        assert_eq!(history.rows.len(), PAGE + 1);
        assert!(history.rows.iter().all(|ping| !ping.unread));
        store.apply(Command::Account("second".into())).unwrap();
        assert!(store.snapshot(false).unwrap().rows.is_empty());
        store
            .apply(Command::Add(vec![ping("one", "0", 130, false)]))
            .unwrap();
        let selection = Selection::all(&store.snapshot(false).unwrap());
        store
            .apply(Command::Edit(Action::Delete(false, selection)))
            .unwrap();
        assert!(store.snapshot(false).unwrap().rows.is_empty());
        store.apply(Command::Account("first".into())).unwrap();
        assert_eq!(store.snapshot(false).unwrap().rows.len(), PAGE);
        store.apply(Command::Edit(Action::Reset)).unwrap();
        assert!(store.snapshot(false).unwrap().rows.is_empty());
    }

    #[gpui_kit::test]
    fn ping_alert_uses_sender_login_for_the_profile_image(cx: &mut gpui_kit::TestAppContext) {
        crate::runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut config = ops::set_active_channel(&AppConfig::default(), "alice");
        config
            .twitch
            .channels
            .iter_mut()
            .find(|c| c.login == "alice")
            .unwrap()
            .profile_image_url = Some("https://cdn.example/alice.png".into());
        config.highlights.pings.push(HighlightPingRule {
            id: "test".into(),
            pattern: "hello".into(),
            enabled: true,
            notify: true,
        });
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        let mut events = cx.events::<crate::session::SessionEvent, _>(&session);
        session.update(cx,|session,cx| {
            let message = parse_recent_chat_messages(
                &["@id=ping;display-name=アリス :alice!alice@alice.tmi.twitch.tv PRIVMSG #other :hello".into()],
                Utc::now()
            ).pop().unwrap();
            session.incoming_ping("other",&message,cx);
        });
        cx.run_until_parked();
        let crate::session::SessionEvent::Alert(alert) = events.try_recv().unwrap() else {
            panic!("expected an alert")
        };
        assert_eq!(alert.channel, "other");
        assert_eq!(alert.notification("owner").tag.as_ref(), "owner:other:ping");
        session.read_with(cx, |session, _| {
            assert_eq!(
                session.ping_avatar(&alert.sender),
                Some("https://cdn.example/alice.png")
            );
            assert_eq!(session.pings.history.rows[0].login, alert.sender);
            assert_eq!(session.pings.history.rows[0].message_id, "ping");
        });
    }

    #[gpui_kit::test]
    fn live_pings_respect_visibility_even_with_highlights_and_alerts_off(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        crate::runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut config = AppConfig::default();
        for login in ["one", "two", "three"] {
            config = ops::set_active_channel(&config, login);
        }
        config.highlights.highlight_pinged_messages = false;
        config.highlights.do_not_disturb_enabled = true;
        config.highlights.unread_indicators_enabled = false;
        config.highlights.pings.push(HighlightPingRule {
            id: "rule".into(),
            pattern: "hello".into(),
            enabled: true,
            notify: false,
        });
        let session = cx.update(|cx| Session::offline(dir.path().into(), config, cx));
        session.update(cx, |session, cx| {
            session.set_visible_rooms(["one".into()].into(), cx);
            for channel in ["one", "two", "three"] {
                let lines = [format!(
                    "@id={channel};display-name=Alice;tmi-sent-ts=1700000000000 \
                     :alice!alice@alice.tmi.twitch.tv PRIVMSG #{channel} :🦀 HeLLo"
                )];
                let message = parse_recent_chat_messages(&lines, Utc::now())
                    .pop()
                    .unwrap();
                let event = ChatEvent::Message(Box::new(message));
                session.handle_read_events(vec![event.clone(), event], cx);
            }
        });
        cx.run_until_parked();
        session.update(cx, |session, cx| {
            assert_eq!(session.pings.history.unread.len(), 2);
            session.set_visible_rooms(["one".into(), "two".into()].into(), cx);
        });
        cx.run_until_parked();
        let done = session.read_with(cx, |session, _| session.pings.quit());
        cx.run_until_parked();
        assert_eq!(done.now_or_never(), Some(Ok(())));
        let db = Connection::open(dir.path().join("pings.sqlite3")).unwrap();
        let store = Store {
            db,
            owner: String::new(),
            cutoff: 0,
            limit: [PAGE; 2],
        };
        let history = store.snapshot(false).unwrap();
        assert_eq!(history.rows.len(), 3);
        assert_eq!(history.unread, HashMap::from([("three".into(), 1)]));
        assert!(history.rows.iter().all(|ping| ping.range == Some(5..10)));
    }
}
