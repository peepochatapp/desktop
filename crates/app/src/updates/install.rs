use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::Update;
use crate::runtime;

pub(super) async fn run(update: Update) -> Result<PathBuf> {
    install_to(update, destination()?).await
}

async fn install_to(update: Update, destination: PathBuf) -> Result<PathBuf> {
    let parent = destination
        .parent()
        .context("Missing installation directory")?;
    let staging = tempfile::tempdir_in(parent)?;
    let package = staging.path().join("package");
    let mut response = runtime::http()
        .get(&update.url)
        .timeout(Duration::from_secs(600))
        .send()
        .await?
        .error_for_status()?;
    let mut file = tokio::fs::File::create_new(&package).await?;
    let mut hash = Sha256::new();
    let mut received = 0;
    while let Some(chunk) = response.chunk().await? {
        received += chunk.len() as u64;
        ensure!(received <= update.size, "Oversized download");
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    ensure!(
        received == update.size && format_digest(&hash.finalize()) == update.digest,
        "Package verification failed"
    );
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    tokio::task::spawn_blocking(move || {
        apply(&package, &destination)?;
        drop(staging);
        Ok(destination)
    })
    .await?
}

fn format_digest(bytes: &[u8]) -> String {
    bytes.iter().fold(String::from("sha256:"), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(target_os = "linux")]
fn destination() -> Result<PathBuf> {
    let appdir = std::env::var_os("APPDIR").context("Not running an AppImage")?;
    ensure!(
        std::env::current_exe()?.starts_with(std::fs::canonicalize(appdir)?),
        "Invalid AppImage directory"
    );
    Ok(std::fs::canonicalize(
        std::env::var_os("APPIMAGE").context("Missing AppImage path")?,
    )?)
}

#[cfg(target_os = "linux")]
fn apply(package: &Path, destination: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(package, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(package, destination)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn destination() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let bundle = exe.ancestors().nth(3).context("Missing app bundle")?;
    ensure!(
        bundle.extension().is_some_and(|e| e == "app") && exe.ends_with("Contents/MacOS/peepochat"),
        "Invalid app bundle"
    );
    Ok(bundle.to_owned())
}

#[cfg(target_os = "macos")]
fn apply(package: &Path, destination: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let staging = package.parent().context("Missing staging directory")?;
    let status = std::process::Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(package)
        .arg(staging)
        .status()?;
    let bundle = staging.join("Peepochat.app");
    ensure!(
        status.success() && bundle.join("Contents/MacOS/peepochat").is_file(),
        "Invalid app archive"
    );
    let from = CString::new(bundle.as_os_str().as_bytes())?;
    let to = CString::new(destination.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn destination() -> Result<PathBuf> {
    let dir = runtime::cache_dir().join("updates");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("Peepochat-setup.exe"))
}

#[cfg(target_os = "windows")]
fn apply(package: &Path, destination: &Path) -> Result<()> {
    std::fs::rename(package, destination)?;
    std::process::Command::new(destination)
        .args(["/P", "/R"])
        .spawn()?;
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::{io::AsyncReadExt, net::TcpListener};

    #[test]
    fn formats_digest_as_lowercase_hex() {
        assert_eq!(
            format_digest(&Sha256::digest(b"abc")),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn replaces_only_after_size_and_hash_match() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Peepochat.AppImage");
        std::fs::write(&path, b"old").unwrap();
        for (size, expected, valid) in [
            (2, "new", false),
            (4, "new", false),
            (3, "bad", false),
            (3, "new", true),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/asset", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let _ = client.read(&mut request).await.unwrap();
                client
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew",
                    )
                    .await
                    .unwrap();
            });
            let update = Update {
                version: semver::Version::new(1, 0, 0),
                url,
                size,
                digest: format_digest(&Sha256::digest(expected)),
            };
            assert_eq!(install_to(update, path.clone()).await.is_ok(), valid);
            server.await.unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap(),
                if valid { b"new" } else { b"old" }
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        assert_ne!(path.metadata().unwrap().permissions().mode() & 0o100, 0);
    }
}
