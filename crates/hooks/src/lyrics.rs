//! Shared lyrics loader: turns a track plus the app config into a lyrics lookup, so the
//! right bar, the fullscreen view and the next-track prefetch do not each repeat the plumbing.

use config::AppConfig;
use utils::lyrics::{LyricsFailure, LyricsRequest};

pub use utils::lyrics::Lyrics;

/// The track fields a lyrics lookup depends on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LyricsTrack {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration: u64,
    pub path: String,
}

impl LyricsTrack {
    pub fn from_track(track: &reader::Track) -> Self {
        Self {
            artist: track.artist.clone(),
            title: track.title.clone(),
            album: track.album.clone(),
            duration: track.duration,
            path: track.path.to_string_lossy().into_owned(),
        }
    }
}

/// The config values a lyrics lookup depends on, copied out so no config lock is held while
/// the lookup runs.
#[derive(Debug, Clone, Default)]
pub struct LyricsSettings {
    pub server_url: Option<String>,
    pub server_token: Option<String>,
    pub server_user_id: Option<String>,
    pub prefer_local: bool,
    pub word_sync: bool,
}

impl LyricsSettings {
    pub fn from_config(conf: &AppConfig) -> Self {
        let (server_url, server_token, server_user_id) = match &conf.server {
            Some(server) => (
                Some(server.url.clone()),
                server.access_token.clone(),
                server.user_id.clone(),
            ),
            None => (None, None, None),
        };
        Self {
            server_url,
            server_token,
            server_user_id,
            prefer_local: conf.prefer_local_lyrics,
            word_sync: conf.prefer_word_synced_lyrics,
        }
    }
}

/// Answer already in the in-memory cache, if any.
pub fn cached(track: &LyricsTrack, settings: &LyricsSettings) -> Option<Option<Lyrics>> {
    utils::lyrics::cached_lyrics(
        &track.artist,
        &track.title,
        &track.album,
        track.duration,
        &track.path,
        settings.word_sync,
    )
}

/// Look lyrics up. `Ok(None)` is a conclusive "no lyrics"; `Err` means a source could not be
/// reached and the outcome was not cached.
pub async fn load(
    track: &LyricsTrack,
    settings: &LyricsSettings,
) -> Result<Option<Lyrics>, LyricsFailure> {
    utils::lyrics::fetch_lyrics(&LyricsRequest {
        artist: &track.artist,
        title: &track.title,
        album: &track.album,
        duration: track.duration,
        track_path: &track.path,
        server_url: settings.server_url.as_deref(),
        server_token: settings.server_token.as_deref(),
        server_user_id: settings.server_user_id.as_deref(),
        prefer_local: settings.prefer_local,
        word_sync: settings.word_sync,
    })
    .await
}

/// Short, translated reason for a failed lookup.
pub fn reason_text(failure: LyricsFailure) -> String {
    match failure {
        LyricsFailure::Network => i18n::t("lyrics_failed_offline"),
        LyricsFailure::Timeout => i18n::t("lyrics_failed_timeout"),
        LyricsFailure::Auth => i18n::t("lyrics_failed_auth"),
        LyricsFailure::Http(status) => {
            i18n::t_with("lyrics_failed_http", &[("status", status.to_string())])
        }
        LyricsFailure::Parse => i18n::t("lyrics_failed_parse"),
    }
}

/// What the lyrics panel shows for a lookup outcome: a miss and a failure get distinct text.
pub fn display(result: Result<Option<Lyrics>, LyricsFailure>) -> Option<Lyrics> {
    match result {
        Ok(found) => display_cached(found),
        Err(failure) => {
            tracing::warn!(?failure, "lyrics could not be read");
            Some(Lyrics::Plain(i18n::t_with(
                "lyrics_failed",
                &[("reason", reason_text(failure))],
            )))
        }
    }
}

/// Same as [`display`] for an answer that came from the cache (never a failure).
pub fn display_cached(found: Option<Lyrics>) -> Option<Lyrics> {
    found.or_else(|| Some(Lyrics::Plain(i18n::t("lyrics_not_found"))))
}
