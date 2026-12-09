use serde::{Deserialize, Deserializer, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub genre: String,
    pub year: u16,
    pub cover_path: Option<PathBuf>,
    #[serde(default)]
    pub manual_cover: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub album_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u64,
    pub khz: u32,
    #[serde(default)]
    pub bitrate: u16,
    /// Bits per sample for lossless sources; 0 = lossy or unknown.
    #[serde(default)]
    pub bit_depth: u8,
    /// Upper-case container/codec label ("FLAC", "OPUS"); empty = unknown.
    #[serde(default)]
    pub format: String,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    #[serde(default)]
    pub musicbrainz_release_id: Option<String>,
    #[serde(default)]
    pub musicbrainz_recording_id: Option<String>,
    #[serde(default)]
    pub musicbrainz_track_id: Option<String>,
    #[serde(default)]
    pub playlist_item_id: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    /// ReplayGain values from tags or server metadata; empty = unknown.
    #[serde(default)]
    pub replay_gain: config::ReplayGainInfo,
}

impl Track {
    /// Format label: the stored one, else the file extension of a real local
    /// path (so existing libraries show it without a rescan).
    pub fn format_label(&self) -> String {
        if !self.format.is_empty() {
            return self.format.clone();
        }
        if !self.path.is_absolute() {
            return String::new();
        }
        self.path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_default()
    }

    /// Display parts such as ["FLAC", "24-bit", "96 kHz"]; unknown parts are
    /// omitted. Bitrate ("320 kbps") is appended only when `with_bitrate`.
    pub fn quality(&self, with_bitrate: bool) -> Vec<String> {
        let mut parts = Vec::new();
        let format = self.format_label();
        if !format.is_empty() {
            parts.push(format);
        }
        let depth = format_bit_depth(self.bit_depth);
        if !depth.is_empty() {
            parts.push(depth);
        }
        let rate = format_sample_rate(self.khz);
        if !rate.is_empty() {
            parts.push(rate);
        }
        if with_bitrate && self.bitrate > 0 {
            parts.push(format!("{} kbps", self.bitrate));
        }
        parts
    }
}

/// What to do with the track's embedded front-cover picture on save.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum CoverChange {
    /// Leave the existing picture untouched.
    #[default]
    Keep,
    /// Strip the front-cover picture from the file.
    Remove,
    /// Replace the front cover with these image bytes (format auto-detected).
    Set(Vec<u8>),
}

/// User-supplied edits to a track's tags. Empty strings / `None` mean
/// "remove this tag from the file". Produced by the metadata editor UI and
/// consumed by [`crate::metadata::write_tags`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackEdits {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub cover: CoverChange,
}

#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Library {
    #[serde(
        default,
        alias = "root_path",
        deserialize_with = "deserialize_root_paths"
    )]
    pub root_paths: Vec<PathBuf>,
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    #[serde(default)]
    pub jellyfin_tracks: Vec<Track>,
    #[serde(default)]
    pub jellyfin_albums: Vec<Album>,
    #[serde(default)]
    pub jellyfin_genres: Vec<(String, String)>,
    /// When each server album first showed up here (unix seconds), keyed by
    /// the normalised album id. Backs the home "Recently added" row: the
    /// library vectors are in sync/name order, which says nothing about
    /// recency. 0 = known, but already there before we started tracking.
    #[serde(default)]
    pub album_added: std::collections::HashMap<String, u64>,
    /// Unix timestamp (seconds) of the last successful YT library sync.
    /// `None` means "never synced" → the Favorites page kicks off an
    /// initial fetch on next mount. Cleared by the manual refresh
    /// button to force a re-fetch.
    #[serde(default)]
    pub last_yt_sync_at: Option<u64>,
    /// Companion to `last_yt_sync_at` for the YT playlists list.
    /// Tracked separately because the favorites page and the playlists
    /// page are independent — one synced doesn't imply the other.
    #[serde(default)]
    pub last_yt_playlists_sync_at: Option<u64>,
    #[serde(default)]
    pub server_artist_images: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub local_artist_images: std::collections::HashMap<String, PathBuf>,
    /// User-set custom artist photos, keyed by normalized (trim+lowercase) artist name.
    /// Overrides both local_artist_images and server_artist_images when present.
    #[serde(default)]
    pub custom_artist_images: std::collections::HashMap<String, PathBuf>,
    /// Reason the last server library sync failed. Runtime-only: never
    /// persisted, so a stale error cannot survive a restart.
    #[serde(skip)]
    pub sync_error: Option<String>,
    /// True while a server library sync is running (runtime-only).
    #[serde(skip)]
    pub sync_in_progress: bool,
}

fn deserialize_root_paths<'de, D>(deserializer: D) -> Result<Vec<PathBuf>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(PathBuf),
        Many(Vec<PathBuf>),
    }
    match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(p) => Ok(vec![p]),
        OneOrMany::Many(v) => Ok(v),
    }
}

impl Library {
    pub fn new(root_paths: Vec<PathBuf>) -> Self {
        Self {
            root_paths,
            ..Default::default()
        }
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(path)?;
        let library = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(library)
    }

