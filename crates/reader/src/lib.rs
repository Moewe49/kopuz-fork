#[cfg(not(target_arch = "wasm32"))]
pub mod candidates;
pub mod audiobook;
pub mod cover_fetcher;
pub mod for_you;
pub mod jamlive;
#[cfg(not(target_arch = "wasm32"))]
pub mod metadata;
pub mod models;
#[cfg(not(target_arch = "wasm32"))]
pub mod profile_add;
#[cfg(not(target_arch = "wasm32"))]
pub mod profile_boot;
pub mod podcast;
pub mod profile_manage;
pub mod rediscover;
pub mod smart_playlist;
pub mod spoken;
pub mod song_radio;
#[cfg(not(target_arch = "wasm32"))]
pub mod replaygain;
#[cfg(not(target_arch = "wasm32"))]
pub mod scanner;
pub mod search_rank;
pub mod server_library;
pub mod share;
pub mod styles;
pub mod taste;
#[cfg(not(target_arch = "wasm32"))]
pub mod utils;
pub mod vectors;

#[cfg(not(target_arch = "wasm32"))]
pub use metadata::{read, read_cover, write_tags};
pub use models::{
    Album, CoverChange, FavoritesStore, Library, PlaylistFolder, PlaylistStore, Track, TrackEdits,
};
pub use server_library::{ServerLibrary, Takeover, take_over_server_part};
#[cfg(not(target_arch = "wasm32"))]
pub use scanner::scan_directory;
