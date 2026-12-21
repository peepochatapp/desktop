use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::StreamError;

const DEFAULT_MAX_DURATION_SECS: f64 = 60.0;
const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BufferedSegment {
    pub duration_secs: f64,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct SegmentRingBuffer {
    init_segment: Option<Vec<u8>>,
    segments: VecDeque<BufferedSegment>,
    total_duration_secs: f64,
    total_bytes: usize,
    max_duration_secs: f64,
    max_bytes: usize,
}

impl Default for SegmentRingBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_DURATION_SECS, DEFAULT_MAX_BYTES)
    }
}

impl SegmentRingBuffer {
    pub fn new(max_duration_secs: f64, max_bytes: usize) -> Self {
        Self {
            init_segment: None,
            segments: VecDeque::new(),
            total_duration_secs: 0.0,
            total_bytes: 0,
            max_duration_secs: max_duration_secs.max(2.0),
            max_bytes: max_bytes.max(1024 * 1024),
        }
    }

    pub fn set_init_segment(&mut self, bytes: Option<Vec<u8>>) {
        self.init_segment = bytes;
    }

    pub fn is_fmp4(&self) -> bool {
        self.init_segment.is_some()
    }

    pub fn push(&mut self, duration_secs: f64, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let duration = if duration_secs.is_finite() && duration_secs > 0.0 {
            duration_secs
        } else {
            2.0
        };
        let len = bytes.len();
        self.segments.push_back(BufferedSegment {
            duration_secs: duration,
            bytes,
        });
        self.total_duration_secs += duration;
        self.total_bytes += len;

        while self.segments.len() > 1
            && (self.total_duration_secs > self.max_duration_secs
                || self.total_bytes > self.max_bytes)
        {
            if let Some(evicted) = self.segments.pop_front() {
                self.total_duration_secs =
                    (self.total_duration_secs - evicted.duration_secs).max(0.0);
                self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes.len());
            }
        }
    }

    pub fn clear(&mut self) {
        self.init_segment = None;
        self.segments.clear();
        self.total_duration_secs = 0.0;
        self.total_bytes = 0;
    }

    pub fn buffered_duration_secs(&self) -> f64 {
        self.total_duration_secs
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn export_last_seconds(&self, seconds: f64) -> Vec<u8> {
        if self.segments.is_empty() || seconds <= 0.0 {
            return Vec::new();
        }
        let mut selected = Vec::new();
        let mut accumulated = 0.0;
        for seg in self.segments.iter().rev() {
            selected.push(seg);
            accumulated += seg.duration_secs;
            if accumulated >= seconds {
                break;
            }
        }
        selected.reverse();
        let init_len = self.init_segment.as_ref().map_or(0, Vec::len);
        let cap: usize = init_len + selected.iter().map(|s| s.bytes.len()).sum::<usize>();
        let mut out = Vec::with_capacity(cap);
        if let Some(ref init) = self.init_segment {
            out.extend_from_slice(init);
        }
        for seg in selected {
            out.extend_from_slice(&seg.bytes);
        }
        out
    }

    pub fn save_clip_to_path(&self, path: &Path, seconds: f64) -> Result<usize, StreamError> {
        let data = self.export_last_seconds(seconds);
        if data.is_empty() {
            return Err(StreamError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "no buffered stream segments available yet",
            )));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(path)?;
        file.write_all(&data)?;
        file.sync_all()?;
        Ok(data.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_segments_and_exports_tail() {
        let mut ring = SegmentRingBuffer::new(6.0, 1024 * 1024);
        ring.push(2.0, vec![1, 1]);
        ring.push(2.0, vec![2, 2]);
        ring.push(2.0, vec![3, 3]);
        ring.push(2.0, vec![4, 4]);
        assert!((ring.buffered_duration_secs() - 6.0).abs() < 0.01);
        assert_eq!(ring.export_last_seconds(4.0), vec![3, 3, 4, 4]);
    }
}