    /// Writes the **local part only** (scanned files, local artist images):
    /// the server mirror belongs to the account profile and lives in its
    /// `server_library.json` ([`Library::save_server_part`],
    /// [`Library::save_split`]). Use [`Library::save_complete`] for the legacy
    /// single-file layout.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        self.save_local(path)
    }

    /// Writes everything into one file (the pre-profiles layout). Only for an
    /// installation that has no profile store to put the server part into.
    pub fn save_complete(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        config::atomic::write_atomic(path, data)
    }

    pub fn add_track(&mut self, track: Track) {
        if let Some(index) = self.tracks.iter().position(|t| t.path == track.path) {
            self.tracks[index] = track;
        } else {
            self.tracks.push(track);
        }
    }

    pub fn add_album(&mut self, album: Album) {
        if let Some(index) = self.albums.iter().position(|a| a.id == album.id) {
            let mut new_album = album;
            let existing = &self.albums[index];
            if new_album.cover_path.is_none() || existing.manual_cover {
                new_album.cover_path = existing.cover_path.clone();
            }
            if existing.manual_cover {
                new_album.manual_cover = true;
            }
            self.albums[index] = new_album;
        } else {
            self.albums.push(album);
        }
    }

    pub fn remove_track(&mut self, path: &Path) {
        self.tracks.retain(|t| t.path != path);
    }

    pub fn remove_album(&mut self, album_id: &str) {
        self.albums.retain(|a| a.id != album_id);
        self.tracks.retain(|t| t.album_id != album_id);
    }
}

