//! Shared building blocks for spoken-word content (podcasts + audiobooks):
//! settings, playback-speed helpers, the key that names one spoken item, the
//! on-disk layout and the JSON store helpers.
//!
//! Design: `docs/podcasts-audiobooks-plan.md`. Spoken items never mix into the
//! music library or the music listening stats; every queue entry that belongs
//! to this feature carries a [`SpokenRef`] in `Track::album_id`
//! (see `reader::spoken`).
//!
//! Work packages: see the table in the plan (IDs `SP-*`).

use crate::audiobook::BookProgress;
use crate::podcast::{EpisodeProgress, Subscription};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// --- constants ---------------------------------------------------------------

/// Slowest playback speed.
pub const MIN_SPEED: f32 = 0.5;
/// Fastest playback speed.
pub const MAX_SPEED: f32 = 3.0;
/// Speeds are kept on a 0.05 grid.
pub const SPEED_STEP: f32 = 0.05;
/// Speed cycle used by the speed chip in the player bar.
pub const SPEED_PRESETS: [f32; 9] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// An item with at most this many seconds left counts as finished.
pub const PLAYED_TAIL_SECS: u32 = 30;
/// A saved position below this is not worth resuming (start from 0).
pub const MIN_RESUME_SECS: u32 = 5;
/// "Continue listening" ignores items listened to for less than this.
pub const SHELF_MIN_SECS: u32 = 10;
/// Seconds between progress saves while playing (see `reader::podcast::state::SaveThrottle`).
pub const PROGRESS_SAVE_INTERVAL_SECS: u64 = 10;
/// File version written into every store file.
pub const STORE_VERSION: u32 = 1;

// --- settings ----------------------------------------------------------------

/// Shared settings (`AppConfig::spoken`, stored in `config.json`).
/// Subscriptions and progress are per profile, see [`SpokenPaths`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpokenSettings {
    /// Speed used for items without their own remembered speed.
    pub default_speed: f32,
    /// Skip-back button, seconds.
    pub skip_back_secs: u32,
    /// Skip-forward button, seconds.
    pub skip_forward_secs: u32,
    /// Rewind a little after a pause (`reader::podcast::state::smart_rewind_secs`).
    pub smart_rewind: bool,
    /// Delete the downloaded file once an episode is played.
    pub auto_delete_played: bool,
    /// Wait this long after "played" before deleting (hours).
    pub auto_delete_grace_hours: u32,
    /// Check subscribed feeds this often (hours); 0 = only manually.
    pub refresh_interval_hours: u32,
    /// Episodes kept per feed (older ones that are neither downloaded nor started are dropped).
    pub max_episodes_per_feed: usize,
    /// Folders scanned for audiobooks. Never part of the music library scan.
    pub audiobook_roots: Vec<PathBuf>,
    /// Where podcast downloads go; `None` = `<download dir>/Podcasts`.
    pub podcast_download_dir: Option<PathBuf>,
}

impl Default for SpokenSettings {
    fn default() -> Self {
        Self {
            default_speed: 1.0,
            skip_back_secs: 15,
            skip_forward_secs: 30,
            smart_rewind: true,
            auto_delete_played: false,
            auto_delete_grace_hours: 0,
            refresh_interval_hours: 6,
            max_episodes_per_feed: 300,
            audiobook_roots: Vec::new(),
            podcast_download_dir: None,
        }
    }
}

/// Allowed range for `max_episodes_per_feed` (same as the settings field).
pub const MAX_EPISODES_RANGE: (usize, usize) = (10, 2000);

impl SpokenSettings {
    /// `max_episodes_per_feed` clamped to [`MAX_EPISODES_RANGE`]: a hand-edited 0 would
    /// drop every episode, a huge value would only be bounded by the feed size limit.
    pub fn effective_max_episodes(&self) -> usize {
        self.max_episodes_per_feed
            .clamp(MAX_EPISODES_RANGE.0, MAX_EPISODES_RANGE.1)
    }
}

// --- playback speed ----------------------------------------------------------

/// `speed` rounded to the nearest [`SPEED_STEP`] and clamped to
/// [`MIN_SPEED`]..=[`MAX_SPEED`]. NaN gives 1.0; ±infinity clamps.
pub fn clamp_speed(speed: f32) -> f32 {
    if speed.is_nan() {
        return 1.0;
    }
    let rounded = (speed / SPEED_STEP).round() * SPEED_STEP;
    rounded.clamp(MIN_SPEED, MAX_SPEED)
}

