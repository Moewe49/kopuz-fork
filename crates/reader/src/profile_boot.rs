//! Start-up and persistence glue between the app and [`config::ProfileStore`].
//!
//! The app (`kopuz/src/main.rs`) keeps one runtime [`AppConfig`] and one
//! [`Library`]; this module decides *which files* they are loaded from and
//! saved to, so that logic lives next to the formats it touches and is covered
//! by tests (`cargo test -p reader`) instead of being buried in a component.
//!
//! * [`open_store`] — open the profile index; on the very first start of a
//!   pre-profiles installation, migrate it into the `default` profile (and take
//!   over the server part of `library.json`). Never deletes anything.
//! * [`data_paths`] — where favourites, playlists, queue, play log and the
//!   server library of the active profile live.
//! * [`load_config`] / [`persist_config`] — shared `config.json` + the active
//!   profile's account/listening data.
//! * [`load_library`] / [`save_library`] — shared local library + the active
//!   profile's server library.
//!
//! **Legacy mode.** If the profile store cannot be used (unreadable or
//! too-new `profiles.json`, migration failed half-way) the store stays
//! uninitialised and every function here falls back to the pre-profiles files
//! in the config directory, exactly as before. Nothing is overwritten that
//! could belong to a profile.

use crate::models::Library;
use crate::server_library::{Takeover, take_over_server_part};
use config::{AppConfig, DEFAULT_PROFILE_ID, MigrationOutcome, ProfileStore};
use std::io;
use std::path::{Path, PathBuf};

/// Where an unusable index is replaced by an empty in-memory-only store, so
/// nothing can overwrite the broken `profiles.json` (see [`open_store`]).
pub const UNAVAILABLE_DIR: &str = ".profiles-unavailable";

/// File locations the app reads and writes, resolved for the active profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    /// Shared local library (`library.json`), the same for every profile.
    pub library: PathBuf,
    /// Account part of the library; `None` in legacy mode (it stays inside
    /// `library`).
    pub server_library: Option<PathBuf>,
    pub favorites: PathBuf,
    pub playlists: PathBuf,
    pub queue_state: PathBuf,
    pub plays_log: PathBuf,
}

/// Open the profile index in `config_dir`, migrating a single-user
/// installation on first start. Never fails: problems are logged and the
/// returned store is then uninitialised (legacy mode).
pub fn open_store(config_dir: &Path) -> ProfileStore {
    let mut store = match ProfileStore::open(config_dir) {
        Ok(store) => store,
        Err(e) => {
            tracing::error!(
                "profiles unavailable ({e}); running without profiles, files left untouched"
            );
            // An index that exists but cannot be used must not be overwritten
            // by a new one: anchor the placeholder store somewhere harmless.
            return ProfileStore::open(&config_dir.join(UNAVAILABLE_DIR))
                .expect("an index file that does not exist always opens");
        }
    };

    if !store.is_initialised() {
        let legacy = AppConfig::load(&config_dir.join("config.json"));
        match store.migrate_legacy(&legacy, config::plays::now_secs()) {
            Ok(MigrationOutcome::Migrated) => {
                tracing::info!("migrated the existing installation into the default profile")
            }
            Ok(MigrationOutcome::AlreadyMigrated) => {}
            Err(e) => {
                tracing::error!("profile migration failed ({e}); running without profiles");
                return store;
            }
        }
    }

    // One-time: the account part of an old library.json belongs to the
    // migrated (default) profile, whichever profile is active now. Cheap
    // (a stat) once done.
    if let Some(paths) = store
        .get(DEFAULT_PROFILE_ID)
        .and_then(|p| store.paths(&p.id))
    {
        match take_over_server_part(&config_dir.join("library.json"), &paths.server_library) {
            Ok(Takeover::Taken) => {
                tracing::info!("moved the server library into the default profile")
            }
            Ok(Takeover::AlreadyDone | Takeover::NothingToTake) => {}
            Err(e) => tracing::error!("could not move the server library into the profile: {e}"),
        }
    }
    store
}

