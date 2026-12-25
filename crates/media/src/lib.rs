pub mod ffi;
pub mod player;
pub mod stream_bridge;
pub mod surface;

pub use ffi::{MpvAvailability, availability, is_available};
pub use player::{MpvPlayer, PlayerConfig, PlayerStats, StreamLoader};
pub use stream_bridge::ByteStreamBridge;
pub use surface::{SoftwareSurface, VideoFrame, VideoSurface};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("libmpv could not be loaded: {0}")]
    LibraryUnavailable(String),
    #[error("mpv initialization failed: {0}")]
    InitFailed(String),
    #[error("mpv render context failed: {0}")]
    RenderInitFailed(String),
    #[error("mpv error ({code}): {message}")]
    Mpv { code: i32, message: String },
    #[error("invalid string passed to libmpv")]
    InvalidString,
}
