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

    fn local(id: &str, tracks: &[&str]) -> Playlist {
        Playlist {
            id: id.into(),
            name: id.into(),
            tracks: tracks.iter().map(PathBuf::from).collect(),
            cover_path: None,
        }
    }

    fn server(id: &str) -> JellyfinPlaylist {
        JellyfinPlaylist {
            id: id.into(),
            name: id.into(),
            tracks: vec!["vid1".into()],
            image_tag: None,
            cover_path: None,
        }
    }

    fn portable_track(path: &str, title: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: String::new(),
            title: title.into(),
            artist: "A".into(),
            album: String::new(),
            duration: 200,
            khz: 0,
            bitrate: 0,
            bit_depth: 0,
            format: String::new(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: vec![],
            replay_gain: Default::default(),
        }
    }

    #[test]
    fn portable_means_every_entry_plays_without_the_library() {
        assert!(local("m", &["ytmusic:abc", "soundcloud:00:x"]).is_portable());
        assert!(!local("f", &["ytmusic:abc", "C:/music/a.flac"]).is_portable());
        assert!(
            !local("e", &[]).is_portable(),
            "an empty playlist is not portable"
        );
    }

    #[test]
    fn removing_a_playlist_cleans_folders_overlay_and_metadata() {
        let mut store = PlaylistStore {
            playlists: vec![local("a", &["ytmusic:x"]), local("b", &["ytmusic:y"])],
            jellyfin_playlists: vec![server("PL1")],
            folders: vec![PlaylistFolder {
                id: "f".into(),
                name: "f".into(),
                playlist_ids: vec!["a".into(), "b".into()],
            }],
            ..Default::default()
        };
        store
            .external_tracks
            .insert("PL1".into(), vec![PathBuf::from("soundcloud:sc1")]);
        store.remember_entry(&portable_track("ytmusic:x", "X"));
        store.remember_entry(&portable_track("ytmusic:y", "Y"));
        store.remember_entry(&portable_track("soundcloud:sc1", "SC"));

        assert!(store.remove_playlist("a"));
        assert_eq!(store.folders[0].playlist_ids, vec!["b".to_string()]);
        assert!(!store.entry_meta.contains_key("ytmusic:x"));
        assert!(store.entry_meta.contains_key("ytmusic:y"));

        assert!(store.remove_playlist("PL1"));
        assert!(store.jellyfin_playlists.is_empty());
        assert!(!store.external_tracks.contains_key("PL1"));
        assert!(!store.entry_meta.contains_key("soundcloud:sc1"));

        assert!(!store.remove_playlist("nope"));
    }

    #[test]
    fn rename_trims_and_refuses_empty_names() {
        let mut store = PlaylistStore {
            playlists: vec![local("a", &[])],
            jellyfin_playlists: vec![server("PL1")],
            ..Default::default()
        };
        assert!(store.rename_playlist("a", "  Chill  "));
        assert_eq!(store.playlists[0].name, "Chill");
        assert!(store.rename_playlist("PL1", "Gym"));
        assert_eq!(store.jellyfin_playlists[0].name, "Gym");
        assert!(!store.rename_playlist("a", "   "));
        assert_eq!(store.playlists[0].name, "Chill");
        assert!(!store.rename_playlist("missing", "x"));
    }

    #[test]
    fn only_portable_entries_with_a_title_are_remembered() {
        let mut store = PlaylistStore::default();
        store.remember_entry(&portable_track("C:/m/a.flac", "File"));
        store.remember_entry(&portable_track("ytmusic:abc", ""));
        assert!(store.entry_meta.is_empty());
        store.remember_entry(&portable_track("ytmusic:abc", "Song"));
        assert_eq!(store.entry_meta["ytmusic:abc"].title, "Song");
    }

    #[test]
    fn stray_overlay_of_a_local_playlist_is_folded_in_once() {
        let mut store = PlaylistStore {
            playlists: vec![local("a", &["soundcloud:x"])],
            jellyfin_playlists: vec![server("PL1")],
            ..Default::default()
        };
        store.external_tracks.insert(
            "a".into(),
            vec![PathBuf::from("soundcloud:x"), PathBuf::from("soundcloud:y")],
        );
        store
            .external_tracks
            .insert("PL1".into(), vec![PathBuf::from("soundcloud:z")]);
        assert_eq!(store.absorb_overlay_into_local("a"), 1);
        assert_eq!(store.playlists[0].tracks.len(), 2);
        assert!(!store.external_tracks.contains_key("a"));
        assert_eq!(store.absorb_overlay_into_local("a"), 0);
        assert_eq!(
            store.absorb_overlay_into_local("PL1"),
            0,
            "server overlay stays"
        );
        assert!(store.external_tracks.contains_key("PL1"));
    }

    #[test]
    fn old_store_files_without_entry_meta_still_load() {
        let json = r#"{"playlists":[{"id":"a","name":"A","tracks":["ytmusic:x"]}]}"#;
        let store: PlaylistStore = serde_json::from_str(json).unwrap();
        assert!(store.entry_meta.is_empty());
        assert_eq!(store.playlists[0].tracks.len(), 1);
    }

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
    /// Title/artist/duration of playlist entries that are not files in the
    /// scanned library — YouTube ids and SoundCloud paths. A local playlist
    /// only stores paths, and a bare `ytmusic:<id>` path carries no title, so
    /// without this a YouTube song in a local (mixed) playlist could not be
    /// shown. Keyed by the entry's path string.
    #[serde(default)]
    pub entry_meta: std::collections::HashMap<String, EntryMeta>,
}