/// Label for the speed chip: `"1×"`, `"1.25×"`, `"1.5×"`, `"0.5×"`, `"3×"`.
/// Shortest form without trailing zeros; the sign is U+00D7.
pub fn format_speed(speed: f32) -> String {
    // Speeds live on the 0.05 grid, so two decimals is the exact shortest form.
    let s = format!("{:.2}", speed);
    let s = s.trim_end_matches('0');
    let s = s.trim_end_matches('.');
    format!("{s}\u{d7}")
}

/// The first preset strictly above `current`; after the last one, wraps to the first.
pub fn next_speed_preset(current: f32) -> f32 {
    for preset in SPEED_PRESETS {
        if preset > current {
            return preset;
        }
    }
    SPEED_PRESETS[0]
}

/// Position after a skip button: `position + delta`, never below 0 and, when the
/// duration is known (`> 0`), never beyond `duration - 1` (so a long skip does
/// not silently finish the item).
pub fn skip_target(position_secs: u64, delta_secs: i64, duration_secs: Option<u64>) -> u64 {
    let moved = if delta_secs >= 0 {
        position_secs.saturating_add(delta_secs as u64)
    } else {
        position_secs.saturating_sub(delta_secs.unsigned_abs())
    };
    match duration_secs {
        Some(duration) if duration > 0 => moved.min(duration - 1),
        _ => moved,
    }
}

// --- naming one spoken item --------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpokenKind {
    Podcast,
    Audiobook,
}

/// Names one playable spoken item. Stored in `Track::album_id`.
///
/// | kind      | `container`  | `item`                 | `to_key()`                              |
/// |-----------|--------------|------------------------|-----------------------------------------|
/// | Podcast   | feed id      | episode id             | `spoken:podcast:<feed_id>:<episode_id>` |
/// | Audiobook | book id      | file index (decimal)   | `spoken:book:<book_id>:<file_index>`    |
///
/// Ids are `[A-Za-z0-9_-]{1,64}` ([`is_valid_spoken_id`]); the file index is digits only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpokenRef {
    pub kind: SpokenKind,
    pub container: String,
    pub item: String,
}

impl SpokenRef {
    pub fn podcast(feed_id: &str, episode_id: &str) -> Self {
        Self {
            kind: SpokenKind::Podcast,
            container: feed_id.to_string(),
            item: episode_id.to_string(),
        }
    }

    pub fn audiobook(book_id: &str, file_index: usize) -> Self {
        Self {
            kind: SpokenKind::Audiobook,
            container: book_id.to_string(),
            item: file_index.to_string(),
        }
    }

    /// Canonical string form, see the table above.
    pub fn to_key(&self) -> String {
        let kind = match self.kind {
            SpokenKind::Podcast => "podcast",
            SpokenKind::Audiobook => "book",
        };
        format!("spoken:{kind}:{}:{}", self.container, self.item)
    }

    /// Inverse of [`to_key`](Self::to_key). `None` for anything that is not exactly
    /// that shape: wrong prefix, wrong number of parts, invalid ids, non-numeric
    /// audiobook file index, trailing text.
    pub fn parse(s: &str) -> Option<SpokenRef> {
        let mut parts = s.split(':');
        let (Some(prefix), Some(kind), Some(container), Some(item)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if parts.next().is_some() || prefix != "spoken" {
            return None;
        }
        if !is_valid_spoken_id(container) || !is_valid_spoken_id(item) {
            return None;
        }
        match kind {
            "podcast" => Some(SpokenRef {
                kind: SpokenKind::Podcast,
                container: container.to_string(),
                item: item.to_string(),
            }),
            "book" => {
                if !item.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(SpokenRef {
                    kind: SpokenKind::Audiobook,
                    container: container.to_string(),
                    item: item.to_string(),
                })
            }
            _ => None,
        }
    }
}

/// `[A-Za-z0-9_-]{1,64}`: safe as a file-name component and inside a [`SpokenRef`].
pub fn is_valid_spoken_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

// --- on-disk layout ----------------------------------------------------------

/// Per-profile spoken-word files. Pure path arithmetic; nothing is created.
///
/// ```text
/// <config>/profiles/<profile>/spoken/
///     subscriptions.json         SubscriptionList
///     progress.json              SpokenProgress (episodes + books, small, saved often)
///     episodes/<feed_id>.json    EpisodeList (metadata of one feed, saved on refresh)
/// <config>/audiobooks.json       reader::audiobook::BookLibrary (shared by all profiles)
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokenPaths {
    pub dir: PathBuf,
    pub subscriptions: PathBuf,
    pub progress: PathBuf,
    pub episodes_dir: PathBuf,
}

impl SpokenPaths {
    /// `profile_dir` is `ProfilePaths::dir`.
    pub fn new(profile_dir: &Path) -> Self {
        let dir = profile_dir.join("spoken");
        Self {
            dir: dir.clone(),
            subscriptions: dir.join("subscriptions.json"),
            progress: dir.join("progress.json"),
            episodes_dir: dir.join("episodes"),
        }
    }

