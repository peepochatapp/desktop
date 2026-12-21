use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void};
use std::sync::Arc;

use parking_lot::{Condvar, Mutex};

use crate::ffi::{MPV_ERROR_SUCCESS, MPV_ERROR_UNSUPPORTED, MpvStreamCbInfo};

const MAX_BUFFERED_BYTES: usize = 16 * 1024 * 1024;

struct BridgeInner {
    queue: VecDeque<u8>,
    eof: bool,
    cancelled: bool,
}

#[derive(Clone)]
pub struct ByteStreamBridge {
    inner: Arc<(Mutex<BridgeInner>, Condvar)>,
}

impl Default for ByteStreamBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl ByteStreamBridge {
    pub fn new() -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(BridgeInner {
                    queue: VecDeque::with_capacity(256 * 1024),
                    eof: false,
                    cancelled: false,
                }),
                Condvar::new(),
            )),
        }
    }

    pub fn push_bytes(&self, bytes: &[u8]) -> bool {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock();
        if guard.cancelled || guard.eof {
            return false;
        }
        if guard.queue.len() + bytes.len() > MAX_BUFFERED_BYTES {
            let overflow = (guard.queue.len() + bytes.len()).saturating_sub(MAX_BUFFERED_BYTES);
            let drop_count = overflow.min(guard.queue.len());
            guard.queue.drain(..drop_count);
        }
        guard.queue.extend(bytes);
        cv.notify_one();
        true
    }

    pub fn finish(&self) {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock();
        guard.eof = true;
        cv.notify_all();
    }

    pub fn cancel(&self) {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock();
        guard.cancelled = true;
        guard.queue.clear();
        cv.notify_all();
    }

    pub fn reset_for_reload(&self) {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock();
        guard.queue.clear();
        guard.eof = false;
        guard.cancelled = false;
        cv.notify_all();
    }

    pub fn read_blocking(&self, dst: &mut [u8]) -> i64 {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock();
        while guard.queue.is_empty() && !guard.eof && !guard.cancelled {
            cv.wait(&mut guard);
        }
        if guard.cancelled {
            return 0;
        }
        if guard.queue.is_empty() {
            return 0;
        }
        let to_read = dst.len().min(guard.queue.len());
        let (first, second) = guard.queue.as_slices();
        let first_len = to_read.min(first.len());
        dst[..first_len].copy_from_slice(&first[..first_len]);
        if to_read > first_len {
            let rem = to_read - first_len;
            dst[first_len..to_read].copy_from_slice(&second[..rem]);
        }
        guard.queue.drain(..to_read);
        to_read as i64
    }
}

pub struct ProtocolHolder {
    pub active: Mutex<Option<ByteStreamBridge>>,
}

impl ProtocolHolder {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn swap(&self, next: Option<ByteStreamBridge>) {
        if let Some(prev) = self.active.lock().replace_opt(next) {
            prev.cancel();
        }
    }
}

trait OptionReplaceExt<T> {
    fn replace_opt(&mut self, next: Option<T>) -> Option<T>;
}

impl<T> OptionReplaceExt<T> for Option<T> {
    fn replace_opt(&mut self, next: Option<T>) -> Option<T> {
        std::mem::replace(self, next)
    }
}

impl Default for ProtocolHolder {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) unsafe extern "C" fn stream_cb_open_ro(
    user_data: *mut c_void,
    _uri: *mut c_char,
    info: *mut MpvStreamCbInfo,
) -> c_int {
    if user_data.is_null() || info.is_null() {
        return MPV_ERROR_UNSUPPORTED;
    }
    let holder = unsafe { &*(user_data as *const ProtocolHolder) };
    let Some(bridge) = holder.active.lock().clone() else {
        return MPV_ERROR_UNSUPPORTED;
    };
    let boxed = Box::new(bridge);
    unsafe {
        (*info).cookie = Box::into_raw(boxed) as *mut c_void;
        (*info).read_fn = Some(stream_cb_read);
        (*info).seek_fn = Some(stream_cb_seek);
        (*info).size_fn = Some(stream_cb_size);
        (*info).close_fn = Some(stream_cb_close);
        (*info).cancel_fn = Some(stream_cb_cancel);
    }
    MPV_ERROR_SUCCESS
}

unsafe extern "C" fn stream_cb_read(cookie: *mut c_void, buf: *mut c_char, nbytes: u64) -> i64 {
    if cookie.is_null() || buf.is_null() || nbytes == 0 {
        return 0;
    }
    let bridge = unsafe { &*(cookie as *const ByteStreamBridge) };
    let slice = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, nbytes as usize) };
    bridge.read_blocking(slice)
}

unsafe extern "C" fn stream_cb_seek(_cookie: *mut c_void, _offset: i64) -> i64 {
    MPV_ERROR_UNSUPPORTED as i64
}

unsafe extern "C" fn stream_cb_size(_cookie: *mut c_void) -> i64 {
    MPV_ERROR_UNSUPPORTED as i64
}

unsafe extern "C" fn stream_cb_cancel(cookie: *mut c_void) {
    if cookie.is_null() {
        return;
    }
    let bridge = unsafe { &*(cookie as *const ByteStreamBridge) };
    bridge.cancel();
}

unsafe extern "C" fn stream_cb_close(cookie: *mut c_void) {
    if cookie.is_null() {
        return;
    }
    let bridge = unsafe { Box::from_raw(cookie as *mut ByteStreamBridge) };
    bridge.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_written_bytes_and_wakes_on_cancel() {
        let bridge = ByteStreamBridge::new();
        assert!(bridge.push_bytes(b"hello "));
        assert!(bridge.push_bytes(b"world"));
        bridge.finish();

        let mut buf = [0u8; 32];
        let n = bridge.read_blocking(&mut buf);
        assert_eq!(&buf[..n as usize], b"hello world");
        assert_eq!(bridge.read_blocking(&mut buf), 0);
    }
}
