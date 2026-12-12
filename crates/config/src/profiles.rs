//! Account profiles: who is listening, and everything that belongs to them.
//!
//! One installation can hold several people (the owner, a sister on the same
//! PC, ...). A [`Profile`] is the identity shown in the account switcher; the
//! data that belongs to it is split off [`AppConfig`] into [`ProfileData`] and
//! lives in its own directory, so switching profile swaps one small bundle
//! instead of touching the ~60 call sites that read `AppConfig`.
//!
//! Design in one paragraph (details: `docs/account-profiles-plan.md`):
//! `AppConfig` stays the *runtime* shape. On disk, `config.json` keeps only the
//! shared settings; the per-profile fields are written to
//! `<config>/profiles/<id>/{account,listening}.json`, next to that profile's
//! favourites, playlists, queue, play log and mixes. At boot the active
//! profile's [`ProfileData`] is overlaid on the loaded shared config
//! ([`ProfileStore::load_active_config`]); on switch the outgoing data is saved
//! and the incoming data overlaid ([`ProfileStore::switch_to`]).
//!
//! Nothing in the app calls this module yet: it is the agreed interface, with a
//! real implementation, so work packages can be built against it.
//!
//! Profiles are **not** a security boundary: the files are plain JSON in the
//! user's own config directory, like every other credential here.

use crate::{AppConfig, MusicServer, MusicService, MusicSource, PlayRecord, SavedServer, atomic};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Version of `profiles.json`. A file written by a newer app is never rewritten
/// by an older one ([`ProfileError::IndexTooNew`]).
pub const PROFILE_INDEX_VERSION: u32 = 1;
/// Id of the profile an existing single-user installation is migrated into.
/// Fixed (not a UUID) so migration is idempotent and testable.
pub const DEFAULT_PROFILE_ID: &str = "default";
/// Name given to the migrated profile; the UI shows the YouTube account name
/// instead once it is known and the user has not renamed the profile.
pub const DEFAULT_PROFILE_NAME: &str = "Default";
/// Longest profile name kept (characters); longer input is truncated.
pub const MAX_PROFILE_NAME_CHARS: usize = 40;
/// Index file, directly in the config directory.
pub const PROFILE_INDEX_FILE: &str = "profiles.json";
/// Directory holding one sub-directory per profile.
pub const PROFILES_DIR: &str = "profiles";
/// Copy of the single-user `config.json`, made once before migration.
pub const LEGACY_CONFIG_BACKUP: &str = "config.json.pre-profiles.bak";

// --- identity ---------------------------------------------------------------

/// A SoundCloud account linked to a profile. Reserved: nothing writes it yet.
/// Unknown fields survive a load/save round trip (`extra`), so the real shape
/// can grow later — or be written by a newer app — without a migration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundCloudLink {
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

/// The identity shown in the account switcher.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Path-safe id (`[A-Za-z0-9_-]{1,64}`), see [`is_valid_profile_id`].
    pub id: String,
    pub name: String,
    /// Remote avatar URL as reported by the account (re-fetched on sign-in).
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Plain file name of the locally cached avatar inside the profile
    /// directory. The UI renders this, never the remote URL.
    #[serde(default)]
    pub avatar_file: Option<String>,
    /// `SavedServer::id` of this profile's YouTube Music account, if it has one.
    /// `None` = local-only profile.
    #[serde(default)]
    pub yt_server_id: Option<String>,
    /// Reserved for the later SoundCloud phase.
    #[serde(default)]
    pub soundcloud: Option<SoundCloudLink>,
    /// Unix seconds.
    #[serde(default)]
    pub created_at: u64,
}

impl Profile {
    pub fn new(id: impl Into<String>, name: impl Into<String>, created_at: u64) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            avatar_url: None,
            avatar_file: None,
            yt_server_id: None,
            soundcloud: None,
            created_at,
        }
    }

    /// One or two uppercase letters for the fallback avatar circle: the first
    /// letters of the first two words, `"?"` for an empty name.
    pub fn initials(&self) -> String {
        let letters: String = self
            .name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .flat_map(|c| c.to_uppercase())
            .collect();
        if letters.is_empty() {
            "?".to_string()
        } else {
            letters
        }
    }
}

/// `profiles.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ProfileIndex {
    #[serde(default = "index_version")]
    version: u32,
    #[serde(default)]
    active: String,
    #[serde(default)]
    profiles: Vec<Profile>,
}

fn index_version() -> u32 {
    PROFILE_INDEX_VERSION
}

impl Default for ProfileIndex {
    fn default() -> Self {
        Self {
            version: PROFILE_INDEX_VERSION,
            active: String::new(),
            profiles: Vec::new(),
        }
    }
}

/// Ids become directory names, so only a conservative alphabet is allowed.
pub fn is_valid_profile_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

// --- per-profile data -------------------------------------------------------

/// Accounts and links: everything that says *who* this profile is online.
/// Holds credentials (cookies, tokens) — same plaintext posture as `config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileAccounts {
    /// The active server of this profile (YT Music, Jellyfin, ...).
    #[serde(default)]
    pub server: Option<MusicServer>,
    /// This profile's saved servers, including per-server YT cookies.
    #[serde(default)]
    pub servers: Vec<SavedServer>,
    #[serde(default)]
    pub active_source: MusicSource,
    #[serde(default)]
    pub source_explicitly_set: bool,
    /// Re-read YT cookies from a desktop browser. Per profile because that
    /// browser is signed in as *one* person: with several profiles it would
    /// overwrite another profile's session.
    #[serde(default)]
    pub yt_auto_refresh: bool,
    /// OAuth refresh token of this profile's Google account. (The OAuth *client*
    /// id/secret stay shared settings.)
    #[serde(default)]
    pub yt_oauth_refresh_token: String,
    /// Last.fm session of this profile. (API key/secret stay shared: they
    /// identify the app registration, and cover fetching needs them.)
    #[serde(default)]
    pub lastfm_session_key: String,
    #[serde(default)]
    pub musicbrainz_token: String,
    /// Relay of this profile. Per profile because mixes live under one fixed
    /// relay key: two profiles sharing a token would overwrite each other.
    #[serde(default)]
    pub relay_url: String,
    #[serde(default)]
    pub relay_token: String,
}

