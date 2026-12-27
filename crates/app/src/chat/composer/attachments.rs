use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use chrono::Utc;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InlineToken, InlineTokenContext, InputContent};
use gpui_kit::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, EntityInputHandler, ImageSource,
    InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement, PathPromptOptions,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage, Task, WeakEntity,
    Window, div, img, prelude::FluentBuilder, px,
};
use peepochat_irc::parse::empty_system_message;
use peepochat_model::{ChatReply, SystemEventKind, SystemLevel};
use tokio::sync::Semaphore;

use super::Composer;
use crate::chat::row::lucide;
use crate::images::preview_image;
use crate::runtime;
use crate::session::NoticeLevel;
use crate::theme::{ActivePalette, Palette, radius};
use crate::ui::button::surface;
use crate::ui::text::ShadcnRadius;
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;
use crate::uploads::{Content, Progress, UploadError, UploadFile, Uploaded, prepare, upload};

const MARKERS: RangeInclusive<u32> = 0x10F000..=0x10FFFD;
pub(super) const MAX_ATTACHMENTS: usize = 5;
const MAX_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const CHIP_MAX_WIDTH: f32 = 180.;
const PREVIEW_WIDTH: f32 = 288.;
const PREVIEW_HEIGHT: f32 = 216.;

static PREVIEW_JOBS: Semaphore = Semaphore::const_new(2);
static NEXT_MARKER: AtomicU32 = AtomicU32::new(0);

fn next_marker() -> char {
    let offset =
        NEXT_MARKER.fetch_add(1, Ordering::Relaxed) % (MARKERS.end() - MARKERS.start() + 1);
    char::from_u32(MARKERS.start() + offset).unwrap_or('\u{10F000}')
}

fn is_marker(character: char) -> bool {
    MARKERS.contains(&u32::from(character))
}

pub(super) fn without_markers(text: &str) -> String {
    text.chars().filter(|c| !is_marker(*c)).collect()
}

#[derive(Clone)]
struct Attachment {
    file: UploadFile,
    image: Option<Arc<RenderImage>>,
    link: Option<String>,
}

impl Attachment {
    fn label(&self) -> SharedString {
        self.file.display_name().into()
    }
}

#[derive(Default)]
pub(super) struct Attachments {
    files: HashMap<char, Attachment>,
    previews: HashMap<char, Task<()>>,
}

impl Attachments {
    pub(super) fn content(&self, text: &str) -> InputContent {
        let mut content = InputContent::new(text);
        if self.files.is_empty() {
            return content;
        }
        for (offset, marker) in text.char_indices() {
            let Some(attachment) = self.files.get(&marker) else {
                continue;
            };
            let marker = marker.to_string();
            let range = offset..offset + marker.len();
            let token = InlineToken::new(marker.clone(), marker).with_label(attachment.label());
            if let Ok(next) = content.clone().with_token(range, token) {
                content = next;
            }
        }
        content
    }

    fn without_unknown(&self, text: &str) -> Option<String> {
        let unknown = |c: &char| is_marker(*c) && !self.files.contains_key(c);
        text.chars()
            .any(|c| unknown(&c))
            .then(|| text.chars().filter(|c| !unknown(c)).collect())
    }

    pub(super) fn count(&self, text: &str) -> usize {
        text.chars().filter(|c| self.files.contains_key(c)).count()
    }

    pub(super) fn pending(&self, text: &str) -> Vec<(char, UploadFile)> {
        let mut pending: Vec<(char, UploadFile)> = Vec::new();
        for marker in text.chars() {
            if let Some(attachment) = self.files.get(&marker)
                && attachment.link.is_none()
                && pending.iter().all(|(known, _)| *known != marker)
            {
                pending.push((marker, attachment.file.clone()));
            }
        }
        pending
    }

    pub(super) fn resolve(&self, text: &str) -> String {
        let mut resolved = String::with_capacity(text.len());
        let mut after_link = false;
        for character in text.chars() {
            if is_marker(character) {
                let link = self
                    .files
                    .get(&character)
                    .and_then(|attachment| attachment.link.as_deref());
                if let Some(link) = link {
                    if !resolved.is_empty() && !resolved.ends_with(char::is_whitespace) {
                        resolved.push(' ');
                    }
                    resolved.push_str(link);
                    after_link = true;
                }
                continue;
            }
            if after_link && !character.is_whitespace() {
                resolved.push(' ');
            }
            after_link = false;
            resolved.push(character);
        }
        resolved
    }

    fn remove(&mut self, marker: char, window: &mut Window, cx: &mut App) {
        self.previews.remove(&marker);
        if let Some(image) = self
            .files
            .remove(&marker)
            .and_then(|attachment| attachment.image)
        {
            cx.drop_image(image, Some(window));
        }
    }

