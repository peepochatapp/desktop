use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::{AnyWindowHandle, App, Global, RenderImage, SharedString, Task, Window, WindowId};
use parking_lot::RwLock;
use tokio::sync::Semaphore;

use super::decode::{DecodedImage, decode};
use crate::runtime;

const MEMORY_BUDGET_BYTES: usize = 384 * 1024 * 1024;
const EVICTION_IDLE: Duration = Duration::from_secs(10);
const MAX_DOWNLOAD_BYTES: usize = 24 * 1024 * 1024;
const RETRY_AFTER: Duration = Duration::from_secs(45);
const MAX_ATTEMPTS: u32 = 4;
const DISK_CACHE_MAX_AGE: Duration = Duration::from_secs(60 * 60 * 24 * 30);
const MAX_CONCURRENT_DOWNLOADS: usize = 24;
const REFRESH_COALESCE: Duration = Duration::from_millis(32);

#[derive(Clone)]
pub struct FrameTimeline {
    frame_ends_ms: Arc<[u64]>,
    total_ms: u64,
}

impl FrameTimeline {
    fn from_image(image: &RenderImage) -> Option<FrameTimeline> {
        let count = image.frame_count();
        if count < 2 {
            return None;
        }
        let mut ends = Vec::with_capacity(count);
        let mut total = 0u64;
        for index in 0..count {
            let delay = Duration::from(image.delay(index)).as_millis() as u64;
            total += delay.max(1);
            ends.push(total);
        }
        Some(FrameTimeline {
            frame_ends_ms: ends.into(),
            total_ms: total,
        })
    }

    pub fn frame_at(&self, elapsed: Duration) -> (usize, Duration) {
        let position = (elapsed.as_millis() as u64) % self.total_ms.max(1);
        let index = self
            .frame_ends_ms
            .partition_point(|end| *end <= position)
            .min(self.frame_ends_ms.len() - 1);
        let remaining = self.frame_ends_ms[index].saturating_sub(position).max(1);
        (index, Duration::from_millis(remaining))
    }
}

#[derive(Clone)]
pub struct LoadedImage {
    pub image: Arc<RenderImage>,
    pub timeline: Option<FrameTimeline>,
}

pub enum ImageStatus {
    Ready(LoadedImage),
    Loading,
    Failed,
}

enum EntryState {
    Loading,
    Ready(LoadedImage, usize),
    Failed { at: Instant, attempts: u32 },
}

struct Entry {
    state: EntryState,
    last_used: Instant,
}

struct FrameRequest {
    deadline: Instant,
    _task: Task<()>,
}

pub struct ImageStore {
    entries: HashMap<SharedString, Entry>,
    total_bytes: usize,
    disk_dir: PathBuf,
    epoch: Instant,
    refresh_task: Option<Task<()>>,
    frame_requests: HashMap<WindowId, FrameRequest>,
    semaphore: Arc<Semaphore>,
    retired: Vec<Arc<RenderImage>>,
}

impl Global for ImageStore {}

static IMAGE_SIZES: LazyLock<RwLock<HashMap<SharedString, (u32, u32)>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static GENERATION: AtomicU64 = AtomicU64::new(0);

