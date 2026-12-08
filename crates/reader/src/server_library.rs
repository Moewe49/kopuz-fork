//! The account-bound half of [`Library`].
//!
//! `library.json` used to mix two things: the scanned local files (shared by
//! everyone who uses this installation) and the mirror of one online account
//! (Jellyfin/Subsonic/YouTube Music tracks, albums, sync stamps, artist images).
//! With account profiles the mirror belongs to the profile, otherwise a second
//! person would see the first one's likes and playlists' tracks.
//!
//! * [`ServerLibrary`] is that account-bound part. It lives in
//!   `profiles/<id>/server_library.json`.
//! * `library.json` keeps only the local part ([`Library::save`] writes exactly
//!   that), in a layout an older app still reads.
//! * [`take_over_server_part`] moves the server part of an existing
//!   `library.json` into the default profile once. It copies; the old file is
//!   backed up and never deleted.
//!
//! The runtime shape does not change: the app keeps one [`Library`] value and
//! the ~100 readers of `jellyfin_tracks` & co. stay as they are
//! ([`Library::with_server`] recombines the halves after loading).

use crate::models::{Album, Library, Track};
use config::atomic::{sibling_with_suffix, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Suffix of the one-time copy of `library.json` made before its server part
/// is taken over (`library.json.pre-profiles.bak`).
pub const LIBRARY_BACKUP_SUFFIX: &str = ".pre-profiles.bak";

/// Everything in a [`Library`] that belongs to the signed-in account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerLibrary {
    #[serde(default)]
    pub jellyfin_tracks: Vec<Track>,
    #[serde(default)]
    pub jellyfin_albums: Vec<Album>,
    #[serde(default)]
    pub jellyfin_genres: Vec<(String, String)>,
    /// See [`Library::album_added`].
    #[serde(default)]
    pub album_added: HashMap<String, u64>,
    /// See [`Library::last_yt_sync_at`].
    #[serde(default)]
    pub last_yt_sync_at: Option<u64>,
    /// See [`Library::last_yt_playlists_sync_at`].
    #[serde(default)]
    pub last_yt_playlists_sync_at: Option<u64>,
    #[serde(default)]
    pub server_artist_images: HashMap<String, String>,
}

/// Borrowed views used to write each half without cloning the track vectors.
/// `tests::views_cover_every_library_field` fails to compile when a field is
/// added to [`Library`] without deciding which half it belongs to.
#[derive(Serialize)]
struct LocalView<'a> {
    root_paths: &'a [PathBuf],
    tracks: &'a [Track],
    albums: &'a [Album],
    local_artist_images: &'a HashMap<String, PathBuf>,
    custom_artist_images: &'a HashMap<String, PathBuf>,
}

#[derive(Serialize)]
struct ServerView<'a> {
    jellyfin_tracks: &'a [Track],
    jellyfin_albums: &'a [Album],
    jellyfin_genres: &'a [(String, String)],
    album_added: &'a HashMap<String, u64>,
    last_yt_sync_at: Option<u64>,
    last_yt_playlists_sync_at: Option<u64>,
    server_artist_images: &'a HashMap<String, String>,
}

fn invalid_data(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

impl ServerLibrary {
    /// A missing file is an empty server library. An unreadable one is backed
    /// up (`.bak`) and replaced by an empty one: it is only a mirror of the
    /// account and the next sync rebuilds it.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        match serde_json::from_str(&text) {
            Ok(v) => Ok(v),
            Err(e) => {
                tracing::warn!("server library {path:?} is unreadable ({e}); starting empty");
                if let Err(be) = fs::copy(path, sibling_with_suffix(path, ".bak")) {
                    tracing::warn!("could not back up the broken server library: {be}");
                }
                Ok(Self::default())
            }
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        save_json(path, self)
    }
}

fn save_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_string(value).map_err(invalid_data)?;
    write_atomic(path, data)
}

