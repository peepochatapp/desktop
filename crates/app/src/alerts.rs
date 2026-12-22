pub mod desktop;

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use peepochat_config::{BackupExtras, HighlightsConfig};
use rodio::{Decoder, DeviceSinkBuilder, Player, Source};
use serde_json::{Value, json};

use crate::{backup_extras::load_extras, runtime};

const DEFAULT_SOUND: &[u8] = include_bytes!("../assets/sounds/ping.wav");
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ping,
    Live,
}

impl Kind {
    pub fn id(self, config: &HighlightsConfig) -> Option<&str> {
        match self {
            Self::Ping => config.ping_sound_custom_id.as_deref(),
            Self::Live => config.live_sound_custom_id.as_deref(),
        }
    }

    pub fn set(self, config: &mut HighlightsConfig, id: Option<String>) {
        match self {
            Self::Ping => config.ping_sound_custom_id = id,
            Self::Live => config.live_sound_custom_id = id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub kind: Kind,
    pub message_id: Option<String>,
    pub channel: String,
    pub sender: String,
    pub title: String,
    pub body: String,
    pub desktop: bool,
}

pub fn target<'a>(tag: &'a str, account: Option<&str>) -> Option<(&'a str, Option<&'a str>)> {
    let (owner, target) = tag.split_once(':')?;
    if owner != account.unwrap_or_default() {
        return None;
    }
    Some(
        target
            .split_once(':')
            .map_or((target, None), |(login, id)| (login, Some(id))),
    )
}

impl Alert {
    pub fn notification(&self, owner: &str) -> gpui_kit::SystemNotification {
        let body = if cfg!(target_os = "linux") {
            self.body
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        } else {
            self.body.clone()
        };
        gpui_kit::SystemNotification {
            tag: match &self.message_id {
                Some(id) => format!("{owner}:{}:{id}", self.channel),
                None => format!("{owner}:{}", self.channel),
            }
            .into(),
            title: self.title.clone().into(),
            body: body.into(),
            actions: Vec::new(),
        }
    }

    pub fn delivery(&self, config: &HighlightsConfig, focused: bool) -> (bool, bool) {
        if config.do_not_disturb_enabled {
            return (false, false);
        }
        let desktop = self.desktop && !focused;
        (desktop, self.kind == Kind::Ping || desktop)
    }
}

pub fn import_sound(path: &Path) -> anyhow::Result<Value> {
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "Choose an audio file");
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "Choose a sound up to 1 MB");
    let mime = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        _ => anyhow::bail!("Choose a WAV, MP3, Ogg Vorbis, FLAC or M4A file"),
    };
    let valid = Decoder::try_from(Cursor::new(bytes.clone()))
        .ok()
        .and_then(|mut d| d.next())
        .is_some();
    anyhow::ensure!(valid, "Could not decode this sound");
    Ok(json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "name": path.file_name().unwrap_or_default().to_string_lossy(),
        "mimeType": mime,
        "data": STANDARD.encode(bytes),
    }))
}

fn embedded(extras: &BackupExtras, id: &str) -> Option<Vec<u8>> {
    let data = extras
        .embedded_sounds
        .iter()
        .find(|s| s["id"].as_str() == Some(id))?
        .get("data")?
        .as_str()?;
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return None;
    }
    STANDARD
        .decode(data)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_BYTES)
}

struct Request {
    id: Option<String>,
    result: futures::channel::oneshot::Sender<Result<(), String>>,
}

pub fn play(
    kind: Kind,
    config: &HighlightsConfig,
) -> futures::channel::oneshot::Receiver<Result<(), String>> {
    static AUDIO: OnceLock<mpsc::SyncSender<Request>> = OnceLock::new();
    let audio = AUDIO.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(2);
        if let Err(error) = std::thread::Builder::new()
            .name("alert-audio".into())
            .spawn(move || audio_worker(rx))
        {
            tracing::warn!(%error, "unable to start audio");
        }
        tx
    });
    let (result, rx) = futures::channel::oneshot::channel();
    let id = if config.use_default_sounds {
        None
    } else {
        kind.id(config).map(str::to_owned)
    };
    let _ = audio.try_send(Request { id, result });
    rx
}

fn audio_worker(rx: mpsc::Receiver<Request>) {
    let mut output = None;
    let mut playing: Option<Player> = None;
    loop {
        let request = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if playing.as_ref().is_none_or(Player::empty) {
                    playing = None;
                    output = None;
                }
                continue;
            }
        };
        let result = (|| -> anyhow::Result<()> {
            let custom = request
                .id
                .as_deref()
                .and_then(|id| embedded(&load_extras(&runtime::config_dir()).ok()?, id))
                .and_then(|bytes| Decoder::try_from(Cursor::new(bytes)).ok());
            let source = match custom {
                Some(decoder) => decoder,
                None => Decoder::try_from(Cursor::new(DEFAULT_SOUND.to_vec()))?,
            };
            if output.is_none() {
                let mut device = DeviceSinkBuilder::open_default_sink()?;
                device.log_on_drop(false);
                output = Some(device);
            }
            let device = output.as_ref().expect("audio device initialized");
            let player = Player::connect_new(device.mixer());
            player.append(source.take_duration(Duration::from_secs(30)));
            playing = Some(player);
            Ok(())
        })();
        if let Err(error) = &result {
            tracing::warn!(%error, "could not play alert");
        }
        let _ = request
            .result
            .send(result.map_err(|error| error.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_delivery_respects_focus_rules_and_do_not_disturb() {
        let mut config = HighlightsConfig::default();
        let mut alert = Alert {
            kind: Kind::Ping,
            message_id: Some("message".into()),
            channel: "one".into(),
            sender: "alice".into(),
            title: "title".into(),
            body: "body".into(),
            desktop: true,
        };
        assert_eq!(alert.delivery(&config, false), (true, true));
        assert_eq!(alert.delivery(&config, true), (false, true));
        alert.desktop = false;
        assert_eq!(alert.delivery(&config, false), (false, true));
        alert.kind = Kind::Live;
        alert.desktop = true;
        assert_eq!(alert.delivery(&config, true), (false, false));
        assert_eq!(alert.delivery(&config, false), (true, true));
        config.do_not_disturb_enabled = true;
        for kind in [Kind::Ping, Kind::Live] {
            alert.kind = kind;
            assert_eq!(alert.delivery(&config, false), (false, false));
        }
    }

    #[test]
    #[ignore = "opens the configured audio device"]
    fn plays_alert_on_configured_device() {
        let result = play(Kind::Ping, &HighlightsConfig::default());
        futures::executor::block_on(result).unwrap().unwrap();
    }

    #[test]
    fn sound_round_trips_through_web_backup_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ping.wav");
        std::fs::write(&path, DEFAULT_SOUND).unwrap();
        let sound = import_sound(&path).unwrap();
        let mut extras = BackupExtras::default();
        extras.embedded_sounds.push(sound.clone());
        assert_eq!(
            embedded(&extras, sound["id"].as_str().unwrap()).unwrap(),
            DEFAULT_SOUND
        );
        std::fs::write(&path, b"bad").unwrap();
        assert!(import_sound(&path).is_err());
        std::fs::write(&path, vec![0; MAX_BYTES + 1]).unwrap();
        assert!(import_sound(&path).is_err());
    }
}