    pub(super) fn clear(&mut self, window: Option<&mut Window>, cx: &mut App) {
        self.previews.clear();
        let images: Vec<_> = self
            .files
            .drain()
            .filter_map(|(_, attachment)| attachment.image)
            .collect();
        match window {
            Some(window) => {
                for image in images {
                    cx.drop_image(image, Some(&mut *window));
                }
            }
            None => {
                for image in images {
                    cx.drop_image(image, None);
                }
            }
        }
    }
}

pub(super) struct Upload {
    label: String,
    progress: Arc<Progress>,
    reply: Option<ChatReply>,
    _task: Task<()>,
    _ticker: Task<()>,
}

impl Upload {
    pub(super) fn message(&self) -> String {
        if self.progress.fraction() >= 1. {
            "Finishing upload…".into()
        } else {
            self.label.clone()
        }
    }

    pub(super) fn fraction(&self) -> f32 {
        self.progress.fraction()
    }
}

enum Pasted {
    Text,
    Files(Vec<UploadFile>),
    #[cfg(target_os = "linux")]
    Uncertain(Option<String>),
}

fn pasted(item: Option<ClipboardItem>) -> Pasted {
    let Some(item) = item else {
        #[cfg(target_os = "linux")]
        return Pasted::Uncertain(None);
        #[cfg(not(target_os = "linux"))]
        return Pasted::Text;
    };
    let mut text = String::new();
    let mut images = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
                return Pasted::Files(
                    paths
                        .paths()
                        .iter()
                        .cloned()
                        .map(UploadFile::from_path)
                        .collect(),
                );
            }
            ClipboardEntry::ExternalPaths(_) => {}
            ClipboardEntry::String(entry) => text.push_str(entry.text()),
            ClipboardEntry::Image(image) if !image.bytes.is_empty() => images.push(UploadFile {
                name: format!("image.{}", image.format.extension()),
                mime: image.format.mime_type().into(),
                content: Content::Memory(image.bytes.as_slice().into()),
            }),
            ClipboardEntry::Image(_) => {}
        }
    }
    #[cfg(target_os = "linux")]
    if names_files(&text) {
        return Pasted::Uncertain(Some(text));
    }
    if text.is_empty() && !images.is_empty() {
        Pasted::Files(images)
    } else {
        Pasted::Text
    }
}

#[cfg(target_os = "linux")]
fn names_files(text: &str) -> bool {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();
    lines.peek().is_some()
        && lines.all(|line| {
            line.starts_with("file://")
                || line
                    .strip_prefix('/')
                    .is_some_and(|path| path.contains('/'))
        })
}

async fn load_preview(file: UploadFile) -> Result<Option<Arc<RenderImage>>, UploadError> {
    let size = file.size().await?;
    if !file.is_image() || size > MAX_PREVIEW_BYTES {
        return Ok(None);
    }
    let Ok(permit) = PREVIEW_JOBS.acquire().await else {
        return Ok(None);
    };
    let Some(bytes) = file.read(MAX_PREVIEW_BYTES).await? else {
        return Ok(None);
    };
    let image = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        preview_image(&bytes)
    })
    .await;
    Ok(image.ok().and_then(Result::ok))
}

impl Composer {
    pub(crate) fn can_attach(&self, cx: &App) -> bool {
        self.upload.is_none()
            && UiPrefs::state(cx).file_uploader.enabled
            && self.session.read(cx).can_send()
            && self.ban_block(cx).is_none()
    }

    pub(crate) fn attach_paths(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = paths.iter().cloned().map(UploadFile::from_path).collect();
        let range = self.insertion_point(window, cx);
        self.attach(files, range, window, cx);
    }

    fn insertion_point(&self, window: &Window, cx: &App) -> Range<usize> {
        let input = self.input.read(cx);
        let at = if input.presentation().focus_handle().is_focused(window) {
            input.cursor()
        } else {
            input.value().len()
        };
        at..at
    }