/// Resolve the file locations for the active profile (legacy layout when the
/// store is uninitialised).
pub fn data_paths(store: &ProfileStore, config_dir: &Path) -> DataPaths {
    let library = config_dir.join("library.json");
    match store.active_paths() {
        Some(p) => DataPaths {
            library,
            server_library: Some(p.server_library),
            favorites: p.favorites,
            playlists: p.playlists,
            queue_state: p.queue_state,
            plays_log: p.plays_log,
        },
        None => DataPaths {
            library,
            server_library: None,
            favorites: config_dir.join("favorites.json"),
            playlists: config_dir.join("playlists.json"),
            queue_state: config_dir.join("queue_state.json"),
            plays_log: config_dir.join("plays.jsonl"),
        },
    }
}

/// `config.json` with the active profile's data overlaid.
pub fn load_config(store: &ProfileStore, config_path: &Path) -> AppConfig {
    match store.load_active_config(AppConfig::load(config_path)) {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::error!("could not load the profile data ({e}); using shared settings only");
            AppConfig::load(config_path)
        }
    }
}

/// Save the runtime config: profile part into the active profile, the rest
/// into `config_path` (everything into `config_path` in legacy mode).
pub fn persist_config(
    store: &ProfileStore,
    config: &AppConfig,
    config_path: &Path,
) -> io::Result<()> {
    if store.is_initialised() {
        store
            .save_active(config, config_path)
            .map_err(io::Error::other)
    } else {
        config.save(config_path)
    }
}

pub fn load_library(paths: &DataPaths) -> io::Result<Library> {
    match &paths.server_library {
        Some(server) => Library::load_split(&paths.library, server),
        None => Library::load(&paths.library),
    }
}