impl Library {
    /// Split into the local part (server fields cleared) and the account part.
    /// Lossless: `local.with_server(server)` is the original again.
    pub fn split_server(self) -> (Library, ServerLibrary) {
        let Library {
            root_paths,
            tracks,
            albums,
            jellyfin_tracks,
            jellyfin_albums,
            jellyfin_genres,
            album_added,
            last_yt_sync_at,
            last_yt_playlists_sync_at,
            server_artist_images,
            local_artist_images,
            custom_artist_images,
            sync_error,
            sync_in_progress,
        } = self;
        (
            Library {
                root_paths,
                tracks,
                albums,
                local_artist_images,
                custom_artist_images,
                sync_error,
                sync_in_progress,
                ..Library::default()
            },
            ServerLibrary {
                jellyfin_tracks,
                jellyfin_albums,
                jellyfin_genres,
                album_added,
                last_yt_sync_at,
                last_yt_playlists_sync_at,
                server_artist_images,
            },
        )
    }

    /// This library with its account part replaced by `server`.
    pub fn with_server(self, server: ServerLibrary) -> Library {
        let ServerLibrary {
            jellyfin_tracks,
            jellyfin_albums,
            jellyfin_genres,
            album_added,
            last_yt_sync_at,
            last_yt_playlists_sync_at,
            server_artist_images,
        } = server;
        Library {
            jellyfin_tracks,
            jellyfin_albums,
            jellyfin_genres,
            album_added,
            last_yt_sync_at,
            last_yt_playlists_sync_at,
            server_artist_images,
            ..self
        }
    }

    /// Copy of the account part.
    pub fn server_part(&self) -> ServerLibrary {
        self.clone().split_server().1
    }

    /// Load the local part from `local_path` and the account part from
    /// `server_path`. Server fields still present in `local_path` (a file
    /// written before profiles, or by an older app) are ignored: the profile's
    /// own file is the source of truth once it exists
    /// ([`take_over_server_part`] does the one-time move).
    pub fn load_split(local_path: &Path, server_path: &Path) -> io::Result<Library> {
        let (local, _embedded) = Library::load(local_path)?.split_server();
        Ok(local.with_server(ServerLibrary::load(server_path)?))
    }

    /// Write the local part only (what `library.json` holds with profiles).
    pub fn save_local(&self, path: &Path) -> io::Result<()> {
        save_json(
            path,
            &LocalView {
                root_paths: &self.root_paths,
                tracks: &self.tracks,
                albums: &self.albums,
                local_artist_images: &self.local_artist_images,
                custom_artist_images: &self.custom_artist_images,
            },
        )
    }

    /// Write the account part only (`profiles/<id>/server_library.json`).
    pub fn save_server_part(&self, path: &Path) -> io::Result<()> {
        save_json(
            path,
            &ServerView {
                jellyfin_tracks: &self.jellyfin_tracks,
                jellyfin_albums: &self.jellyfin_albums,
                jellyfin_genres: &self.jellyfin_genres,
                album_added: &self.album_added,
                last_yt_sync_at: self.last_yt_sync_at,
                last_yt_playlists_sync_at: self.last_yt_playlists_sync_at,
                server_artist_images: &self.server_artist_images,
            },
        )
    }

    /// Persist both halves: local part first (it is the bigger loss if it
    /// goes missing), then the account part. Both writes are atomic.
    pub fn save_split(&self, local_path: &Path, server_path: &Path) -> io::Result<()> {
        self.save_local(local_path)?;
        self.save_server_part(server_path)
    }
}

/// What [`take_over_server_part`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    /// The server part was copied into `server_path`.
    Taken,
    /// `server_path` already exists; nothing was touched.
    AlreadyDone,
    /// There is no `library.json` yet, so there is nothing to take over.
    NothingToTake,
}

