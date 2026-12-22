pub mod artist_tags;
pub mod lastfm;
pub mod musicbrainz;
pub mod similar;

use std::sync::OnceLock;
use std::time::Duration;

/// Shared client so a stalled scrobble/MusicBrainz server cannot hang a
/// request forever.
pub(crate) fn http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default()
        })
        .clone()
}
