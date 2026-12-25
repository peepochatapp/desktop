use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use parking_lot::Mutex;

pub const DEFAULT_RENDER_WIDTH: u32 = 1280;
pub const DEFAULT_RENDER_HEIGHT: u32 = 720;
pub const MIN_RENDER_WIDTH: u32 = 64;
pub const MIN_RENDER_HEIGHT: u32 = 36;
pub const MAX_RENDER_WIDTH: u32 = 1920;
pub const MAX_RENDER_HEIGHT: u32 = 1080;

#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub sequence: u64,
}

impl VideoFrame {
    pub fn byte_len(&self) -> usize {
        self.bgra.len()
    }
}

pub trait VideoSurface: Send + Sync {
    fn latest_frame(&self) -> Option<Arc<VideoFrame>>;
    fn set_target_size(&self, width: u32, height: u32);
    fn set_visible(&self, visible: bool);
    fn set_max_fps(&self, max_fps: u32);
}

pub struct SoftwareSurface {
    frame: Mutex<Option<Arc<VideoFrame>>>,
    sequence: AtomicU64,
    target_width: AtomicU32,
    target_height: AtomicU32,
    visible: AtomicBool,
    max_fps: AtomicU32,
}

impl Default for SoftwareSurface {
    fn default() -> Self {
        Self::new(DEFAULT_RENDER_WIDTH, DEFAULT_RENDER_HEIGHT)
    }
}

impl SoftwareSurface {
    pub fn new(width: u32, height: u32) -> Self {
        let (w, h) = align_render_size(width, height);
        Self {
            frame: Mutex::new(None),
            sequence: AtomicU64::new(0),
            target_width: AtomicU32::new(w),
            target_height: AtomicU32::new(h),
            visible: AtomicBool::new(true),
            max_fps: AtomicU32::new(60),
        }
    }

    pub fn target_size(&self) -> (u32, u32) {
        (
            self.target_width.load(Ordering::Relaxed),
            self.target_height.load(Ordering::Relaxed),
        )
    }

    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }

    pub fn max_fps(&self) -> u32 {
        self.max_fps.load(Ordering::Relaxed)
    }

    pub fn publish_frame(&self, width: u32, height: u32, bgra: Vec<u8>) -> u64 {
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Arc::new(VideoFrame {
            width,
            height,
            bgra,
            sequence: seq,
        });
        *self.frame.lock() = Some(frame);
        seq
    }

    pub fn take_latest_frame(&self) -> Option<VideoFrame> {
        let frame = self.frame.lock().take()?;
        match Arc::try_unwrap(frame) {
            Ok(owned) => Some(owned),
            Err(shared) => Some((*shared).clone()),
        }
    }

    pub fn clear_frame(&self) {
        *self.frame.lock() = None;
    }
}

impl VideoSurface for SoftwareSurface {
    fn latest_frame(&self) -> Option<Arc<VideoFrame>> {
        self.frame.lock().clone()
    }

    fn set_target_size(&self, width: u32, height: u32) {
        let (w, h) = align_render_size(width, height);
        self.target_width.store(w, Ordering::Relaxed);
        self.target_height.store(h, Ordering::Relaxed);
    }

    fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Relaxed);
    }

    fn set_max_fps(&self, max_fps: u32) {
        self.max_fps.store(max_fps, Ordering::Relaxed);
    }
}

pub fn align_render_size(width: u32, height: u32) -> (u32, u32) {
    let clamped_w = width.clamp(MIN_RENDER_WIDTH, MAX_RENDER_WIDTH);
    let clamped_h = height.clamp(MIN_RENDER_HEIGHT, MAX_RENDER_HEIGHT);
    let aligned_w = ((clamped_w + 8) / 16 * 16).clamp(MIN_RENDER_WIDTH, MAX_RENDER_WIDTH);
    let aligned_h = (clamped_h.div_ceil(2) * 2).clamp(MIN_RENDER_HEIGHT, MAX_RENDER_HEIGHT);
    (aligned_w, aligned_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_width_to_16_pixels_for_64_byte_stride() {
        let (w, h) = align_render_size(853, 479);
        assert_eq!(w % 16, 0);
        assert_eq!((w * 4) % 64, 0);
        assert_eq!(h % 2, 0);
    }
}
