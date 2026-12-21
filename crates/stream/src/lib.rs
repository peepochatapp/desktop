pub mod fetcher;
pub mod gql;
pub mod hls;
pub mod proxy;
pub mod ring;

pub use fetcher::{
    StreamCommand, StreamConfig, StreamHandle, StreamSink, StreamState, StreamTelemetry,
};
pub use gql::{PlaybackAccessToken, PlayerType, TWITCH_WEB_CLIENT_ID};
pub use hls::{MediaPlaylist, MediaSegment, PrefetchSegment, StreamQuality, select_quality};
pub use proxy::{ProxyClients, ProxyConfig};
pub use ring::{BufferedSegment, SegmentRingBuffer};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StreamError {
    #[error("invalid channel login: {0}")]
    InvalidChannel(String),
    #[error("invalid proxy configuration: {0}")]
    InvalidProxy(String),
    #[error("channel is offline")]
    Offline,
    #[error("playback access token unavailable: {0}")]
    TokenUnavailable(String),
    #[error("no playable variants in master playlist")]
    NoVariants,
    #[error("playlist parse error: {0}")]
    PlaylistParse(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
