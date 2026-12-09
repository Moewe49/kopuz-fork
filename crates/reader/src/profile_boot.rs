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

use crate::models::{FavoritesStore, Library, PlaylistStore};
use crate::server_library::{ServerLibrary, Takeover, take_over_server_part};
use config::profiles::DEFAULT_PROFILE_NAME;
use config::{
    AppConfig, DEFAULT_PROFILE_ID, MigrationOutcome, MusicService, ProfileError, ProfilePaths,
    ProfileStore,
};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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
    /// Generated "For You" mixes (`mixes.json`).
    pub mixes: PathBuf,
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

/// File locations of one profile (`library` is the shared local library).
pub fn data_paths_for(library: PathBuf, p: ProfilePaths) -> DataPaths {
    DataPaths {
        library,
        server_library: Some(p.server_library),
        favorites: p.favorites,
        playlists: p.playlists,
        queue_state: p.queue_state,
        plays_log: p.plays_log,
        mixes: p.mixes,
    }
}

/// Resolve the file locations for the active profile (legacy layout when the
/// store is uninitialised).
pub fn data_paths(store: &ProfileStore, config_dir: &Path) -> DataPaths {
    let library = config_dir.join("library.json");
    match store.active_paths() {
        Some(p) => data_paths_for(library, p),
        None => DataPaths {
            library,
            server_library: None,
            favorites: config_dir.join("favorites.json"),
            playlists: config_dir.join("playlists.json"),
            queue_state: config_dir.join("queue_state.json"),
            plays_log: config_dir.join("plays.jsonl"),
            mixes: config_dir.join("mixes.json"),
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

// --- switching --------------------------------------------------------------

/// Everything the app holds in memory for the *outgoing* profile that has to
/// reach its files before another profile is activated.
pub struct Outgoing<'a> {
    pub config: &'a AppConfig,
    pub library: &'a Library,
    pub playlists: &'a PlaylistStore,
    pub favorites: &'a FavoritesStore,
    /// Where the outgoing profile's files live.
    pub paths: &'a DataPaths,
    /// Shared `config.json`.
    pub config_path: &'a Path,
}

/// What a profile switch loads from the target profile's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IncomingData {
    pub server: ServerLibrary,
    pub favorites: FavoritesStore,
    pub playlists: PlaylistStore,
}

fn context(what: &str, e: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{what}: {e}"))
}

/// Read the target profile's favourites, playlists and server library.
///
/// Fails (instead of defaulting) when a file exists but cannot be read, so a
/// broken file stops the switch rather than being silently replaced by an
/// empty one at the next save.
pub fn load_incoming(paths: &DataPaths) -> io::Result<IncomingData> {
    let server_path = paths
        .server_library
        .as_deref()
        .ok_or_else(|| io::Error::other("profiles are unavailable"))?;
    Ok(IncomingData {
        server: ServerLibrary::load(server_path).map_err(|e| context("server library", e))?,
        favorites: FavoritesStore::load(&paths.favorites).map_err(|e| context("favourites", e))?,
        playlists: PlaylistStore::load(&paths.playlists).map_err(|e| context("playlists", e))?,
    })
}

/// Persist the outgoing profile completely, then make `target_id` active.
///
/// Returns the runtime config for the new profile (shared settings of
/// `outgoing.config` + the target's account/listening data). On any error
/// `store` is unchanged, so the caller simply stays on the old profile: all
/// writes of the outgoing state happen first and `ProfileStore::switch_to`
/// (which commits `profiles.json`) comes last. Blocking; run it on a blocking
/// thread.
pub fn commit_switch(
    store: &mut ProfileStore,
    outgoing: &Outgoing<'_>,
    target_id: &str,
) -> io::Result<AppConfig> {
    if !store.is_initialised() {
        return Err(io::Error::other("profiles are unavailable"));
    }
    if store.get(target_id).is_none() {
        return Err(io::Error::other(format!("unknown profile {target_id:?}")));
    }
    persist_config(store, outgoing.config, outgoing.config_path)
        .map_err(|e| context("settings", e))?;
    outgoing
        .playlists
        .save(&outgoing.paths.playlists)
        .map_err(|e| context("playlists", e))?;
    outgoing
        .favorites
        .save(&outgoing.paths.favorites)
        .map_err(|e| context("favourites", e))?;
    save_library(outgoing.library, outgoing.paths).map_err(|e| context("library", e))?;
    store
        .switch_to(outgoing.config, target_id)
        .map_err(|e| context("profile index", e))
}

// --- account info refresh ---------------------------------------------------

/// Cached avatars older than this are fetched again on activation.
pub const AVATAR_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const AVATAR_FILE_PREFIX: &str = "avatar-";

/// Whether the YouTube name/avatar of profile `id` should be fetched now: it
/// has a YouTube account and either still carries the placeholder name, has no
/// avatar yet, or its cached avatar is missing or older than [`AVATAR_MAX_AGE`].
pub fn account_refresh_due(store: &ProfileStore, id: &str, now: SystemTime) -> bool {
    let Some(profile) = store.get(id) else {
        return false;
    };
    if profile.yt_server_id.is_none() {
        return false;
    }
    if profile.name == DEFAULT_PROFILE_NAME {
        return true;
    }
    let Some(file) = profile.avatar_file.as_deref() else {
        return true;
    };
    let Some(path) = store.paths(id).and_then(|p| p.avatar(file)) else {
        return true;
    };
    match std::fs::metadata(&path).and_then(|m| m.modified()) {
        Ok(modified) => now
            .duration_since(modified)
            .map(|age| age > AVATAR_MAX_AGE)
            .unwrap_or(false),
        Err(_) => true,
    }
}

/// Store a freshly fetched YouTube account name / avatar for profile `id`.
///
/// The name is only adopted while the profile still has the placeholder name
/// (`Default`): a name the user chose is never overwritten. A new avatar
/// replaces the previous cached one (only files this app created, i.e. named
/// `avatar-*`, are ever deleted).
pub fn apply_account_info(
    store: &mut ProfileStore,
    id: &str,
    name: Option<&str>,
    avatar_url: Option<&str>,
    avatar_file: Option<&str>,
) -> Result<(), ProfileError> {
    let Some(profile) = store.get(id) else {
        return Err(ProfileError::UnknownProfile(id.to_string()));
    };
    let placeholder_name = profile.name == DEFAULT_PROFILE_NAME;
    let old_avatar = profile.avatar_file.clone();

    if let Some(file) = avatar_file {
        store.set_avatar(id, avatar_url.map(str::to_string), Some(file.to_string()))?;
        if let Some(old) = old_avatar
            && old != file
            && old.starts_with(AVATAR_FILE_PREFIX)
            && let Some(path) = store.paths(id).and_then(|p| p.avatar(&old))
        {
            let _ = std::fs::remove_file(path);
        }
    }
    if placeholder_name
        && let Some(name) = name.map(str::trim).filter(|n| !n.is_empty())
        && name != DEFAULT_PROFILE_NAME
    {
        store.rename(id, name)?;
    }
    Ok(())
}

/// Id of the YouTube server that is the account of the runtime config `cfg`:
/// the active server if it is YouTube Music, else the first saved YouTube
/// server (the same rule the migration uses for the `default` profile).
pub fn yt_account_server_id(cfg: &AppConfig) -> Option<String> {
    if let Some(server) = cfg
        .server
        .as_ref()
        .filter(|s| s.service == MusicService::YtMusic)
        && let Some(id) = server.id.as_deref().filter(|id| !id.is_empty())
    {
        return Some(id.to_string());
    }
    cfg.servers
        .iter()
        .find(|s| s.service == MusicService::YtMusic && !s.id.is_empty())
        .map(|s| s.id.clone())
}

/// Make the profile's `yt_server_id` (what the switcher and the settings list
/// show as "has a YouTube account") match the account in `cfg`, the runtime
/// config of profile `id`. A local profile becomes an account profile once a
/// YouTube server was added in Settings; a profile whose YouTube servers were
/// all removed becomes local again. Returns whether the index changed.
pub fn sync_yt_server_id(
    store: &mut ProfileStore,
    id: &str,
    cfg: &AppConfig,
) -> Result<bool, ProfileError> {
    let Some(profile) = store.get(id) else {
        return Err(ProfileError::UnknownProfile(id.to_string()));
    };
    let wanted = yt_account_server_id(cfg);
    if profile.yt_server_id == wanted {
        return Ok(false);
    }
    store.set_yt_server_id(id, wanted)?;
    Ok(true)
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

    // --- switching ---------------------------------------------------------

    /// Runtime state of a booted app, as the switch flow sees it.
    struct Live {
        store: ProfileStore,
        paths: DataPaths,
        config: AppConfig,
        library: Library,
        playlists: PlaylistStore,
        favorites: FavoritesStore,
    }

    fn live_from_boot(dir: &Path) -> Live {
        let (store, paths, config, library) = boot(dir);
        Live {
            playlists: PlaylistStore::load(&paths.playlists).unwrap(),
            favorites: FavoritesStore::load(&paths.favorites).unwrap(),
            store,
            paths,
            config,
            library,
        }
    }

    /// The app's switch flow: load the target's files, persist the outgoing
    /// profile and activate the target, then swap the in-memory state.
    fn switch(live: &mut Live, dir: &Path, target: &str) -> io::Result<()> {
        let target_paths = data_paths_for(
            live.paths.library.clone(),
            live.store.paths(target).expect("valid id"),
        );
        let incoming = load_incoming(&target_paths)?;
        let mut next = live.store.clone();
        let config_path = dir.join("config.json");
        let new_config = commit_switch(
            &mut next,
            &Outgoing {
                config: &live.config,
                library: &live.library,
                playlists: &live.playlists,
                favorites: &live.favorites,
                paths: &live.paths,
                config_path: &config_path,
            },
            target,
        )?;
        live.library = live.library.clone().with_server(incoming.server);
        live.playlists = incoming.playlists;
        live.favorites = incoming.favorites;
        live.config = new_config;
        live.paths = target_paths;
        live.store = next;
        Ok(())
    }

    fn two_profiles(dir: &Path) -> (Live, String) {
        write_legacy_install(dir);
        let mut live = live_from_boot(dir);
        let second = live
            .store
            .create("Sister", &config::ProfileData::default(), 5)
            .unwrap();
        (live, second.id)
    }

    #[test]
    fn switching_there_and_back_keeps_both_profiles_apart() {
        let tmp = TempDir::new();
        let (mut live, sister) = two_profiles(&tmp.0);
        let owner_config = json(&live.config);
        let owner_server_tracks = live.library.jellyfin_tracks.clone();

        // Owner -> sister: nothing of the owner is visible.
        switch(&mut live, &tmp.0, &sister).unwrap();
        assert_eq!(live.store.active_id(), sister);
        assert!(live.config.server.is_none() && live.config.servers.is_empty());
        assert!(live.config.listen_counts.is_empty());
        assert!(live.config.lastfm_session_key.is_empty());
        assert!(live.config.relay_token.is_empty());
        assert!(live.library.jellyfin_tracks.is_empty());
        assert!(live.favorites.jellyfin_favorites.is_empty());
        assert!(live.playlists.playlists.is_empty());
        // Shared things and the local library stay.
        assert_eq!(live.config.theme, "sunset");
        assert_eq!(live.config.lastfm_api_key, "api-key");
        assert_eq!(live.library.tracks.len(), 1);
        assert_eq!(
            live.paths.plays_log,
            live.store.paths(&sister).unwrap().plays_log
        );

        // The sister listens, favourites, builds a playlist.
        live.config.listen_counts.insert("local:s".into(), 7);
        live.config.theme = "ocean".into(); // shared setting changed meanwhile
        live.favorites
            .local_favorites
            .push(PathBuf::from("/music/s.flac"));
        live.playlists.playlists.push(Playlist {
            id: "s1".into(),
            name: "Hers".into(),
            tracks: vec![],
            cover_path: None,
        });

        // Sister -> owner: the owner's data is exactly as left.
        switch(&mut live, &tmp.0, DEFAULT_PROFILE_ID).unwrap();
        assert_eq!(live.store.active_id(), DEFAULT_PROFILE_ID);
        assert_eq!(live.config.listen_counts.get("ytmusic:abc"), Some(&12));
        assert!(!live.config.listen_counts.contains_key("local:s"));
        assert_eq!(live.config.lastfm_session_key, "lfm-owner");
        assert_eq!(
            live.config.theme, "ocean",
            "shared setting follows the user"
        );
        assert_eq!(live.library.jellyfin_tracks, owner_server_tracks);
        assert_eq!(
            live.favorites.jellyfin_favorites,
            vec!["ytmusic:abc".to_string()]
        );
        assert_eq!(live.playlists.playlists.len(), 1);
        assert_eq!(live.playlists.playlists[0].name, "Road trip");
        let mut expected = owner_config;
        expected["theme"] = "ocean".into();
        assert_eq!(json(&live.config), expected);

        // And the sister's data was saved into *her* files, not the owner's.
        switch(&mut live, &tmp.0, &sister).unwrap();
        assert_eq!(live.config.listen_counts.get("local:s"), Some(&7));
        assert_eq!(
            live.favorites.local_favorites,
            vec![PathBuf::from("/music/s.flac")]
        );
        assert_eq!(live.playlists.playlists[0].name, "Hers");
    }

    #[test]
    fn switch_survives_a_restart() {
        let tmp = TempDir::new();
        let (mut live, sister) = two_profiles(&tmp.0);
        switch(&mut live, &tmp.0, &sister).unwrap();
        live.config.listen_counts.insert("local:s".into(), 2);
        switch(&mut live, &tmp.0, DEFAULT_PROFILE_ID).unwrap();

        // Next launch boots the profile that was active, with its own data.
        let (store, _, config, _) = boot(&tmp.0);
        assert_eq!(store.active_id(), DEFAULT_PROFILE_ID);
        assert_eq!(config.listen_counts.get("ytmusic:abc"), Some(&12));
        assert!(!config.listen_counts.contains_key("local:s"));
    }

    #[test]
    fn failed_switch_leaves_the_active_profile_alone() {
        let tmp = TempDir::new();
        let (mut live, sister) = two_profiles(&tmp.0);
        let index_before = fs::read(tmp.0.join("profiles.json")).unwrap();

        // The target's playlist file is garbage: loading must fail loudly.
        let sister_paths = live.store.paths(&sister).unwrap();
        fs::create_dir_all(&sister_paths.dir).unwrap();
        fs::write(&sister_paths.playlists, "{ not json").unwrap();
        let err = switch(&mut live, &tmp.0, &sister).unwrap_err();
        assert!(err.to_string().contains("playlists"), "{err}");
        assert_eq!(live.store.active_id(), DEFAULT_PROFILE_ID);
        assert_eq!(fs::read(tmp.0.join("profiles.json")).unwrap(), index_before);

        // Same for an id that does not exist.
        let mut next = live.store.clone();
        let config_path = tmp.0.join("config.json");
        let err = commit_switch(
            &mut next,
            &Outgoing {
                config: &live.config,
                library: &live.library,
                playlists: &live.playlists,
                favorites: &live.favorites,
                paths: &live.paths,
                config_path: &config_path,
            },
            "no-such-profile",
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown profile"), "{err}");
        assert_eq!(next.active_id(), DEFAULT_PROFILE_ID);
    }

    #[test]
    fn switching_is_refused_without_a_usable_store() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("profiles.json"), "{ broken").unwrap();
        let mut store = open_store(&tmp.0);
        assert!(!store.is_initialised());
        let cfg = AppConfig::default();
        let (library, playlists, favorites) = (
            Library::default(),
            PlaylistStore::default(),
            FavoritesStore::default(),
        );
        let paths = data_paths(&store, &tmp.0);
        let config_path = tmp.0.join("config.json");
        let err = commit_switch(
            &mut store,
            &Outgoing {
                config: &cfg,
                library: &library,
                playlists: &playlists,
                favorites: &favorites,
                paths: &paths,
                config_path: &config_path,
            },
            DEFAULT_PROFILE_ID,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unavailable"), "{err}");
        assert!(!config_path.exists(), "legacy files must not be touched");
    }

    // --- account refresh ---------------------------------------------------

    fn yt_profile(store: &mut ProfileStore, name: &str) -> String {
        let mut data = config::ProfileData::default();
        let mut saved = SavedServer::new(
            "YouTube Music".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        saved.id = "yt-x".into();
        data.accounts.servers.push(saved);
        store.create(name, &data, 3).unwrap().id
    }

    #[test]
    fn local_profiles_never_need_an_account_refresh() {
        let tmp = TempDir::new();
        let (live, sister) = two_profiles(&tmp.0);
        assert!(!account_refresh_due(
            &live.store,
            &sister,
            SystemTime::now()
        ));
        assert!(!account_refresh_due(
            &live.store,
            "missing",
            SystemTime::now()
        ));
    }

    #[test]
    fn refresh_is_due_for_placeholder_name_missing_or_old_avatar() {
        let tmp = TempDir::new();
        let (mut live, _) = two_profiles(&tmp.0);
        let id = yt_profile(&mut live.store, "Jane");
        let now = SystemTime::now();
        // No avatar yet.
        assert!(account_refresh_due(&live.store, &id, now));

        let dir = live.store.paths(&id).unwrap().dir;
        fs::write(dir.join("avatar-0123456789abcdef.png"), b"x").unwrap();
        live.store
            .set_avatar(&id, None, Some("avatar-0123456789abcdef.png".into()))
            .unwrap();
        // Fresh avatar + own name: nothing to do.
        assert!(!account_refresh_due(&live.store, &id, now));
        // The same file seen 8 days later is stale.
        let later = now + AVATAR_MAX_AGE + Duration::from_secs(24 * 60 * 60);
        assert!(account_refresh_due(&live.store, &id, later));
        // Avatar file vanished.
        fs::remove_file(dir.join("avatar-0123456789abcdef.png")).unwrap();
        assert!(account_refresh_due(&live.store, &id, now));

        // Placeholder name is due even with a fresh avatar.
        let other = yt_profile(&mut live.store, DEFAULT_PROFILE_NAME);
        assert!(account_refresh_due(&live.store, &other, now));
    }

    #[test]
    fn account_info_renames_only_the_placeholder_and_swaps_the_avatar() {
        let tmp = TempDir::new();
        let (mut live, _) = two_profiles(&tmp.0);
        let id = yt_profile(&mut live.store, DEFAULT_PROFILE_NAME);
        let dir = live.store.paths(&id).unwrap().dir;
        fs::write(dir.join("avatar-aaaaaaaaaaaaaaaa.png"), b"old").unwrap();
        fs::write(dir.join("avatar-bbbbbbbbbbbbbbbb.png"), b"new").unwrap();
        live.store
            .set_avatar(&id, None, Some("avatar-aaaaaaaaaaaaaaaa.png".into()))
            .unwrap();

        apply_account_info(
            &mut live.store,
            &id,
            Some("  Jane Example "),
            Some("https://yt3.ggpht.com/x=s96-c"),
            Some("avatar-bbbbbbbbbbbbbbbb.png"),
        )
        .unwrap();
        let p = live.store.get(&id).unwrap();
        assert_eq!(p.name, "Jane Example");
        assert_eq!(
            p.avatar_file.as_deref(),
            Some("avatar-bbbbbbbbbbbbbbbb.png")
        );
        assert!(dir.join("avatar-bbbbbbbbbbbbbbbb.png").exists());
        assert!(
            !dir.join("avatar-aaaaaaaaaaaaaaaa.png").exists(),
            "old avatar removed"
        );

        // A name the user chose is kept.
        live.store.rename(&id, "Mine").unwrap();
        apply_account_info(&mut live.store, &id, Some("Jane Again"), None, None).unwrap();
        assert_eq!(live.store.get(&id).unwrap().name, "Mine");
    }

    #[test]
    fn account_info_never_deletes_files_it_did_not_create() {
        let tmp = TempDir::new();
        let (mut live, _) = two_profiles(&tmp.0);
        let id = yt_profile(&mut live.store, "Jane");
        let dir = live.store.paths(&id).unwrap().dir;
        // A hand-edited index pointing the avatar at a data file.
        live.store
            .set_avatar(&id, None, Some("account.json".into()))
            .unwrap();
        fs::write(dir.join("avatar-bbbbbbbbbbbbbbbb.png"), b"new").unwrap();
        apply_account_info(
            &mut live.store,
            &id,
            None,
            None,
            Some("avatar-bbbbbbbbbbbbbbbb.png"),
        )
        .unwrap();
        assert!(dir.join("account.json").exists());
    }

    #[test]
    fn account_info_for_an_unknown_profile_is_an_error() {
        let tmp = TempDir::new();
        let (mut live, _) = two_profiles(&tmp.0);
        assert!(apply_account_info(&mut live.store, "ghost", Some("x"), None, None).is_err());
    }

    /// A config as it looks after "Add server -> YouTube Music" in Settings.
    fn config_with_yt_server(server_id: &str) -> AppConfig {
        let mut server = MusicServer::new_with_service(
            "YouTube Music".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        server.id = Some(server_id.to_string());
        server.access_token = Some("SID=a; SAPISID=b".into());
        let mut saved = SavedServer::new(
            server.name.clone(),
            server.url.clone(),
            MusicService::YtMusic,
        );
        saved.id = server_id.to_string();
        saved.yt_manual = true;
        saved.yt_saved_cookies = server.access_token.clone();
        let mut cfg = AppConfig::default();
        cfg.servers.push(saved);
        cfg.server = Some(server);
        cfg
    }

    #[test]
    fn signing_in_to_youtube_turns_a_local_profile_into_an_account_profile() {
        let tmp = TempDir::new();
        let mut store = open_store(&tmp.0);
        let local = store
            .create("Sister", &config::ProfileData::default(), 5)
            .unwrap();
        assert_eq!(store.get(&local.id).unwrap().yt_server_id, None);
        // A local profile has no YouTube account, so nothing is fetched for it.
        assert!(!account_refresh_due(&store, &local.id, SystemTime::now()));

        let cfg = config_with_yt_server("yt-sister");
        assert!(sync_yt_server_id(&mut store, &local.id, &cfg).unwrap());
        assert_eq!(
            store.get(&local.id).unwrap().yt_server_id.as_deref(),
            Some("yt-sister")
        );
        // Now name + avatar are due, and the link is on disk.
        assert!(account_refresh_due(&store, &local.id, SystemTime::now()));
        assert_eq!(
            open_store(&tmp.0)
                .get(&local.id)
                .unwrap()
                .yt_server_id
                .as_deref(),
            Some("yt-sister")
        );
        // Idempotent.
        assert!(!sync_yt_server_id(&mut store, &local.id, &cfg).unwrap());
    }

    #[test]
    fn removing_the_youtube_server_makes_the_profile_local_again() {
        let tmp = TempDir::new();
        let mut store = open_store(&tmp.0);
        let id = store
            .create("P", &config::ProfileData::default(), 5)
            .unwrap()
            .id;
        sync_yt_server_id(&mut store, &id, &config_with_yt_server("yt-1")).unwrap();
        assert!(sync_yt_server_id(&mut store, &id, &AppConfig::default()).unwrap());
        assert_eq!(store.get(&id).unwrap().yt_server_id, None);
    }

    #[test]
    fn jellyfin_server_does_not_count_as_a_youtube_account() {
        let tmp = TempDir::new();
        let mut store = open_store(&tmp.0);
        let cfg = AppConfig {
            server: Some(MusicServer::new_with_service(
                "J".into(),
                "http://x".into(),
                MusicService::Jellyfin,
            )),
            ..AppConfig::default()
        };
        assert_eq!(yt_account_server_id(&cfg), None);
        assert!(!sync_yt_server_id(&mut store, DEFAULT_PROFILE_ID, &cfg).unwrap());
        assert!(matches!(
            sync_yt_server_id(&mut store, "nope", &cfg),
            Err(ProfileError::UnknownProfile(_))
        ));
    }
}