pub fn save_library(library: &Library, paths: &DataPaths) -> io::Result<()> {
    match &paths.server_library {
        Some(server) => library.save_split(&paths.library, server),
        None => library.save_complete(&paths.library),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FavoritesStore, Playlist, PlaylistStore};
    use crate::server_library::LIBRARY_BACKUP_SUFFIX;
    use crate::server_library::tests::{full_library, track};
    use config::atomic::sibling_with_suffix;
    use config::{MusicServer, MusicService, MusicSource, PlayRecord, SavedServer};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kopuz-boot-{}-{}",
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

    /// What a long-time single user has on disk: a config with a YT account,
    /// listening history and Last.fm session, a library with a YT mirror,
    /// favourites, playlists, a queue and a play log.
    fn legacy_config() -> AppConfig {
        let mut c = AppConfig::default();
        let mut saved = SavedServer::new(
            "YouTube Music".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        saved.id = "yt-owner".into();
        saved.yt_manual = true;
        saved.yt_saved_cookies = Some("SAPISID=owner; __Secure-3PSID=xyz".into());
        let mut active = MusicServer::new_with_service(
            "YouTube Music".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        active.id = Some("yt-owner".into());
        active.access_token = Some("SAPISID=owner; __Secure-3PSID=xyz".into());
        c.server = Some(active);
        c.servers = vec![saved];
        c.active_source = MusicSource::Server;
        c.source_explicitly_set = true;
        c.yt_auto_refresh = true;
        c.yt_oauth_refresh_token = "refresh-owner".into();
        c.lastfm_session_key = "lfm-owner".into();
        c.relay_url = "https://relay.example".into();
        c.relay_token = "relay-owner".into();
        c.listen_counts.insert("ytmusic:abc".into(), 12);
        c.listen_counts.insert("/music/a.flac".into(), 3);
        c.play_history.insert(
            "ytmusic:abc".into(),
            PlayRecord {
                title: "Server A".into(),
                artist: "Artist".into(),
                plays: 12,
                last_played: 1_700_000_000,
            },
        );
        c.recently_played = vec!["/music/a.flac".into()];
        c.recently_played_server = vec!["ytmusic:abc".into()];
        c.theme = "sunset".into();
        c.volume = 0.35;
        c.lastfm_api_key = "api-key".into();
        c.music_directory = vec![PathBuf::from("/music")];
        c
    }

    fn write_legacy_install(dir: &Path) -> LegacyFiles {
        let cfg = legacy_config();
        cfg.save(&dir.join("config.json")).unwrap();
        let library = full_library();
        library.save_complete(&dir.join("library.json")).unwrap();
        let favorites = FavoritesStore {
            local_favorites: vec![PathBuf::from("/music/a.flac")],
            jellyfin_favorites: vec!["ytmusic:abc".into()],
        };
        favorites.save(&dir.join("favorites.json")).unwrap();
        let playlists = PlaylistStore {
            playlists: vec![Playlist {
                id: "p1".into(),
                name: "Road trip".into(),
                tracks: vec![PathBuf::from("/music/a.flac")],
                cover_path: None,
            }],
            ..PlaylistStore::default()
        };
        playlists.save(&dir.join("playlists.json")).unwrap();
        fs::write(dir.join("queue_state.json"), r#"{"queue":[],"x":1}"#).unwrap();
        fs::write(
            dir.join("plays.jsonl"),
            "{\"t\":1,\"id\":\"a\"}\n{\"t\":2,\"id\":\"b\"}\n",
        )
        .unwrap();
        LegacyFiles {
            library,
            favorites,
            playlists,
        }
    }

    struct LegacyFiles {
        library: Library,
        favorites: FavoritesStore,
        playlists: PlaylistStore,
    }

    /// `AppConfig` has no `PartialEq`; compare its JSON.
    fn json(c: &AppConfig) -> serde_json::Value {
        serde_json::to_value(c).unwrap()
    }

    fn snapshot(dir: &Path, names: &[&str]) -> Vec<Vec<u8>> {
        names
            .iter()
            .map(|n| fs::read(dir.join(n)).unwrap())
            .collect()
    }

    const LEGACY_NAMES: [&str; 6] = [
        "config.json",
        "library.json",
        "favorites.json",
        "playlists.json",
        "queue_state.json",
        "plays.jsonl",
    ];

    /// What `main.rs` does at start, in order.
    fn boot(dir: &Path) -> (ProfileStore, DataPaths, AppConfig, Library) {
        let store = open_store(dir);
        let paths = data_paths(&store, dir);
        let config = load_config(&store, &dir.join("config.json"));
        let library = load_library(&paths).unwrap();
        (store, paths, config, library)
    }

    #[test]
    fn existing_install_boots_with_exactly_its_old_data() {
        let tmp = TempDir::new();
        let files = write_legacy_install(&tmp.0);
        let before = snapshot(&tmp.0, &LEGACY_NAMES);

        let (store, paths, config, library) = boot(&tmp.0);

        // Runtime state equals what the pre-profiles build would have loaded.
        assert_eq!(
            json(&config),
            json(&AppConfig::load(&tmp.0.join("config.json")))
        );
        assert_eq!(config.profile_data(), legacy_config().profile_data());
        assert_eq!(config.theme, "sunset");
        assert_eq!(config.lastfm_api_key, "api-key");
        assert_eq!(library, files.library);
        assert_eq!(
            FavoritesStore::load(&paths.favorites).unwrap(),
            files.favorites
        );
        assert_eq!(
            PlaylistStore::load(&paths.playlists).unwrap(),
            files.playlists
        );
        assert_eq!(
            fs::read(&paths.queue_state).unwrap(),
            fs::read(tmp.0.join("queue_state.json")).unwrap()
        );
        assert_eq!(
            fs::read(&paths.plays_log).unwrap(),
            fs::read(tmp.0.join("plays.jsonl")).unwrap()
        );

        // profiles/default/ exists, is the active profile and holds it all.
        assert_eq!(store.active_id(), DEFAULT_PROFILE_ID);
        assert!(tmp.0.join("profiles").join("default").is_dir());
        assert_eq!(
            store.active().unwrap().yt_server_id.as_deref(),
            Some("yt-owner")
        );
        assert!(paths.server_library.as_ref().unwrap().is_file());

        // Old files: still there, byte for byte; config backed up once.
        assert_eq!(snapshot(&tmp.0, &LEGACY_NAMES), before);
        assert_eq!(
            fs::read(tmp.0.join("config.json.pre-profiles.bak")).unwrap(),
            before[0]
        );
        assert_eq!(
            fs::read(sibling_with_suffix(
                &tmp.0.join("library.json"),
                LIBRARY_BACKUP_SUFFIX
            ))
            .unwrap(),
            before[1]
        );
    }

    #[test]
    fn booting_again_changes_nothing_and_sees_the_same_data() {
        let tmp = TempDir::new();
        write_legacy_install(&tmp.0);
        let (_, _, config1, library1) = boot(&tmp.0);
        let tree1 = tree(&tmp.0);

        let (store2, paths2, config2, library2) = boot(&tmp.0);
        assert_eq!(json(&config1), json(&config2));
        assert_eq!(library1, library2);
        assert_eq!(store2.list().len(), 1);
        assert_eq!(tree(&tmp.0), tree1, "second boot must not touch any file");
        assert!(paths2.server_library.is_some());
    }

    #[test]
    fn saving_after_boot_keeps_everything_and_splits_the_files() {
        let tmp = TempDir::new();
        write_legacy_install(&tmp.0);
        let (store, paths, mut config, mut library) = boot(&tmp.0);

        // The app edits things and saves, like the debounced writers do.
        config.volume = 0.8;
        config.listen_counts.insert("ytmusic:new".into(), 1);
        library.tracks.push(track("/music/new.flac", "al-2", "New"));
        library.last_yt_sync_at = Some(42);
        persist_config(&store, &config, &tmp.0.join("config.json")).unwrap();
        save_library(&library, &paths).unwrap();

        // config.json no longer carries profile data (cookies, history) ...
        let shared_text = fs::read_to_string(tmp.0.join("config.json")).unwrap();
        assert!(
            !shared_text.contains("SAPISID"),
            "cookies leaked into config.json"
        );
        assert!(!shared_text.contains("lfm-owner"));
        assert!(!shared_text.contains("ytmusic:abc"));
        assert!(shared_text.contains("sunset"));
        // ... library.json no longer carries the account mirror ...
        let lib_text = fs::read_to_string(tmp.0.join("library.json")).unwrap();
        assert!(!lib_text.contains("ytmusic:abc"));
        assert!(lib_text.contains("new.flac"));

        // ... and a fresh start sees the edited state in full.
        let (store2, _, config2, library2) = boot(&tmp.0);
        assert_eq!(store2.active_id(), DEFAULT_PROFILE_ID);
        assert_eq!(json(&config2), json(&config));
        assert_eq!(config2.listen_counts["ytmusic:abc"], 12);
        assert_eq!(config2.listen_counts["ytmusic:new"], 1);
        assert_eq!(config2.lastfm_session_key, "lfm-owner");
        assert_eq!(library2, library);
        // The pre-save copies of the old files are still the originals.
        assert!(tmp.0.join("config.json.pre-profiles.bak").is_file());
        assert!(
            fs::read_to_string(tmp.0.join("config.json.pre-profiles.bak"))
                .unwrap()
                .contains("SAPISID=owner")
        );
    }

    #[test]
    fn plays_log_is_taken_from_the_profile_but_the_old_one_stays() {
        let tmp = TempDir::new();
        write_legacy_install(&tmp.0);
        let (_, paths, ..) = boot(&tmp.0);
        assert_eq!(
            paths.plays_log,
            tmp.0.join("profiles").join("default").join("plays.jsonl")
        );
        assert!(tmp.0.join("plays.jsonl").is_file());
    }

    #[test]
    fn fresh_install_gets_an_empty_default_profile() {
        let tmp = TempDir::new();
        let (store, paths, config, library) = boot(&tmp.0);
        assert_eq!(store.active_id(), DEFAULT_PROFILE_ID);
        assert!(tmp.0.join("profiles").join("default").is_dir());
        // (`device_id` is random per default config, so compare the rest.)
        assert_eq!(config.profile_data(), AppConfig::default().profile_data());
        assert_eq!(config.theme, AppConfig::default().theme);
        assert_eq!(library, Library::default());
        assert_eq!(store.active().unwrap().yt_server_id, None);
        assert!(
            !paths.library.exists(),
            "nothing invented for a fresh install"
        );
    }

    #[test]
    fn a_library_only_install_still_takes_its_server_part() {
        // config.json missing (never saved) but library.json has a mirror.
        let tmp = TempDir::new();
        let library = full_library();
        library.save_complete(&tmp.0.join("library.json")).unwrap();
        let (_, _, _, loaded) = boot(&tmp.0);
        assert_eq!(loaded, library);
    }

    #[test]
    fn takeover_goes_to_the_default_profile_even_if_another_is_active() {
        let tmp = TempDir::new();
        write_legacy_install(&tmp.0);
        // Migrate, then pretend the sister's profile became active and the
        // server_library.json of the default profile never got written
        // (e.g. app crashed between the two steps of the first start).
        let mut store = open_store(&tmp.0);
        let default_srv = store.paths(DEFAULT_PROFILE_ID).unwrap().server_library;
        let sister = store
            .create("Sister", &config::ProfileData::default(), 5)
            .unwrap();
        store.switch_to(&legacy_config(), &sister.id).unwrap();
        fs::remove_file(&default_srv).unwrap();

        let store = open_store(&tmp.0);
        assert_eq!(store.active_id(), sister.id);
        let sister_paths = data_paths(&store, &tmp.0);
        // Sister sees none of the owner's server library ...
        let sister_lib = load_library(&sister_paths).unwrap();
        assert!(sister_lib.jellyfin_tracks.is_empty());
        assert_eq!(sister_lib.tracks, full_library().tracks);
        // ... it went to the default profile.
        let owner_lib = Library::load_split(&tmp.0.join("library.json"), &default_srv).unwrap();
        assert_eq!(owner_lib, full_library());
    }

    #[test]
    fn broken_index_runs_in_legacy_mode_and_touches_nothing() {
        let tmp = TempDir::new();
        let files = write_legacy_install(&tmp.0);
        fs::write(tmp.0.join("profiles.json"), "{ not json").unwrap();
        let before = snapshot(&tmp.0, &LEGACY_NAMES);

        let (store, paths, config, library) = boot(&tmp.0);
        assert!(!store.is_initialised());
        assert_eq!(paths.server_library, None);
        assert_eq!(paths.favorites, tmp.0.join("favorites.json"));
        assert_eq!(library, files.library);
        assert_eq!(config.profile_data(), legacy_config().profile_data());

        // Legacy persistence writes the old single-file layout back.
        persist_config(&store, &config, &tmp.0.join("config.json")).unwrap();
        save_library(&library, &paths).unwrap();
        assert_eq!(load_library(&paths).unwrap(), files.library);
        assert_eq!(
            AppConfig::load(&tmp.0.join("config.json")).profile_data(),
            legacy_config().profile_data()
        );
        assert_eq!(
            fs::read_to_string(tmp.0.join("profiles.json")).unwrap(),
            "{ not json"
        );
        assert!(!tmp.0.join("profiles").exists());
        let _ = before;
    }

    #[test]
    fn index_from_a_newer_app_is_not_overwritten() {
        let tmp = TempDir::new();
        write_legacy_install(&tmp.0);
        let newer = r#"{"version":99,"active":"x","profiles":[]}"#;
        fs::write(tmp.0.join("profiles.json"), newer).unwrap();
        let (store, ..) = boot(&tmp.0);
        assert!(!store.is_initialised());
        assert_eq!(
            fs::read_to_string(tmp.0.join("profiles.json")).unwrap(),
            newer
        );
    }

    /// Every file under `dir` with its bytes, for "nothing changed" checks.
    fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let mut entries: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            entries.sort();
            for p in entries {
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    let bytes = fs::read(&p).unwrap();
                    out.push((p, bytes));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, &mut out);
        out
    }
}
