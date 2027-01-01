mod install;

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gpui_kit::{App, Global};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{runtime, ui_state::UiPrefs};

const API: &str = "https://api.github.com/repos/peepochatapp/desktop/releases";
pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Nightly,
}

impl Channel {
    pub fn installed() -> Self {
        if cfg!(nightly_build) {
            Self::Nightly
        } else {
            Self::Stable
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }

    fn accepts(self, version: &Version) -> bool {
        if !version.build.is_empty() {
            return false;
        }
        match self {
            Self::Stable => version.pre.is_empty(),
            Self::Nightly => {
                matches!(version.pre.as_str().split('.').collect::<Vec<_>>().as_slice(),
                ["nightly", date, run] if date.len() == 8 && date.parse::<u32>().is_ok() && run.parse::<u64>().is_ok())
            }
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
}

#[derive(Clone)]
pub struct Update {
    pub version: Version,
    url: String,
    digest: String,
    size: u64,
}

fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64.AppImage"),
        ("windows", "x86_64") => Some("windows-x64-setup.exe"),
        ("macos", "aarch64") => Some("macos-arm64.zip"),
        _ => None,
    }
}

fn select(
    releases: Vec<Release>,
    channel: Channel,
    current: &Version,
    target: &str,
) -> Result<Option<Update>> {
    let newest = releases
        .into_iter()
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            (!r.draft
                && r.prerelease == (channel == Channel::Nightly)
                && channel.accepts(&version)
                && version > *current)
                .then_some((version, r.assets))
        })
        .max_by(|a, b| a.0.cmp(&b.0));
    let Some((version, assets)) = newest else {
        return Ok(None);
    };
    let name = format!("Peepochat-{version}-{target}");
    let asset = assets
        .into_iter()
        .find(|a| a.name == name)
        .context("Missing release package")?;
    let digest = asset.digest.context("Missing release digest")?;
    ensure!(
        digest
            .strip_prefix("sha256:")
            .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())),
        "Invalid release digest"
    );
    ensure!(
        (1..=512 * 1024 * 1024).contains(&asset.size),
        "Invalid package size"
    );
    Ok(Some(Update {
        url: format!("{RELEASES}/download/v{version}/{name}"),
        version,
        digest,
        size: asset.size,
    }))
}

async fn check(channel: Channel) -> Result<Option<Update>> {
    let current = Version::parse(runtime::APP_VERSION)?;
    let target = platform().context("Unsupported platform")?;
    let http = runtime::http();
    let releases = match channel {
        Channel::Stable => {
            let response = http.get(format!("{API}/latest")).send().await?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            vec![response.error_for_status()?.json().await?]
        }
        Channel::Nightly => {
            http.get(format!("{API}?per_page=100"))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?
        }
    };
    select(releases, channel, &current, target)
}

#[cfg(target_os = "linux")]
pub use install::destination as appimage;

pub enum Status {
    Idle,
    Checking,
    Current(chrono::DateTime<chrono::Local>),
    Available(Update),
    Installing,
    CheckFailed,
    InstallFailed,
}

impl Global for Status {}

struct Updated(Version);

impl Global for Updated {}

pub fn release_url(version: &Version) -> String {
    format!("{RELEASES}/tag/v{version}")
}

fn was_updated(last: Option<&str>, had_saved_state: bool, current: &Version) -> bool {
    match last.and_then(|last| Version::parse(last).ok()) {
        Some(last) => *current > last,
        None => had_saved_state,
    }
}

fn detect_update(current: Version, cx: &mut App) {
    let last = UiPrefs::state(cx).last_version.as_deref();
    if was_updated(last, UiPrefs::had_saved_state(cx), &current) {
        cx.set_global(Updated(current));
    } else {
        record_version(&current, cx);
    }
}

fn record_version(version: &Version, cx: &mut App) {
    UiPrefs::update(cx, |prefs| prefs.last_version = Some(version.to_string()));
}

