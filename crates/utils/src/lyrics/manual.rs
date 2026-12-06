//! Manual lyrics: candidate search across providers and per-track overrides the
//! user picked, pasted or imported.
//!
//! Interface fixed first (HANDOFF L1) so the hooks and UI packages can build
//! against it while the provider work fills the bodies in.

use super::Lyrics;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Where a candidate came from; shown as a badge in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsSource {
    Lrclib,
    Netease,
    Kugou,
    LyricsOvh,
    YouTubeMusic,
    Manual,
}

impl LyricsSource {
    /// Short display name (not translated: these are service names).
    pub fn label(self) -> &'static str {
        match self {
            LyricsSource::Lrclib => "LRCLIB",
            LyricsSource::Netease => "NetEase",
            LyricsSource::Kugou => "Kugou",
            LyricsSource::LyricsOvh => "lyrics.ovh",
            LyricsSource::YouTubeMusic => "YouTube Music",
            LyricsSource::Manual => "Manual",
        }
    }
}

/// One search hit with its lyrics already fetched, ready to preview and pick.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricsCandidate {
    pub source: LyricsSource,
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Recording length in seconds when the provider reports it.
    pub duration: Option<u64>,
    pub lyrics: Lyrics,
}

/// Search every web provider for `artist` / `title` (the user may have edited
/// them) and return all hits that carry lyrics, best first: closest duration to
/// `duration` (0 = unknown), synced before plain. Never errors: an unreachable
/// provider just contributes nothing. Bounded in time and in hits per provider.
pub async fn search_candidates(artist: &str, title: &str, duration: u64) -> Vec<LyricsCandidate> {
    let _ = (artist, title, duration);
    Vec::new()
}

// --- Per-track overrides -------------------------------------------------

static OVERRIDE_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn override_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    OVERRIDE_DIR.get_or_init(|| Mutex::new(None))
}

/// Directory that holds override files. Set once at startup next to the other
/// app data (see `config::plays::set_log_path`); until then overrides are off.
pub fn set_override_dir(dir: PathBuf) {
    *override_dir_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

/// The user's chosen lyrics for `track_key` (`config::lyrics_track_key`), if any.
pub fn load_override(track_key: &str) -> Option<Lyrics> {
    let _ = track_key;
    None
}

/// Store `lyrics` as the override for `track_key` (as LRC for synced lyrics,
/// plain text otherwise).
pub fn save_override(track_key: &str, lyrics: &Lyrics) -> std::io::Result<()> {
    let _ = (track_key, lyrics);
    Ok(())
}

/// Remove the override for `track_key`; a missing file is not an error.
pub fn clear_override(track_key: &str) -> std::io::Result<()> {
    let _ = track_key;
    Ok(())
}

/// Parse text the user pasted or imported: LRC (with `[mm:ss.xx]` stamps)
/// becomes synced lyrics, anything else plain. `None` for blank input.
pub fn parse_user_lyrics(text: &str) -> Option<Lyrics> {
    let _ = text;
    None
}
