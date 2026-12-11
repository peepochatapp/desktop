use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyElement, App, AppContext, Context, ExternalPaths, FontWeight, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use peepochat_config::{
    BackupExtras, BackupPreview, BackupPreviewSidebarItem, export_config_backup,
    format_backup_meta, merge_restored_config, parse_backup_payload, parse_backup_preview,
};
use serde_json::{Value, json};

use super::widgets::{icon_tile, row_text, section, tab};
use super::{PendingImport, SettingsDialog, SettingsEvent};
use crate::chat::row::lucide;
use crate::runtime;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, apply_theme};
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, surface};
use crate::ui::text::{RADIUS_LG_INNER, ShadcnRadius, TailwindText};
use crate::ui_state::{UiPrefs, UiState};

const BACKUP_EXTRAS_FILE_NAME: &str = "backup-extras.json";
const MAX_VISIBLE_SIDEBAR_ITEMS: usize = 6;

const INCLUDED_IN_BACKUP: [(&str, &str, &str); 3] = [
    (
        "user",
        "Account",
        "Your Twitch ID, display name, and profile image.",
    ),
    (
        "hash",
        "Channels",
        "Your channel list, splits, and sidebar order.",
    ),
    (
        "sliders-horizontal",
        "Preferences",
        "Appearance, chat, and notification settings.",
    ),
];

fn extras_path(dir: &Path) -> PathBuf {
    dir.join(BACKUP_EXTRAS_FILE_NAME)
}