    fn attach(
        &mut self,
        files: Vec<UploadFile>,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if files.is_empty() {
            return;
        }
        if self.upload.is_some() {
            self.show_notice(
                Some(NoticeLevel::Error),
                "Wait for the current upload to finish first.".into(),
                cx,
            );
            return;
        }
        if let Err(message) = UiPrefs::state(cx).file_uploader.endpoint() {
            self.show_notice(Some(NoticeLevel::Error), message, cx);
            return;
        }
        let value = self.input.read(cx).value();
        let before = value.get(..range.start).unwrap_or_default();
        let after = value.get(range.end..).unwrap_or_default();
        let attached = self.attachments.count(before) + self.attachments.count(after);
        if attached + files.len() > MAX_ATTACHMENTS {
            self.show_attachment_limit(cx);
            return;
        }
        let mut inserted = String::new();
        for file in files {
            if inserted.is_empty() {
                if before
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace())
                {
                    inserted.push(' ');
                }
            } else {
                inserted.push(' ');
            }
            let marker = next_marker();
            inserted.push(marker);
            let preview = self.preview(marker, file.clone(), window, cx);
            self.attachments.previews.insert(marker, preview);
            self.attachments.files.insert(
                marker,
                Attachment {
                    file,
                    image: None,
                    link: None,
                },
            );
        }
        if !after.starts_with(char::is_whitespace) {
            inserted.push(' ');
        }
        self.replace_range(range, inserted, window, cx);
        self.focus(window, cx);
    }

    pub(super) fn show_attachment_limit(&mut self, cx: &mut Context<Self>) {
        self.show_notice(
            Some(NoticeLevel::Error),
            format!("You can attach up to {MAX_ATTACHMENTS} files per message."),
            cx,
        );
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            input.unmark_text(window, cx);
            input.set_selected_range(range, cx);
            input.replace(text, window, cx);
        });
        self.on_change(window, cx);
        cx.notify();
    }

    pub(super) fn sync_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        if let Some(known) = self.attachments.without_unknown(&value) {
            let cursor = self.input.read(cx).cursor().min(value.len());
            let caret = self
                .attachments
                .without_unknown(&value[..cursor])
                .map_or(cursor, |before| before.len());
            self.set_text(known, caret, window, cx);
            return;
        }
        let content = self.attachments.content(&value);
        self.input.update(cx, |input, cx| {
            if input.tokens() != content.tokens()
                && let Err(error) = input.set_tokens(content, cx)
            {
                tracing::debug!(%error, "failed to show attachments");
            }
        });
    }

    fn preview(
        &self,
        marker: char,
        file: UploadFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let name = file.display_name();
        cx.spawn_in(window, async move |this, cx| {
            let loaded = runtime::run(load_preview(file)).await;
            let _ = this.update_in(cx, |this, window, cx| match loaded {
                Ok(Ok(Some(image))) => {
                    if let Some(attachment) = this.attachments.files.get_mut(&marker) {
                        attachment.image = Some(image);
                        cx.notify();
                    }
                }
                Ok(Err(error)) if this.upload.is_none() => {
                    this.attachments.remove(marker, window, cx);
                    this.sync_attachments(window, cx);
                    this.show_notice(
                        Some(NoticeLevel::Error),
                        format!("Couldn't attach {name}: {error}."),
                        cx,
                    );
                }
                _ => {}
            });
        })
    }

    fn detach(&mut self, marker: char, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.upload.is_some() {
            return;
        }
        let value = self.input.read(cx).value();
        if value.get(at..).is_some_and(|rest| rest.starts_with(marker)) {
            self.replace_range(at..at + marker.len_utf8(), String::new(), window, cx);
            self.focus(window, cx);
        }
    }

    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_attach(cx) {
            return;
        }
        match pasted(cx.read_from_clipboard()) {
            Pasted::Text => {}
            Pasted::Files(files) => {
                cx.stop_propagation();
                let range = self.input.read(cx).selected_range();
                self.attach(files, range, window, cx);
            }
            #[cfg(target_os = "linux")]
            Pasted::Uncertain(text) => {
                cx.stop_propagation();
                if self.paste_task.is_some() {
                    return;
                }
                let input = self.input.read(cx);
                let before = (input.value(), input.selected_range());
                self.paste_task = Some(cx.spawn_in(window, async move |this, cx| {
                    let paths = runtime::run(crate::images::copied_files())
                        .await
                        .unwrap_or_default();
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.paste_task = None;
                        if !this.can_attach(cx) {
                            return;
                        }
                        let input = this.input.read(cx);
                        let range = if before == (input.value(), input.selected_range()) {
                            before.1
                        } else {
                            input.cursor()..input.cursor()
                        };
                        if !paths.is_empty() {
                            let files = paths.into_iter().map(UploadFile::from_path).collect();
                            this.attach(files, range, window, cx);
                        } else if let Some(text) = text {
                            this.replace_range(range, text, window, cx);
                        }
                    });
                }));
            }
        }
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| match chosen {
                Ok(Ok(Some(paths))) => this.attach_paths(&paths, window, cx),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "file picker failed");
                    this.show_notice(
                        Some(NoticeLevel::Error),
                        "The file picker couldn't be opened.".into(),
                        cx,
                    );
                }
                _ => {}
            });
        })
        .detach();
    }

    fn account_id(&self, cx: &App) -> Option<String> {
        self.session
            .read(cx)
            .account_context()
            .map(|account| account.id)
    }

    pub(super) fn start_upload(
        &mut self,
        files: Vec<(char, UploadFile)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.session.read(cx).can_send() {
            self.show_notice(
                Some(NoticeLevel::Error),
                "Not connected to chat.".into(),
                cx,
            );
            return;
        }
        let endpoint = match UiPrefs::state(cx).file_uploader.endpoint() {
            Ok(endpoint) => Arc::new(endpoint),
            Err(message) => {
                self.show_notice(Some(NoticeLevel::Error), message, cx);
                return;
            }
        };
        let http = match runtime::http_without_redirects() {
            Ok(http) => http,
            Err(error) => {
                tracing::error!(%error, "failed to create the upload client");
                self.show_notice(
                    Some(NoticeLevel::Error),
                    "The upload couldn't be started.".into(),
                    cx,
                );
                return;
            }
        };
        let label = match files.as_slice() {
            [(_, file)] => format!("Uploading {}", file.display_name()),
            files => format!("Uploading {} files", files.len()),
        };
        let account = self.account_id(cx);
        let progress = Arc::new(Progress::default());
        let sent = progress.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let (markers, files): (Vec<_>, Vec<_>) = files.into_iter().unzip();
            let mut failure = None;
            match runtime::run(prepare(files)).await {
                Ok(Ok((files, total))) => {
                    sent.set_total(total);
                    for (marker, file) in markers.into_iter().zip(files) {
                        let name = file.display_name();
                        let job = upload(http.clone(), endpoint.clone(), file, sent.clone());
                        match runtime::run(job).await {
                            Ok(Ok(uploaded)) => {
                                let recorded = this.update(cx, |this, cx| {
                                    this.record_upload(marker, &name, uploaded, cx)
                                });
                                if recorded.is_err() {
                                    return;
                                }
                            }
                            Ok(Err(error)) => {
                                failure = Some(format!("Couldn't upload {name}: {error}."));
                                break;
                            }
                            Err(error) => {
                                tracing::error!(%error, "upload task failed");
                                failure = Some(format!("Couldn't upload {name}."));
                                break;
                            }
                        }
                    }
                }
                Ok(Err((name, error))) => {
                    failure = Some(format!("Couldn't upload {name}: {error}."))
                }
                Err(error) => {
                    tracing::error!(%error, "upload task failed");
                    failure = Some("The upload couldn't be started.".into());
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(upload) = this.end_upload(cx) else {
                    return;
                };
                if failure.is_none() && this.account_id(cx) != account {
                    failure = Some("You switched accounts, so the message wasn't sent.".into());
                }
                match failure {
                    Some(message) => this.show_notice(Some(NoticeLevel::Error), message, cx),
                    None => this.deliver(upload.reply, window, cx),
                }
            });
        });
        let shown = progress.clone();
        let ticker = cx.spawn(async move |this, cx| {
            let mut last = 0;
            loop {
                cx.background_executor().timer(PROGRESS_INTERVAL).await;
                let sent = shown.sent();
                if sent != last {
                    last = sent;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }
        });
        self.notice = None;
        self.notice_task = None;
        self.modes.close();
        self.banner_hovered = false;
        self.upload = Some(Upload {
            label,
            progress,
            reply: self.reply.clone(),
            _task: task,
            _ticker: ticker,
        });
        cx.notify();
    }

    fn record_upload(
        &mut self,
        marker: char,
        name: &str,
        uploaded: Uploaded,
        cx: &mut Context<Self>,
    ) {
        if let Some(attachment) = self.attachments.files.get_mut(&marker) {
            attachment.link = Some(uploaded.link);
        }
        if let Some(deletion_link) = uploaded.deletion_link {
            let login = self.login.clone();
            self.room.update(cx, |room, cx| {
                let message = empty_system_message(
                    format!("{login}:upload:{}", uuid::Uuid::new_v4()),
                    Some(login),
                    room.room_id.clone(),
                    format!("Uploaded {name}. Deletion link: {deletion_link}"),
                    Utc::now(),
                    SystemEventKind::Status,
                    SystemLevel::Info,
                );
                room.push_system(message, cx);
            });
        }
    }

    fn end_upload(&mut self, cx: &mut Context<Self>) -> Option<Upload> {
        self.banner_hovered = false;
        cx.notify();
        self.upload.take()
    }

    pub(super) fn cancel_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_upload(cx);
        self.focus(window, cx);
    }

    pub(super) fn render_attach_button(
        &self,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = self.upload.is_some();
        surface("attach-file-button")
            .colors(gpui_kit::transparent_black(), palette.accent)
            .foreground(palette.muted_foreground, palette.foreground)
            .disabled(disabled)
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .tw_rounded_md()
            .relative()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .when(!disabled, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)))
            })
            .app_tooltip(Tooltip::text("Attach a file"))
            .child(lucide("paperclip").size(px(16.)))
            .into_any_element()
    }

    pub(super) fn chip_renderer(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(&InlineTokenContext, &mut Window, &mut App) -> AnyElement + 'static {
        let files = self.attachments.files.clone();
        let locked = self.upload.is_some();
        let composer = cx.weak_entity();
        move |token, _, cx| {
            let marker = token.token().text().chars().next();
            match marker.and_then(|marker| Some((marker, files.get(&marker)?))) {
                Some((marker, attachment)) => {
                    render_chip(marker, attachment, token, locked, composer.clone(), cx)
                }
                None => div().into_any_element(),
            }
        }
    }
}