impl Default for ProfileAccounts {
    fn default() -> Self {
        Self {
            server: None,
            servers: Vec::new(),
            active_source: MusicSource::Local,
            source_explicitly_set: false,
            yt_auto_refresh: false,
            yt_oauth_refresh_token: String::new(),
            lastfm_session_key: String::new(),
            musicbrainz_token: String::new(),
            relay_url: String::new(),
            relay_token: String::new(),
        }
    }
}

/// What this profile has listened to; feeds For You, mixes and stats.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileListening {
    #[serde(default)]
    pub listen_counts: HashMap<String, u64>,
    #[serde(default)]
    pub play_history: HashMap<String, PlayRecord>,
    #[serde(default)]
    pub recently_played: Vec<String>,
    #[serde(default)]
    pub recently_played_server: Vec<String>,
    #[serde(default, deserialize_with = "crate::smart_playlist::deserialize_lenient")]
    pub smart_playlists: Vec<crate::smart_playlist::SmartPlaylist>,
}

/// The `AppConfig` fields that belong to a profile, as one bundle.
/// Persisted as `account.json` + `listening.json` in the profile directory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileData {
    pub accounts: ProfileAccounts,
    pub listening: ProfileListening,
}

impl AppConfig {
    /// The per-profile part of this config (a copy).
    pub fn profile_data(&self) -> ProfileData {
        ProfileData {
            accounts: ProfileAccounts {
                server: self.server.clone(),
                servers: self.servers.clone(),
                active_source: self.active_source,
                source_explicitly_set: self.source_explicitly_set,
                yt_auto_refresh: self.yt_auto_refresh,
                yt_oauth_refresh_token: self.yt_oauth_refresh_token.clone(),
                lastfm_session_key: self.lastfm_session_key.clone(),
                musicbrainz_token: self.musicbrainz_token.clone(),
                relay_url: self.relay_url.clone(),
                relay_token: self.relay_token.clone(),
            },
            listening: ProfileListening {
                listen_counts: self.listen_counts.clone(),
                play_history: self.play_history.clone(),
                recently_played: self.recently_played.clone(),
                recently_played_server: self.recently_played_server.clone(),
                smart_playlists: self.smart_playlists.clone(),
            },
        }
    }

    /// This config with its per-profile part replaced by `data`; shared
    /// settings are untouched.
    pub fn with_profile_data(self, data: ProfileData) -> AppConfig {
        let ProfileData {
            accounts,
            listening,
        } = data;
        AppConfig {
            server: accounts.server,
            servers: accounts.servers,
            active_source: accounts.active_source,
            source_explicitly_set: accounts.source_explicitly_set,
            yt_auto_refresh: accounts.yt_auto_refresh,
            yt_oauth_refresh_token: accounts.yt_oauth_refresh_token,
            lastfm_session_key: accounts.lastfm_session_key,
            musicbrainz_token: accounts.musicbrainz_token,
            relay_url: accounts.relay_url,
            relay_token: accounts.relay_token,
            listen_counts: listening.listen_counts,
            play_history: listening.play_history,
            recently_played: listening.recently_played,
            recently_played_server: listening.recently_played_server,
            smart_playlists: listening.smart_playlists,
            ..self
        }
    }

    /// The shared settings only: what `config.json` holds once profiles exist.
    pub fn without_profile_data(self) -> AppConfig {
        self.with_profile_data(ProfileData::default())
    }
}

// --- paths ------------------------------------------------------------------

/// Where one profile's files live. Pure path arithmetic; nothing is created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    pub dir: PathBuf,
    /// [`ProfileAccounts`].
    pub account: PathBuf,
    /// [`ProfileListening`].
    pub listening: PathBuf,
    /// `reader::FavoritesStore`.
    pub favorites: PathBuf,
    /// `reader::PlaylistStore`.
    pub playlists: PathBuf,
    /// The account-bound part of `reader::Library` (server tracks/albums/sync
    /// stamps). The local part stays in the shared `library.json`.
    pub server_library: PathBuf,
    /// Persisted play queue.
    pub queue_state: PathBuf,
    /// Append-only play/skip log (`plays::set_log_path`).
    pub plays_log: PathBuf,
    /// Mix set shown on Home.
    pub mixes: PathBuf,
}

impl ProfilePaths {
    /// `None` when `id` is not a valid profile id (never joins untrusted text).
    pub fn new(config_dir: &Path, id: &str) -> Option<Self> {
        if !is_valid_profile_id(id) {
            return None;
        }
        let dir = config_dir.join(PROFILES_DIR).join(id);
        Some(Self {
            account: dir.join("account.json"),
            listening: dir.join("listening.json"),
            favorites: dir.join("favorites.json"),
            playlists: dir.join("playlists.json"),
            server_library: dir.join("server_library.json"),
            queue_state: dir.join("queue_state.json"),
            plays_log: dir.join("plays.jsonl"),
            mixes: dir.join("mixes.json"),
            dir,
        })
    }

    /// Cached avatar file, if `file_name` is a plain file name.
    pub fn avatar(&self, file_name: &str) -> Option<PathBuf> {
        is_plain_file_name(file_name).then(|| self.dir.join(file_name))
    }