pub fn take_updated(cx: &mut App) -> Option<Version> {
    if !cx.has_global::<Updated>() {
        return None;
    }
    let Updated(version) = cx.remove_global::<Updated>();
    record_version(&version, cx);
    Some(version)
}

#[cfg(test)]
pub(crate) fn available_fixture() -> Status {
    Status::Available(Update {
        version: Version::parse("0.2.0-nightly.20261215.123").unwrap(),
        url: String::new(),
        digest: String::new(),
        size: 0,
    })
}

pub fn init(cx: &mut App) {
    cx.set_global(Status::Idle);
    if !cfg!(debug_assertions) {
        match Version::parse(runtime::APP_VERSION) {
            Ok(current) => detect_update(current, cx),
            Err(error) => tracing::error!(%error, "invalid app version"),
        }
        automatic_check(cx);
        cx.spawn(async |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(6 * 3600))
                    .await;
                cx.update(automatic_check);
            }
        })
        .detach();
    }
}

fn automatic_check(cx: &mut App) {
    if UiPrefs::state(cx).automatic_update_checks {
        refresh(cx);
    }
}

pub fn select_channel(channel: Channel, cx: &mut App) {
    if UiPrefs::state(cx).update_channel == channel
        || matches!(cx.global::<Status>(), Status::Installing)
    {
        return;
    }
    UiPrefs::update(cx, |prefs| prefs.update_channel = channel);
    refresh(cx);
}

pub fn refresh(cx: &mut App) {
    if matches!(
        cx.try_global::<Status>(),
        Some(Status::Checking | Status::Installing)
    ) {
        return;
    }
    let channel = UiPrefs::state(cx).update_channel;
    cx.set_global(Status::Checking);
    cx.spawn(async move |cx| {
        let result = runtime::spawn(check(channel))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
        cx.update(|cx| {
            if UiPrefs::state(cx).update_channel != channel {
                cx.set_global(Status::Idle);
                refresh(cx);
                return;
            }
            cx.set_global(match result {
                Ok(Some(update)) => Status::Available(update),
                Ok(None) => Status::Current(chrono::Local::now()),
                Err(error) => {
                    tracing::warn!(%error, "update check failed");
                    Status::CheckFailed
                }
            });
        });
    })
    .detach();
}