fn render_chip(
    marker: char,
    attachment: &Attachment,
    token: &InlineTokenContext,
    locked: bool,
    composer: WeakEntity<Composer>,
    cx: &App,
) -> AnyElement {
    let palette = *cx.palette();
    let label = attachment.label();
    let image = attachment.image.clone();
    let thumbnail = match &image {
        Some(image) => img(ImageSource::Render(image.clone()))
            .size(px(14.))
            .flex_shrink_0()
            .rounded(radius(2.))
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => {
            let icon = if attachment.file.is_image() {
                "image"
            } else {
                "file"
            };
            lucide(icon)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(palette.muted_foreground)
                .into_any_element()
        }
    };
    let tooltip_label = label.clone();
    let at = token.range().start;
    div()
        .relative()
        .flex()
        .items_center()
        .gap_1()
        .h(token.line_height() - px(2.))
        .max_w(token.available_width().min(px(CHIP_MAX_WIDTH)))
        .px(px(3.))
        .rounded(radius(4.))
        .border_1()
        .map(|this| {
            if token.is_selected() {
                this.border_color(palette.primary)
                    .bg(palette.primary.opacity(0.2))
            } else {
                this.border_color(palette.border).bg(palette.muted)
            }
        })
        .text_size(px(12.))
        .text_color(palette.foreground)
        .app_tooltip(
            Tooltip::element(move |_, _| render_preview(image.clone(), tooltip_label.clone()))
                .padding(px(8.), px(8.)),
        )
        .child(thumbnail)
        .child(div().min_w_0().truncate().child(label.clone()))
        .child(
            div()
                .id(SharedString::from(format!("remove-{label}")))
                .test_support()
                .flex_shrink_0()
                .when(locked, |this| this.invisible())
                .cursor_pointer()
                .text_color(palette.muted_foreground)
                .hover(|style| style.text_color(palette.foreground))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ =
                        composer.update(cx, |composer, cx| composer.detach(marker, at, window, cx));
                })
                .child(lucide("x").size(px(12.))),
        )
        .into_any_element()
}