    /// Single-user file name -> its per-profile destination. Everything the
    /// config crate can move without knowing its format; the library split is
    /// the reader crate's job.
    fn legacy_sidecars(&self, config_dir: &Path) -> [(PathBuf, PathBuf); 5] {
        [
            (config_dir.join("favorites.json"), self.favorites.clone()),
            (config_dir.join("playlists.json"), self.playlists.clone()),
            (
                config_dir.join("queue_state.json"),
                self.queue_state.clone(),
            ),
            (config_dir.join("plays.jsonl"), self.plays_log.clone()),
            (config_dir.join("mixes.json"), self.mixes.clone()),
        ]
    }
}

// --- errors -----------------------------------------------------------------

#[derive(Debug)]
pub enum ProfileError {
    Io(io::Error),
    UnknownProfile(String),
    InvalidId(String),
    EmptyName,
    /// The last remaining profile cannot be removed.
    LastProfile,
    /// Switch to another profile before removing the active one.
    ActiveProfile,
    /// `profiles.json` was written by a newer app.
    IndexTooNew {
        found: u32,
        supported: u32,
    },
    InvalidIndex(String),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "profile storage error: {e}"),
            Self::UnknownProfile(id) => write!(f, "unknown profile {id:?}"),
            Self::InvalidId(id) => write!(f, "invalid profile id {id:?}"),
            Self::EmptyName => write!(f, "profile name is empty"),
            Self::LastProfile => write!(f, "the last profile cannot be removed"),
            Self::ActiveProfile => write!(f, "the active profile cannot be removed"),
            Self::IndexTooNew { found, supported } => write!(
                f,
                "profiles.json has version {found}, this app supports up to {supported}"
            ),
            Self::InvalidIndex(why) => write!(f, "profiles.json is invalid: {why}"),
        }
    }
}

impl std::error::Error for ProfileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ProfileError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What [`ProfileStore::migrate_legacy`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// The single-user data was copied into the default profile.
    Migrated,
    /// Profiles already exist; nothing was touched.
    AlreadyMigrated,
}

// --- the store --------------------------------------------------------------

/// The profile index plus the per-profile files under one config directory.
///
/// Mutating methods persist before returning and take `&mut self`; the in-memory
/// index is only updated once the write succeeded.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    config_dir: PathBuf,
    index: ProfileIndex,
}