    /// `episodes/<feed_id>.json`; `None` when `feed_id` is not a valid id.
    pub fn episodes_file(&self, feed_id: &str) -> Option<PathBuf> {
        if !is_valid_spoken_id(feed_id) {
            return None;
        }
        Some(self.episodes_dir.join(format!("{feed_id}.json")))
    }

    /// The shared audiobook library file: `<config_dir>/audiobooks.json`.
    pub fn audiobook_library(config_dir: &Path) -> PathBuf {
        config_dir.join("audiobooks.json")
    }

    /// Where `episode_file_name` output for one feed goes:
    /// `<root>/<profile_id>/<feed_id>`. `None` unless both ids are valid.
    pub fn download_dir(root: &Path, profile_id: &str, feed_id: &str) -> Option<PathBuf> {
        if !is_valid_spoken_id(profile_id) || !is_valid_spoken_id(feed_id) {
            return None;
        }
        Some(root.join(profile_id).join(feed_id))
    }
}

// --- stores ------------------------------------------------------------------

/// `subscriptions.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionList {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub feeds: Vec<Subscription>,
}

impl Default for SubscriptionList {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            feeds: Vec::new(),
        }
    }
}

/// `progress.json`: everything that changes while playing. Keys are
/// [`SpokenRef::to_key`] for episodes and the book id for books.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpokenProgress {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub episodes: HashMap<String, EpisodeProgress>,
    #[serde(default)]
    pub books: HashMap<String, BookProgress>,
}

impl Default for SpokenProgress {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            episodes: HashMap::new(),
            books: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    /// The file exists but is not valid JSON for `T`.
    Corrupt(String),
    /// Written by a newer app (`version > STORE_VERSION`); never overwritten.
    TooNew(u32),
}

/// Reads `path` as JSON. A missing file gives `T::default()`. Invalid JSON is
/// `Corrupt` (the caller decides; nothing is deleted or renamed here). Parse
/// into a `serde_json::Value` first: a top-level `"version"` number greater than
/// [`STORE_VERSION`] is `TooNew(version)` whatever `T` is.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> Result<T, StoreError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(StoreError::Io(e)),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64) {
        if version > u64::from(STORE_VERSION) {
            return Err(StoreError::TooNew(version as u32));
        }
    }
    serde_json::from_value(value).map_err(|e| StoreError::Corrupt(e.to_string()))
}

