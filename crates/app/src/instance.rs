use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_channel::Receiver;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::runtime;

const NAME: &str = if cfg!(debug_assertions) {
    "instance-dev"
} else {
    "instance"
};
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(3);
const HANDOVER_RETRY: Duration = Duration::from_millis(100);
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);

pub enum Instance {
    Primary {
        _lock: Option<File>,
        launches: Receiver<()>,
    },
    Running,
}

pub fn claim(dir: &Path) -> Instance {
    let deadline = Instant::now() + HANDOVER_TIMEOUT;
    let lock = loop {
        match lock(dir) {
            Ok(Some(lock)) => break Some(lock),
            Ok(None) => {
                if channel::ask_to_show(dir).is_ok() {
                    return Instance::Running;
                }
                if Instant::now() >= deadline {
                    tracing::warn!("another instance is running but did not respond");
                    break None;
                }
                std::thread::sleep(HANDOVER_RETRY);
            }
            Err(error) => {
                tracing::warn!(%error, "could not check for a running instance");
                break None;
            }
        }
    };
    let (sender, launches) = async_channel::bounded(1);
    if lock.is_some() {
        let _guard = runtime::handle().enter();
        match channel::Listener::bind(dir) {
            Ok(listener) => {
                runtime::spawn(async move {
                    if let Err(error) = listener.serve(sender).await {
                        tracing::warn!(%error, "stopped listening for other launches");
                    }
                });
            }
            Err(error) => tracing::warn!(%error, "could not listen for other launches"),
        }
    }
    Instance::Primary {
        _lock: lock,
        launches,
    }
}

fn lock(dir: &Path) -> Result<Option<File>> {
    std::fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(NAME).with_extension("lock"))
        .context("Could not open the instance lock")?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn channel_name(dir: &Path) -> String {
    let digest = Sha256::digest(dir.as_os_str().as_encoded_bytes());
    let id: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("peepochat-{NAME}-{id}")
}

async fn acknowledge(mut stream: impl AsyncRead + AsyncWrite + Unpin) {
    let _ = tokio::time::timeout(REPLY_TIMEOUT, async {
        stream.write_all(&[1]).await?;
        stream.flush().await?;
        stream.read(&mut [0]).await
    })
    .await;
}

#[cfg(unix)]
mod channel {
    use std::io::{self, Read};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

    use async_channel::{Sender, TrySendError};
    use tokio::net::UnixListener;

    use super::{REPLY_TIMEOUT, acknowledge, channel_name};

    pub fn path(dir: &Path) -> PathBuf {
        dirs::runtime_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(channel_name(dir))
            .with_extension("sock")
    }

    pub fn ask_to_show(dir: &Path) -> io::Result<()> {
        let mut stream = UnixStream::connect(path(dir))?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        stream.read_exact(&mut [0])
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn bind(dir: &Path) -> io::Result<Self> {
            let path = path(dir);
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            UnixListener::bind(path).map(Self)
        }

        pub async fn serve(self, launches: Sender<()>) -> io::Result<()> {
            loop {
                let (stream, _) = self.0.accept().await?;
                if let Err(TrySendError::Closed(())) = launches.try_send(()) {
                    return Ok(());
                }
                tokio::spawn(acknowledge(stream));
            }
        }
    }
}

#[cfg(windows)]
mod channel {
    use std::io::{self, Read};
    use std::path::Path;

    use async_channel::{Sender, TrySendError};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    use super::{acknowledge, channel_name};

    fn name(dir: &Path) -> String {
        format!(r"\\.\pipe\{}", channel_name(dir))
    }

    pub fn ask_to_show(dir: &Path) -> io::Result<()> {
        let mut pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name(dir))?;
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        pipe.read_exact(&mut [0])
    }

    pub struct Listener {
        name: String,
        server: NamedPipeServer,
    }

    impl Listener {
        pub fn bind(dir: &Path) -> io::Result<Self> {
            let name = name(dir);
            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)?;
            Ok(Self { name, server })
        }

        pub async fn serve(mut self, launches: Sender<()>) -> io::Result<()> {
            loop {
                self.server.connect().await?;
                let next = ServerOptions::new().create(&self.name)?;
                let stream = std::mem::replace(&mut self.server, next);
                if let Err(TrySendError::Closed(())) = launches.try_send(()) {
                    return Ok(());
                }
                tokio::spawn(acknowledge(stream));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_hands_over_until_the_first_exits() {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let Instance::Primary { _lock, launches } = claim(dir.path()) else {
            panic!("the first launch should be the primary instance")
        };
        assert!(launches.try_recv().is_err());
        assert!(matches!(claim(dir.path()), Instance::Running));
        assert!(launches.recv_blocking().is_ok());

        launches.close();
        let exiting = std::thread::spawn(move || {
            std::thread::sleep(HANDOVER_RETRY * 3);
            drop(_lock);
        });
        assert!(matches!(
            claim(dir.path()),
            Instance::Primary { _lock: Some(_), .. }
        ));
        exiting.join().unwrap();
        #[cfg(unix)]
        std::fs::remove_file(channel::path(dir.path())).unwrap();
    }
}