/// Split a display artist string into individual names. Deliberately
/// conservative: only `;` and "feat."/"ft."/"featuring" markers split, because
/// ", " and " & " appear inside real names ("Earth, Wind & Fire",
/// "Simon & Garfunkel"). Sources that know the real list fill `Track.artists`.
pub fn split_artist_names(artist: &str) -> Vec<String> {
    const SEP: char = '\u{1}';
    let mut normalized = artist.replace(';', "\u{1}");
    for marker in [
        " feat. ",
        " feat ",
        " ft. ",
        " featuring ",
        " Feat. ",
        " Ft. ",
        " Featuring ",
    ] {
        normalized = normalized.replace(marker, "\u{1}");
    }
    let mut out: Vec<String> = Vec::new();
    for part in normalized.split(SEP) {
        let name = part.trim();
        if !name.is_empty() && !out.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    out
}

impl Track {
    /// All artist names for display. Prefers the `artists` list when it holds
    /// more than one entry, otherwise splits the `artist` string. Falls back to
    /// the whole `artist` string so a single artist is never altered.
    pub fn artist_names(&self) -> Vec<String> {
        let listed: Vec<String> = self
            .artists
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        if listed.len() > 1 {
            return listed;
        }
        let split = split_artist_names(&self.artist);
        if split.len() > 1 {
            return split;
        }
        vec![self.artist.clone()]
    }
}

#[cfg(test)]
mod tests {
    use super::{Library, split_artist_names};
    use std::path::PathBuf;

    #[test]
    fn split_artist_names_handles_separators() {
        assert_eq!(split_artist_names("A; B"), vec!["A", "B"]);
        assert_eq!(split_artist_names("A feat. B"), vec!["A", "B"]);
        assert_eq!(
            split_artist_names("Simon & Garfunkel"),
            vec!["Simon & Garfunkel"]
        );
        assert_eq!(
            split_artist_names("Earth, Wind & Fire"),
            vec!["Earth, Wind & Fire"]
        );
        assert_eq!(split_artist_names("A; a"), vec!["A"]);
        assert!(split_artist_names("  ").is_empty());
    }

    #[test]
    fn library_deserializes_legacy_root_path() {
        let json = r#"{
            "root_path": "/music",
            "tracks": [],
            "albums": []
        }"#;

        let library: Library = serde_json::from_str(json).unwrap();

        assert_eq!(library.root_paths, vec![PathBuf::from("/music")]);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<PathBuf>,
    #[serde(default)]
    pub cover_path: Option<PathBuf>,
}

impl Playlist {
    /// Appends the paths not already present; returns `(added, skipped)`.
    pub fn add_unique(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> (usize, usize) {
        let (mut added, mut skipped) = (0, 0);
        for path in paths {
            if self.tracks.contains(&path) {
                skipped += 1;
            } else {
                self.tracks.push(path);
                added += 1;
            }
        }
        (added, skipped)
    }
}

#[cfg(test)]
mod playlist_tests {
    use super::*;

    #[test]
    fn add_unique_counts_added_and_skipped() {
        let mut pl = Playlist {
            id: "1".into(),
            name: "p".into(),
            tracks: vec![PathBuf::from("a")],
            cover_path: None,
        };
        let r = pl.add_unique(["a", "b", "b", "c"].map(PathBuf::from));
        assert_eq!(r, (2, 2));
        assert_eq!(pl.tracks.len(), 3);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JellyfinPlaylist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<String>,
    #[serde(default)]
    pub image_tag: Option<String>,
    #[serde(default)]
    pub cover_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaylistFolder {
    pub id: String,
    pub name: String,
    pub playlist_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PlaylistStore {
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    pub jellyfin_playlists: Vec<JellyfinPlaylist>,
    #[serde(default)]
    pub folders: Vec<PlaylistFolder>,
    /// Non-server tracks (e.g. SoundCloud) attached to a playlist that can't
    /// hold them server-side — keyed by playlist id (a YT/Jellyfin playlist
    /// id or "LM"). Each value is a list of self-describing track paths. The
    /// playlist view merges these in so a SoundCloud song shows and plays
    /// inside a YouTube Music playlist even though YT can't store it.
    #[serde(default)]
    pub external_tracks: std::collections::HashMap<String, Vec<PathBuf>>,
}

impl PlaylistStore {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(path)?;
        let store = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        config::atomic::write_atomic(path, data)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FavoritesStore {
    #[serde(default)]
    pub local_favorites: Vec<PathBuf>,
    #[serde(default)]
    pub jellyfin_favorites: Vec<String>,
}

impl FavoritesStore {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(path)?;
        let store = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        config::atomic::write_atomic(path, data)
    }

    pub fn is_local_favorite(&self, path: &Path) -> bool {
        self.local_favorites.iter().any(|p| p == path)
    }

    pub fn is_jellyfin_favorite(&self, id: &str) -> bool {
        self.jellyfin_favorites.iter().any(|i| i == id)
    }

    pub fn toggle_local(&mut self, path: PathBuf) -> bool {
        if let Some(pos) = self.local_favorites.iter().position(|p| p == &path) {
            self.local_favorites.remove(pos);
            false
        } else {
            self.local_favorites.push(path);
            true
        }
    }

    pub fn set_jellyfin(&mut self, id: String, is_fav: bool) {
        if is_fav {
            if !self.jellyfin_favorites.contains(&id) {
                self.jellyfin_favorites.push(id);
            }
        } else {
            self.jellyfin_favorites.retain(|i| i != &id);
        }
    }
}

/// "44.1 kHz" / "96 kHz": one decimal only when the rate is not a whole kHz.
/// Returns an empty string for an unknown (0) rate.
pub fn format_sample_rate(hz: u32) -> String {
    if hz == 0 {
        return String::new();
    }
    let tenths = (u64::from(hz) + 50) / 100;
    if tenths % 10 == 0 {
        format!("{} kHz", tenths / 10)
    } else {
        format!("{}.{} kHz", tenths / 10, tenths % 10)
    }
}

/// "24-bit", or an empty string when the depth is unknown / lossy.
pub fn format_bit_depth(bits: u8) -> String {
    if bits == 0 {
        String::new()
    } else {
        format!("{bits}-bit")
    }
}

#[cfg(test)]
mod quality_format_tests {
    use super::*;

    #[test]
    fn sample_rate_formatting() {
        assert_eq!(format_sample_rate(0), "");
        assert_eq!(format_sample_rate(44_100), "44.1 kHz");
        assert_eq!(format_sample_rate(48_000), "48 kHz");
        assert_eq!(format_sample_rate(96_000), "96 kHz");
        assert_eq!(format_sample_rate(88_200), "88.2 kHz");
    }

    #[test]
    fn bit_depth_formatting() {
        assert_eq!(format_bit_depth(0), "");
        assert_eq!(format_bit_depth(24), "24-bit");
    }

    fn blank_track() -> Track {
        serde_json::from_str(
            r#"{"path":"jellyfin:1","album_id":"x","title":"t","artist":"a","album":"b","duration":1,"khz":0,"track_number":null,"disc_number":null}"#,
        )
        .expect("track json")
    }

    #[test]
    fn quality_hi_res_flac() {
        let mut t = blank_track();
        t.format = "FLAC".into();
        t.bit_depth = 24;
        t.khz = 96_000;
        t.bitrate = 2304;
        assert_eq!(t.quality(false), vec!["FLAC", "24-bit", "96 kHz"]);
        assert_eq!(
            t.quality(true).last().map(String::as_str),
            Some("2304 kbps")
        );
    }

    #[test]
    fn quality_lossy_and_unknown() {
        let mut t = blank_track();
        assert!(t.quality(true).is_empty());
        t.format = "MP3".into();
        t.khz = 44_100;
        t.bitrate = 320;
        assert_eq!(t.quality(true).join(" · "), "MP3 · 44.1 kHz · 320 kbps");
    }

    #[test]
    fn quality_format_falls_back_to_local_extension() {
        let mut t = blank_track();
        t.path = std::env::temp_dir().join("song.flac");
        assert_eq!(t.quality(false), vec!["FLAC"]);
    }

    #[test]
    fn old_library_json_without_bit_depth_loads() {
        let json = r#"{"path":"a.flac","album_id":"x","title":"t","artist":"a","album":"b","duration":1,"khz":44100,"track_number":null,"disc_number":null}"#;
        let t: Track = serde_json::from_str(json).expect("old track json");
        assert_eq!(t.bit_depth, 0);
    }
}