/// Pretty-prints `value` to `path` with `atomic::write_atomic`, creating parent
/// directories first.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(StoreError::Io)?;
    }
    let data = serde_json::to_vec_pretty(value).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    crate::atomic::write_atomic(path, data).map_err(StoreError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("kopuz-spoken-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    // ---- settings (implemented, must keep passing) --------------------------

    #[test]
    fn settings_default_values() {
        let s = SpokenSettings::default();
        assert_eq!(s.skip_back_secs, 15);
        assert_eq!(s.skip_forward_secs, 30);
        assert!(close(s.default_speed, 1.0));
        assert!(!s.auto_delete_played);
    }

    #[test]
    fn settings_deserialize_from_empty_object() {
        let s: SpokenSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, SpokenSettings::default());
    }

    #[test]
    fn settings_deserialize_partial_keeps_other_defaults() {
        let s: SpokenSettings =
            serde_json::from_str(r#"{"skip_forward_secs":45,"future_field":1}"#).unwrap();
        assert_eq!(s.skip_forward_secs, 45);
        assert_eq!(s.skip_back_secs, 15);
    }

    // ---- SP-C1 speed ---------------------------------------------------------

    #[test]
    fn effective_max_episodes_is_clamped() {
        let mut s = SpokenSettings::default();
        assert_eq!(s.effective_max_episodes(), 300);
        s.max_episodes_per_feed = 0;
        assert_eq!(s.effective_max_episodes(), MAX_EPISODES_RANGE.0);
        s.max_episodes_per_feed = usize::MAX;
        assert_eq!(s.effective_max_episodes(), MAX_EPISODES_RANGE.1);
    }

    #[test]
    fn clamp_speed_limits() {
        assert!(close(clamp_speed(0.1), 0.5));
        assert!(close(clamp_speed(5.0), 3.0));
        assert!(close(clamp_speed(f32::INFINITY), 3.0));
        assert!(close(clamp_speed(f32::NEG_INFINITY), 0.5));
        assert!(close(clamp_speed(f32::NAN), 1.0));
    }

    #[test]
    fn clamp_speed_rounds_to_grid() {
        assert!(close(clamp_speed(1.0), 1.0));
        assert!(close(clamp_speed(1.2), 1.2));
        assert!(close(clamp_speed(1.234), 1.25));
        assert!(close(clamp_speed(0.5), 0.5));
        assert!(close(clamp_speed(3.0), 3.0));
    }

    #[test]
    fn format_speed_shortest_form() {
        assert_eq!(format_speed(1.0), "1\u{d7}");
        assert_eq!(format_speed(1.5), "1.5\u{d7}");
        assert_eq!(format_speed(1.25), "1.25\u{d7}");
        assert_eq!(format_speed(0.5), "0.5\u{d7}");
        assert_eq!(format_speed(3.0), "3\u{d7}");
        assert_eq!(format_speed(1.05), "1.05\u{d7}");
    }

    #[test]
    fn next_speed_preset_cycles() {
        assert!(close(next_speed_preset(1.0), 1.25));
        assert!(close(next_speed_preset(1.1), 1.25));
        assert!(close(next_speed_preset(0.1), 0.5));
        assert!(close(next_speed_preset(2.5), 3.0));
        assert!(close(next_speed_preset(3.0), 0.5));
    }

    #[test]
    fn skip_target_basics() {
        assert_eq!(skip_target(100, 30, Some(1000)), 130);
        assert_eq!(skip_target(100, -15, Some(1000)), 85);
        assert_eq!(skip_target(10, -15, Some(1000)), 0);
        assert_eq!(skip_target(0, -15, None), 0);
    }

    #[test]
    fn skip_target_never_reaches_the_end() {
        assert_eq!(skip_target(990, 30, Some(1000)), 999);
        assert_eq!(skip_target(5, 30, Some(1)), 0);
    }

    #[test]
    fn skip_target_unknown_or_zero_duration_is_unbounded_above() {
        assert_eq!(skip_target(100, 30, None), 130);
        assert_eq!(skip_target(100, 30, Some(0)), 130);
    }

    // ---- SP-C2 refs ----------------------------------------------------------

    #[test]
    fn spoken_ref_round_trip_podcast() {
        let r = SpokenRef::podcast("2e86815cbc504197", "ab12cd34ef56ab78");
        assert_eq!(
            r.to_key(),
            "spoken:podcast:2e86815cbc504197:ab12cd34ef56ab78"
        );
        assert_eq!(SpokenRef::parse(&r.to_key()), Some(r));
    }

    #[test]
    fn spoken_ref_round_trip_audiobook() {
        let r = SpokenRef::audiobook("book-1_x", 12);
        assert_eq!(r.to_key(), "spoken:book:book-1_x:12");
        assert_eq!(SpokenRef::parse(&r.to_key()), Some(r));
    }

    #[test]
    fn spoken_ref_parse_rejects_malformed() {
        for bad in [
            "",
            "spoken",
            "spoken:podcast",
            "spoken:podcast:feed",
            "spoken:podcast:feed:ep:extra",
            "spoken:radio:a:b",
            "podcast:a:b",
            "spoken:podcast::ep",
            "spoken:podcast:fe ed:ep",
            "spoken:podcast:../x:ep",
            "spoken:book:b:notanumber",
            "spoken:book:b:-1",
            "spoken:book:b:",
            "/music/song.mp3",
            "jellyfin:abc:def",
        ] {
            assert_eq!(SpokenRef::parse(bad), None, "{bad:?} must not parse");
        }
    }

    #[test]
    fn valid_spoken_ids() {
        assert!(is_valid_spoken_id("abc-DEF_123"));
        assert!(is_valid_spoken_id(&"a".repeat(64)));
        assert!(!is_valid_spoken_id(""));
        assert!(!is_valid_spoken_id(&"a".repeat(65)));
        assert!(!is_valid_spoken_id("a b"));
        assert!(!is_valid_spoken_id("a/b"));
        assert!(!is_valid_spoken_id("a\\b"));
        assert!(!is_valid_spoken_id(".."));
        assert!(!is_valid_spoken_id("a:b"));
        assert!(!is_valid_spoken_id("\u{e4}"));
    }

    // ---- SP-C3 paths ---------------------------------------------------------

    #[test]
    fn spoken_paths_layout() {
        let p = SpokenPaths::new(Path::new("/cfg/profiles/p1"));
        assert_eq!(p.dir, Path::new("/cfg/profiles/p1").join("spoken"));
        assert_eq!(p.subscriptions, p.dir.join("subscriptions.json"));
        assert_eq!(p.progress, p.dir.join("progress.json"));
        assert_eq!(p.episodes_dir, p.dir.join("episodes"));
    }

    #[test]
    fn episodes_file_validates_feed_id() {
        let p = SpokenPaths::new(Path::new("/cfg/profiles/p1"));
        assert_eq!(
            p.episodes_file("abc123"),
            Some(p.episodes_dir.join("abc123.json"))
        );
        assert_eq!(p.episodes_file("../evil"), None);
        assert_eq!(p.episodes_file(""), None);
        assert_eq!(p.episodes_file("a/b"), None);
    }

    #[test]
    fn audiobook_library_is_in_config_dir() {
        assert_eq!(
            SpokenPaths::audiobook_library(Path::new("/cfg")),
            Path::new("/cfg").join("audiobooks.json")
        );
    }

    #[test]
    fn download_dir_validates_both_ids() {
        let root = Path::new("/dl/Podcasts");
        assert_eq!(
            SpokenPaths::download_dir(root, "default", "feed1"),
            Some(root.join("default").join("feed1"))
        );
        assert_eq!(SpokenPaths::download_dir(root, "..", "feed1"), None);
        assert_eq!(SpokenPaths::download_dir(root, "default", "a/b"), None);
        assert_eq!(SpokenPaths::download_dir(root, "", "feed1"), None);
    }

    // ---- SP-C4 stores --------------------------------------------------------

    #[test]
    fn load_missing_file_gives_default() {
        let dir = temp_dir("missing");
        let list: SubscriptionList = load_or_default(&dir.join("nope.json")).unwrap();
        assert_eq!(list, SubscriptionList::default());
    }

    #[test]
    fn save_then_load_round_trips_and_creates_parents() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("a").join("b").join("progress.json");
        let mut progress = SpokenProgress::default();
        progress.episodes.insert(
            "spoken:podcast:f:e".into(),
            EpisodeProgress {
                position_secs: 321,
                played: false,
                ..Default::default()
            },
        );
        save_json(&path, &progress).unwrap();
        let back: SpokenProgress = load_or_default(&path).unwrap();
        assert_eq!(back, progress);
    }

    #[test]
    fn load_corrupt_file_is_an_error_not_a_default() {
        let dir = temp_dir("corrupt");
        let path = dir.join("subscriptions.json");
        std::fs::write(&path, b"{ not json").unwrap();
        let r: Result<SubscriptionList, _> = load_or_default(&path);
        assert!(matches!(r, Err(StoreError::Corrupt(_))));
        // the broken file is left untouched
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
    }

    #[test]
    fn load_tolerates_missing_fields_and_unknown_fields() {
        let dir = temp_dir("lenient");
        let path = dir.join("progress.json");
        std::fs::write(&path, br#"{"episodes":{},"something_new":true}"#).unwrap();
        let p: SpokenProgress = load_or_default(&path).unwrap();
        assert!(p.episodes.is_empty());
        assert!(p.books.is_empty());
    }

    #[test]
    fn load_newer_version_is_too_new() {
        let dir = temp_dir("toonew");
        let path = dir.join("subscriptions.json");
        std::fs::write(&path, br#"{"version":99,"feeds":[]}"#).unwrap();
        let r: Result<SubscriptionList, _> = load_or_default(&path);
        assert!(matches!(r, Err(StoreError::TooNew(99))));
    }
}