/// One-time move of the server part of an existing single-user `library.json`
/// into `server_path` (the default profile's `server_library.json`).
///
/// * Idempotent: once `server_path` exists it returns [`Takeover::AlreadyDone`]
///   without reading `local_path`. (So it is cheap to call on every start.)
/// * Lossless: `local_path` is copied to `library.json.pre-profiles.bak` once
///   *before* anything is written; it is never deleted. The first
///   [`Library::save`] afterwards rewrites it without the server part.
/// * Crash-safe: `server_path` is written last and atomically; an interrupted
///   run is simply repeated.
///
/// An empty `server_path` is written for a local-only install too, so the
/// (potentially large) `library.json` is not parsed again on later starts.
pub fn take_over_server_part(local_path: &Path, server_path: &Path) -> io::Result<Takeover> {
    if server_path.exists() {
        return Ok(Takeover::AlreadyDone);
    }
    if !local_path.is_file() {
        return Ok(Takeover::NothingToTake);
    }
    let library = Library::load(local_path)?;

    let backup = sibling_with_suffix(local_path, LIBRARY_BACKUP_SUFFIX);
    if !backup.exists() {
        let tmp = sibling_with_suffix(&backup, ".tmp");
        let copied = fs::copy(local_path, &tmp).and_then(|_| fs::rename(&tmp, &backup));
        if let Err(e) = copied {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }

    library.save_server_part(server_path)?;
    Ok(Takeover::Taken)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kopuz-serverlib-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn track(path: &str, album_id: &str, title: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: album_id.into(),
            title: title.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration: 200,
            khz: 44100,
            bitrate: 320,
            bit_depth: 0,
            format: String::new(),
            track_number: Some(1),
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: Some("pl-item".into()),
            artists: vec!["Artist".into()],
            replay_gain: Default::default(),
        }
    }

    pub(crate) fn album(id: &str, title: &str) -> Album {
        Album {
            id: id.into(),
            title: title.into(),
            artist: "Artist".into(),
            genre: "Rock".into(),
            year: 2001,
            cover_path: Some(PathBuf::from("/covers/a.jpg")),
            manual_cover: true,
        }
    }

    /// A library with every persisted field set to something non-default.
    pub(crate) fn full_library() -> Library {
        Library {
            root_paths: vec![PathBuf::from("/music"), PathBuf::from("/more")],
            tracks: vec![track("/music/a.flac", "al-1", "Local A")],
            albums: vec![album("al-1", "Local Album")],
            jellyfin_tracks: vec![
                track("ytmusic:abc", "yt-al", "Server A"),
                track("ytmusic:def", "yt-al", "Server B"),
            ],
            jellyfin_albums: vec![album("yt-al", "Server Album")],
            jellyfin_genres: vec![("g1".into(), "Rock".into())],
            album_added: [("yt-al".to_string(), 1_700_000_000)].into(),
            last_yt_sync_at: Some(1_700_000_100),
            last_yt_playlists_sync_at: Some(1_700_000_200),
            server_artist_images: [("Artist".to_string(), "https://img/x".to_string())].into(),
            local_artist_images: [("Artist".to_string(), PathBuf::from("/img/l.jpg"))].into(),
            custom_artist_images: [("artist".to_string(), PathBuf::from("/img/c.jpg"))].into(),
            sync_error: None,
            sync_in_progress: false,
        }
    }

    /// Compile-time guard: adding a `Library` field breaks this until the new
    /// field is assigned to the local or the server half.
    #[test]
    fn views_cover_every_library_field() {
        let lib = full_library();
        let Library {
            root_paths: _,
            tracks: _,
            albums: _,
            jellyfin_tracks: _,
            jellyfin_albums: _,
            jellyfin_genres: _,
            album_added: _,
            last_yt_sync_at: _,
            last_yt_playlists_sync_at: _,
            server_artist_images: _,
            local_artist_images: _,
            custom_artist_images: _,
            sync_error: _,
            sync_in_progress: _,
        } = lib;
    }

    #[test]
    fn split_and_recombine_is_lossless() {
        let original = full_library();
        let (local, server) = original.clone().split_server();

        assert!(local.jellyfin_tracks.is_empty() && local.jellyfin_albums.is_empty());
        assert!(local.jellyfin_genres.is_empty() && local.album_added.is_empty());
        assert!(local.last_yt_sync_at.is_none() && local.last_yt_playlists_sync_at.is_none());
        assert!(local.server_artist_images.is_empty());
        assert_eq!(local.tracks, original.tracks);
        assert_eq!(local.root_paths, original.root_paths);
        assert_eq!(local.local_artist_images, original.local_artist_images);
        assert_eq!(local.custom_artist_images, original.custom_artist_images);
        assert_eq!(server.jellyfin_tracks.len(), 2);
        assert_eq!(original.server_part(), server);

        assert_eq!(local.with_server(server), original);
    }

    #[test]
    fn split_files_round_trip_and_hold_only_their_half() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        let original = full_library();

        original.save_split(&lib_path, &srv_path).unwrap();

        let local_text = fs::read_to_string(&lib_path).unwrap();
        assert!(!local_text.contains("jellyfin_"), "{local_text}");
        assert!(!local_text.contains("last_yt_sync_at"));
        assert!(!local_text.contains("server_artist_images"));
        assert!(!local_text.contains("album_added"));
        let server_text = fs::read_to_string(&srv_path).unwrap();
        assert!(!server_text.contains("\"tracks\""));
        assert!(!server_text.contains("root_paths"));

        assert_eq!(Library::load_split(&lib_path, &srv_path).unwrap(), original);
        // The local file alone is still a valid library for an older app.
        let old_app_view = Library::load(&lib_path).unwrap();
        assert_eq!(old_app_view.tracks, original.tracks);
    }

    #[test]
    fn save_writes_the_local_part_only() {
        let tmp = TempDir::new();
        let path = tmp.0.join("library.json");
        let original = full_library();
        original.save(&path).unwrap();
        let loaded = Library::load(&path).unwrap();
        assert!(loaded.jellyfin_tracks.is_empty());
        assert_eq!(loaded.tracks, original.tracks);
    }

    #[test]
    fn save_complete_keeps_the_legacy_single_file_layout() {
        let tmp = TempDir::new();
        let path = tmp.0.join("library.json");
        let original = full_library();
        original.save_complete(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), original);
    }

    #[test]
    fn load_split_ignores_a_server_part_left_in_library_json() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        full_library().save_complete(&lib_path).unwrap();
        let mine = Library::default().with_server(ServerLibrary {
            last_yt_sync_at: Some(5),
            ..ServerLibrary::default()
        });
        mine.save_server_part(&srv_path).unwrap();

        let loaded = Library::load_split(&lib_path, &srv_path).unwrap();
        assert_eq!(loaded.tracks.len(), 1);
        assert!(loaded.jellyfin_tracks.is_empty());
        assert_eq!(loaded.last_yt_sync_at, Some(5));
    }

    #[test]
    fn missing_server_file_is_an_empty_server_library() {
        let tmp = TempDir::new();
        let lib_path = tmp.0.join("library.json");
        full_library().save_local(&lib_path).unwrap();
        let loaded = Library::load_split(&lib_path, &tmp.0.join("nope.json")).unwrap();
        assert!(loaded.jellyfin_tracks.is_empty());
        assert_eq!(loaded.tracks.len(), 1);
    }

    #[test]
    fn broken_server_file_is_backed_up_and_reset() {
        let tmp = TempDir::new();
        let srv_path = tmp.0.join("srv.json");
        fs::write(&srv_path, "{ not json").unwrap();
        assert_eq!(
            ServerLibrary::load(&srv_path).unwrap(),
            ServerLibrary::default()
        );
        assert_eq!(
            fs::read_to_string(sibling_with_suffix(&srv_path, ".bak")).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn takeover_moves_the_server_part_and_keeps_the_original() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        let original = full_library();
        original.save_complete(&lib_path).unwrap();
        let original_bytes = fs::read(&lib_path).unwrap();

        assert_eq!(
            take_over_server_part(&lib_path, &srv_path).unwrap(),
            Takeover::Taken
        );

        // Server part arrived intact; library.json untouched (until the next save).
        assert_eq!(
            ServerLibrary::load(&srv_path).unwrap(),
            original.server_part()
        );
        assert_eq!(fs::read(&lib_path).unwrap(), original_bytes);
        let backup = sibling_with_suffix(&lib_path, LIBRARY_BACKUP_SUFFIX);
        assert_eq!(fs::read(&backup).unwrap(), original_bytes);

        // The state a boot builds is the original library.
        assert_eq!(Library::load_split(&lib_path, &srv_path).unwrap(), original);
    }

    #[test]
    fn takeover_is_idempotent() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        let original = full_library();
        original.save_complete(&lib_path).unwrap();
        take_over_server_part(&lib_path, &srv_path).unwrap();
        let srv_bytes = fs::read(&srv_path).unwrap();
        let backup = sibling_with_suffix(&lib_path, LIBRARY_BACKUP_SUFFIX);
        let backup_bytes = fs::read(&backup).unwrap();

        // After the first save library.json has lost the server part; a second
        // takeover must not replace the profile's data with that.
        original.save_split(&lib_path, &srv_path).unwrap();
        let srv_after_save = fs::read(&srv_path).unwrap();
        assert_eq!(srv_after_save, srv_bytes);
        assert_eq!(
            take_over_server_part(&lib_path, &srv_path).unwrap(),
            Takeover::AlreadyDone
        );
        assert_eq!(fs::read(&srv_path).unwrap(), srv_bytes);
        assert_eq!(fs::read(&backup).unwrap(), backup_bytes);
    }

    #[test]
    fn takeover_after_a_crash_before_the_server_file_is_repeated() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        let original = full_library();
        original.save_complete(&lib_path).unwrap();
        // Crash after the backup, before the server file was written.
        fs::copy(
            &lib_path,
            sibling_with_suffix(&lib_path, LIBRARY_BACKUP_SUFFIX),
        )
        .unwrap();

        assert_eq!(
            take_over_server_part(&lib_path, &srv_path).unwrap(),
            Takeover::Taken
        );
        assert_eq!(Library::load_split(&lib_path, &srv_path).unwrap(), original);
    }

    #[test]
    fn takeover_for_a_local_only_library_writes_an_empty_server_file() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        let local = Library::new(vec![PathBuf::from("/music")]);
        local.save_complete(&lib_path).unwrap();
        assert_eq!(
            take_over_server_part(&lib_path, &srv_path).unwrap(),
            Takeover::Taken
        );
        assert_eq!(
            ServerLibrary::load(&srv_path).unwrap(),
            ServerLibrary::default()
        );
    }

    #[test]
    fn takeover_without_a_library_does_nothing() {
        let tmp = TempDir::new();
        let srv_path = tmp.0.join("srv.json");
        assert_eq!(
            take_over_server_part(&tmp.0.join("library.json"), &srv_path).unwrap(),
            Takeover::NothingToTake
        );
        assert!(!srv_path.exists());
    }

    #[test]
    fn takeover_does_not_write_when_library_json_is_unreadable() {
        let tmp = TempDir::new();
        let (lib_path, srv_path) = (tmp.0.join("library.json"), tmp.0.join("srv.json"));
        fs::write(&lib_path, "{ broken").unwrap();
        assert!(take_over_server_part(&lib_path, &srv_path).is_err());
        assert!(!srv_path.exists());
        assert!(!sibling_with_suffix(&lib_path, LIBRARY_BACKUP_SUFFIX).exists());
    }
}
