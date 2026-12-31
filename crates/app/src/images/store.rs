use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::{AnyWindowHandle, App, Global, RenderImage, SharedString, Task, Window, WindowId};
use parking_lot::RwLock;
use tokio::sync::Semaphore;

use super::decode::{DecodedImage, MAX_STATIC_DIMENSION, decode};
use crate::runtime;

const MEMORY_BUDGET_BYTES: usize = 96 * 1024 * 1024;
const MEMORY_EVICT_TARGET_BYTES: usize = 64 * 1024 * 1024;
const EVICTION_IDLE: Duration = Duration::from_secs(10);
const IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const ANIMATED_IDLE_EVICT: Duration = Duration::from_secs(120);
const FAILED_IDLE_EVICT: Duration = Duration::from_secs(180);
const MAX_DOWNLOAD_BYTES: usize = 24 * 1024 * 1024;
const RETRY_AFTER: Duration = Duration::from_secs(45);
const MAX_BANNER_DIMENSION: u32 = 1920;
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
    sweep_task: Option<Task<()>>,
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
            sweep_task: None,
            frame_requests: HashMap::new(),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            retired: Vec::new(),
        });
    }

    pub fn peek_size(url: &SharedString) -> Option<(u32, u32)> {
        IMAGE_SIZES.read().get(url).copied()
    }

    fn record_size(url: &SharedString, size: (u32, u32)) {
        let prev = IMAGE_SIZES.write().insert(url.clone(), size);
        if prev != Some(size) {
            GENERATION.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn generation() -> u64 {
        GENERATION.load(Ordering::Relaxed)
    }

    pub fn epoch(cx: &App) -> Instant {
        cx.global::<ImageStore>().epoch
    }

    pub fn get(url: &SharedString, cx: &mut App) -> ImageStatus {
        Self::get_with(url, true, cx)
    }

    pub fn get_with(url: &SharedString, redirects: bool, cx: &mut App) -> ImageStatus {
        Self::get_sized(url, redirects, MAX_STATIC_DIMENSION, cx)
    }

    pub fn get_banner(url: &SharedString, cx: &mut App) -> ImageStatus {
        Self::get_sized(url, true, MAX_BANNER_DIMENSION, cx)
    }

    fn get_sized(
        url: &SharedString,
        redirects: bool,
        max_extent: u32,
        cx: &mut App,
    ) -> ImageStatus {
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
            Self::start_load(url.clone(), redirects, max_extent, attempts, cx);
        }
        ImageStatus::Loading
    }

    pub fn peek_ready(url: &SharedString, cx: &mut App) -> Option<LoadedImage> {
        let entry = cx.global_mut::<ImageStore>().entries.get_mut(url)?;
        let EntryState::Ready(image, _) = &entry.state else {
            return None;
        };
        entry.last_used = Instant::now();
        Some(image.clone())
    }

    fn start_load(
        url: SharedString,
        redirects: bool,
        max_extent: u32,
        attempts: u32,
        cx: &mut App,
    ) {
        let store = cx.global::<ImageStore>();
        let disk_dir = store.disk_dir.clone();
        let semaphore = store.semaphore.clone();
        let fetch_url = url.to_string();
        let job = runtime::spawn(async move {
            let _permit = semaphore.acquire_owned().await.ok();
            let http = if redirects {
                runtime::http()
            } else {
                runtime::http_without_redirects()?
            };
            load_image(&http, &fetch_url, &disk_dir, max_extent).await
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
                Self::record_size(&url, (decoded.width, decoded.height));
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
        if let Some(Entry {
            state: EntryState::Ready(previous, old_bytes),
            ..
        }) = store.entries.insert(url, Entry { state, last_used })
        {
            store.total_bytes = store.total_bytes.saturating_sub(old_bytes);
            store.retired.push(previous.image);
        }
        store.evict_if_needed(now);
        Self::ensure_sweep_scheduled(cx);
        Self::schedule_refresh(cx);
    }

    fn needs_sweep(&self) -> bool {
        self.entries.values().any(|entry| {
            matches!(
                entry.state,
                EntryState::Ready(
                    LoadedImage {
                        timeline: Some(_),
                        ..
                    },
                    _,
                ) | EntryState::Failed { .. }
            )
        })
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
            if self.total_bytes <= MEMORY_EVICT_TARGET_BYTES {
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

    fn sweep_idle(&mut self, now: Instant) -> Vec<Arc<RenderImage>> {
        let mut retired = Vec::new();
        let mut removed_bytes = 0usize;
        self.entries.retain(|_, entry| match &entry.state {
            EntryState::Ready(
                LoadedImage {
                    image,
                    timeline: Some(timeline),
                },
                bytes,
            ) => {
                let threshold = ANIMATED_IDLE_EVICT
                    .max(Duration::from_millis(timeline.total_ms.saturating_mul(2)));
                if now.duration_since(entry.last_used) > threshold {
                    removed_bytes = removed_bytes.saturating_add(*bytes);
                    retired.push(image.clone());
                    false
                } else {
                    true
                }
            }
            EntryState::Failed { at, .. } => now.duration_since(*at) <= FAILED_IDLE_EVICT,
            _ => true,
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        retired
    }

    fn ensure_sweep_scheduled(cx: &mut App) {
        let store = cx.global::<ImageStore>();
        if store.sweep_task.is_some() || !store.needs_sweep() {
            return;
        }
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(IDLE_SWEEP_INTERVAL).await;
            cx.update(|cx| {
                let retired = {
                    let store = cx.global_mut::<ImageStore>();
                    store.sweep_task = None;
                    store.sweep_idle(Instant::now())
                };
                for image in retired {
                    cx.drop_image(image, None);
                }
                Self::ensure_sweep_scheduled(cx);
            });
        });
        cx.global_mut::<ImageStore>().sweep_task = Some(task);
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
                for image in retired {
                    cx.drop_image(image, None);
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

#[cfg(test)]
impl ImageStore {
    pub(crate) fn install_failed_for_tests(urls: &[&str], last_used: Instant, cx: &mut App) {
        let entries = urls
            .iter()
            .map(|url| {
                (
                    SharedString::from(url.to_string()),
                    Entry {
                        state: EntryState::Failed {
                            at: last_used,
                            attempts: MAX_ATTEMPTS,
                        },
                        last_used,
                    },
                )
            })
            .collect();
        cx.set_global(ImageStore {
            entries,
            total_bytes: 0,
            disk_dir: PathBuf::new(),
            epoch: last_used,
            refresh_task: None,
            sweep_task: None,
            frame_requests: HashMap::new(),
            semaphore: Arc::new(Semaphore::new(1)),
            retired: Vec::new(),
        });
    }

    pub(crate) fn insert_ready_for_tests(url: &str, frame: image::RgbaImage, cx: &mut App) {
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(frame)]));
        cx.global_mut::<ImageStore>().entries.insert(
            SharedString::from(url.to_string()),
            Entry {
                state: EntryState::Ready(
                    LoadedImage {
                        image,
                        timeline: None,
                    },
                    0,
                ),
                last_used: Instant::now(),
            },
        );
    }

    pub(crate) fn last_used_for_tests(url: &str, cx: &App) -> Option<Instant> {
        cx.global::<ImageStore>()
            .entries
            .get(url)
            .map(|entry| entry.last_used)
    }
}

fn cache_key(url: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    format!("{:016x}-{:x}", hasher.finish(), url.len())
}

async fn load_image(
    http: &reqwest::Client,
    url: &str,
    disk_dir: &Path,
    max_extent: u32,
) -> anyhow::Result<DecodedImage> {
    let path = disk_dir.join(cache_key(url));
    let cached = tokio::fs::read(&path).await.ok();
    let (bytes, from_disk) = match cached {
        Some(bytes) if !bytes.is_empty() => (bytes, true),
        _ => (download(http, url).await?, false),
    };
    let (decoded, write_back) = tokio::task::spawn_blocking(move || {
        let decoded = decode(&bytes, max_extent);
        let write_back = (decoded.is_ok() && !from_disk).then_some(bytes);
        (decoded, write_back)
    })
    .await?;
    match decoded {
        Ok(decoded) => {
            if let Some(bytes) = write_back {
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
    let bytes = image_bytes(url).await?;
    let png = tokio::task::spawn_blocking(move || icon_png(&bytes)).await??;
    write_atomic(&dir, &output, &png).await?;
    Ok(output)
}

pub(super) async fn image_bytes(url: &str) -> anyhow::Result<Vec<u8>> {
    let path = runtime::cache_dir().join("images").join(cache_key(url));
    match tokio::fs::read(path).await {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => download(&runtime::http(), url).await,
    }
}

fn icon_png(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let (_, image) = decode_image(bytes)?;
    encode_png(&image.thumbnail(128, 128))
}

pub(super) fn decode_image(
    bytes: &[u8],
) -> anyhow::Result<(image::ImageFormat, image::DynamicImage)> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let format = reader
        .format()
        .ok_or_else(|| anyhow::anyhow!("Unknown image format"))?;
    Ok((format, reader.decode()?))
}

pub(super) fn encode_png(image: &image::DynamicImage) -> anyhow::Result<Vec<u8>> {
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

async fn download(http: &reqwest::Client, url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = http.get(url).send().await?.error_for_status()?;
    if response.status().is_redirection() {
        anyhow::bail!("image redirects elsewhere");
    }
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

    #[tokio::test]
    async fn downloads_can_refuse_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/a.png", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let read = client.read(&mut request).await.unwrap_or(0);
                let response = if request[..read].starts_with(b"GET /a.png") {
                    "HTTP/1.1 302 Found\r\nLocation: /b.png\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nimage"
                };
                let _ = client.write_all(response.as_bytes()).await;
            }
        });
        let client = |policy| {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(policy)
                .build()
                .unwrap()
        };
        let follows = client(reqwest::redirect::Policy::default());
        assert_eq!(download(&follows, &url).await.unwrap(), b"image");
        let refuses = client(reqwest::redirect::Policy::none());
        assert!(download(&refuses, &url).await.is_err());
    }

    fn test_store(now: Instant) -> ImageStore {
        ImageStore {
            entries: HashMap::new(),
            total_bytes: 0,
            disk_dir: PathBuf::new(),
            epoch: now,
            refresh_task: None,
            sweep_task: None,
            frame_requests: HashMap::new(),
            semaphore: Arc::new(Semaphore::new(1)),
            retired: Vec::new(),
        }
    }

    fn dummy_loaded(animated: bool, total_ms: u64) -> LoadedImage {
        let frame = image::Frame::new(image::RgbaImage::new(2, 2));
        let image = Arc::new(RenderImage::new(vec![frame]));
        let timeline = animated.then(|| FrameTimeline {
            frame_ends_ms: Arc::from([total_ms / 2, total_ms]),
            total_ms,
        });
        LoadedImage { image, timeline }
    }

    #[test]
    fn evict_if_needed_drops_oldest_idle_entries_and_keeps_active_ones() {
        let now = Instant::now();
        let mut store = test_store(now);
        let chunk = 40 * 1024 * 1024;
        for (url, age_secs) in [("old", 60), ("mid", 30), ("fresh", 2)] {
            store.entries.insert(
                SharedString::from(url),
                Entry {
                    state: EntryState::Ready(dummy_loaded(false, 0), chunk),
                    last_used: now - Duration::from_secs(age_secs),
                },
            );
            store.total_bytes += chunk;
        }
        store.evict_if_needed(now);
        assert!(!store.entries.contains_key("old"));
        assert!(!store.entries.contains_key("mid"));
        assert!(store.entries.contains_key("fresh"));
        assert_eq!(store.total_bytes, chunk);
        assert_eq!(store.retired.len(), 2);
    }

    #[test]
    fn sweep_idle_evicts_stale_animated_and_failed_entries_but_preserves_static_and_active() {
        let now = Instant::now();
        let mut store = test_store(now);
        store.entries.insert(
            SharedString::from("idle-anim"),
            Entry {
                state: EntryState::Ready(dummy_loaded(true, 1000), 1024),
                last_used: now - ANIMATED_IDLE_EVICT - Duration::from_secs(5),
            },
        );
        store.entries.insert(
            SharedString::from("active-anim"),
            Entry {
                state: EntryState::Ready(dummy_loaded(true, 1000), 1024),
                last_used: now - Duration::from_secs(5),
            },
        );
        store.entries.insert(
            SharedString::from("idle-static"),
            Entry {
                state: EntryState::Ready(dummy_loaded(false, 0), 512),
                last_used: now - Duration::from_secs(600),
            },
        );
        store.entries.insert(
            SharedString::from("stale-fail"),
            Entry {
                state: EntryState::Failed {
                    at: now - FAILED_IDLE_EVICT - Duration::from_secs(1),
                    attempts: 1,
                },
                last_used: now - FAILED_IDLE_EVICT - Duration::from_secs(1),
            },
        );
        store.total_bytes = 2560;

        let retired = store.sweep_idle(now);
        assert_eq!(retired.len(), 1);
        assert!(!store.entries.contains_key("idle-anim"));
        assert!(!store.entries.contains_key("stale-fail"));
        assert!(store.entries.contains_key("active-anim"));
        assert!(store.entries.contains_key("idle-static"));
        assert_eq!(store.total_bytes, 1536);
    }

    #[test]
    fn record_size_bumps_generation_only_when_size_is_new_or_changed() {
        let url = SharedString::from("https://test.invalid/generation-check");
        let before = ImageStore::generation();
        ImageStore::record_size(&url, (128, 64));
        let first = ImageStore::generation();
        assert!(first > before);
        assert_eq!(ImageStore::peek_size(&url), Some((128, 64)));

        ImageStore::record_size(&url, (128, 64));
        assert_eq!(ImageStore::generation(), first);

        ImageStore::record_size(&url, (64, 64));
        assert!(ImageStore::generation() > first);
    }
}