impl ImageStore {
    pub fn init(cx: &mut App) {
        let disk_dir = runtime::cache_dir().join("images");
        let prune_dir = disk_dir.clone();
        runtime::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || prune_disk_cache(&prune_dir)).await;
        });
        cx.set_global(ImageStore {
            entries: HashMap::new(),
            total_bytes: 0,
            disk_dir,
            epoch: Instant::now(),
            refresh_task: None,
            frame_requests: HashMap::new(),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            retired: Vec::new(),
        });
    }

    pub fn peek_size(url: &SharedString) -> Option<(u32, u32)> {
        IMAGE_SIZES.read().get(url).copied()
    }

    pub fn generation() -> u64 {
        GENERATION.load(Ordering::Relaxed)
    }

    pub fn epoch(cx: &App) -> Instant {
        cx.global::<ImageStore>().epoch
    }

    pub fn get(url: &SharedString, cx: &mut App) -> ImageStatus {
        if url.is_empty() {
            return ImageStatus::Failed;
        }
        let now = Instant::now();
        let store = cx.global_mut::<ImageStore>();
        let needs_load = match store.entries.get_mut(url) {
            Some(entry) => {
                entry.last_used = now;
                match &entry.state {
                    EntryState::Ready(image, _) => return ImageStatus::Ready(image.clone()),
                    EntryState::Loading => return ImageStatus::Loading,
                    EntryState::Failed { at, attempts } => {
                        if *attempts >= MAX_ATTEMPTS || now.duration_since(*at) < RETRY_AFTER {
                            return ImageStatus::Failed;
                        }
                        Some(*attempts)
                    }
                }
            }
            None => Some(0),
        };
        if let Some(attempts) = needs_load {
            store.entries.insert(
                url.clone(),
                Entry {
                    state: EntryState::Loading,
                    last_used: now,
                },
            );
            Self::start_load(url.clone(), attempts, cx);
        }
        ImageStatus::Loading
    }

    fn start_load(url: SharedString, attempts: u32, cx: &mut App) {
        let store = cx.global::<ImageStore>();
        let disk_dir = store.disk_dir.clone();
        let semaphore = store.semaphore.clone();
        let fetch_url = url.to_string();
        let job = runtime::spawn(async move {
            let _permit = semaphore.acquire_owned().await.ok();
            load_image(&fetch_url, &disk_dir).await
        });
        cx.spawn(async move |cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(error) => Err(anyhow::anyhow!("image task failed: {error}")),
            };
            cx.update(|cx| Self::finish_load(url, attempts, result, cx));
        })
        .detach();
    }

    fn finish_load(
        url: SharedString,
        attempts: u32,
        result: anyhow::Result<DecodedImage>,
        cx: &mut App,
    ) {
        let now = Instant::now();
        let store = cx.global_mut::<ImageStore>();
        let state = match result {
            Ok(decoded) => {
                let bytes = decoded.byte_size();
                let (width, height) = (decoded.width, decoded.height);
                IMAGE_SIZES.write().insert(url.clone(), (width, height));
                GENERATION.fetch_add(1, Ordering::Relaxed);
                let image = Arc::new(RenderImage::new(decoded.frames));
                let timeline = FrameTimeline::from_image(&image);
                store.total_bytes += bytes;
                EntryState::Ready(LoadedImage { image, timeline }, bytes)
            }
            Err(error) => {
                tracing::debug!(%url, %error, "image load failed");
                EntryState::Failed {
                    at: now,
                    attempts: attempts + 1,
                }
            }
        };
        let last_used = store.entries.get(&url).map_or(now, |entry| entry.last_used);
        store.entries.insert(url, Entry { state, last_used });
        store.evict_if_needed(now);
        Self::schedule_refresh(cx);
    }

    fn evict_if_needed(&mut self, now: Instant) {
        if self.total_bytes <= MEMORY_BUDGET_BYTES {
            return;
        }
        let mut candidates: Vec<(SharedString, Instant)> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                matches!(entry.state, EntryState::Ready(..))
                    && now.duration_since(entry.last_used) > EVICTION_IDLE
            })
            .map(|(url, entry)| (url.clone(), entry.last_used))
            .collect();
        candidates.sort_by_key(|(_, last_used)| *last_used);
        for (url, _) in candidates {
            if self.total_bytes <= MEMORY_BUDGET_BYTES * 3 / 4 {
                break;
            }
            if let Some(Entry {
                state: EntryState::Ready(image, bytes),
                ..
            }) = self.entries.remove(&url)
            {
                self.total_bytes = self.total_bytes.saturating_sub(bytes);
                self.retired.push(image.image);
            }
        }
    }

    fn schedule_refresh(cx: &mut App) {
        if cx.global::<ImageStore>().refresh_task.is_some() {
            return;
        }
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(REFRESH_COALESCE).await;
            cx.update(|cx| {
                let retired = {
                    let store = cx.global_mut::<ImageStore>();
                    store.refresh_task = None;
                    std::mem::take(&mut store.retired)
                };
                if !retired.is_empty() {
                    for window in cx.windows() {
                        let images = retired.clone();
                        let _ = window.update(cx, |_, window, _| {
                            for image in images {
                                let _ = window.drop_image(image);
                            }
                        });
                    }
                }
                cx.refresh_windows();
            });
        });
        cx.global_mut::<ImageStore>().refresh_task = Some(task);
    }

    pub fn request_frame(window: &mut Window, after: Duration, cx: &mut App) {
        let window_id = window.window_handle().window_id();
        let deadline = Instant::now() + after;
        let store = cx.global::<ImageStore>();
        if let Some(existing) = store.frame_requests.get(&window_id)
            && existing.deadline <= deadline
            && existing.deadline > Instant::now()
        {
            return;
        }
        let handle: AnyWindowHandle = window.window_handle();
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(after).await;
            cx.update(|cx| {
                cx.global_mut::<ImageStore>()
                    .frame_requests
                    .remove(&window_id);
                let _ = handle.update(cx, |_, window, _| window.refresh());
            });
        });
        cx.global_mut::<ImageStore>().frame_requests.insert(
            window_id,
            FrameRequest {
                deadline,
                _task: task,
            },
        );
    }
}

