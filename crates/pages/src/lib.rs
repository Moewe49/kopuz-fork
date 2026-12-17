pub mod activity;
pub mod album;
pub mod audiobook_detail;
pub mod audiobooks;
pub mod artist;
pub mod favorites;
pub mod for_you_view;
pub mod home;
pub mod library;
pub mod listening_stats;
pub mod local;
pub mod playlists;
pub mod podcast_show;
pub mod podcasts;
pub mod radio;
pub mod search;
pub mod server;
pub mod settings;
pub mod settings_profiles;
#[cfg(not(target_os = "android"))]
pub mod theme_editor;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
pub mod ytdlp;
mod ytdlp_trim;
