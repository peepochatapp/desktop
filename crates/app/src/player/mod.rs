pub mod details;
pub mod popout;
pub mod prefs;
pub mod state;
pub mod tile;

pub use details::render_player_details;
pub use popout::PopoutPlayerWindow;
pub use prefs::{PlayerPrefs, PlayerProxyMode, clear_web_auth_token, save_web_auth_token};
pub use state::{WatchAction, WatchState, watch_reduce};
pub use tile::{PlayerTile, PlayerTileEvent};
