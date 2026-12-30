#![allow(non_camel_case_types)]

use std::error::Error;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use libloading::Library;

use crate::MediaError;

#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

pub const MPV_ERROR_SUCCESS: c_int = 0;
pub const MPV_ERROR_UNSUPPORTED: c_int = -18;

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_SKIP_RENDERING: c_int = 13;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

pub const MPV_RENDER_API_TYPE_SW: &std::ffi::CStr = c"sw";

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MpvRenderParam {
    pub param_type: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

pub type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

pub type MpvStreamCbReadFn =
    unsafe extern "C" fn(cookie: *mut c_void, buf: *mut c_char, nbytes: u64) -> i64;
pub type MpvStreamCbSeekFn = unsafe extern "C" fn(cookie: *mut c_void, offset: i64) -> i64;
pub type MpvStreamCbSizeFn = unsafe extern "C" fn(cookie: *mut c_void) -> i64;
pub type MpvStreamCbCloseFn = unsafe extern "C" fn(cookie: *mut c_void);
pub type MpvStreamCbCancelFn = unsafe extern "C" fn(cookie: *mut c_void);

#[repr(C)]
pub struct MpvStreamCbInfo {
    pub cookie: *mut c_void,
    pub read_fn: Option<MpvStreamCbReadFn>,
    pub seek_fn: Option<MpvStreamCbSeekFn>,
    pub size_fn: Option<MpvStreamCbSizeFn>,
    pub close_fn: Option<MpvStreamCbCloseFn>,
    pub cancel_fn: Option<MpvStreamCbCancelFn>,
}

pub type MpvStreamCbOpenRoFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    uri: *mut c_char,
    info: *mut MpvStreamCbInfo,
) -> c_int;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpvAvailability {
    pub available: bool,
    pub bundled: bool,
    pub api_version: Option<(u32, u32)>,
    pub source: Option<String>,
    pub error: Option<String>,
}