fn render_preview(image: Option<Arc<RenderImage>>, label: SharedString) -> AnyElement {
    let picture = image.map(|image| {
        let size = image.size(0);
        let (width, height) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
        let scale = (PREVIEW_WIDTH / width).min(PREVIEW_HEIGHT / height).min(1.);
        img(ImageSource::Render(image))
            .w(px(width * scale))
            .h(px(height * scale))
            .rounded(radius(4.))
    });
    div()
        .max_w(px(PREVIEW_WIDTH))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .children(picture)
        .child(div().max_w_full().truncate().child(label))
        .into_any_element()
}

#[cfg(test)]
impl Composer {
    pub(crate) fn upload_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AnyWindowHandle, Entity, ExternalPaths, FileDropEvent, Image, ImageFormat, Modifiers,
        TestAppContext, VisualTestContext,
    };
    use pretty_assertions::assert_eq;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::session::Session;
    use crate::uploads::UploaderSettings;
    use crate::windows::tests::{click, workspace};

    const FOUND: &str =
        "HTTP/1.1 200 OK\r\nContent-Length: 21\r\nConnection: close\r\n\r\nhttps://host.test/cat";
    const BROKEN: &str =
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    struct Fixture {
        dir: tempfile::TempDir,
        window: AnyWindowHandle,
        composer: Entity<Composer>,
        session: Entity<Session>,
        sent: async_channel::Receiver<String>,
    }

    impl Fixture {
        fn new(request_url: &str, cx: &mut TestAppContext) -> Self {
            let (dir, window, workspace, session) = workspace(cx);
            cx.executor().allow_parking();
            cx.update(|cx| {
                UiPrefs::update(cx, |state| {
                    state.file_uploader = UploaderSettings {
                        enabled: true,
                        request_url: request_url.into(),
                        form_field: "file".into(),
                        ..Default::default()
                    }
                })
            });
            let sent = session.update(cx, |session, cx| session.mock_connection(cx));
            cx.run_until_parked();
            let composer = workspace.read_with(cx, |workspace, cx| {
                workspace
                    .pane_for("channel")
                    .unwrap()
                    .read(cx)
                    .composer()
                    .clone()
            });
            Self {
                dir,
                window,
                composer,
                session,
                sent,
            }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            std::fs::write(&path, b"contents").unwrap();
            path
        }

        fn draft(&self, text: &str, cursor: usize, cx: &mut TestAppContext) {
            self.update(cx, |composer, window, cx| {
                composer.set_draft(text, window, cx);
                composer
                    .input
                    .update(cx, |input, cx| input.set_selected_range(cursor..cursor, cx));
            });
        }

        fn update<R>(
            &self,
            cx: &mut TestAppContext,
            change: impl FnOnce(&mut Composer, &mut Window, &mut Context<Composer>) -> R,
        ) -> R {
            self.window
                .update(cx, |_, window, cx| {
                    self.composer
                        .update(cx, |composer, cx| change(composer, window, cx))
                })
                .unwrap()
        }

        fn shown(&self, cx: &mut TestAppContext) -> String {
            self.composer.read_with(cx, |composer, cx| {
                let input = composer.input.read(cx);
                let mut shown = input.value().to_string();
                for span in input.tokens().iter().rev() {
                    let marker = span.token().text().chars().next().unwrap();
                    let label = composer.attachments.files[&marker].label();
                    shown.replace_range(span.range(), &format!("[{label}]"));
                }
                shown
            })
        }

        fn wait(&self, cx: &mut TestAppContext, done: impl Fn(&Composer) -> bool) {
            for _ in 0..500 {
                cx.run_until_parked();
                if self.composer.read_with(cx, |composer, _| done(composer)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the composer never reached the expected state");
        }

        fn view(&self, cx: &TestAppContext) -> VisualTestContext {
            VisualTestContext::from_window(self.window, cx)
        }
    }

    fn serve(
        response: &'static str,
    ) -> (
        String,
        async_channel::Receiver<()>,
        async_channel::Sender<()>,
    ) {
        runtime::init().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (received, requests) = async_channel::unbounded();
        let (respond, responses) = async_channel::unbounded::<()>();
        runtime::spawn(async move {
            let listener = TcpListener::from_std(listener).unwrap();
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"--\r\n") {
                    if socket.read_buf(&mut request).await.unwrap() == 0 {
                        break;
                    }
                }
                received.send(()).await.unwrap();
                if responses.recv().await.is_err() {
                    return;
                }
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (url, requests, respond)
    }

    #[test]
    fn links_replace_their_files_and_stay_separate_words() {
        let (first, second) = ('\u{10F001}', '\u{10F002}');
        let mut attachments = Attachments::default();
        for (marker, link) in [(first, "https://a.test"), (second, "https://b.test")] {
            attachments.files.insert(
                marker,
                Attachment {
                    file: UploadFile::from_path("a.txt".into()),
                    image: None,
                    link: Some(link.into()),
                },
            );
        }
        let resolve = |text: String| attachments.resolve(&text);
        assert_eq!(resolve(format!("{first}")), "https://a.test");
        assert_eq!(
            resolve(format!("see{first}{second}, ok")),
            "see https://a.test https://b.test , ok"
        );
        assert_eq!(resolve(format!("a {first} b")), "a https://a.test b");
        assert_eq!(resolve("a\u{10F0FF}b".into()), "ab");
        assert_eq!(without_markers(&format!("a{first}")), "a");
        assert!(attachments.pending(&format!("{first}{second}")).is_empty());
    }

    #[gpui_kit::test]
    fn files_go_to_the_cursor_and_survive_edits(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("hello world", 5, cx);
        let paths = [fixture.file("cat.txt"), fixture.file("dog.txt")];
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&paths, window, cx)
        });
        assert_eq!(fixture.shown(cx), "hello [cat.txt] [dog.txt] world");

        fixture.update(cx, |composer, window, cx| {
            composer.append_token("Kappa", window, cx)
        });
        assert_eq!(
            fixture.shown(cx).trim(),
            "hello [cat.txt] [dog.txt] world Kappa"
        );

        let mut view = fixture.view(cx);
        view.run_until_parked();
        click(&mut view, "remove-cat.txt");
        view.run_until_parked();
        assert_eq!(fixture.shown(cx).trim(), "hello  [dog.txt] world Kappa");
        view.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        view.run_until_parked();
        assert_eq!(
            fixture.shown(cx).trim(),
            "hello [cat.txt] [dog.txt] world Kappa"
        );
    }

    #[gpui_kit::test]
    fn files_can_be_dropped_anywhere_on_the_chat(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("hello", 5, cx);
        let paths = ExternalPaths(vec![fixture.file("cat.txt")].into());
        let mut view = fixture.view(cx);
        view.run_until_parked();
        let position = view.update(|window, _| {
            let size = window.viewport_size();
            gpui_kit::point(size.width * 0.6, size.height * 0.3)
        });
        view.simulate_event(FileDropEvent::Entered { position, paths });
        view.simulate_event(FileDropEvent::Pending { position });
        view.simulate_event(FileDropEvent::Submit { position });
        view.run_until_parked();
        assert_eq!(fixture.shown(cx), "hello [cat.txt] ");
    }

    #[gpui_kit::test]
    fn messages_take_a_limited_number_of_files(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("", 0, cx);
        let paths: Vec<_> = (0..MAX_ATTACHMENTS)
            .map(|index| fixture.file(&format!("{index}.txt")))
            .collect();
        let count = |composer: &Composer, cx: &App| {
            composer.attachments.count(&composer.input.read(cx).value())
        };
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&paths[..3], window, cx);
            composer.attach_paths(&paths[..3], window, cx);
            assert_eq!(count(composer, cx), 3);
            assert!(composer.notice.is_some());
            composer.attach_paths(&paths[3..], window, cx);
            assert_eq!(count(composer, cx), MAX_ATTACHMENTS);
            composer.attach_paths(&paths[..1], window, cx);
            assert_eq!(count(composer, cx), MAX_ATTACHMENTS);

            let all = 0..composer.input.read(cx).value().len();
            let replacement = vec![UploadFile::from_path(paths[0].clone())];
            composer.attach(replacement, all, window, cx);
            assert_eq!(count(composer, cx), 1);

            let marker = composer.input.read(cx).value().chars().next().unwrap();
            let copies = marker.to_string().repeat(MAX_ATTACHMENTS + 1);
            composer.set_text(copies, 0, window, cx);
            composer.submit(window, cx);
            assert!(composer.upload.is_none());
        });
    }

    #[gpui_kit::test]
    fn missing_files_and_folders_are_taken_back_out(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("hi", 2, cx);
        let paths = [
            fixture.dir.path().join("gone.png"),
            fixture.dir.path().into(),
        ];
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&paths, window, cx)
        });
        fixture.wait(cx, |composer| composer.attachments.files.is_empty());
        assert_eq!(fixture.shown(cx).trim(), "hi");
        assert!(
            fixture
                .composer
                .read_with(cx, |composer, _| composer.notice.is_some())
        );
    }

    #[gpui_kit::test]
    fn pasted_images_are_attached_only_while_the_uploader_is_on(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("look ", 5, cx);
        let image = ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]));
        let paste = if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        };
        let mut view = fixture.view(cx);
        view.run_until_parked();
        view.write_to_clipboard(image.clone());
        view.simulate_keystrokes(paste);
        view.run_until_parked();
        assert_eq!(fixture.shown(cx), "look [image.png] ");

        view.write_to_clipboard(ClipboardItem::new_string("text".into()));
        view.simulate_keystrokes(paste);
        view.run_until_parked();
        assert_eq!(fixture.shown(cx), "look [image.png] text");

        view.update(|_, cx| UiPrefs::update(cx, |state| state.file_uploader.enabled = false));
        view.write_to_clipboard(image);
        view.simulate_keystrokes(paste);
        view.run_until_parked();
        assert_eq!(fixture.shown(cx), "look [image.png] text");
    }

    #[gpui_kit::test]
    fn the_message_waits_for_the_upload(cx: &mut TestAppContext) {
        let (url, requests, respond) = serve(FOUND);
        let fixture = Fixture::new(&url, cx);
        fixture.draft("look  wow", 5, cx);
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&[path], window, cx);
            composer.submit(window, cx);
        });
        let received = requests.clone();
        fixture.wait(cx, move |_| !received.is_empty());
        assert!(fixture.sent.is_empty());
        assert_eq!(fixture.shown(cx), "look [cat.txt] wow");
        fixture.update(cx, |composer, window, cx| {
            assert!(composer.upload.is_some());
            composer.append_token("Kappa", window, cx);
            composer.submit(window, cx);
        });
        assert_eq!(fixture.shown(cx), "look [cat.txt] wow");

        respond.try_send(()).unwrap();
        let sent = fixture.sent.clone();
        fixture.wait(cx, move |composer| {
            composer.upload.is_none() && !sent.is_empty()
        });
        assert_eq!(
            fixture.sent.try_recv().unwrap(),
            "PRIVMSG #channel :look https://host.test/cat wow"
        );
        assert_eq!(fixture.shown(cx), "");
        assert_eq!(requests.len(), 1);
    }

    #[gpui_kit::test]
    fn replies_chosen_during_an_upload_are_for_the_next_message(cx: &mut TestAppContext) {
        let (url, requests, respond) = serve(FOUND);
        let fixture = Fixture::new(&url, cx);
        let reply = |id: &str| ChatReply {
            parent_message_id: id.into(),
            thread_root_message_id: id.into(),
            parent_display_name: "Alice".into(),
            parent_user_name: "alice".into(),
            parent_body: "hello".into(),
            parent_color: None,
        };
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.set_reply(Some(reply("first")), window, cx);
            composer.attach_paths(&[path], window, cx);
            composer.submit(window, cx);
        });
        let received = requests.clone();
        fixture.wait(cx, move |_| !received.is_empty());
        fixture.update(cx, |composer, window, cx| {
            composer.set_reply(Some(reply("second")), window, cx)
        });
        respond.try_send(()).unwrap();
        let sent = fixture.sent.clone();
        fixture.wait(cx, move |_| !sent.is_empty());
        assert_eq!(
            fixture.sent.try_recv().unwrap(),
            "@reply-parent-msg-id=first PRIVMSG #channel :https://host.test/cat"
        );
        assert!(
            fixture
                .composer
                .read_with(cx, |composer, _| composer.reply == Some(reply("second")))
        );
    }

    #[gpui_kit::test]
    fn pasted_text_naming_a_file_stays_text(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("", 0, cx);
        let text = url::Url::from_file_path(fixture.file("secret.txt"))
            .unwrap()
            .to_string();
        let mut view = fixture.view(cx);
        view.run_until_parked();
        view.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        view.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        let expected = text.clone();
        for _ in 0..200 {
            cx.run_until_parked();
            if !fixture.shown(cx).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fixture.shown(cx), expected);
        assert!(
            fixture
                .composer
                .read_with(cx, |composer, _| composer.attachments.files.is_empty())
        );
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn sending_waits_for_a_paste_that_is_still_being_read(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("look ", 5, cx);
        cx.write_to_clipboard(ClipboardItem::new_string("/home/me/cat.txt".into()));
        fixture.update(cx, |composer, window, cx| {
            composer.paste(window, cx);
            composer.paste(window, cx);
            composer.submit(window, cx);
        });
        assert_eq!(fixture.shown(cx), "look ");
        fixture.wait(cx, |composer| composer.paste_task.is_none());
        assert!(fixture.sent.is_empty());
        assert_eq!(fixture.shown(cx), "look /home/me/cat.txt");
        fixture.update(cx, |composer, window, cx| composer.submit(window, cx));
        cx.run_until_parked();
        assert_eq!(
            fixture.sent.recv_blocking().unwrap(),
            "PRIVMSG #channel :look /home/me/cat.txt"
        );
    }

    #[gpui_kit::test]
    fn attaching_keeps_text_that_is_still_being_composed(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("a ", 2, cx);
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "に", None, window, cx)
            });
            composer.attach_paths(&[path], window, cx);
        });
        assert_eq!(fixture.shown(cx), "a に [cat.txt] ");
    }

    #[gpui_kit::test]
    fn removing_a_repeated_file_removes_the_one_that_was_clicked(cx: &mut TestAppContext) {
        let fixture = Fixture::new("https://host.test/up", cx);
        fixture.draft("", 0, cx);
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&[path], window, cx);
            let marker = *composer.attachments.files.keys().next().unwrap();
            let text = format!("{marker} and {marker}");
            composer.set_text(text.clone(), text.len(), window, cx);
            composer.detach(marker, text.len() - marker.len_utf8(), window, cx);
        });
        assert_eq!(fixture.shown(cx), "[cat.txt] and ");
    }

    #[gpui_kit::test]
    fn failed_uploads_keep_the_message_unsent(cx: &mut TestAppContext) {
        let (url, _requests, respond) = serve(BROKEN);
        let fixture = Fixture::new(&url, cx);
        fixture.draft("look ", 5, cx);
        let path = fixture.file("cat.txt");
        respond.try_send(()).unwrap();
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&[path], window, cx);
            composer.submit(window, cx);
        });
        fixture.wait(cx, |composer| composer.upload.is_none());
        assert!(fixture.sent.is_empty());
        assert_eq!(fixture.shown(cx), "look [cat.txt] ");
        assert!(
            fixture
                .composer
                .read_with(cx, |composer, _| composer.notice.is_some())
        );
    }

    #[gpui_kit::test]
    fn uploads_can_be_cancelled_from_the_banner(cx: &mut TestAppContext) {
        let (url, requests, respond) = serve(FOUND);
        let fixture = Fixture::new(&url, cx);
        fixture.draft("look ", 5, cx);
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&[path], window, cx);
            composer.submit(window, cx);
        });
        let received = requests.clone();
        fixture.wait(cx, move |_| !received.is_empty());
        let mut view = fixture.view(cx);
        let cancel = view.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &"composer-upload-cancel".into())
                .unwrap()
                .bounds()
                .center()
        });
        view.simulate_click(cancel, Modifiers::default());
        view.run_until_parked();
        assert!(
            fixture
                .composer
                .read_with(cx, |composer, _| composer.upload.is_none())
        );
        respond.try_send(()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(fixture.sent.is_empty());
        assert_eq!(fixture.shown(cx), "look [cat.txt] ");
    }

    #[gpui_kit::test]
    fn switching_accounts_during_an_upload_stops_the_message(cx: &mut TestAppContext) {
        let (url, requests, respond) = serve(FOUND);
        let fixture = Fixture::new(&url, cx);
        let path = fixture.file("cat.txt");
        fixture.update(cx, |composer, window, cx| {
            composer.attach_paths(&[path], window, cx);
            composer.submit(window, cx);
        });
        let received = requests.clone();
        fixture.wait(cx, move |_| !received.is_empty());
        fixture.session.update(cx, |session, cx| {
            session.mock_saved_accounts(&["other"], cx)
        });
        respond.try_send(()).unwrap();
        fixture.wait(cx, |composer| composer.upload.is_none());
        assert!(fixture.sent.is_empty());
        assert!(fixture.shown(cx).starts_with("[cat.txt]"));
    }
}
