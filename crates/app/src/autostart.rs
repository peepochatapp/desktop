use anyhow::Result;
use gpui_kit::{App, Global};

pub struct Autostart {
    enabled: bool,
}

impl Global for Autostart {}

impl Autostart {
    pub fn init(cx: &mut App) {
        let enabled = platform::is_enabled();
        if enabled
            && !cfg!(debug_assertions)
            && let Err(error) = platform::enable()
        {
            tracing::warn!(%error, "failed to refresh the startup entry");
        }
        cx.set_global(Self { enabled });
    }

    pub fn enabled(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|state| state.enabled)
    }

    pub fn set(enabled: bool, cx: &mut App) -> Result<()> {
        if enabled {
            platform::enable()?;
        } else {
            platform::disable()?;
        }
        cx.set_global(Self { enabled });
        Ok(())
    }
}

#[cfg(unix)]
fn write_if_changed(path: &std::path::Path, contents: &str) -> Result<()> {
    if std::fs::read(path).is_ok_and(|current| current == contents.as_bytes()) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)?;
    Ok(())
}

#[cfg(unix)]
fn remove_if_present(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result};

    use super::{remove_if_present, write_if_changed};

    fn path() -> Result<PathBuf> {
        Ok(dirs::config_dir()
            .context("Missing configuration directory")?
            .join("autostart/peepochat.desktop"))
    }

    pub fn is_enabled() -> bool {
        path()
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|entry| starts(&entry))
    }

    pub fn enable() -> Result<()> {
        let program = match crate::updates::appimage() {
            Ok(path) => path,
            Err(_) => std::env::current_exe()?,
        };
        write_if_changed(&path()?, &entry(&program)?)
    }

    pub fn disable() -> Result<()> {
        remove_if_present(&path()?)
    }

    fn starts(entry: &str) -> bool {
        !entry.lines().any(|line| {
            line.split_once('=').is_some_and(|(key, value)| {
                matches!(
                    (key.trim(), value.trim()),
                    ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false")
                )
            })
        })
    }

    fn entry(program: &Path) -> Result<String> {
        let program = program
            .to_str()
            .context("The program path is not valid UTF-8")?;
        Ok(format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Peepochat\n\
             Comment=A fully-featured Twitch chat client.\n\
             Exec={}\n\
             Icon=peepochat\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            quote(program)
        ))
    }

    fn quote(program: &str) -> String {
        let mut quoted = String::from("\"");
        for character in program.chars() {
            match character {
                '"' | '`' | '$' => {
                    quoted.push_str(r"\\");
                    quoted.push(character);
                }
                '\\' => quoted.push_str(r"\\\\"),
                '%' => quoted.push_str("%%"),
                '\n' => quoted.push_str(r"\n"),
                '\t' => quoted.push_str(r"\t"),
                '\r' => quoted.push_str(r"\r"),
                _ => quoted.push(character),
            }
        }
        quoted.push('"');
        quoted
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn program_paths_are_escaped_for_desktop_entries() {
            assert_eq!(
                quote("/opt/My Apps/Peepochat.AppImage"),
                r#""/opt/My Apps/Peepochat.AppImage""#
            );
            assert_eq!(quote(r#"/a"$`\%b"#), r#""/a\\"\\$\\`\\\\%%b""#);
        }

        #[test]
        fn entries_disabled_by_the_desktop_count_as_off() {
            let entry = entry(Path::new("/usr/bin/peepochat")).unwrap();
            assert!(entry.contains("\nExec=\"/usr/bin/peepochat\"\n"));
            assert!(starts(&entry));
            assert!(!starts(&format!("{entry}Hidden=true\n")));
            assert!(!starts(&entry.replace("enabled=true", "enabled=false")));
        }

        #[test]
        fn entries_are_written_and_removed() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("autostart/peepochat.desktop");
            remove_if_present(&path).unwrap();
            write_if_changed(&path, "one").unwrap();
            write_if_changed(&path, "two").unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
            remove_if_present(&path).unwrap();
            assert!(!path.exists());
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;

    use anyhow::{Context, Result};

    use super::{remove_if_present, write_if_changed};

    const LABEL: &str = "lol.rcw.peepochat";

    fn path() -> Result<PathBuf> {
        Ok(dirs::home_dir()
            .context("Missing home directory")?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    pub fn is_enabled() -> bool {
        path().is_ok_and(|path| path.is_file())
    }

    pub fn enable() -> Result<()> {
        let program = std::env::current_exe()?;
        let program = program
            .to_str()
            .context("The program path is not valid UTF-8")?
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        write_if_changed(
            &path()?,
            &format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
            ),
        )
    }

    pub fn disable() -> Result<()> {
        remove_if_present(&path()?)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use anyhow::{Context, Result};
    use windows_registry::CURRENT_USER;

    const NAME: &str = "Peepochat";
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    pub fn is_enabled() -> bool {
        let registered = CURRENT_USER
            .open(RUN)
            .is_ok_and(|key| key.get_string(NAME).is_ok());
        let blocked = CURRENT_USER
            .open(APPROVED)
            .and_then(|key| key.get_value(NAME))
            .is_ok_and(|value| value.first().is_some_and(|state| state & 1 == 1));
        registered && !blocked
    }

    pub fn enable() -> Result<()> {
        let program = std::env::current_exe()?;
        let program = program
            .to_str()
            .context("The program path is not valid Unicode")?;
        CURRENT_USER
            .create(RUN)?
            .set_string(NAME, format!("\"{program}\""))?;
        remove(APPROVED)
    }

    pub fn disable() -> Result<()> {
        remove(RUN)?;
        remove(APPROVED)
    }

    fn remove(path: &str) -> Result<()> {
        let key = CURRENT_USER.create(path)?;
        if key.get_type(NAME).is_ok() {
            key.remove_value(NAME)?;
        }
        Ok(())
    }
}