pub fn install(expected: &Version, cx: &mut App) {
    let Status::Available(update) = cx.global::<Status>() else {
        return;
    };
    if update.version != *expected {
        return;
    }
    let update = update.clone();
    cx.set_global(Status::Installing);
    cx.spawn(async move |cx| {
        let result = runtime::spawn(install::run(update))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
        cx.update(|cx| match result {
            Ok(path) => {
                #[cfg(not(target_os = "windows"))]
                {
                    cx.set_restart_path(path);
                    cx.restart();
                }
                #[cfg(target_os = "windows")]
                {
                    let _ = path;
                    cx.quit();
                }
            }
            Err(error) => {
                tracing::warn!(%error, "update installation failed");
                cx.set_global(Status::InstallFailed);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: &str = "linux-x86_64.AppImage";

    #[gpui_kit::test]
    fn automatic_checks_respect_opt_out(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            UiPrefs::init(crate::ui_state::UiStateStore::new(dir.path().into()), cx);
            UiPrefs::update(cx, |prefs| prefs.automatic_update_checks = false);
            cx.set_global(Status::Idle);
            automatic_check(cx);
            assert!(matches!(cx.global::<Status>(), Status::Idle));
        });
    }

    #[gpui_kit::test]
    fn stale_action_cannot_install_a_different_release(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(available_fixture());
            install(&Version::new(1, 0, 0), cx);
            assert!(matches!(cx.global::<Status>(), Status::Available(_)));
        });
    }

    #[test]
    fn only_newer_versions_count_as_updates() {
        let current = Version::parse("1.0.1-nightly.20270102.10").unwrap();
        for (last, had_saved_state, expected) in [
            (Some("1.0.0"), true, true),
            (Some("1.0.1-nightly.20270102.9"), true, true),
            (Some("1.0.1-nightly.20270102.10"), true, false),
            (Some("1.0.1"), true, false),
            (Some("invalid"), true, true),
            (None, true, true),
            (None, false, false),
        ] {
            assert_eq!(
                was_updated(last, had_saved_state, &current),
                expected,
                "{last:?}"
            );
        }
    }

    #[gpui_kit::test]
    fn an_update_is_recorded_once_it_has_been_announced(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            UiPrefs::init(crate::ui_state::UiStateStore::new(dir.path().into()), cx);
            detect_update(Version::new(1, 0, 0), cx);
            assert_eq!(take_updated(cx), None);
            assert_eq!(UiPrefs::state(cx).last_version.as_deref(), Some("1.0.0"));

            let next = Version::new(1, 1, 0);
            detect_update(next.clone(), cx);
            assert_eq!(UiPrefs::state(cx).last_version.as_deref(), Some("1.0.0"));
            assert_eq!(take_updated(cx), Some(next));
            assert_eq!(UiPrefs::state(cx).last_version.as_deref(), Some("1.1.0"));
            assert_eq!(take_updated(cx), None);
        });
    }

    #[test]
    fn release_url_points_to_the_version_tag() {
        let version = Version::parse("1.0.1-nightly.20270102.10").unwrap();
        assert_eq!(
            release_url(&version),
            "https://github.com/peepochatapp/desktop/releases/tag/v1.0.1-nightly.20270102.10"
        );
    }

    fn release(version: &str) -> Release {
        Release {
            tag_name: format!("v{version}"),
            prerelease: version.contains('-'),
            draft: false,
            assets: vec![Asset {
                name: format!("Peepochat-{version}-{TARGET}"),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
                size: 1024,
            }],
        }
    }

    fn offered(current: &str, channel: Channel, versions: &[&str]) -> Option<String> {
        let releases = versions.iter().map(|v| release(v)).collect();
        select(releases, channel, &Version::parse(current).unwrap(), TARGET)
            .unwrap()
            .map(|u| u.version.to_string())
    }

    #[test]
    fn stable_waits_for_promotion_without_downgrading() {
        let current = "0.2.0-nightly.20261213.5";
        for versions in [&[][..], &["0.1.9", "0.2.0-nightly.20261214.6"]] {
            assert_eq!(offered(current, Channel::Stable, versions), None);
        }
        assert_eq!(
            offered(current, Channel::Stable, &["0.2.0"]).as_deref(),
            Some("0.2.0")
        );
        assert_eq!(offered("0.2.0", Channel::Stable, &["0.2.0"]), None);
    }

    #[test]
    fn nightly_uses_numeric_order_and_excludes_other_channels() {
        let latest = "0.2.0-nightly.20261214.10";
        let versions = [
            "0.2.0",
            latest,
            "0.2.0-nightly.20261214.9",
            "0.3.0-beta.1",
            "0.4.0-nightly.bad",
        ];
        assert_eq!(
            offered("0.1.0", Channel::Nightly, &versions).as_deref(),
            Some(latest)
        );
        assert_eq!(offered(latest, Channel::Nightly, &versions), None);
        assert_eq!(offered("0.2.0", Channel::Nightly, &versions), None);
    }

    #[test]
    fn ignores_drafts_and_requires_exact_package_and_digest() {
        let current = Version::new(0, 1, 0);
        let check = |r| select(vec![r], Channel::Stable, &current, TARGET);
        let mut r = release("0.2.0");
        r.draft = true;
        assert!(check(r).unwrap().is_none());
        let mut r = release("0.2.0");
        r.assets[0].name.push_str(".exe");
        assert!(check(r).is_err());
        let mut r = release("0.2.0");
        r.assets[0].digest = None;
        assert!(check(r).is_err());
        assert_eq!(
            check(release("0.2.0")).unwrap().unwrap().url,
            format!("{RELEASES}/download/v0.2.0/Peepochat-0.2.0-{TARGET}")
        );
    }
}