pub struct MpvLibrary {
    _lib: Library,
    source: String,
    bundled: bool,
    api_version: (u32, u32),
    pub mpv_error_string: unsafe extern "C" fn(error: c_int) -> *const c_char,
    pub mpv_free: unsafe extern "C" fn(data: *mut c_void),
    pub mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    pub mpv_initialize: unsafe extern "C" fn(ctx: *mut MpvHandle) -> c_int,
    pub mpv_terminate_destroy: unsafe extern "C" fn(ctx: *mut MpvHandle),
    pub mpv_set_option_string: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int,
    pub mpv_set_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_set_property_string: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int,
    pub mpv_get_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_get_property_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char,
    pub mpv_observe_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
    ) -> c_int,
    pub mpv_command: unsafe extern "C" fn(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int,
    pub mpv_wait_event:
        unsafe extern "C" fn(ctx: *mut MpvHandle, timeout: c_double) -> *const MpvEvent,
    pub mpv_wakeup: unsafe extern "C" fn(ctx: *mut MpvHandle),
    pub mpv_stream_cb_add_ro: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        protocol: *const c_char,
        user_data: *mut c_void,
        open_fn: MpvStreamCbOpenRoFn,
    ) -> c_int,
    pub mpv_render_context_create: unsafe extern "C" fn(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int,
    pub mpv_render_context_set_update_callback: unsafe extern "C" fn(
        ctx: *mut MpvRenderContext,
        callback: Option<MpvRenderUpdateFn>,
        callback_ctx: *mut c_void,
    ),
    pub mpv_render_context_update: unsafe extern "C" fn(ctx: *mut MpvRenderContext) -> u64,
    pub mpv_render_context_render:
        unsafe extern "C" fn(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int,
    pub mpv_render_context_report_swap: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
    pub mpv_render_context_free: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
}

unsafe impl Send for MpvLibrary {}
unsafe impl Sync for MpvLibrary {}

static LOADED: OnceLock<Result<Arc<MpvLibrary>, String>> = OnceLock::new();

pub fn load() -> Result<Arc<MpvLibrary>, MediaError> {
    LOADED
        .get_or_init(load_inner)
        .clone()
        .map_err(MediaError::LibraryUnavailable)
}

pub fn is_available() -> bool {
    load().is_ok()
}

pub fn availability() -> MpvAvailability {
    match load() {
        Ok(lib) => MpvAvailability {
            available: true,
            bundled: lib.bundled,
            api_version: Some(lib.api_version),
            source: Some(lib.source.clone()),
            error: None,
        },
        Err(err) => MpvAvailability {
            available: false,
            bundled: false,
            api_version: None,
            source: None,
            error: Some(err.to_string()),
        },
    }
}

impl MpvLibrary {
    pub fn error_message(&self, code: c_int) -> String {
        unsafe {
            let ptr = (self.mpv_error_string)(code);
            if ptr.is_null() {
                format!("mpv error {code}")
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn check(&self, code: c_int) -> Result<(), MediaError> {
        if code >= 0 {
            Ok(())
        } else {
            Err(MediaError::Mpv {
                code,
                message: self.error_message(code),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    path: String,
    bundled: bool,
}

fn bundled_relative_dirs() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &[""]
    } else if cfg!(target_os = "macos") {
        &["../Frameworks", "../Resources", ""]
    } else {
        &["../lib/peepochat", "../lib", ""]
    }
}

fn library_names() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll", "libmpv.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    }
}

fn system_paths() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll", "libmpv.dll"]
    } else if cfg!(target_os = "macos") {
        &[
            "libmpv.2.dylib",
            "libmpv.dylib",
            "/opt/homebrew/lib/libmpv.2.dylib",
            "/usr/local/lib/libmpv.2.dylib",
        ]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    }
}

fn candidate_paths_with(custom_env: Option<&str>, exe_dir: Option<&Path>) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    if let Some(custom) = custom_env
        && !custom.trim().is_empty()
    {
        candidates.push(Candidate {
            path: custom.to_owned(),
            bundled: false,
        });
    }

    if let Some(dir) = exe_dir {
        for rel in bundled_relative_dirs() {
            let base = if rel.is_empty() {
                dir.to_path_buf()
            } else {
                dir.join(rel)
            };
            for name in library_names() {
                let candidate = base.join(name);
                if candidate.is_file() {
                    let resolved = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                    let path = resolved.to_string_lossy().into_owned();
                    if !candidates.iter().any(|existing| existing.path == path) {
                        candidates.push(Candidate {
                            path,
                            bundled: true,
                        });
                    }
                }
            }
        }
    }

    for name in system_paths() {
        candidates.push(Candidate {
            path: (*name).to_owned(),
            bundled: false,
        });
    }
    candidates
}

fn candidate_paths() -> Vec<Candidate> {
    let custom = std::env::var("PEEPOCHAT_LIBMPV_PATH").ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    candidate_paths_with(custom.as_deref(), exe_dir.as_deref())
}

fn load_inner() -> Result<Arc<MpvLibrary>, String> {
    let mut last_err = String::from("no candidate library found");
    for candidate in candidate_paths() {
        match load_candidate(&candidate) {
            Ok(library) => return Ok(Arc::new(library)),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

fn describe(err: &libloading::Error) -> String {
    match err.source() {
        Some(source) => format!("{err}: {source}"),
        None => err.to_string(),
    }
}

fn load_candidate(candidate: &Candidate) -> Result<MpvLibrary, String> {
    let lib = unsafe { Library::new(&candidate.path) }
        .map_err(|err| format!("{}: {}", candidate.path, describe(&err)))?;

    macro_rules! sym {
        ($name:literal, $ty:ty) => {{
            let loaded: libloading::Symbol<'_, $ty> = unsafe { lib.get($name) }.map_err(|err| {
                format!(
                    "{}: missing symbol {:?}: {}",
                    candidate.path,
                    $name,
                    describe(&err)
                )
            })?;
            *loaded
        }};
    }

    let mpv_client_api_version: unsafe extern "C" fn() -> c_ulong = sym!(
        b"mpv_client_api_version\0",
        unsafe extern "C" fn() -> c_ulong
    );
    let raw_version = unsafe { mpv_client_api_version() };
    #[allow(clippy::unnecessary_cast)]
    let api_version = (
        ((raw_version >> 16) & 0xFFFF) as u32,
        (raw_version & 0xFFFF) as u32,
    );

    Ok(MpvLibrary {
        source: candidate.path.clone(),
        bundled: candidate.bundled,
        api_version,
        mpv_error_string: sym!(
            b"mpv_error_string\0",
            unsafe extern "C" fn(c_int) -> *const c_char
        ),
        mpv_free: sym!(b"mpv_free\0", unsafe extern "C" fn(*mut c_void)),
        mpv_create: sym!(b"mpv_create\0", unsafe extern "C" fn() -> *mut MpvHandle),
        mpv_initialize: sym!(
            b"mpv_initialize\0",
            unsafe extern "C" fn(*mut MpvHandle) -> c_int
        ),
        mpv_terminate_destroy: sym!(
            b"mpv_terminate_destroy\0",
            unsafe extern "C" fn(*mut MpvHandle)
        ),
        mpv_set_option_string: sym!(
            b"mpv_set_option_string\0",
            unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
        ),
        mpv_set_property: sym!(
            b"mpv_set_property\0",
            unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
        ),
        mpv_set_property_string: sym!(
            b"mpv_set_property_string\0",
            unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
        ),
        mpv_get_property: sym!(
            b"mpv_get_property\0",
            unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
        ),
        mpv_get_property_string: sym!(
            b"mpv_get_property_string\0",
            unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char
        ),
        mpv_observe_property: sym!(
            b"mpv_observe_property\0",
            unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int
        ),
        mpv_command: sym!(
            b"mpv_command\0",
            unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
        ),
        mpv_wait_event: sym!(
            b"mpv_wait_event\0",
            unsafe extern "C" fn(*mut MpvHandle, c_double) -> *const MpvEvent
        ),
        mpv_wakeup: sym!(b"mpv_wakeup\0", unsafe extern "C" fn(*mut MpvHandle)),
        mpv_stream_cb_add_ro: sym!(
            b"mpv_stream_cb_add_ro\0",
            unsafe extern "C" fn(
                *mut MpvHandle,
                *const c_char,
                *mut c_void,
                MpvStreamCbOpenRoFn,
            ) -> c_int
        ),
        mpv_render_context_create: sym!(
            b"mpv_render_context_create\0",
            unsafe extern "C" fn(
                *mut *mut MpvRenderContext,
                *mut MpvHandle,
                *mut MpvRenderParam,
            ) -> c_int
        ),
        mpv_render_context_set_update_callback: sym!(
            b"mpv_render_context_set_update_callback\0",
            unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void)
        ),
        mpv_render_context_update: sym!(
            b"mpv_render_context_update\0",
            unsafe extern "C" fn(*mut MpvRenderContext) -> u64
        ),
        mpv_render_context_render: sym!(
            b"mpv_render_context_render\0",
            unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int
        ),
        mpv_render_context_report_swap: sym!(
            b"mpv_render_context_report_swap\0",
            unsafe extern "C" fn(*mut MpvRenderContext)
        ),
        mpv_render_context_free: sym!(
            b"mpv_render_context_free\0",
            unsafe extern "C" fn(*mut MpvRenderContext)
        ),
        _lib: lib,
    })
}

pub fn cstring(value: &str) -> Result<CString, MediaError> {
    CString::new(value).map_err(|_| MediaError::InvalidString)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_env_takes_precedence_over_bundled_and_system() {
        let dir = tempfile::tempdir().unwrap();
        let exe_dir = dir.path().join("bin");
        std::fs::create_dir_all(&exe_dir).unwrap();

        let bundled_rel = bundled_relative_dirs()[0];
        let bundled_dir = if bundled_rel.is_empty() {
            exe_dir.clone()
        } else {
            exe_dir.join(bundled_rel)
        };
        std::fs::create_dir_all(&bundled_dir).unwrap();
        let bundled_file = bundled_dir.join(library_names()[0]);
        std::fs::write(&bundled_file, b"").unwrap();
        let expected_bundled = std::fs::canonicalize(&bundled_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();

        let candidates = candidate_paths_with(Some("/custom/libmpv"), Some(&exe_dir));
        assert_eq!(
            candidates[0],
            Candidate {
                path: "/custom/libmpv".to_owned(),
                bundled: false,
            }
        );
        assert_eq!(
            candidates[1],
            Candidate {
                path: expected_bundled,
                bundled: true,
            }
        );
        assert!(candidates.iter().skip(2).all(|c| !c.bundled));
        assert_eq!(candidates[2].path, system_paths()[0]);
    }

    #[test]
    fn missing_bundled_files_fall_back_to_system_paths() {
        let dir = tempfile::tempdir().unwrap();
        let candidates = candidate_paths_with(None, Some(dir.path()));
        assert_eq!(candidates.len(), system_paths().len());
        assert!(candidates.iter().all(|c| !c.bundled));
    }

    #[test]
    fn load_errors_keep_the_reason_from_the_system() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-library");
        let err = unsafe { Library::new(&path) }.unwrap_err();
        let reason = err.source().unwrap().to_string();
        let message = load_candidate(&Candidate {
            path: path.to_string_lossy().into_owned(),
            bundled: false,
        })
        .err()
        .unwrap();
        assert!(!reason.is_empty());
        assert!(message.ends_with(&reason), "{message}");
    }
}
