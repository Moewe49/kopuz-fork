//! Persisted podcast data. Plain serde types, no logic: parsing lives in
//! `reader::podcast`, fetching in `server::podcast`, files in `config::spoken`.
//!
//! * [`Subscription`] — one followed feed (`subscriptions.json`, per profile).
//! * [`Episode`] — immutable metadata of one episode (`episodes/<feed_id>.json`).
//! * [`EpisodeProgress`] — what the listener did with it (`progress.json`).
//!
//! All text fields hold PLAIN TEXT (HTML already stripped by the parser); the UI
//! must render them as text, never as markup. All URLs were checked
//! (`reader::podcast::url_policy`) before they were stored, but are checked again
//! before use.

use serde::{Deserialize, Serialize};

/// One followed feed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    /// `reader::podcast::feed_id(feed_url)`.
    pub id: String,
    /// Normalised feed URL (`reader::podcast::normalize_feed_url`).
    pub feed_url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    /// Plain text, at most `reader::podcast::MAX_DESCRIPTION_CHARS` characters.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image_url: Option<String>,
    /// The show's web page.
    #[serde(default)]
    pub link: Option<String>,
    /// Language tag as written in the feed (`"en"`, `"de-DE"`), may be empty.
    #[serde(default)]
    pub language: String,
    /// Unix seconds.
    #[serde(default)]
    pub added_at: u64,
    /// Last attempt (also failed ones); 0 = never.
    #[serde(default)]
    pub last_checked: u64,
    /// Last successful refresh; 0 = never.
    #[serde(default)]
    pub last_success: u64,
    /// HTTP validators of the last successful fetch, for conditional requests.
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    /// Consecutive failed refreshes (drives back-off).
    #[serde(default)]
    pub fail_count: u32,
    /// Download new episodes automatically.
    #[serde(default)]
    pub auto_download: bool,
    /// Per-feed override of `SpokenSettings::auto_delete_played`.
    #[serde(default)]
    pub auto_delete_played: Option<bool>,
    /// Remembered speed for this show; `None` = `SpokenSettings::default_speed`.
    #[serde(default)]
    pub speed: Option<f32>,
}

/// One chapter (from `podcast:chapters` JSON or embedded). Sorted by start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Milliseconds from the start of the episode.
    pub start_ms: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
}

/// Metadata of one episode.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    /// `reader::podcast::episode_id(guid)`; stable across refreshes.
    pub id: String,
    /// The feed's own identifier (guid / atom:id), or a fallback, see `feed::parse_feed`.
    pub guid: String,
    pub title: String,
    /// Unix seconds; `None` when missing or unparseable.
    #[serde(default)]
    pub published: Option<i64>,
    /// Seconds, from `itunes:duration`; `None` when unknown.
    #[serde(default)]
    pub duration_secs: Option<u32>,
    /// http(s) URL of the audio.
    pub enclosure_url: String,
    /// MIME type as written, may be empty.
    #[serde(default)]
    pub enclosure_type: String,
    /// Declared size in bytes; `None` when missing or not a number.
    #[serde(default)]
    pub enclosure_len: Option<u64>,
    /// Plain text, at most `reader::podcast::MAX_DESCRIPTION_CHARS` characters.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub season: Option<u32>,
    #[serde(default)]
    pub episode_number: Option<u32>,
    #[serde(default)]
    pub explicit: bool,
    /// `<podcast:chapters url=…>`; fetched lazily by `server::podcast`.
    #[serde(default)]
    pub chapters_url: Option<String>,
    /// Chapters once fetched.
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

/// A downloaded episode file, relative to `SpokenPaths::download_dir(..)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedFile {
    /// Plain file name (no separators), from `reader::podcast::episode_file_name`.
    pub file_name: String,
    pub bytes: u64,
    /// Unix seconds.
    pub downloaded_at: u64,
}

/// What the listener did with one episode. Created on first play; absent = new.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EpisodeProgress {
    /// Resume position in seconds.
    #[serde(default)]
    pub position_secs: u32,
    #[serde(default)]
    pub played: bool,
    /// Unix seconds when it became played.
    #[serde(default)]
    pub played_at: Option<u64>,
    /// Unix seconds of the last time it was playing (orders "continue listening").
    #[serde(default)]
    pub last_played_at: u64,
    #[serde(default)]
    pub download: Option<DownloadedFile>,
    /// Remembered speed for this episode.
    #[serde(default)]
    pub speed: Option<f32>,
}

/// Episode metadata of one feed (`episodes/<feed_id>.json`), newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EpisodeList {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub episodes: Vec<Episode>,
}
