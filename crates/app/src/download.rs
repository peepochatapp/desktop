use std::fmt::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::runtime;

pub async fn verified(
    url: &str,
    size: u64,
    digest: &str,
    timeout: Duration,
    path: &Path,
) -> Result<()> {
    let mut response = runtime::http()
        .get(url)
        .timeout(timeout)
        .send()
        .await?
        .error_for_status()?;
    let mut file = tokio::fs::File::create_new(path).await?;
    let mut hash = Sha256::new();
    let mut received = 0;
    while let Some(chunk) = response.chunk().await? {
        received += chunk.len() as u64;
        ensure!(received <= size, "Oversized download");
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    ensure!(
        received == size && format_digest(&hash.finalize()) == digest,
        "Download verification failed"
    );
    file.flush().await?;
    file.sync_all().await?;
    Ok(())
}

pub fn format_digest(bytes: &[u8]) -> String {
    bytes.iter().fold(String::from("sha256:"), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_digest_as_lowercase_hex() {
        assert_eq!(
            format_digest(&Sha256::digest(b"abc")),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
