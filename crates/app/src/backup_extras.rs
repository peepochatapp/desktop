use peepochat_config::BackupExtras;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const BACKUP_EXTRAS_FILE_NAME: &str = "backup-extras.json";

fn extras_path(dir: &Path) -> PathBuf {
    dir.join(BACKUP_EXTRAS_FILE_NAME)
}

pub(crate) fn load_extras(dir: &Path) -> io::Result<BackupExtras> {
    let bytes = match fs::read(extras_path(dir)) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BackupExtras::default()),
        Err(err) => return Err(err),
    };
    let value: Value = serde_json::from_slice(&bytes)?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid backup extras",
        ));
    }
    Ok(BackupExtras {
        embedded_sounds: value
            .get("embeddedSounds")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        tts: value.get("tts").filter(|tts| tts.is_object()).cloned(),
    })
}

pub(crate) fn save_extras(dir: &Path, extras: &BackupExtras) -> io::Result<()> {
    if extras.embedded_sounds.is_empty() && extras.tts.is_none() {
        return clear_extras(dir);
    }
    fs::create_dir_all(dir)?;
    let payload = serde_json::to_vec_pretty(&json!({
        "embeddedSounds": extras.embedded_sounds,
        "tts": extras.tts,
    }))
    .map_err(io::Error::other)?;
    let temp = dir.join(format!("{BACKUP_EXTRAS_FILE_NAME}.tmp"));
    {
        let mut file = fs::File::create(&temp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }
    fs::rename(&temp, extras_path(dir))
}

pub(crate) fn clear_extras(dir: &Path) -> io::Result<()> {
    match fs::remove_file(extras_path(dir)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extras_round_trip_and_clear() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(load_extras(dir.path()).unwrap(), BackupExtras::default());
        let extras = BackupExtras {
            embedded_sounds: vec![
                json!({"id": "a", "name": "ping", "mimeType": "audio/mpeg", "data": "AA=="}),
            ],
            tts: Some(json!({"assignments": [{"login": "bob"}], "soundEffects": []})),
        };
        save_extras(dir.path(), &extras).expect("save");
        assert_eq!(load_extras(dir.path()).unwrap(), extras);
        save_extras(dir.path(), &BackupExtras::default()).expect("clear");
        assert!(!extras_path(dir.path()).exists());
        clear_extras(dir.path()).expect("clear missing");
    }
}