impl ProfileStore {
    /// Read `<config_dir>/profiles.json`. A missing file gives an empty store
    /// ([`Self::is_initialised`] is false) — call [`Self::migrate_legacy`].
    pub fn open(config_dir: &Path) -> Result<Self, ProfileError> {
        let path = config_dir.join(PROFILE_INDEX_FILE);
        let mut index = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<ProfileIndex>(&text)
                .map_err(|e| ProfileError::InvalidIndex(e.to_string()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => ProfileIndex::default(),
            Err(e) => return Err(e.into()),
        };
        if index.version > PROFILE_INDEX_VERSION {
            return Err(ProfileError::IndexTooNew {
                found: index.version,
                supported: PROFILE_INDEX_VERSION,
            });
        }
        let mut seen = std::collections::HashSet::new();
        for p in &index.profiles {
            if !is_valid_profile_id(&p.id) {
                return Err(ProfileError::InvalidIndex(format!("bad id {:?}", p.id)));
            }
            if !seen.insert(p.id.as_str()) {
                return Err(ProfileError::InvalidIndex(format!(
                    "duplicate id {:?}",
                    p.id
                )));
            }
        }
        // A hand-edited `active` that points nowhere falls back to the first
        // profile (in memory only; the next write fixes the file).
        if !index.profiles.iter().any(|p| p.id == index.active)
            && let Some(first) = index.profiles.first()
        {
            index.active = first.id.clone();
        }
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            index,
        })
    }

    /// True once at least one profile exists.
    pub fn is_initialised(&self) -> bool {
        !self.index.profiles.is_empty()
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn list(&self) -> &[Profile] {
        &self.index.profiles
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.index.profiles.iter().find(|p| p.id == id)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.get(&self.index.active)
    }

    /// Id of the active profile; empty while the store is not initialised.
    pub fn active_id(&self) -> &str {
        &self.index.active
    }

    /// File locations of profile `id`; `None` for an invalid id.
    pub fn paths(&self, id: &str) -> Option<ProfilePaths> {
        ProfilePaths::new(&self.config_dir, id)
    }

    /// Paths of the active profile, `None` before initialisation.
    pub fn active_paths(&self) -> Option<ProfilePaths> {
        self.active().and_then(|p| self.paths(&p.id))
    }

    fn paths_checked(&self, id: &str) -> Result<ProfilePaths, ProfileError> {
        self.paths(id)
            .ok_or_else(|| ProfileError::InvalidId(id.to_string()))
    }

    fn known(&self, id: &str) -> Result<usize, ProfileError> {
        self.index
            .profiles
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| ProfileError::UnknownProfile(id.to_string()))
    }

    fn write_index(&self, index: &ProfileIndex) -> Result<(), ProfileError> {
        fs::create_dir_all(&self.config_dir)?;
        let text = serde_json::to_string_pretty(index)
            .map_err(|e| ProfileError::Io(io::Error::other(e)))?;
        atomic::write_atomic(&self.config_dir.join(PROFILE_INDEX_FILE), text)?;
        Ok(())
    }

    /// Persist `next` as the index, then adopt it in memory.
    fn commit(&mut self, next: ProfileIndex) -> Result<(), ProfileError> {
        self.write_index(&next)?;
        self.index = next;
        Ok(())
    }

    // -- migration ----------------------------------------------------------

    /// Move a single-user installation into the `default` profile.
    ///
    /// * Lossless: the per-profile fields of `legacy` are written to the profile
    ///   directory; the sidecar files this crate knows (favourites, playlists,
    ///   queue, play log, mixes) are **copied**, never moved. The originals stay
    ///   as a safety net and as the downgrade path; `config.json` is copied to
    ///   [`LEGACY_CONFIG_BACKUP`] once. (The server part of `library.json` is
    ///   split by the reader crate, which owns that format.)
    /// * Idempotent: once `profiles.json` exists this returns
    ///   [`MigrationOutcome::AlreadyMigrated`] and touches nothing.
    /// * Crash-safe: `profiles.json` is written last. An interrupted run leaves
    ///   no index, so the next start repeats the (overwriting) copy.
    ///
    /// `legacy` is the config as loaded from the old `config.json`. For a fresh
    /// install pass `AppConfig::default()`.
    pub fn migrate_legacy(
        &mut self,
        legacy: &AppConfig,
        now: u64,
    ) -> Result<MigrationOutcome, ProfileError> {
        if self.is_initialised() {
            return Ok(MigrationOutcome::AlreadyMigrated);
        }
        let paths = self.paths_checked(DEFAULT_PROFILE_ID)?;
        fs::create_dir_all(&paths.dir)?;

        let config_json = self.config_dir.join("config.json");
        let backup = self.config_dir.join(LEGACY_CONFIG_BACKUP);
        if config_json.is_file() && !backup.exists() {
            copy_atomic(&config_json, &backup)?;
        }

        self.save_data(DEFAULT_PROFILE_ID, &legacy.profile_data())?;
        for (from, to) in paths.legacy_sidecars(&self.config_dir) {
            if from.is_file() {
                copy_atomic(&from, &to)?;
            }
        }

        let mut profile = Profile::new(DEFAULT_PROFILE_ID, DEFAULT_PROFILE_NAME, now);
        profile.yt_server_id = legacy_yt_server_id(legacy);
        self.commit(ProfileIndex {
            version: PROFILE_INDEX_VERSION,
            active: profile.id.clone(),
            profiles: vec![profile],
        })?;
        Ok(MigrationOutcome::Migrated)
    }

    // -- profile management -------------------------------------------------

    /// Add a profile holding `data` (use `ProfileData::default()` for a
    /// local-only one) and return it. Does not switch to it.
    pub fn create(
        &mut self,
        name: &str,
        data: &ProfileData,
        now: u64,
    ) -> Result<Profile, ProfileError> {
        let name = clean_name(name)?;
        let mut profile = Profile::new(uuid::Uuid::new_v4().to_string(), name, now);
        profile.yt_server_id = data
            .accounts
            .servers
            .iter()
            .find(|s| s.service == MusicService::YtMusic)
            .map(|s| s.id.clone());
        let paths = self.paths_checked(&profile.id)?;
        fs::create_dir_all(&paths.dir)?;
        self.save_data(&profile.id, data)?;

        let mut next = self.index.clone();
        if next.active.is_empty() {
            next.active = profile.id.clone();
        }
        next.profiles.push(profile.clone());
        self.commit(next)?;
        Ok(profile)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), ProfileError> {
        let name = clean_name(name)?;
        self.update(id, |p| p.name = name)
    }

    /// Record a freshly fetched avatar. `file` is the plain file name of the
    /// cached image inside the profile directory.
    pub fn set_avatar(
        &mut self,
        id: &str,
        url: Option<String>,
        file: Option<String>,
    ) -> Result<(), ProfileError> {
        if let Some(f) = &file
            && !is_plain_file_name(f)
        {
            return Err(ProfileError::InvalidIndex(format!("bad avatar file {f:?}")));
        }
        self.update(id, |p| {
            p.avatar_url = url;
            p.avatar_file = file;
        })
    }

    pub fn set_yt_server_id(
        &mut self,
        id: &str,
        server_id: Option<String>,
    ) -> Result<(), ProfileError> {
        self.update(id, |p| p.yt_server_id = server_id)
    }

    pub fn set_soundcloud(
        &mut self,
        id: &str,
        link: Option<SoundCloudLink>,
    ) -> Result<(), ProfileError> {
        self.update(id, |p| p.soundcloud = link)
    }

    fn update(&mut self, id: &str, f: impl FnOnce(&mut Profile)) -> Result<(), ProfileError> {
        let at = self.known(id)?;
        let mut next = self.index.clone();
        f(&mut next.profiles[at]);
        // The id is the directory name; no setter may change it.
        next.profiles[at].id = id.to_string();
        self.commit(next)
    }

    /// Delete a profile and its directory; returns the removed entry so the
    /// caller can also delete what lives elsewhere (the isolated browser
    /// profile of its YT server, cached avatars of other devices, ...).
    /// Refuses the last and the active profile.
    pub fn remove(&mut self, id: &str) -> Result<Profile, ProfileError> {
        let at = self.known(id)?;
        if self.index.profiles.len() == 1 {
            return Err(ProfileError::LastProfile);
        }
        if self.index.active == id {
            return Err(ProfileError::ActiveProfile);
        }
        let paths = self.paths_checked(id)?;
        let mut next = self.index.clone();
        let removed = next.profiles.remove(at);
        // Index first: a crash leaves an orphan directory, never a dangling entry.
        self.commit(next)?;
        match fs::remove_dir_all(&paths.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if id == DEFAULT_PROFILE_ID {
            // The migrated installation's pre-profiles copies hold its cookies
            // and tokens; deleting the profile must not leave them behind.
            self.remove_legacy_copies(&paths);
        }
        Ok(removed)
    }

    /// Best effort: delete the migration backup and the root-level files the
    /// `default` profile was migrated from.
    fn remove_legacy_copies(&self, paths: &ProfilePaths) {
        let backup = self.config_dir.join(LEGACY_CONFIG_BACKUP);
        let copies = paths
            .legacy_sidecars(&self.config_dir)
            .into_iter()
            .map(|(from, _)| from)
            .chain(std::iter::once(backup));
        for file in copies {
            match fs::remove_file(&file) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => eprintln!("Could not remove {file:?}: {e}"),
            }
        }
    }

    // -- data ---------------------------------------------------------------

    /// Load a profile's bundle; missing files give defaults. An unreadable file
    /// is backed up (`.bak`) and replaced by defaults, like `AppConfig::load`.
    pub fn load_data(&self, id: &str) -> Result<ProfileData, ProfileError> {
        let paths = self.paths_checked(id)?;
        Ok(ProfileData {
            accounts: read_json_or_default(&paths.account)?,
            listening: read_json_or_default(&paths.listening)?,
        })
    }

    pub fn save_data(&self, id: &str, data: &ProfileData) -> Result<(), ProfileError> {
        let paths = self.paths_checked(id)?;
        fs::create_dir_all(&paths.dir)?;
        write_json(&paths.account, &data.accounts, true)?;
        // Compact: play_history can be large.
        write_json(&paths.listening, &data.listening, false)?;
        Ok(())
    }

    /// Boot: the shared config as loaded from `config.json`, with the active
    /// profile's data overlaid. Returns `shared` unchanged before initialisation.
    pub fn load_active_config(&self, shared: AppConfig) -> Result<AppConfig, ProfileError> {
        match self.active() {
            Some(p) => Ok(shared.with_profile_data(self.load_data(&p.id)?)),
            None => Ok(shared),
        }
    }

    /// Persist the runtime config: profile part to the active profile's files,
    /// shared part to `config_path`. Profile files first, so a crash between the
    /// two can only leave `config.json` older, never lose profile data.
    pub fn save_active(&self, cfg: &AppConfig, config_path: &Path) -> Result<(), ProfileError> {
        let id = self.index.active.clone();
        self.save_data(&id, &cfg.profile_data())?;
        cfg.clone().without_profile_data().save(config_path)?;
        Ok(())
    }

    // -- switching ----------------------------------------------------------

    /// Make `target_id` the active profile.
    ///
    /// Saves the outgoing profile's data from `current`, loads the incoming
    /// one, records the switch in `profiles.json` and returns the new runtime
    /// config (shared settings of `current` + incoming profile data). Switching
    /// to the already-active profile returns a copy of `current`.
    ///
    /// Persistence only. Stopping playback, swapping the favourite / playlist /
    /// library / queue stores, resetting UI signals and restarting the
    /// YT-bound background tasks is the caller's job (see the plan).
    pub fn switch_to(
        &mut self,
        current: &AppConfig,
        target_id: &str,
    ) -> Result<AppConfig, ProfileError> {
        self.known(target_id)?;
        if self.index.active == target_id {
            return Ok(current.clone());
        }
        let incoming = self.load_data(target_id)?;
        let outgoing_id = self.index.active.clone();
        if self.get(&outgoing_id).is_some() {
            self.save_data(&outgoing_id, &current.profile_data())?;
        }
        let mut next = self.index.clone();
        next.active = target_id.to_string();
        self.commit(next)?;
        Ok(current.clone().with_profile_data(incoming))
    }
}