/// Display data remembered for a portable playlist entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct EntryMeta {
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub album_id: String,
}

/// Whether a playlist entry plays without the local library: a YouTube id or
/// a self-describing SoundCloud path. Such entries work in every source mode.
pub fn is_portable_entry(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("ytmusic:") || s.starts_with("soundcloud:")
}

impl Playlist {
    /// True when every entry is portable (and there is at least one), i.e. the
    /// playlist does not depend on the local library at all. These are the
    /// mixed YouTube + SoundCloud playlists; they are offered in server mode
    /// as well as in local mode.
    pub fn is_portable(&self) -> bool {
        !self.tracks.is_empty() && self.tracks.iter().all(|p| is_portable_entry(p))
    }
}

impl PlaylistStore {
    /// Remove a playlist of any kind together with everything that hangs off
    /// its id: folder membership, the external-track overlay and remembered
    /// entry metadata nothing else uses. Returns whether anything was removed.
    pub fn remove_playlist(&mut self, id: &str) -> bool {
        let before = self.playlists.len() + self.jellyfin_playlists.len();
        self.playlists.retain(|p| p.id != id);
        self.jellyfin_playlists.retain(|p| p.id != id);
        let removed = before != self.playlists.len() + self.jellyfin_playlists.len();
        for folder in &mut self.folders {
            folder.playlist_ids.retain(|pid| pid != id);
        }
        let had_overlay = self.external_tracks.remove(id).is_some();
        self.prune_entry_meta();
        removed || had_overlay
    }

    /// Rename a local or server playlist in the store. Returns whether a
    /// playlist with that id exists. The name is trimmed; empty is refused.
    pub fn rename_playlist(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        if let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) {
            p.name = name.to_string();
            return true;
        }
        if let Some(p) = self.jellyfin_playlists.iter_mut().find(|p| p.id == id) {
            p.name = name.to_string();
            return true;
        }
        false
    }

    /// Remember display data for a portable entry so a local playlist can
    /// show it later. Non-portable (file) entries are ignored: the library
    /// already knows them.
    pub fn remember_entry(&mut self, track: &Track) {
        if !is_portable_entry(&track.path) || track.title.is_empty() {
            return;
        }
        self.entry_meta.insert(
            track.path.to_string_lossy().into_owned(),
            EntryMeta {
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                duration: track.duration,
                album_id: track.album_id.clone(),
            },
        );
    }

    /// Move overlay entries stored under a LOCAL playlist's id into the
    /// playlist itself (skipping ones it already holds). Returns how many
    /// moved. Server playlists keep their overlay: it is the only place their
    /// SoundCloud songs can live.
    pub fn absorb_overlay_into_local(&mut self, id: &str) -> usize {
        let Some(pl) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return 0;
        };
        let Some(extra) = self.external_tracks.remove(id) else {
            return 0;
        };
        pl.add_unique(extra).0
    }

    /// Drop remembered metadata no playlist or overlay refers to any more.
    pub fn prune_entry_meta(&mut self) {
        if self.entry_meta.is_empty() {
            return;
        }
        let used: std::collections::HashSet<String> = self
            .playlists
            .iter()
            .flat_map(|p| p.tracks.iter())
            .chain(self.external_tracks.values().flatten())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.entry_meta.retain(|k, _| used.contains(k));
    }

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