fn cache_key(url: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    format!("{:016x}-{:x}", hasher.finish(), url.len())
}

async fn load_image(url: &str, disk_dir: &Path) -> anyhow::Result<DecodedImage> {
    let path = disk_dir.join(cache_key(url));
    let cached = tokio::fs::read(&path).await.ok();
    let (bytes, from_disk) = match cached {
        Some(bytes) if !bytes.is_empty() => (bytes, true),
        _ => (download(url).await?, false),
    };
    let decode_bytes = bytes.clone();
    let decoded = tokio::task::spawn_blocking(move || decode(&decode_bytes)).await?;
    match decoded {
        Ok(decoded) => {
            if !from_disk {
                let _ = write_atomic(disk_dir, &path, &bytes).await;
            }
            Ok(decoded)
        }
        Err(error) => {
            if from_disk {
                let _ = tokio::fs::remove_file(&path).await;
            }
            Err(error.into())
        }
    }
}

pub async fn notification_icon(url: &str) -> anyhow::Result<PathBuf> {
    let dir = runtime::cache_dir().join("images");
    let key = cache_key(url);
    let output = dir.join(format!("{key}.png"));
    if tokio::fs::try_exists(&output).await? {
        return Ok(output);
    }
    let bytes = match tokio::fs::read(dir.join(key)).await {
        Ok(bytes) => bytes,
        Err(_) => download(url).await?,
    };
    let png = tokio::task::spawn_blocking(move || icon_png(&bytes)).await??;
    write_atomic(&dir, &output, &png).await?;
    Ok(output)
}

fn icon_png(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let mut png = std::io::Cursor::new(Vec::new());
    reader
        .decode()?
        .thumbnail(128, 128)
        .write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

async fn download(url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = runtime::http().get(url).send().await?.error_for_status()?;
    if let Some(length) = response.content_length()
        && length as usize > MAX_DOWNLOAD_BYTES
    {
        anyhow::bail!("image exceeds download limit");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_DOWNLOAD_BYTES {
            anyhow::bail!("image exceeds download limit");
        }
    }
    Ok(bytes)
}

async fn write_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&temp, bytes).await?;
    if let Err(error) = tokio::fs::rename(&temp, path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }
    Ok(())
}

fn prune_disk_cache(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let stale = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > DISK_CACHE_MAX_AGE);
        let orphaned_temp = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.contains(".tmp-"));
        if stale || orphaned_temp {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_icons_preserve_color_and_bound_size() {
        let input = image::RgbaImage::from_pixel(256, 256, image::Rgba([235, 10, 77, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        input.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let png = icon_png(bytes.get_ref()).unwrap();
        let icon = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(icon.dimensions(), (128, 128));
        assert_eq!(icon.get_pixel(0, 0), input.get_pixel(0, 0));
        assert!(icon_png(b"invalid").is_err());
    }

    #[test]
    fn cache_keys_are_stable_and_distinct() {
        assert_eq!(cache_key("https://a/1"), cache_key("https://a/1"));
        assert_ne!(cache_key("https://a/1"), cache_key("https://a/2"));
    }
}