// --- helpers ----------------------------------------------------------------

fn clean_name(name: &str) -> Result<String, ProfileError> {
    let trimmed: String = name.trim().chars().take(MAX_PROFILE_NAME_CHARS).collect();
    let trimmed = trimmed.trim().to_string();
    if trimmed.is_empty() {
        Err(ProfileError::EmptyName)
    } else {
        Ok(trimmed)
    }
}

/// Id of the YT server that becomes the default profile's account: the active
/// server if it is YT Music, else the first saved YT server.
fn legacy_yt_server_id(legacy: &AppConfig) -> Option<String> {
    if let Some(s) = &legacy.server
        && s.service == MusicService::YtMusic
        && let Some(id) = &s.id
    {
        return Some(id.clone());
    }
    legacy
        .servers
        .iter()
        .find(|s| s.service == MusicService::YtMusic)
        .map(|s| s.id.clone())
}

fn copy_atomic(from: &Path, to: &Path) -> io::Result<()> {
    let tmp = atomic::sibling_with_suffix(to, ".tmp");
    let result = fs::copy(from, &tmp)
        .and_then(|_| atomic::restrict_to_owner(&tmp))
        .and_then(|_| fs::rename(&tmp, to));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_json<T: Serialize>(path: &Path, value: &T, pretty: bool) -> Result<(), ProfileError> {
    let text = if pretty {
        serde_json::to_string_pretty(value)
    } else {
        serde_json::to_string(value)
    }
    .map_err(|e| ProfileError::Io(io::Error::other(e)))?;
    atomic::write_atomic(path, text)?;
    Ok(())
}

/// Missing file -> defaults; unparsable file -> `.bak` copy + defaults. Any
/// other read error (file locked by antivirus/sync, permissions) is returned:
/// defaulting there would let the next save overwrite the real data.
fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e),
    };
    Ok(match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Failed to parse {path:?}: {e}");
            let bak = atomic::sibling_with_suffix(path, ".bak");
            if let Err(be) = fs::copy(path, &bak) {
                eprintln!("Warning: could not back up broken file: {be}");
            }
            T::default()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("kopuz-profiles-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn yt_server(id: &str, name: &str) -> SavedServer {
        let mut s = SavedServer::new(
            name.into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        s.id = id.into();
        s.yt_manual = true;
        s.yt_saved_cookies = Some(format!("SAPISID={id}"));
        s
    }

    fn jellyfin_server(id: &str, name: &str) -> SavedServer {
        let mut s = SavedServer::new(name.into(), "http://nas".into(), MusicService::Jellyfin);
        s.id = id.into();
        s
    }

    /// A single-user config with every per-profile field set to something
    /// non-default, plus shared settings that must NOT move.
    fn legacy_config() -> AppConfig {
        let mut c = AppConfig::default();
        let saved = yt_server("yt-1", "YouTube Music");
        let mut active = MusicServer::new_with_service(
            "YouTube Music".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        active.id = Some("yt-1".into());
        active.access_token = Some("SAPISID=yt-1".into());
        c.server = Some(active);
        c.servers = vec![saved, jellyfin_server("jf-1", "Home")];
        c.active_source = MusicSource::Server;
        c.source_explicitly_set = true;
        c.yt_auto_refresh = true;
        c.yt_oauth_refresh_token = "refresh".into();
        c.lastfm_session_key = "lfm-session".into();
        c.musicbrainz_token = "mb".into();
        c.relay_url = "https://relay.example".into();
        c.relay_token = "relay-secret".into();
        c.listen_counts.insert("ytmusic:abc".into(), 7);
        c.play_history.insert(
            "ytmusic:abc".into(),
            PlayRecord {
                title: "T".into(),
                artist: "A".into(),
                plays: 7,
                last_played: 1_700_000_000,
            },
        );
        c.recently_played = vec!["/music/a.flac".into()];
        c.recently_played_server = vec!["ytmusic:abc".into()];
        // shared
        c.theme = "sunset".into();
        c.volume = 0.4;
        c.lastfm_api_key = "api-key".into();
        c.lastfm_api_secret = "api-secret".into();
        c.yt_oauth_client_id = "client".into();
        c
    }

    #[test]
    fn profile_data_round_trips_through_config() {
        let c = legacy_config();
        let data = c.profile_data();
        let rebuilt = AppConfig::default().with_profile_data(data.clone());
        assert_eq!(rebuilt.profile_data(), data);
        assert_eq!(rebuilt.lastfm_session_key, "lfm-session");
        assert_eq!(rebuilt.listen_counts["ytmusic:abc"], 7);
    }

    #[test]
    fn without_profile_data_keeps_exactly_the_shared_fields() {
        let shared = legacy_config().without_profile_data();
        assert_eq!(shared.profile_data(), ProfileData::default());
        assert!(shared.server.is_none() && shared.servers.is_empty());
        assert_eq!(shared.active_source, MusicSource::Local);
        // shared settings survive
        assert_eq!(shared.theme, "sunset");
        assert_eq!(shared.volume, 0.4);
        assert_eq!(shared.lastfm_api_key, "api-key");
        assert_eq!(shared.lastfm_api_secret, "api-secret");
        assert_eq!(shared.yt_oauth_client_id, "client");
    }

    #[test]
    fn migration_moves_the_fields_losslessly() {
        let tmp = TempDir::new();
        let legacy = legacy_config();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        assert!(!store.is_initialised());

        assert_eq!(
            store.migrate_legacy(&legacy, 42).unwrap(),
            MigrationOutcome::Migrated
        );

        assert_eq!(store.active_id(), DEFAULT_PROFILE_ID);
        let p = store.active().unwrap();
        assert_eq!(p.name, DEFAULT_PROFILE_NAME);
        assert_eq!(p.created_at, 42);
        assert_eq!(p.yt_server_id.as_deref(), Some("yt-1"));
        assert!(p.soundcloud.is_none());
        assert_eq!(
            store.load_data(DEFAULT_PROFILE_ID).unwrap(),
            legacy.profile_data()
        );

        // A fresh process sees the same thing and rebuilds the original config.
        let reopened = ProfileStore::open(&tmp.0).unwrap();
        let rebuilt = reopened
            .load_active_config(legacy.clone().without_profile_data())
            .unwrap();
        assert_eq!(rebuilt.profile_data(), legacy.profile_data());
        assert_eq!(rebuilt.theme, "sunset");
    }

    #[test]
    fn unreadable_account_file_is_an_error_not_a_logged_out_profile() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        let account = store.paths(DEFAULT_PROFILE_ID).unwrap().account;
        // A directory in its place: reading fails with something other than
        // NotFound, like a file locked by antivirus or a sync client.
        fs::remove_file(&account).unwrap();
        fs::create_dir(&account).unwrap();

        assert!(matches!(
            store.load_data(DEFAULT_PROFILE_ID),
            Err(ProfileError::Io(_))
        ));
    }

    #[test]
    fn missing_account_file_still_gives_defaults() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        fs::remove_file(store.paths(DEFAULT_PROFILE_ID).unwrap().account).unwrap();

        let data = store.load_data(DEFAULT_PROFILE_ID).unwrap();
        assert_eq!(data.accounts, Default::default());
    }

    #[test]
    fn migration_without_a_yt_server_makes_a_local_only_profile() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        assert_eq!(store.active().unwrap().yt_server_id, None);
    }

    #[test]
    fn migration_is_idempotent() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        let index_before = fs::read(tmp.0.join(PROFILE_INDEX_FILE)).unwrap();

        // Same process, then a fresh one; the second legacy config differs and
        // must NOT overwrite what is already there.
        let mut other = legacy_config();
        other.listen_counts.clear();
        other.lastfm_session_key = "someone-else".into();
        assert_eq!(
            store.migrate_legacy(&other, 99).unwrap(),
            MigrationOutcome::AlreadyMigrated
        );
        let mut again = ProfileStore::open(&tmp.0).unwrap();
        assert_eq!(
            again.migrate_legacy(&other, 99).unwrap(),
            MigrationOutcome::AlreadyMigrated
        );

        assert_eq!(
            fs::read(tmp.0.join(PROFILE_INDEX_FILE)).unwrap(),
            index_before
        );
        assert_eq!(
            again.load_data(DEFAULT_PROFILE_ID).unwrap(),
            legacy_config().profile_data()
        );
    }

    #[test]
    fn migration_copies_sidecars_keeps_originals_and_backs_up_config_once() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("config.json"), "{\"theme\":\"sunset\"}").unwrap();
        fs::write(tmp.0.join("favorites.json"), "fav").unwrap();
        fs::write(tmp.0.join("playlists.json"), "pl").unwrap();
        fs::write(tmp.0.join("plays.jsonl"), "log\n").unwrap();
        // queue_state.json and mixes.json deliberately absent.

        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        let paths = store.paths(DEFAULT_PROFILE_ID).unwrap();

        assert_eq!(fs::read_to_string(&paths.favorites).unwrap(), "fav");
        assert_eq!(fs::read_to_string(&paths.playlists).unwrap(), "pl");
        assert_eq!(fs::read_to_string(&paths.plays_log).unwrap(), "log\n");
        assert!(!paths.queue_state.exists() && !paths.mixes.exists());
        // originals untouched (downgrade path)
        assert_eq!(
            fs::read_to_string(tmp.0.join("favorites.json")).unwrap(),
            "fav"
        );
        assert_eq!(
            fs::read_to_string(tmp.0.join(LEGACY_CONFIG_BACKUP)).unwrap(),
            "{\"theme\":\"sunset\"}"
        );
    }

    #[test]
    fn interrupted_migration_is_repeated_cleanly() {
        let tmp = TempDir::new();
        // Debris of a run that died before writing the index.
        let dir = tmp.0.join(PROFILES_DIR).join(DEFAULT_PROFILE_ID);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("account.json"), "{ half written").unwrap();
        fs::write(dir.join("favorites.json.tmp"), "x").unwrap();
        fs::write(tmp.0.join("favorites.json"), "fav").unwrap();

        let mut store = ProfileStore::open(&tmp.0).unwrap();
        assert!(!store.is_initialised());
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        assert_eq!(
            store.load_data(DEFAULT_PROFILE_ID).unwrap(),
            legacy_config().profile_data()
        );
        assert_eq!(
            fs::read_to_string(store.paths(DEFAULT_PROFILE_ID).unwrap().favorites).unwrap(),
            "fav"
        );
    }

    #[test]
    fn switching_swaps_profile_data_and_keeps_shared_settings() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        let owner_cfg = legacy_config();
        store.migrate_legacy(&owner_cfg, 1).unwrap();

        let mut sister_data = ProfileData::default();
        sister_data.accounts.servers = vec![yt_server("yt-2", "Sister YT")];
        sister_data.accounts.lastfm_session_key = "sister-lfm".into();
        let sister = store.create("Sister", &sister_data, 2).unwrap();
        assert_eq!(sister.yt_server_id.as_deref(), Some("yt-2"));
        assert_eq!(
            store.active_id(),
            DEFAULT_PROFILE_ID,
            "create does not switch"
        );

        // Owner changes a shared setting and listens to something, then switches.
        let mut running = owner_cfg.clone();
        running.theme = "ocean".into();
        running.listen_counts.insert("ytmusic:new".into(), 1);
        let on_sister = store.switch_to(&running, &sister.id).unwrap();

        assert_eq!(store.active_id(), sister.id);
        assert_eq!(on_sister.theme, "ocean", "shared settings carry over");
        assert_eq!(on_sister.lastfm_api_key, "api-key");
        assert_eq!(on_sister.lastfm_session_key, "sister-lfm");
        assert!(
            on_sister.listen_counts.is_empty(),
            "owner's listening is not visible"
        );
        assert!(on_sister.server.is_none());
        assert_eq!(on_sister.servers.len(), 1);

        // The sister listens; switching back restores the owner incl. the
        // listen made just before the first switch.
        let mut sister_running = on_sister.clone();
        sister_running.listen_counts.insert("ytmusic:sis".into(), 3);
        let back = store
            .switch_to(&sister_running, DEFAULT_PROFILE_ID)
            .unwrap();
        assert_eq!(back.listen_counts["ytmusic:new"], 1);
        assert_eq!(back.listen_counts["ytmusic:abc"], 7);
        assert!(!back.listen_counts.contains_key("ytmusic:sis"));
        assert_eq!(back.lastfm_session_key, "lfm-session");
        assert_eq!(
            store.load_data(&sister.id).unwrap().listening.listen_counts["ytmusic:sis"],
            3
        );

        // Survives a restart.
        assert_eq!(
            ProfileStore::open(&tmp.0).unwrap().active_id(),
            DEFAULT_PROFILE_ID
        );
    }

    #[test]
    fn switching_to_the_active_or_an_unknown_profile() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        let same = store
            .switch_to(&legacy_config(), DEFAULT_PROFILE_ID)
            .unwrap();
        assert_eq!(same.profile_data(), legacy_config().profile_data());
        assert!(matches!(
            store.switch_to(&legacy_config(), "nope"),
            Err(ProfileError::UnknownProfile(_))
        ));
        assert_eq!(store.active_id(), DEFAULT_PROFILE_ID);
    }

    #[test]
    fn save_active_splits_shared_and_profile_parts() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        let config_path = tmp.0.join("config.json");

        store.save_active(&legacy_config(), &config_path).unwrap();

        let on_disk = AppConfig::load(&config_path);
        assert_eq!(on_disk.theme, "sunset");
        assert_eq!(
            on_disk.profile_data(),
            ProfileData::default(),
            "no profile data in config.json"
        );
        let text = fs::read_to_string(&config_path).unwrap();
        assert!(!text.contains("relay-secret") && !text.contains("lfm-session"));
        assert_eq!(
            store.load_data(DEFAULT_PROFILE_ID).unwrap(),
            legacy_config().profile_data()
        );
    }

    #[test]
    fn remove_refuses_active_and_last_and_deletes_the_directory() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        assert!(matches!(
            store.remove(DEFAULT_PROFILE_ID),
            Err(ProfileError::LastProfile)
        ));
        let p = store.create("Sister", &ProfileData::default(), 2).unwrap();
        assert!(matches!(
            store.remove(DEFAULT_PROFILE_ID),
            Err(ProfileError::ActiveProfile)
        ));
        let dir = store.paths(&p.id).unwrap().dir;
        assert!(dir.is_dir());
        let removed = store.remove(&p.id).unwrap();
        assert_eq!(removed.id, p.id);
        assert!(!dir.exists());
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn removing_default_also_removes_the_migration_copies() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("config.json"), "{}").unwrap();
        fs::write(tmp.0.join("favorites.json"), "{}").unwrap();
        fs::write(tmp.0.join("mixes.json"), "{}").unwrap();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        let backup = tmp.0.join(LEGACY_CONFIG_BACKUP);
        assert!(backup.is_file());

        let other = store.create("Sister", &ProfileData::default(), 2).unwrap();
        store.switch_to(&legacy_config(), &other.id).unwrap();
        store.remove(DEFAULT_PROFILE_ID).unwrap();

        assert!(!backup.exists());
        assert!(!tmp.0.join("favorites.json").exists());
        assert!(!tmp.0.join("mixes.json").exists());
        // The shared config.json is not profile data and stays.
        assert!(tmp.0.join("config.json").is_file());
    }

    #[test]
    fn removing_another_profile_keeps_the_migration_copies() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("config.json"), "{}").unwrap();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&legacy_config(), 1).unwrap();
        let other = store.create("Sister", &ProfileData::default(), 2).unwrap();
        store.remove(&other.id).unwrap();
        assert!(tmp.0.join(LEGACY_CONFIG_BACKUP).is_file());
    }

    #[test]
    fn names_are_trimmed_truncated_and_never_empty() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(&tmp.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        assert!(matches!(
            store.create("   ", &ProfileData::default(), 2),
            Err(ProfileError::EmptyName)
        ));
        let long = "x".repeat(200);
        let p = store
            .create(&format!("  {long}  "), &ProfileData::default(), 2)
            .unwrap();
        assert_eq!(p.name.chars().count(), MAX_PROFILE_NAME_CHARS);
        store.rename(&p.id, "  Anna  ").unwrap();
        assert_eq!(store.get(&p.id).unwrap().name, "Anna");
    }

    #[test]
    fn ids_cannot_escape_the_profiles_directory() {
        let tmp = TempDir::new();
        for bad in ["", "..", "../x", "a/b", "a\\b", "a b", "ä"] {
            assert!(!is_valid_profile_id(bad), "{bad:?}");
            assert!(ProfilePaths::new(&tmp.0, bad).is_none(), "{bad:?}");
        }
        fs::write(
            tmp.0.join(PROFILE_INDEX_FILE),
            r#"{"version":1,"active":"../x","profiles":[{"id":"../x","name":"evil"}]}"#,
        )
        .unwrap();
        assert!(matches!(
            ProfileStore::open(&tmp.0),
            Err(ProfileError::InvalidIndex(_))
        ));

        // Avatar file names are plain names too.
        let t2 = TempDir::new();
        let mut store = ProfileStore::open(&t2.0).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        assert!(
            store
                .set_avatar(DEFAULT_PROFILE_ID, None, Some("../../evil.png".into()))
                .is_err()
        );
        assert!(
            store
                .set_avatar(
                    DEFAULT_PROFILE_ID,
                    Some("https://x".into()),
                    Some("avatar.png".into())
                )
                .is_ok()
        );
        assert!(store.paths("x/y").is_none());
    }

    #[test]
    fn a_newer_index_is_refused_not_overwritten() {
        let tmp = TempDir::new();
        let text = r#"{"version":99,"active":"default","profiles":[{"id":"default","name":"D"}]}"#;
        fs::write(tmp.0.join(PROFILE_INDEX_FILE), text).unwrap();
        assert!(matches!(
            ProfileStore::open(&tmp.0),
            Err(ProfileError::IndexTooNew { found: 99, .. })
        ));
        assert_eq!(
            fs::read_to_string(tmp.0.join(PROFILE_INDEX_FILE)).unwrap(),
            text
        );
    }

    #[test]
    fn a_dangling_active_id_falls_back_to_the_first_profile() {
        let tmp = TempDir::new();
        fs::write(
            tmp.0.join(PROFILE_INDEX_FILE),
            r#"{"version":1,"active":"gone","profiles":[{"id":"a","name":"A"},{"id":"b","name":"B"}]}"#,
        )
        .unwrap();
        let store = ProfileStore::open(&tmp.0).unwrap();
        assert_eq!(store.active_id(), "a");
    }

    #[test]
    fn soundcloud_link_keeps_unknown_fields_across_a_round_trip() {
        let json = r#"{"id":"p","name":"P","soundcloud":{"user_id":"7","future_field":{"a":1}}}"#;
        let p: Profile = serde_json::from_str(json).unwrap();
        let link = p.soundcloud.clone().unwrap();
        assert_eq!(link.user_id.as_deref(), Some("7"));
        assert!(link.extra.contains_key("future_field"));
        let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // An old profile without the field still loads.
        let old: Profile = serde_json::from_str(r#"{"id":"p","name":"P"}"#).unwrap();
        assert!(old.soundcloud.is_none());
    }

    #[test]
    fn initials_for_the_fallback_avatar() {
        let n = |s: &str| Profile::new("p", s, 0).initials();
        assert_eq!(n("Anna Lena Meier"), "AL");
        assert_eq!(n("bob"), "B");
        assert_eq!(n("  émile  zola "), "ÉZ");
        assert_eq!(n(""), "?");
    }
}
