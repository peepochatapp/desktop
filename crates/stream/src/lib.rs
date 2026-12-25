pub mod fetcher;
pub mod gql;
pub mod hls;
pub mod proxy;

pub use fetcher::{
    StreamCommand, StreamConfig, StreamHandle, StreamSink, StreamState, StreamTelemetry,
};
pub use gql::{PlaybackAccessToken, PlayerType, TWITCH_WEB_CLIENT_ID};
pub use hls::{MediaPlaylist, MediaSegment, PrefetchSegment, StreamQuality, select_quality};
pub use proxy::{ProxyClients, ProxyConfig};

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
    Http(#[source] reqwest::Error),
}

impl From<reqwest::Error> for StreamError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.without_url())
    }
}