fn load_extras(dir: &Path) -> BackupExtras {
    let Some(value) = fs::read(extras_path(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return BackupExtras::default();
    };
    BackupExtras {
        embedded_sounds: value
            .get("embeddedSounds")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        tts: value.get("tts").filter(|tts| tts.is_object()).cloned(),
    }
}

fn save_extras(dir: &Path, extras: &BackupExtras) -> io::Result<()> {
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

fn clear_extras(dir: &Path) -> io::Result<()> {
    match fs::remove_file(extras_path(dir)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn backup_file_name() -> String {
    format!(
        "peepochat-backup-{}.json",
        chrono::Local::now().format("%Y-%m-%d")
    )
}

fn summary_label(text: &str, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    div()
        .flex_shrink_0()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.muted_foreground)
        .child(text.to_uppercase())
        .into_any_element()
}

fn summary_row(label: &str, value: String, muted: bool, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap_3()
        .child(summary_label(label, cx))
        .child(
            div()
                .truncate()
                .tw_text_sm()
                .map(|this| {
                    if muted {
                        this.text_color(palette.muted_foreground)
                    } else {
                        this.font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                    }
                })
                .child(value),
        )
        .into_any_element()
}

fn preview_summary(preview: &BackupPreview, cx: &App) -> AnyElement {
    let palette = *cx.palette();
    let from = preview
        .account_display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or(preview.account_login.as_deref())
        .map(str::to_owned);
    let meta = format_backup_meta(
        preview.exported_at.as_deref(),
        preview.app_version.as_deref(),
    );
    let chip = || {
        div()
            .flex()
            .items_center()
            .gap_1()
            .max_w_full()
            .tw_rounded_md()
            .bg(palette.muted.opacity(0.6))
            .px_2()
            .py_1()
            .tw_text_xs()
            .text_color(palette.foreground)
    };
    let channels: AnyElement = if preview.channel_count == 0 {
        div()
            .mt_1p5()
            .tw_text_sm()
            .text_color(palette.muted_foreground)
            .child("None")
            .into_any_element()
    } else {
        let hidden = preview
            .sidebar_items
            .len()
            .saturating_sub(MAX_VISIBLE_SIDEBAR_ITEMS);
        div()
            .mt_1p5()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .children(
                preview
                    .sidebar_items
                    .iter()
                    .take(MAX_VISIBLE_SIDEBAR_ITEMS)
                    .map(|item| match item {
                        BackupPreviewSidebarItem::Channel { name } => chip()
                            .child(
                                lucide("hash")
                                    .size(px(12.))
                                    .text_color(palette.muted_foreground),
                            )
                            .child(name.clone())
                            .into_any_element(),
                        BackupPreviewSidebarItem::Split { names } => chip()
                            .child(
                                lucide("columns-2")
                                    .size(px(12.))
                                    .text_color(palette.primary),
                            )
                            .child(div().truncate().child(names.join(" · ")))
                            .into_any_element(),
                    }),
            )
            .when(hidden > 0, |this| {
                this.child(
                    div()
                        .px_1p5()
                        .py_1()
                        .tw_text_xs()
                        .text_color(palette.muted_foreground)
                        .child(format!("+{hidden} more")),
                )
            })
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .when_some(from, |this, from| {
            this.child(summary_row("From", from, false, cx))
        })
        .when_some(meta, |this, meta| {
            this.child(summary_row("Backup", meta, true, cx))
        })
        .child(summary_row(
            "Ping rules",
            preview.ping_rule_count.to_string(),
            false,
            cx,
        ))
        .child(div().child(summary_label("Channels", cx)).child(channels))
        .into_any_element()
}

impl SettingsDialog {
    fn export_backup(&mut self, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        let config = self.config(cx).clone();
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let receiver = cx.prompt_for_new_path(&directory, Some(&backup_file_name()));
        self.data_busy = true;
        cx.notify();
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(path))) => Some(path),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "save dialog failed");
                    None
                }
                _ => None,
            };
            let result = match path {
                Some(path) => Some(
                    cx.background_spawn(async move {
                        let extras = load_extras(&runtime::config_dir());
                        let payload = export_config_backup(&config, runtime::APP_VERSION, &extras);
                        fs::write(&path, payload)
                    })
                    .await,
                ),
                None => None,
            };
            let _ = this.update(cx, |dialog, cx| {
                dialog.data_busy = false;
                match result {
                    Some(Ok(())) => dialog.notice(NoticeLevel::Success, "Backup exported", cx),
                    Some(Err(error)) => dialog.notice(
                        NoticeLevel::Error,
                        format!("Backup export failed: {error}"),
                        cx,
                    ),
                    None => {}
                }
                cx.notify();
            });
        }));
    }

    fn choose_import_file(&mut self, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a backup file".into()),
        });
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |dialog, cx| dialog.load_import_file(path, cx));
        }));
    }

    fn load_import_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let payload = fs::read_to_string(&path).map_err(|error| error.to_string())?;
                    let preview =
                        parse_backup_preview(&payload).map_err(|error| error.to_string())?;
                    Ok::<_, String>((payload, preview))
                })
                .await;
            let _ = this.update(cx, |dialog, cx| {
                match result {
                    Ok((payload, preview)) => {
                        dialog.pending_import = Some(PendingImport {
                            file_name,
                            payload,
                            preview,
                        })
                    }
                    Err(error) => dialog.notice(
                        NoticeLevel::Error,
                        format!("Could not read backup file: {error}"),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
    }

    fn confirm_import(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_import.as_ref() else {
            return;
        };
        let parsed = match parse_backup_payload(&pending.payload) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.notice(NoticeLevel::Error, format!("Restore failed: {error}"), cx);
                return;
            }
        };
        let merged =
            merge_restored_config(parsed.config, self.config(cx), &runtime::twitch_client_id());
        let extras = parsed.extras;
        self.data_busy = true;
        cx.notify();
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move { save_extras(&runtime::config_dir(), &extras) })
                .await;
            let _ = this.update(cx, |dialog, cx| {
                dialog.data_busy = false;
                if let Err(error) = saved {
                    tracing::error!(%error, "failed to store backup extras");
                }
                dialog
                    .session
                    .update(cx, |session, cx| session.restore_config(merged, cx));
                dialog.pending_import = None;
                dialog.notice(NoticeLevel::Success, "Your backup has been restored.", cx);
                cx.notify();
            });
        }));
    }

    fn delete_all_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.data_busy = true;
        if let Err(error) = clear_extras(&runtime::config_dir()) {
            tracing::error!(%error, "failed to remove backup extras");
        }
        self.session
            .update(cx, |session, cx| session.delete_all_data(cx));
        let defaults = UiState::default();
        UiPrefs::update(cx, |state| {
            state.theme_mode = defaults.theme_mode;
            state.color_scheme = defaults.color_scheme;
        });
        apply_theme(
            defaults.theme_mode,
            defaults.color_scheme,
            window.appearance(),
            Some(window),
            cx,
        );
        self.data_busy = false;
        self.confirming_delete = false;
        cx.emit(SettingsEvent::Dismiss);
    }

    fn render_export_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let busy = self.data_busy;
        let mut included = div().mt_2().grid().grid_cols(2).gap_x_4().gap_y_2p5();
        for (icon, title, description) in INCLUDED_IN_BACKUP {
            included = included.child(
                div()
                    .flex()
                    .min_w_0()
                    .gap_2p5()
                    .child(
                        lucide(icon)
                            .mt(px(1.))
                            .size(px(14.))
                            .flex_shrink_0()
                            .text_color(palette.muted_foreground),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .tw_text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.foreground)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .tw_text_xs()
                                    .text_color(palette.muted_foreground)
                                    .child(description),
                            ),
                    ),
            );
        }
        div()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.border)
            .bg(palette.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .child(icon_tile("archive", false, cx))
                    .child(row_text(
                        "Export a backup",
                        Some("Save your whole setup as a single file to keep a copy or move to another device."),
                        cx,
                    ))
                    .child(
                        disabled_when(button("settings-export", ButtonVariant::Outline, ButtonSize::Sm, cx), busy)
                            .when(!busy, |this| {
                                this.on_click(cx.listener(|dialog, _, _, cx| dialog.export_backup(cx)))
                            })
                            .child(lucide("download").size(px(14.)))
                            .child(if busy { "Exporting…" } else { "Export" }),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(palette.border)
                    .bg(palette.muted.opacity(0.2))
                    .rounded_b(RADIUS_LG_INNER)
                    .p_3()
                    .child(summary_label("What's included", cx))
                    .child(included)
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .gap_2()
                            .border_t_1()
                            .border_color(palette.border.opacity(0.6))
                            .pt_2p5()
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child(lucide("shield-check").mt(px(1.)).size(px(14.)).flex_shrink_0())
                            .child(
                                "Sign-in tokens are never saved in backups. You'll need to sign in again when restoring on a new device.",
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        if let Some(pending) = &self.pending_import {
            let busy = self.data_busy;
            return div()
                .overflow_hidden()
                .tw_rounded_lg()
                .border_1()
                .border_color(palette.border)
                .bg(palette.background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .border_b_1()
                        .border_color(palette.border)
                        .px_3()
                        .py_2p5()
                        .child(icon_tile("file-braces", false, cx))
                        .child(row_text("Peepochat backup", Some(&pending.file_name), cx)),
                )
                .child(div().p_3().child(preview_summary(&pending.preview, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .border_t_1()
                        .border_color(palette.border)
                        .bg(palette.muted.opacity(0.2))
                        .rounded_b(RADIUS_LG_INNER)
                        .px_3()
                        .py_2p5()
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .tw_text_xs()
                                .text_color(palette.muted_foreground)
                                .child(lucide("info").mt(px(1.)).size(px(14.)).flex_shrink_0())
                                .child(
                                    "All of your current settings will be replaced. You'll stay signed in if the backup is from the account you're using now.",
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_2()
                                .child(
                                    disabled_when(
                                        button("settings-import-cancel", ButtonVariant::Outline, ButtonSize::Sm, cx),
                                        busy,
                                    )
                                    .when(!busy, |this| {
                                        this.on_click(cx.listener(|dialog, _, _, cx| {
                                            dialog.pending_import = None;
                                            cx.notify();
                                        }))
                                    })
                                    .child("Cancel"),
                                )
                                .child(
                                    disabled_when(
                                        button("settings-import-confirm", ButtonVariant::Default, ButtonSize::Sm, cx),
                                        busy,
                                    )
                                    .when(!busy, |this| {
                                        this.on_click(cx.listener(|dialog, _, _, cx| dialog.confirm_import(cx)))
                                    })
                                    .child(lucide("download").size(px(14.)))
                                    .child(if busy { "Restoring…" } else { "Restore backup" }),
                                ),
                        ),
                )
                .into_any_element();
        }
        surface("settings-import-drop")
            .colors(palette.background, palette.muted.opacity(0.2))
            .border_colors(palette.border, palette.foreground.opacity(0.25))
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .tw_rounded_lg()
            .border_1()
            .border_dashed()
            .px_4()
            .py_6()
            .cursor_pointer()
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .border_color(palette.primary)
                    .bg(palette.primary.opacity(0.05))
            })
            .on_drop(cx.listener(|dialog, paths: &ExternalPaths, _, cx| {
                if let Some(path) = paths.paths().first() {
                    dialog.load_import_file(path.clone(), cx);
                }
            }))
            .on_click(cx.listener(|dialog, _, _, cx| dialog.choose_import_file(cx)))
            .child(
                div()
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(palette.muted)
                    .text_color(palette.muted_foreground)
                    .child(lucide("upload").size(px(16.))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .tw_text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child("Choose a backup file"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw_text_xs()
                            .text_color(palette.muted_foreground)
                            .child("Or drag one here. Compatible with Peepochat backups."),
                    ),
            )
            .into_any_element()
    }

    fn render_delete_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let confirming = self.confirming_delete;
        let busy = self.data_busy;
        div()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.destructive.opacity(0.3))
            .bg(palette.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .child(icon_tile("triangle-alert", true, cx))
                    .child(row_text(
                        "Delete all data",
                        Some("Removes your settings, channels, and sign-in from this device."),
                        cx,
                    ))
                    .when(!confirming, |this| {
                        this.child(
                            button("settings-delete", ButtonVariant::Destructive, ButtonSize::Sm, cx)
                                .on_click(cx.listener(|dialog, _, _, cx| {
                                    dialog.confirming_delete = true;
                                    cx.notify();
                                }))
                                .child(lucide("trash").size(px(14.)))
                                .child("Delete"),
                        )
                    }),
            )
            .when(confirming, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_x_3()
                        .gap_y_2()
                        .border_t_1()
                        .border_color(palette.destructive.opacity(0.2))
                        .bg(palette.destructive.opacity(0.05))
                        .rounded_b(RADIUS_LG_INNER)
                        .px_3()
                        .py_2p5()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .tw_text_xs()
                                .text_color(palette.destructive)
                                .child("This can't be undone. Export a backup first if you might want your setup back."),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .gap_2()
                                .child(
                                    disabled_when(
                                        button("settings-delete-cancel", ButtonVariant::Outline, ButtonSize::Sm, cx),
                                        busy,
                                    )
                                    .on_click(cx.listener(|dialog, _, _, cx| {
                                        dialog.confirming_delete = false;
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                                )
                                .child(
                                    disabled_when(
                                        button("settings-delete-confirm", ButtonVariant::Destructive, ButtonSize::Sm, cx),
                                        busy,
                                    )
                                    .when(!busy, |this| {
                                        this.on_click(
                                            cx.listener(|dialog, _, window, cx| dialog.delete_all_data(window, cx)),
                                        )
                                    })
                                    .child(lucide("trash").size(px(14.)))
                                    .child(if busy { "Deleting…" } else { "Delete everything" }),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_data(&mut self, cx: &mut Context<Self>) -> AnyElement {
        tab(vec![
            section("Backup", None, self.render_export_card(cx), cx),
            section(
                "Restore",
                Some(
                    "Restore a Peepochat backup. You'll get to preview the backup before making changes.",
                ),
                self.render_import(cx),
                cx,
            ),
            section("Danger zone", None, self.render_delete_card(cx), cx),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extras_round_trip_and_clear() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(load_extras(dir.path()), BackupExtras::default());
        let extras = BackupExtras {
            embedded_sounds: vec![
                json!({"id": "a", "name": "ping", "mimeType": "audio/mpeg", "data": "AA=="}),
            ],
            tts: Some(json!({"assignments": [{"login": "bob"}], "soundEffects": []})),
        };
        save_extras(dir.path(), &extras).expect("save");
        assert_eq!(load_extras(dir.path()), extras);
        save_extras(dir.path(), &BackupExtras::default()).expect("clear");
        assert!(!extras_path(dir.path()).exists());
        clear_extras(dir.path()).expect("clear missing");
    }

    #[test]
    fn backup_file_name_has_date() {
        let name = backup_file_name();
        assert!(name.starts_with("peepochat-backup-"));
        assert!(name.ends_with(".json"));
        assert_eq!(name.len(), "peepochat-backup-2026-01-01.json".len());
    }
}
