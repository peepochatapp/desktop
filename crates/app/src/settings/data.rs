use std::fs;
use std::path::PathBuf;

use crate::autostart::Autostart;
use crate::backup_extras::{clear_extras, load_extras, save_extras};
use gpui_kit::{
    AnyElement, App, AppContext, Context, ExternalPaths, FontWeight, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::ops::reset_preferences;
use peepochat_config::{
    BackupPreview, BackupPreviewSidebarItem, ClockFormat, export_config_backup, format_backup_meta,
    merge_restored_config, parse_backup_payload, parse_backup_preview,
};

use super::widgets::{icon_tile, row_text, section, tab};
use super::{PendingImport, Settings};
use crate::chat::row::lucide;
use crate::runtime;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, sync_theme};
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, surface};
use crate::ui::text::{ShadcnRadius, TailwindText, radius_lg_inner};
use crate::ui_state::{UiPrefs, UiState};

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DangerAction {
    Reset,
    Delete,
}

struct DangerCopy {
    id: &'static str,
    tile_icon: &'static str,
    icon: &'static str,
    title: &'static str,
    description: &'static str,
    button: &'static str,
    warning: &'static str,
    confirm: &'static str,
}

impl DangerAction {
    fn copy(self) -> DangerCopy {
        match self {
            Self::Reset => DangerCopy {
                id: "settings-reset",
                tile_icon: "rotate-ccw",
                icon: "rotate-ccw",
                title: "Reset settings",
                description: "Returns every setting to its default. Your accounts, channels, and splits are kept.",
                button: "Reset",
                warning: "This can't be undone. It also clears your nicknames, ping rules, keybindings, learned words, and uploader setup.",
                confirm: "Reset settings",
            },
            Self::Delete => DangerCopy {
                id: "settings-delete",
                tile_icon: "triangle-alert",
                icon: "trash",
                title: "Delete all data",
                description: "Removes your settings, channels, and saved accounts from this device.",
                button: "Delete",
                warning: "This can't be undone. Export a backup first if you might want your setup back.",
                confirm: "Delete everything",
            },
        }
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

fn preview_summary(preview: &BackupPreview, clock: ClockFormat, cx: &App) -> AnyElement {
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
        clock,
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

impl Settings {
    fn export_backup(&mut self, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        let config = self.config(cx).clone();
        let system_clock = crate::clock::system(cx);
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
                        let extras = load_extras(&runtime::config_dir())?;
                        let payload = export_config_backup(
                            &config,
                            system_clock,
                            runtime::APP_VERSION,
                            &extras,
                        );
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
        let names = super::notifications::sound_names(&extras);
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
                dialog.sound_names = names;
                dialog.pending_import = None;
                dialog.notice(NoticeLevel::Success, "Your backup has been restored.", cx);
                cx.notify();
            });
        }));
    }

    fn reset_device_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        UiPrefs::update(cx, UiState::reset_preferences);
        crate::shell::hotkeys::bind_keys(cx);
        sync_theme(window.appearance(), cx);
        if Autostart::enabled(cx)
            && let Err(error) = Autostart::set(false, cx)
        {
            tracing::error!(%error, "failed to remove the startup entry");
            self.notice(
                NoticeLevel::Error,
                "Couldn't change whether Peepochat runs on startup.",
                cx,
            );
        }
    }

    fn reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data_busy {
            return;
        }
        window.focus(&self.focus, cx);
        let highlights = &self.config(cx).highlights;
        let sounds: Vec<String> = [
            highlights.ping_sound_custom_id.clone(),
            highlights.live_sound_custom_id.clone(),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.session.update(cx, |session, cx| {
            let config = reset_preferences(session.config());
            session.replace_config(config, cx);
        });
        self.reset_device_preferences(window, cx);
        let proxy_url = UiPrefs::state(cx).player.proxy_url.clone();
        self.player_proxy_url
            .update(cx, |input, cx| input.set_value(proxy_url, window, cx));
        self.max_messages_preview = None;
        self.confirming_danger = None;
        self.notice(
            NoticeLevel::Success,
            "Your settings have been reset to their defaults.",
            cx,
        );
        cx.notify();
        if sounds.is_empty() {
            return;
        }
        self.data_busy = true;
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let dir = runtime::config_dir();
                    let mut extras = load_extras(&dir)?;
                    extras
                        .embedded_sounds
                        .retain(|sound| !sounds.iter().any(|id| sound["id"].as_str() == Some(id)));
                    save_extras(&dir, &extras)
                })
                .await;
            if let Err(error) = result {
                tracing::error!(%error, "failed to remove custom sounds");
            }
            let _ = this.update(cx, |dialog, cx| {
                dialog.data_busy = false;
                dialog.sound_names.clear();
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
        self.reset_device_preferences(window, cx);
        crate::spellcheck::Spellcheck::remove_all(cx);
        self.data_busy = false;
        self.confirming_danger = None;
        window.remove_window();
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
                    .rounded_b(radius_lg_inner())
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
        let clock = self
            .config(cx)
            .chat
            .message_timestamp_format
            .or_system(crate::clock::system(cx));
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
                .child(div().p_3().child(preview_summary(&pending.preview, clock, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .border_t_1()
                        .border_color(palette.border)
                        .bg(palette.muted.opacity(0.2))
                        .rounded_b(radius_lg_inner())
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

    fn render_danger_row(
        &self,
        action: DangerAction,
        last: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let confirming = self.confirming_danger == Some(action);
        let busy = self.data_busy;
        let copy = action.copy();
        let id = |suffix: &str| SharedString::from(format!("{}{suffix}", copy.id));
        div()
            .when(!last, |this| {
                this.border_b_1()
                    .border_color(palette.destructive.opacity(0.2))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .child(icon_tile(copy.tile_icon, true, cx))
                    .child(row_text(copy.title, Some(copy.description), cx))
                    .when(!confirming, |this| {
                        this.child(
                            button(id(""), ButtonVariant::Destructive, ButtonSize::Sm, cx)
                                .on_click(cx.listener(move |dialog, _, _, cx| {
                                    dialog.confirming_danger = Some(action);
                                    cx.notify();
                                }))
                                .child(lucide(copy.icon).size(px(14.)))
                                .child(copy.button),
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
                        .when(last, |this| this.rounded_b(radius_lg_inner()))
                        .px_3()
                        .py_2p5()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .tw_text_xs()
                                .text_color(palette.destructive)
                                .child(copy.warning),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .gap_2()
                                .child(
                                    disabled_when(
                                        button(
                                            id("-cancel"),
                                            ButtonVariant::Outline,
                                            ButtonSize::Sm,
                                            cx,
                                        ),
                                        busy,
                                    )
                                    .on_click(cx.listener(|dialog, _, _, cx| {
                                        dialog.confirming_danger = None;
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                                )
                                .child(
                                    disabled_when(
                                        button(
                                            id("-confirm"),
                                            ButtonVariant::Destructive,
                                            ButtonSize::Sm,
                                            cx,
                                        ),
                                        busy,
                                    )
                                    .when(!busy, |this| {
                                        this.on_click(cx.listener(move |dialog, _, window, cx| {
                                            match action {
                                                DangerAction::Reset => {
                                                    dialog.reset_settings(window, cx)
                                                }
                                                DangerAction::Delete => {
                                                    dialog.delete_all_data(window, cx)
                                                }
                                            }
                                        }))
                                    })
                                    .child(lucide(copy.icon).size(px(14.)))
                                    .child(copy.confirm),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_danger_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        div()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.destructive.opacity(0.3))
            .bg(palette.background)
            .child(self.render_danger_row(DangerAction::Reset, false, cx))
            .child(self.render_danger_row(DangerAction::Delete, true, cx))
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
            section("Danger zone", None, self.render_danger_card(cx), cx),
        ])
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};
    use peepochat_config::{ChatModesVisibility, NicknameEntry, PlayerMode};

    use super::*;
    use crate::settings::SettingsPage;
    use crate::theme::ThemeMode;
    use crate::windows::tests::{click, workspace};

    #[gpui_kit::test]
    fn resetting_settings_needs_confirmation_and_keeps_channels(cx: &mut TestAppContext) {
        let (_dir, main, workspace, session) = workspace(cx);
        let before = session.update(cx, |session, cx| {
            session.update_config(cx, |config| {
                let mut config = config.clone();
                config.chat.font_family = "Comic Sans".into();
                config.chat.chat_modes_visibility = ChatModesVisibility::Hidden;
                config.player.mode = PlayerMode::Classic;
                config.nicknames.entries = vec![NicknameEntry {
                    login: "alice".into(),
                    nickname: "Al".into(),
                }];
                config
            });
            session.config().clone()
        });
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                state.theme_mode = ThemeMode::Light;
                state.sidebar_visible = false;
                state.player.proxy_url = "socks5h://127.0.0.1:1080".into();
                state.keybindings = [("AddChannel".into(), None)].into();
            })
        });
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::Data, window, cx)
            })
        })
        .unwrap();
        cx.run_until_parked();
        let window = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let settings = window
            .update(cx, |_, window, cx| {
                gpui_kit::base::Root::read(window, cx)
                    .view()
                    .clone()
                    .downcast::<Settings>()
                    .unwrap()
            })
            .unwrap();
        let mut view = VisualTestContext::from_window(window, cx);
        settings.update(&mut view, |settings, _| {
            settings.scroll.scroll_to_bottom();
        });
        view.update(|window, _| window.refresh());
        view.run_until_parked();

        click(&mut view, "settings-reset");
        view.run_until_parked();
        assert!(session.read_with(&view, |session, _| *session.config() == before));

        click(&mut view, "settings-reset-confirm");
        view.run_until_parked();
        session.read_with(&view, |session, _| {
            let config = session.config();
            assert_eq!(config.twitch, before.twitch);
            assert_eq!(config.layout, before.layout);
            assert_eq!(config.chat, Default::default());
            assert_eq!(config.player, Default::default());
            assert!(config.nicknames.entries.is_empty());
        });
        view.update(|_, cx| {
            let expected = UiState {
                sidebar_visible: false,
                window: UiPrefs::state(cx).window,
                ..UiState::default()
            };
            assert_eq!(*UiPrefs::state(cx), expected);
            let settings = settings.read(cx);
            assert_eq!(settings.player_proxy_url.read(cx).value().as_ref(), "");
            assert_eq!(settings.font_family.read(cx).value().as_ref(), "");
        });
    }

    #[test]
    fn backup_file_name_has_date() {
        let name = backup_file_name();
        assert!(name.starts_with("peepochat-backup-"));
        assert!(name.ends_with(".json"));
        assert_eq!(name.len(), "peepochat-backup-2026-01-01.json".len());
    }
}
