pub mod app_dirs;
pub mod atomic;
pub mod audiobook;
pub mod podcast;
pub mod spoken;
pub mod replay_gain;

pub use app_dirs::app_dirs;
pub use replay_gain::{ReplayGainInfo, ReplayGainMode, ReplayGainSettings, album_context};
pub mod plays;
pub mod profiles;
pub mod services;
pub mod smart_playlist;

pub use profiles::{
    DEFAULT_PROFILE_ID, MigrationOutcome, Profile, ProfileAccounts, ProfileData, ProfileError,
    ProfileListening, ProfilePaths, ProfileStore, SoundCloudLink,
};

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::fs;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum FetchStrategy {
    #[default]
    MusicBrainzFirst,
    LastFmFirst,
    MusicBrainzOnly,
    LastFmOnly,
}

// Maybe host on the website?
pub const DEFAULT_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/Kopuz-org/kopuz/refs/heads/master/radio-registry/index.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegistryEntry {
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub is_default: bool,
}

pub fn default_radio_registries() -> Vec<RegistryEntry> {
    vec![RegistryEntry {
        url: DEFAULT_REGISTRY_URL.to_string(),
        enabled: true,
        is_default: true,
    }]
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct YtdlpOptions {
    #[serde(default = "default_true")]
    pub embed_metadata: bool,
    #[serde(default = "default_true")]
    pub embed_thumbnail: bool,
    #[serde(default)]
    pub postprocess_thumbnail_square: bool,
    #[serde(default)]
    pub embed_chapters: bool,
    #[serde(default)]
    pub embed_subs: bool,
    #[serde(default)]
    pub embed_info_json: bool,
    #[serde(default)]
    pub write_thumbnail: bool,
    #[serde(default)]
    pub write_description: bool,
    #[serde(default)]
    pub write_info_json: bool,
    #[serde(default)]
    pub write_subs: bool,
    #[serde(default)]
    pub write_auto_subs: bool,
    #[serde(default)]
    pub write_comments: bool,
    #[serde(default)]
    pub sponsorblock: bool,
    #[serde(default)]
    pub sponsorblock_mark: bool,
    /// Cut SponsorBlock "Non-Music Section" parts (film intros, skits,
    /// silence) out of downloaded music videos.
    #[serde(default = "default_true")]
    pub skip_non_music: bool,
    #[serde(default)]
    pub split_chapters: bool,
    #[serde(default)]
    pub convert_thumbnail: String,
    #[serde(default)]
    pub no_playlist: bool,
    #[serde(default)]
    pub xattrs: bool,
    #[serde(default)]
    pub no_mtime: bool,
    #[serde(default)]
    pub rate_limit: String,
    #[serde(default)]
    pub cookies_from_browser: String,
    #[serde(default)]
    pub js_runtimes: String,
    #[serde(default = "default_audio_quality")]
    pub audio_quality: u8,
}

impl Default for YtdlpOptions {
    fn default() -> Self {
        Self {
            embed_metadata: true,
            embed_thumbnail: true,
            postprocess_thumbnail_square: false,
            embed_chapters: false,
            embed_subs: false,
            embed_info_json: false,
            write_thumbnail: false,
            write_description: false,
            write_info_json: false,
            write_subs: false,
            write_auto_subs: false,
            write_comments: false,
            sponsorblock: false,
            sponsorblock_mark: false,
            skip_non_music: true,
            split_chapters: false,
            convert_thumbnail: String::new(),
            no_playlist: false,
            xattrs: false,
            no_mtime: false,
            rate_limit: String::new(),
            cookies_from_browser: String::new(),
            js_runtimes: String::new(),
            audio_quality: 0,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_audio_quality() -> u8 {
    0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct YtdlpHistoryEntry {
    pub url: String,
    pub title: String,
    pub format: String,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CustomTheme {
    pub name: String,
    pub vars: HashMap<String, String>,
}
use std::path::{Path, PathBuf};

#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Default)]
pub enum MusicSource {
    #[default]
    Local,
    #[serde(alias = "Jellyfin")]
    Server,
}

/// Which platform the unified search bar queries. Persisted so the choice
/// survives a restart — the config loads asynchronously, so anything derived
/// from it at first render would always read the default instead.
///
/// `Local`/`Server` mirror [`MusicSource`] (the sidebar toggle and the search
/// dropdown stay in lockstep); `SoundCloud` is an overlay source with no
/// backend of its own.
#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SearchSource {
    #[default]
    Local,
    Server,
    SoundCloud,
}

impl SearchSource {
    /// The one to actually use given what is configured. A saved `Server` with
    /// no server left configured would select an option the dropdown doesn't
    /// render, leaving it showing nothing.
    pub fn resolve(self, has_server: bool) -> Self {
        match self {
            Self::Server if !has_server => Self::Local,
            other => other,
        }
    }
}

impl MusicSource {
    pub fn is_server(&self) -> bool {
        matches!(self, Self::Server)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum MusicService {
    #[default]
    Jellyfin,
    #[serde(alias = "Navidrome")]
    Subsonic,
    Custom,
    YtMusic,
}

impl MusicService {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Jellyfin => "Jellyfin",
            Self::Subsonic => "Subsonic",
            Self::Custom => "Custom",
            Self::YtMusic => "YouTube Music",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SortOrder {
    Title,
    Artist,
    Album,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ArtistViewOrder {
    Tracks,
    Albums,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ArtistPhotoSource {
    #[default]
    AlbumCover,
    ArtistPhoto,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BackBehavior {
    #[default]
    RewindThenPrev,
    AlwaysPrev,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ChannelMode {
    #[default]
    Stereo,
    Mono,
    LeftOnly,
    RightOnly,
    SwapLeftRight,
}

impl ChannelMode {
    pub const ALL: &'static [Self] = &[
        Self::Stereo,
        Self::Mono,
        Self::LeftOnly,
        Self::RightOnly,
        Self::SwapLeftRight,
    ];

    pub const fn value_str(self) -> &'static str {
        match self {
            Self::Stereo => "stereo",
            Self::Mono => "mono",
            Self::LeftOnly => "left-only",
            Self::RightOnly => "right-only",
            Self::SwapLeftRight => "swap-left-right",
        }
    }

    pub fn from_value_str(value: &str) -> Self {
        match value {
            "mono" => Self::Mono,
            "left-only" => Self::LeftOnly,
            "right-only" => Self::RightOnly,
            "swap-left-right" => Self::SwapLeftRight,
            _ => Self::Stereo,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum EqPreset {
    #[default]
    Flat,
    BassBoost,
    TrebleBoost,
    VocalBoost,
    Loudness,
    Custom,
}

impl EqPreset {
    pub const fn all() -> [Self; 6] {
        [
            Self::Flat,
            Self::BassBoost,
            Self::TrebleBoost,
            Self::VocalBoost,
            Self::Loudness,
            Self::Custom,
        ]
    }

    pub const fn as_storage(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::BassBoost => "bass-boost",
            Self::TrebleBoost => "treble-boost",
            Self::VocalBoost => "vocal-boost",
            Self::Loudness => "loudness",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::BassBoost => "Bass Boost",
            Self::TrebleBoost => "Treble Boost",
            Self::VocalBoost => "Vocal Boost",
            Self::Loudness => "Loudness",
            Self::Custom => "Custom",
        }
    }

    pub fn from_storage(value: &str) -> Self {
        match value {
            "bass-boost" => Self::BassBoost,
            "treble-boost" => Self::TrebleBoost,
            "vocal-boost" => Self::VocalBoost,
            "loudness" => Self::Loudness,
            "custom" => Self::Custom,
            _ => Self::Flat,
        }
    }

    /// Gains of the preset on the [`EQ_FREQUENCIES`] bands.
    pub fn gains(self) -> [f32; EQ_BAND_COUNT] {
        upgrade_legacy_bands(self.legacy_gains())
    }

    /// The original 5-band (60/250/1k/4k/12k Hz) curve of the preset.
    const fn legacy_gains(self) -> [f32; 5] {
        match self {
            Self::Flat | Self::Custom => [0.0, 0.0, 0.0, 0.0, 0.0],
            Self::BassBoost => [6.0, 4.5, 2.0, -0.5, -1.5],
            Self::TrebleBoost => [-1.5, -0.5, 0.5, 4.0, 6.0],
            Self::VocalBoost => [-2.0, 0.5, 3.5, 2.5, -0.5],
            Self::Loudness => [4.0, 2.0, 0.5, 2.5, 4.0],
        }
    }

    pub const fn default_preamp_db(self) -> Option<f32> {
        match self {
            Self::Flat => Some(0.0),
            Self::BassBoost => Some(-4.0),
            Self::TrebleBoost => Some(-2.0),
            Self::VocalBoost => Some(-1.5),
            Self::Loudness => Some(-5.0),
            Self::Custom => None,
        }
    }
}

/// Number of equalizer bands.
pub const EQ_BAND_COUNT: usize = 10;
/// Centre frequencies (Hz) of the bands: ISO octave bands.
pub const EQ_FREQUENCIES: [f32; EQ_BAND_COUNT] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
/// Centre frequencies (Hz) of the former 5-band equalizer.
const LEGACY_EQ_FREQUENCIES: [f32; 5] = [60.0, 250.0, 1_000.0, 4_000.0, 12_000.0];

fn default_eq_bands() -> [f32; EQ_BAND_COUNT] {
    [0.0; EQ_BAND_COUNT]
}

/// Maps a former 5-band curve onto [`EQ_FREQUENCIES`]: linear in
/// log-frequency between the old centres, held flat beyond the outer ones.
pub fn upgrade_legacy_bands(old: [f32; 5]) -> [f32; EQ_BAND_COUNT] {
    std::array::from_fn(|i| {
        let f = EQ_FREQUENCIES[i].ln();
        let lf = LEGACY_EQ_FREQUENCIES.map(f32::ln);
        if f <= lf[0] {
            return old[0];
        }
        if f >= lf[4] {
            return old[4];
        }
        let k = (0..4).find(|&k| f <= lf[k + 1]).unwrap_or(3);
        let t = (f - lf[k]) / (lf[k + 1] - lf[k]);
        old[k] + (old[k + 1] - old[k]) * t
    })
}

/// Accepts the current 10-band list, a saved 5-band list (upgraded) or
/// anything else (flat), so old configs keep loading.
fn deserialize_eq_bands<'de, D>(deserializer: D) -> Result<[f32; EQ_BAND_COUNT], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Vec<f32> = Vec::deserialize(deserializer).unwrap_or_default();
    Ok(match raw.len() {
        EQ_BAND_COUNT => std::array::from_fn(|i| raw[i]),
        5 => upgrade_legacy_bands([raw[0], raw[1], raw[2], raw[3], raw[4]]),
        _ => default_eq_bands(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EqualizerSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub preset: EqPreset,
    #[serde(default = "default_eq_bands", deserialize_with = "deserialize_eq_bands")]
    pub bands: [f32; EQ_BAND_COUNT],
    #[serde(default)]
    pub preamp_db: f32,
}

impl EqualizerSettings {
    pub fn resolved_bands(&self) -> [f32; EQ_BAND_COUNT] {
        if self.preset == EqPreset::Custom {
            self.bands
        } else {
            self.preset.gains()
        }
    }
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: EqPreset::Flat,
            bands: default_eq_bands(),
            preamp_db: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum OfflineQuality {
    Kbps128,
    Kbps160,
    Kbps192,
    Kbps256,
    #[default]
    Kbps320,
    Original,
}

impl OfflineQuality {
    pub const ALL: &'static [Self] = &[
        Self::Kbps128,
        Self::Kbps160,
        Self::Kbps192,
        Self::Kbps256,
        Self::Kbps320,
        Self::Original,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Kbps128 => "128 kbps",
            Self::Kbps160 => "160 kbps",
            Self::Kbps192 => "192 kbps",
            Self::Kbps256 => "256 kbps",
            Self::Kbps320 => "320 kbps",
            Self::Original => "Original",
        }
    }

    pub fn value_str(self) -> &'static str {
        match self {
            Self::Kbps128 => "128",
            Self::Kbps160 => "160",
            Self::Kbps192 => "192",
            Self::Kbps256 => "256",
            Self::Kbps320 => "320",
            Self::Original => "original",
        }
    }

    pub fn from_value_str(s: &str) -> Self {
        match s {
            "128" => Self::Kbps128,
            "160" => Self::Kbps160,
            "192" => Self::Kbps192,
            "256" => Self::Kbps256,
            "320" => Self::Kbps320,
            _ => Self::Original,
        }
    }

    pub fn jellyfin_bitrate_bps(self) -> Option<u32> {
        match self {
            Self::Kbps128 => Some(128_000),
            Self::Kbps160 => Some(160_000),
            Self::Kbps192 => Some(192_000),
            Self::Kbps256 => Some(256_000),
            Self::Kbps320 => Some(320_000),
            Self::Original => None,
        }
    }

    pub fn subsonic_max_bitrate_kbps(self) -> u32 {
        match self {
            Self::Kbps128 => 128,
            Self::Kbps160 => 160,
            Self::Kbps192 => 192,
            Self::Kbps256 => 256,
            Self::Kbps320 => 320,
            Self::Original => 0,
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Original => "bin",
            _ => "mp3",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub enum TitlebarMode {
    #[default]
    Custom,
    System,
    Off,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub enum PlayerBarPosition {
    #[default]
    Bottom,
    Top,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub enum UiStyle {
    #[default]
    Normal,
    Modern,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ListenNowStyle {
    #[default]
    List,
    Cards,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HomeSection {
    pub key: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Default order: personal sections first, generic catalogue rows at the
/// bottom. There is no playlists section: on YouTube Music the "From your
/// library" shelf leads the home instead (and the sidebar lists playlists).
pub const HOME_SECTION_KEYS: &[&str] = &[
    "hero",
    "for_you",
    "continue_listening",
    "made_for_you",
    "top_artists",
    "new_releases",
    "listen_now",
];

/// The default order before the "for you" rework; only lists in exactly this
/// order (enabled flags ignored) are reordered by the v1 migration.
const LEGACY_HOME_SECTION_KEYS: &[&str] = &[
    "hero",
    "continue_listening",
    "listen_now",
    "top_artists",
    "new_releases",
    "made_for_you",
];

/// Generic (non-personal) sections that the v1 migration pushes to the end.
const GENERIC_HOME_SECTIONS: &[&str] = &["recently_added", "new_releases", "listen_now"];

/// Bumped whenever the home layout migration needs to run again.
pub const HOME_SECTIONS_VERSION: u32 = 2;

pub fn default_home_sections() -> Vec<HomeSection> {
    HOME_SECTION_KEYS
        .iter()
        .map(|k| HomeSection {
            key: (*k).to_string(),
            enabled: true,
        })
        .collect()
}

fn default_recently_played_limit() -> usize {
    50
}

fn default_hero_height() -> u32 {
    300
}

/// One track's listening record. Written only when a track finishes — both
/// call sites are end-of-track paths guarded by `!skip_in_progress`, so a skip
/// never lands here and a count means the track was actually heard through.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PlayRecord {
    pub title: String,
    pub artist: String,
    /// Completed plays.
    pub plays: u64,
    /// Unix seconds of the most recent completed play. 0 for records written
    /// before this field existed.
    #[serde(default)]
    pub last_played: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub server: Option<MusicServer>,
    #[serde(default)]
    pub servers: Vec<SavedServer>,
    #[serde(default)]
    pub active_source: MusicSource,
    #[serde(default)]
    pub source_explicitly_set: bool,
    #[serde(default, deserialize_with = "deserialize_music_directories")]
    pub music_directory: Vec<PathBuf>,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_device_id")]
    pub device_id: String,
    #[serde(default = "default_discord_presence")]
    pub discord_presence: Option<bool>,
    #[serde(default = "default_discord_presence_paused")]
    pub discord_presence_paused: Option<bool>,
    /// Skip SponsorBlock "Non-Music Section" parts of YouTube music videos
    /// while streaming. `None` (older configs) = on.
    #[serde(default)]
    pub skip_non_music: Option<bool>,
    #[serde(default = "default_sort_order")]
    pub sort_order: SortOrder,
    #[serde(default = "default_artist_view_order")]
    pub artist_view_order: ArtistViewOrder,
    #[serde(default)]
    pub listen_counts: HashMap<String, u64>,
    /// What was actually listened to, with enough metadata to use it later.
    ///
    /// `listen_counts` only ever held a number against a path, which turned out
    /// to be too little: 240 tracks had three or more completed plays, but only
    /// 33 of them existed in `library.json` — the rest were played from search,
    /// radio or playlists, which never add to the library. Anything built on
    /// the library therefore saw a seventh of the real history. This keeps the
    /// title and artist so a played track stands on its own, and the time so
    /// "not heard in months" becomes expressible at all.
    #[serde(default)]
    pub play_history: HashMap<String, PlayRecord>,
    /// Rule-based playlists, evaluated against the library on open.
    #[serde(default, deserialize_with = "smart_playlist::deserialize_lenient")]
    pub smart_playlists: Vec<smart_playlist::SmartPlaylist>,
    /// Podcast / audiobook settings (shared; subscriptions and progress are per
    /// profile, see `spoken::SpokenPaths`).
    #[serde(default)]
    pub spoken: spoken::SpokenSettings,
    /// Analyse how the library actually sounds, to group it into mixes.
    ///
    /// Off unless asked for. Turning it on fetches ~96 MB — an inference
    /// runtime and a model whose licence is non-commercial, which is not
    /// something to place on someone's disk by surprise — and then spends
    /// background network and CPU working through the library. Nothing breaks
    /// while it is off; the mixes shelf falls back to YouTube radio.
    #[serde(default)]
    pub audio_analysis: bool,
    /// Base URL of a relay this listener runs themselves, so their devices can
    /// hand state to each other. Empty means the feature is off, which is the
    /// default and stays the default: it costs a machine to run.
    #[serde(default)]
    pub relay_url: String,
    /// The relay's shared secret. Held by the relay and by every device of
    /// this listener's — there are no accounts, because there is one person.
    ///
    /// Stored in the config file in the clear, like every other credential
    /// here. Encrypting it would need a key, and the only place to keep that
    /// key is the same file.
    #[serde(default)]
    pub relay_token: String,
    #[serde(default)]
    pub musicbrainz_token: String,
    #[serde(default)]
    pub lastfm_api_key: String,
    #[serde(default)]
    pub lastfm_api_secret: String,
    #[serde(default)]
    pub lastfm_session_key: String,
    /// Last source picked in the search bar's dropdown. Restored on launch so
    /// the search bar doesn't silently fall back to Local every start.
    #[serde(default)]
    pub search_source: SearchSource,
    /// "Stay signed in to YouTube Music automatically": when true, kopuz
    /// re-reads YouTube cookies from a signed-in desktop browser (Firefox /
    /// Chrome / Brave / Edge / …) on startup and periodically, so the session
    /// never has to be pasted again. The browser keeps the cookies fresh.
    #[serde(default)]
    pub yt_auto_refresh: bool,
    /// YouTube OAuth (device-code "TV" flow): the rotating refresh token for
    /// the signed-in Google account. When set, kopuz mints a fresh access
    /// token on startup and periodically — no browser process and no pasted
    /// cookies. Empty = OAuth not used. Held in `server.access_token` at
    /// runtime as `oauth:<access_token>`.
    #[serde(default)]
    pub yt_oauth_refresh_token: String,
    /// The user's own Google Cloud OAuth client (type "TV and Limited Input
    /// Devices"). Required because Google disabled the YouTube Data API on the
    /// old shared ytmusicapi client, so a personal client whose project has the
    /// API enabled is the only OAuth path that works. Empty = not configured.
    #[serde(default)]
    pub yt_oauth_client_id: String,
    #[serde(default)]
    pub yt_oauth_client_secret: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub reduce_animations: bool,
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
    /// When the queue ends, automatically continue with a YT Music radio mix
    /// seeded from the last song (keeps the genre/taste going). On by default.
    #[serde(default = "default_true")]
    pub autoradio: bool,
    #[serde(default = "default_show_source_toggle")]
    pub show_source_toggle: bool,
    #[serde(default = "default_sidebar_order")]
    pub sidebar_order: Vec<String>,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default = "default_volume_scroll_step")]
    pub volume_scroll_step: f32,
    #[serde(default = "default_crossfade_seconds")]
    pub crossfade_seconds: u8,
    /// Chain local/offline tracks with no gap (native engine). Ignored while
    /// crossfade is on or loop mode is "repeat one".
    #[serde(default = "default_gapless")]
    pub gapless: bool,
    #[serde(default)]
    pub custom_themes: HashMap<String, CustomTheme>,
    #[serde(default)]
    pub back_behavior: BackBehavior,
    #[serde(default)]
    pub channel_mode: ChannelMode,
    #[serde(default)]
    pub equalizer: EqualizerSettings,
    #[serde(default)]
    pub ytdlp_output_dir: String,
    #[serde(default)]
    pub ytdlp_options: YtdlpOptions,
    #[serde(default)]
    pub ytdlp_history: Vec<YtdlpHistoryEntry>,
    #[serde(default)]
    pub titlebar_mode: TitlebarMode,
    /// Last window size (logical px) and maximized state, desktop only.
    #[serde(default)]
    pub window_width: Option<f64>,
    #[serde(default)]
    pub window_height: Option<f64>,
    #[serde(default)]
    pub window_maximized: bool,
    /// Desktop: closing the window hides it to a tray icon and keeps playing.
    #[serde(default)]
    pub close_to_tray: bool,
    /// Desktop: the mini player window stays above all other windows.
    #[serde(default = "default_true")]
    pub mini_player_on_top: bool,
    /// Windows: let WebView2 render on the GPU. Off starts WebView2 with
    /// `--disable-gpu` (no GPU process, ~200 MB less RAM, more CPU while the UI
    /// animates). Read once at startup, so a change applies after a restart.
    #[serde(default = "default_true")]
    pub hardware_acceleration: bool,
    #[serde(default)]
    pub offline_quality: OfflineQuality,
    #[serde(default)]
    pub offline_tracks: HashMap<String, String>,
    /// Folder downloads are saved to. `None` resolves to `<Music>/Kopuz` at
    /// download time (see `server::downloads_dir`). Stored as a real, browsable
    /// path with human-readable `Artist - Title.ext` filenames.
    #[serde(default)]
    pub download_directory: Option<PathBuf>,
    #[serde(default)]
    pub player_bar_position: PlayerBarPosition,
    #[serde(default)]
    pub ui_style: UiStyle,
    #[serde(default = "default_hero_height")]
    pub hero_height: u32,
    #[serde(default = "default_home_sections")]
    pub home_sections: Vec<HomeSection>,
    /// Which layout migration `home_sections` has been through (0 = legacy).
    #[serde(default)]
    pub home_sections_version: u32,
    #[serde(default)]
    pub recently_played: Vec<String>,
    #[serde(default)]
    pub recently_played_server: Vec<String>,
    #[serde(default)]
    pub listen_now_style: ListenNowStyle,
    #[serde(default)]
    pub artist_photo_source: ArtistPhotoSource,
    #[serde(default)]
    pub auto_fetch_covers: bool,
    #[serde(default)]
    pub cover_fetch_strategy: FetchStrategy,
    #[serde(default = "default_radio_registries")]
    pub radio_registries: Vec<RegistryEntry>,
    #[serde(default)]
    pub prefer_local_lyrics: bool,
    /// Set once the first-run welcome has been shown, so it never reappears.
    #[serde(default)]
    pub onboarded: bool,
    // port/audio
    /// Show a "Quality" (bit depth / sample rate) column in track lists.
    /// Desktop only; never rendered on Android.
    #[serde(default)]
    pub show_quality_column: bool,
    /// Show format / bit depth / sample rate (bitrate for lossy) in the
    /// player bar and Now Playing.
    #[serde(default)]
    pub show_audio_quality: bool,
    /// ReplayGain / volume normalization. Applied separately from the user volume.
    #[serde(default)]
    pub replay_gain: ReplayGainSettings,
    // port/sidebar
    /// Optional playlist list under the sidebar navigation.
    #[serde(default)]
    pub show_sidebar_playlists: bool,
    /// Show cover art in that list; playlists without art keep the icon.
    #[serde(default)]
    pub sidebar_playlist_covers: bool,

    // port/lyrics
    /// Global lyrics timing offset in ms. Positive shows lyrics later, negative earlier.
    #[serde(default)]
    pub lyrics_offset_ms: i32,
    /// Extra per-track offsets in ms, keyed by `lyrics_track_key`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub lyrics_track_offsets: HashMap<String, i32>,
    /// Keep looking for word-timed lyrics (extra network requests) even when line-timed ones exist.
    #[serde(default)]
    pub prefer_word_synced_lyrics: bool,
    /// Show a Latin reading under lyric lines written in other scripts.
    #[serde(default)]
    pub romanize_lyrics: bool,
    /// YouTube Music: when a clean and an explicit version of the same song or
    /// album exist, pick the explicit one. `false` prefers the clean version.
    #[serde(default = "default_prefer_explicit")]
    pub prefer_explicit: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct MusicServer {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub service: MusicService,
    pub access_token: Option<String>,
    pub user_id: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    /// For `MusicService::YtMusic` only: which Chromium-family browser
    /// the cookies were extracted from. Lets boot-time refresh hit the
    /// right browser directly instead of falling through every
    /// candidate.
    #[serde(default)]
    pub yt_browser: Option<Browser>,
    /// For `MusicService::YtMusic` only: anonymous mode — no sign-in,
    /// no cookies. Browse + play public surfaces work; Liked / Library
    /// Playlists / follow / like are disabled. Set when the user picks
    /// "Continue without signing in".
    #[serde(default)]
    pub yt_anonymous: bool,
    /// For `MusicService::YtMusic` only: the session came from manually
    /// pasted cookies (or a Firefox import) rather than the isolated
    /// browser sign-in. On session loss, re-auth means pasting fresh
    /// cookies — never launching a browser. This is the only signed-in
    /// path on Windows.
    #[serde(default)]
    pub yt_manual: bool,
}

/// Debug output for a credential: never the value, only whether one is set.
struct Redacted(bool);

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 { "<redacted>" } else { "<empty>" })
    }
}

// Manual Debug impls: these types carry tokens, passwords and API secrets that must not end
// up in logs. Serde output is unaffected.
impl std::fmt::Debug for MusicServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MusicServer")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("service", &self.service)
            .field("access_token", &Redacted(self.access_token.is_some()))
            .field("user_id", &self.user_id)
            .field("id", &self.id)
            .field("yt_browser", &self.yt_browser)
            .field("yt_anonymous", &self.yt_anonymous)
            .field("yt_manual", &self.yt_manual)
            .finish()
    }
}

impl std::fmt::Debug for SavedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedServer")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("url", &self.url)
            .field("service", &self.service)
            .field("yt_browser", &self.yt_browser)
            .field("yt_anonymous", &self.yt_anonymous)
            .field("yt_manual", &self.yt_manual)
            .field("yt_saved_cookies", &Redacted(self.yt_saved_cookies.is_some()))
            .finish()
    }
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secret = |s: &str| Redacted(!s.is_empty());
        f.debug_struct("AppConfig")
            .field("server", &self.server)
            .field("servers", &self.servers)
            .field("active_source", &self.active_source)
            .field("source_explicitly_set", &self.source_explicitly_set)
            .field("music_directory", &self.music_directory)
            .field("theme", &self.theme)
            .field("device_id", &self.device_id)
            .field("discord_presence", &self.discord_presence)
            .field("discord_presence_paused", &self.discord_presence_paused)
            .field("skip_non_music", &self.skip_non_music)
            .field("sort_order", &self.sort_order)
            .field("artist_view_order", &self.artist_view_order)
            .field("listen_counts_len", &self.listen_counts.len())
            .field("play_history_len", &self.play_history.len())
            .field("smart_playlists_len", &self.smart_playlists.len())
            .field("audio_analysis", &self.audio_analysis)
            .field("relay_url", &self.relay_url)
            .field("relay_token", &secret(&self.relay_token))
            .field("musicbrainz_token", &secret(&self.musicbrainz_token))
            .field("lastfm_api_key", &secret(&self.lastfm_api_key))
            .field("lastfm_api_secret", &secret(&self.lastfm_api_secret))
            .field("lastfm_session_key", &secret(&self.lastfm_session_key))
            .field("search_source", &self.search_source)
            .field("yt_auto_refresh", &self.yt_auto_refresh)
            .field(
                "yt_oauth_refresh_token",
                &secret(&self.yt_oauth_refresh_token),
            )
            .field("yt_oauth_client_id", &self.yt_oauth_client_id)
            .field(
                "yt_oauth_client_secret",
                &secret(&self.yt_oauth_client_secret),
            )
            .field("language", &self.language)
            .field("reduce_animations", &self.reduce_animations)
            .field("auto_check_updates", &self.auto_check_updates)
            .field("autoradio", &self.autoradio)
            .field("show_source_toggle", &self.show_source_toggle)
            .field("sidebar_order", &self.sidebar_order)
            .field("volume", &self.volume)
            .field("volume_scroll_step", &self.volume_scroll_step)
            .field("crossfade_seconds", &self.crossfade_seconds)
            .field("gapless", &self.gapless)
            .field("custom_themes", &self.custom_themes)
            .field("back_behavior", &self.back_behavior)
            .field("channel_mode", &self.channel_mode)
            .field("equalizer", &self.equalizer)
            .field("ytdlp_output_dir", &self.ytdlp_output_dir)
            .field("ytdlp_options", &self.ytdlp_options)
            .field("ytdlp_history_len", &self.ytdlp_history.len())
            .field("titlebar_mode", &self.titlebar_mode)
            .field("window_width", &self.window_width)
            .field("window_height", &self.window_height)
            .field("window_maximized", &self.window_maximized)
            .field("close_to_tray", &self.close_to_tray)
            .field("hardware_acceleration", &self.hardware_acceleration)
            .field("mini_player_on_top", &self.mini_player_on_top)
            .field("offline_quality", &self.offline_quality)
            .field("offline_tracks_len", &self.offline_tracks.len())
            .field("download_directory", &self.download_directory)
            .field("player_bar_position", &self.player_bar_position)
            .field("ui_style", &self.ui_style)
            .field("hero_height", &self.hero_height)
            .field("home_sections", &self.home_sections)
            .field("home_sections_version", &self.home_sections_version)
            .field("recently_played_len", &self.recently_played.len())
            .field(
                "recently_played_server_len",
                &self.recently_played_server.len(),
            )
            .field("listen_now_style", &self.listen_now_style)
            .field("artist_photo_source", &self.artist_photo_source)
            .field("auto_fetch_covers", &self.auto_fetch_covers)
            .field("cover_fetch_strategy", &self.cover_fetch_strategy)
            .field("radio_registries", &self.radio_registries)
            .field("prefer_local_lyrics", &self.prefer_local_lyrics)
            .field("onboarded", &self.onboarded)
            .field("show_quality_column", &self.show_quality_column)
            .field("show_audio_quality", &self.show_audio_quality)
            .field("replay_gain", &self.replay_gain)
            .field("show_sidebar_playlists", &self.show_sidebar_playlists)
            .field("sidebar_playlist_covers", &self.sidebar_playlist_covers)
            .field("lyrics_offset_ms", &self.lyrics_offset_ms)
            .field("lyrics_track_offsets_len", &self.lyrics_track_offsets.len())
            .field("prefer_word_synced_lyrics", &self.prefer_word_synced_lyrics)
            .field("romanize_lyrics", &self.romanize_lyrics)
            .field("prefer_explicit", &self.prefer_explicit)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Chrome,
    Chromium,
    Brave,
    Edge,
    Vivaldi,
}

impl Browser {
    pub const ALL: &'static [Browser] = &[
        Browser::Chrome,
        Browser::Chromium,
        Browser::Brave,
        Browser::Edge,
        Browser::Vivaldi,
    ];

    /// The stable id used in URL routes, settings UI option values,
    /// libsecret lookups, etc.
    pub fn id(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Chromium => "chromium",
            Browser::Brave => "brave",
            Browser::Edge => "edge",
            Browser::Vivaldi => "vivaldi",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Chromium => "Chromium",
            Browser::Brave => "Brave",
            Browser::Edge => "Edge",
            Browser::Vivaldi => "Vivaldi",
        }
    }

    pub fn from_id(s: &str) -> Option<Browser> {
        Browser::ALL.iter().copied().find(|b| b.id() == s)
    }
}

impl std::fmt::Display for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

pub type JellyfinServer = MusicServer;

impl MusicServer {
    pub fn new(name: String, url: String) -> Self {
        Self::new_with_service(name, url, MusicService::Jellyfin)
    }

    pub fn new_with_service(name: String, url: String, service: MusicService) -> Self {
        Self {
            name,
            // trim once here so every consumer gets a clean url to prevent broken links
            url: url.trim_end_matches('/').to_string(),
            service,
            access_token: None,
            user_id: None,
            id: Some(uuid::Uuid::new_v4().to_string()),
            yt_browser: None,
            yt_anonymous: false,
            yt_manual: false,
        }
    }

    pub fn yt_browser(&self) -> Option<Browser> {
        self.yt_browser
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedServer {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub service: MusicService,
    /// Persisted browser choice for YT Music servers — without this, a
    /// "switch to YT" click re-runs the sign-in flow against whatever
    /// the popup's default browser was (Chrome) instead of the one the
    /// user actually has installed.
    #[serde(default)]
    pub yt_browser: Option<Browser>,
    /// Persisted anonymous-mode flag — when true a "switch to YT"
    /// click skips the sign-in launch entirely and runs anonymously.
    #[serde(default)]
    pub yt_anonymous: bool,
    /// Manual-cookie auth marker (see [`MusicServer::yt_manual`]).
    #[serde(default)]
    pub yt_manual: bool,
    /// Last known cookie header for manual-auth servers, so switching
    /// back to this server restores the session without re-pasting.
    /// Same plaintext-in-config posture as the active server's
    /// `access_token`.
    #[serde(default)]
    pub yt_saved_cookies: Option<String>,
}

impl SavedServer {
    pub fn new(name: String, url: String, service: MusicService) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            url: url.trim_end_matches('/').to_string(),
            service,
            yt_browser: None,
            yt_anonymous: false,
            yt_manual: false,
            yt_saved_cookies: None,
        }
    }

    pub fn matches(&self, server: &MusicServer) -> bool {
        if let Some(sid) = server.id.as_ref()
            && sid == &self.id
        {
            return true;
        }
        self.url == server.url && self.service == server.service
    }
}

fn default_theme() -> String {
    "default".to_string()
}

fn default_device_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn default_discord_presence() -> Option<bool> {
    Some(true)
}

fn default_discord_presence_paused() -> Option<bool> {
    Some(true)
}

fn default_sort_order() -> SortOrder {
    SortOrder::Title
}

fn default_artist_view_order() -> ArtistViewOrder {
    ArtistViewOrder::Tracks
}

fn default_show_source_toggle() -> bool {
    true
}

fn default_auto_check_updates() -> bool {
    true
}

fn default_prefer_explicit() -> bool {
    true
}

pub fn default_sidebar_order() -> Vec<String> {
    vec![
        "home".to_string(),
        "search".to_string(),
        "library".to_string(),
        "albums".to_string(),
        "artists".to_string(),
        "playlists".to_string(),
        "favorites".to_string(),
        "radio".to_string(),
        "activity".to_string(),
        "ytdlp".to_string(),
    ]
}

fn default_volume() -> f32 {
    1.0
}

fn default_volume_scroll_step() -> f32 {
    0.05
}

fn default_crossfade_seconds() -> u8 {
    0
}

fn default_gapless() -> bool {
    true
}

fn default_language() -> String {
    "en".to_string()
}

fn deserialize_music_directories<'de, D>(deserializer: D) -> Result<Vec<PathBuf>, D::Error>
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

impl Default for AppConfig {
    fn default() -> Self {
        let music_directory = directories::UserDirs::new()
            .and_then(|u| u.audio_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("./assets"));
        Self {
            server: None,
            servers: Vec::new(),
            active_source: MusicSource::Local,
            source_explicitly_set: false,
            music_directory: vec![music_directory],
            theme: default_theme(),
            device_id: default_device_id(),
            discord_presence: Some(true),
            discord_presence_paused: Some(true),
            skip_non_music: Some(true),
            sort_order: default_sort_order(),
            artist_view_order: default_artist_view_order(),
            listen_counts: HashMap::new(),
            play_history: HashMap::new(),
            smart_playlists: Vec::new(),
            spoken: spoken::SpokenSettings::default(),
            audio_analysis: false,
            relay_url: String::new(),
            relay_token: String::new(),
            musicbrainz_token: String::new(),
            lastfm_api_key: String::new(),
            lastfm_api_secret: String::new(),
            lastfm_session_key: String::new(),
            search_source: SearchSource::Local,
            yt_auto_refresh: false,
            yt_oauth_refresh_token: String::new(),
            yt_oauth_client_id: String::new(),
            yt_oauth_client_secret: String::new(),
            language: default_language(),
            reduce_animations: false,
            auto_check_updates: default_auto_check_updates(),
            autoradio: true,
            show_source_toggle: default_show_source_toggle(),
            sidebar_order: default_sidebar_order(),
            volume: default_volume(),
            volume_scroll_step: default_volume_scroll_step(),
            crossfade_seconds: default_crossfade_seconds(),
            gapless: default_gapless(),
            custom_themes: HashMap::new(),
            back_behavior: BackBehavior::RewindThenPrev,
            channel_mode: ChannelMode::Stereo,
            equalizer: EqualizerSettings::default(),
            ytdlp_output_dir: String::new(),
            ytdlp_options: YtdlpOptions::default(),
            ytdlp_history: Vec::new(),
            titlebar_mode: TitlebarMode::Custom,
            window_width: None,
            window_height: None,
            window_maximized: false,
            close_to_tray: false,
            mini_player_on_top: true,
            hardware_acceleration: true,
            offline_quality: OfflineQuality::default(),
            offline_tracks: HashMap::new(),
            download_directory: None,
            player_bar_position: PlayerBarPosition::Bottom,
            ui_style: UiStyle::Normal,
            hero_height: default_hero_height(),
            home_sections: default_home_sections(),
            home_sections_version: HOME_SECTIONS_VERSION,
            recently_played: Vec::new(),
            recently_played_server: Vec::new(),
            listen_now_style: ListenNowStyle::default(),
            artist_photo_source: ArtistPhotoSource::AlbumCover,
            auto_fetch_covers: false,
            cover_fetch_strategy: FetchStrategy::default(),
            radio_registries: default_radio_registries(),
            prefer_local_lyrics: false,
            onboarded: false,
            // port/audio
            show_quality_column: false,
            show_audio_quality: false,
            replay_gain: ReplayGainSettings::default(),
            // port/sidebar
            show_sidebar_playlists: false,
            sidebar_playlist_covers: false,
            // port/lyrics
            lyrics_offset_ms: 0,
            lyrics_track_offsets: HashMap::new(),
            prefer_word_synced_lyrics: false,
            romanize_lyrics: false,
            prefer_explicit: true,
        }
    }
}

impl AppConfig {
    /// The browsable downloads folder. Resolution order:
    /// 1. `download_directory` when the user explicitly set one;
    /// 2. else `<your first music library folder>/Kopuz` so downloads land
    ///    inside the music folder configured in Settings;
    /// 3. else `<Music>/Kopuz` (system music dir), then `./downloads`.
    /// Does NOT create the directory — callers that write into it should.
    pub fn resolved_download_dir(&self) -> PathBuf {
        if let Some(dir) = &self.download_directory {
            return dir.clone();
        }
        if let Some(music) = self
            .music_directory
            .iter()
            .find(|p| !p.as_os_str().is_empty())
        {
            return music.join("Kopuz");
        }
        directories::UserDirs::new()
            .and_then(|u| u.audio_dir().map(|p| p.to_path_buf()))
            .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Music")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Kopuz")
    }

    pub fn migrate_home_sections(&mut self) {
        let allowed: std::collections::HashSet<&&str> = HOME_SECTION_KEYS.iter().collect();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let existing = std::mem::take(&mut self.home_sections);
        for s in existing {
            if allowed.contains(&s.key.as_str()) && seen.insert(s.key.clone()) {
                self.home_sections.push(s);
            }
        }
        // One-time: only a list still in the old default order is reordered;
        // customised orders are left alone. Checked before `for_you` is added.
        let reorder = self.home_sections_version < HOME_SECTIONS_VERSION
            && self
                .home_sections
                .iter()
                .map(|s| s.key.as_str())
                .filter(|k| *k != "for_you")
                .eq(LEGACY_HOME_SECTION_KEYS.iter().copied());
        // Decided before the loop: a missing hero is appended to the end by it,
        // which must not drag the personal row down there as well (an empty list
        // is simply rebuilt in the default order).
        let had_hero = seen.contains("hero") || self.home_sections.is_empty();
        for key in HOME_SECTION_KEYS {
            if seen.contains(*key) {
                continue;
            }
            let section = HomeSection {
                key: (*key).to_string(),
                enabled: true,
            };
            if *key == "for_you" {
                // Personal row belongs right below the hero.
                let at = if had_hero {
                    self.home_sections
                        .iter()
                        .position(|s| s.key == "hero")
                        .map_or(0, |i| i + 1)
                } else {
                    0
                };
                self.home_sections.insert(at, section);
            } else {
                self.home_sections.push(section);
            }
        }
        if reorder {
            // Generic rows sink to the bottom; relative order and enabled
            // flags are kept.
            let (generic, mut rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.home_sections)
                .into_iter()
                .partition(|s| GENERIC_HOME_SECTIONS.contains(&s.key.as_str()));
            rest.extend(generic);
            self.home_sections = rest;
        }
        self.home_sections_version = self.home_sections_version.max(HOME_SECTIONS_VERSION);
    }

    pub fn migrate_servers(&mut self) {
        if let Some(server) = self.server.as_mut()
            && server.id.is_none()
        {
            server.id = Some(uuid::Uuid::new_v4().to_string());
        }
        if let Some(server) = self.server.clone() {
            let already = self.servers.iter().any(|s| s.matches(&server));
            if !already {
                let id = server
                    .id
                    .clone()
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                self.servers.push(SavedServer {
                    id,
                    name: server.name.clone(),
                    url: server.url.clone(),
                    service: server.service,
                    yt_browser: server.yt_browser,
                    yt_anonymous: server.yt_anonymous,
                    yt_manual: server.yt_manual,
                    yt_saved_cookies: server
                        .yt_manual
                        .then(|| server.access_token.clone())
                        .flatten(),
                });
            }
        }
    }

    pub fn add_saved_server(&mut self, entry: SavedServer) {
        if !self.servers.iter().any(|s| s.id == entry.id) {
            self.servers.push(entry);
        }
    }

    pub fn remove_saved_server(&mut self, id: &str) {
        self.servers.retain(|s| s.id != id);
        if let Some(active) = &self.server
            && active.id.as_deref() == Some(id)
        {
            self.server = None;
        }
    }

    pub fn find_saved_server(&self, id: &str) -> Option<&SavedServer> {
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn migrate_sidebar_order(&mut self) {
        let all_keys = default_sidebar_order();
        for key in &all_keys {
            if !self.sidebar_order.iter().any(|k| k == key) {
                self.sidebar_order.push(key.to_string());
            }
        }
        self.sidebar_order.retain(|k| all_keys.contains(k));
    }

    pub fn migrate_registry_paths(&mut self) {
        // Ensure the default registry entry is always present
        if !self.radio_registries.iter().any(|r| r.is_default) {
            self.radio_registries.insert(
                0,
                RegistryEntry {
                    url: DEFAULT_REGISTRY_URL.to_string(),
                    enabled: true,
                    is_default: true,
                },
            );
        }
    }

    pub fn push_recent(&mut self, id: String, server: bool) {
        let list = if server {
            &mut self.recently_played_server
        } else {
            &mut self.recently_played
        };
        list.retain(|x| x != &id);
        list.insert(0, id);
        let limit = default_recently_played_limit();
        if list.len() > limit {
            list.truncate(limit);
        }
    }
}

impl Default for MusicServer {
    fn default() -> Self {
        Self {
            name: String::new(),
            url: String::new(),
            service: MusicService::Jellyfin,
            access_token: None,
            user_id: None,
            id: None,
            yt_browser: None,
            yt_anonymous: false,
            yt_manual: false,
        }
    }
}

impl AppConfig {
    pub fn active_service(&self) -> Option<MusicService> {
        if self.active_source.is_server() {
            self.server.as_ref().map(|server| server.service)
        } else {
            None
        }
    }

    pub fn uses_jellyfin_server(&self) -> bool {
        self.active_service() == Some(MusicService::Jellyfin)
    }

    pub fn load(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }
        match fs::read_to_string(path) {
            Ok(data) => match serde_json::from_str::<Self>(&data) {
                Ok(mut config) => {
                    config.migrate_home_sections();
                    config.migrate_sidebar_order();
                    config.migrate_registry_paths();
                    config.migrate_servers();
                    config.sanitize_lyrics_offsets();
                    config.sanitize_ranges();
                    config
                }
                Err(e) => {
                    eprintln!("Failed to parse config at {:?}: {}", path, e);
                    let bak = atomic::sibling_with_suffix(path, ".bak");
                    match fs::copy(path, &bak) {
                        Ok(_) => eprintln!("Warning: broken config backed up to {:?}", bak),
                        Err(be) => eprintln!("Warning: could not back up broken config: {}", be),
                    }
                    Self::default()
                }
            },
            Err(e) => {
                eprintln!("Failed to read config at {:?}: {}", path, e);
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            eprintln!("Failed to create config directory {:?}: {}", parent, e);
            return Err(e);
        }
        let data = match serde_json::to_string_pretty(self) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("Failed to serialize config: {}", e);
                return Err(std::io::Error::other(e));
            }
        };
        if let Err(e) = atomic::write_atomic(path, data) {
            eprintln!("Failed to write config to {:?}: {}", path, e);
            return Err(e);
        }
        Ok(())
    }
}

/// Bounds of the draggable home hero (matches the resize handle in the pages crate).
const MIN_HERO_HEIGHT: u32 = 140;
const MAX_HERO_HEIGHT: u32 = 800;

/// Largest lyrics timing offset (global or per track) in either direction, in ms.
pub const LYRICS_OFFSET_LIMIT_MS: i32 = 5000;
/// Cap on stored per-track offsets so a hand-edited config cannot grow without bound.
const LYRICS_TRACK_OFFSET_CAP: usize = 2000;

/// Key for per-track lyrics offsets: the track path without a trailing `:urlhex_...` part,
/// which changes between plays of the same stream.
pub fn lyrics_track_key(path: &str) -> String {
    match path.find(":urlhex_") {
        Some(pos) => path[..pos].to_string(),
        None => path.to_string(),
    }
}

impl AppConfig {
    /// Total lyrics offset for a track in ms: global plus per-track, clamped.
    pub fn lyrics_offset_for(&self, track_key: &str) -> i32 {
        let track = self
            .lyrics_track_offsets
            .get(track_key)
            .copied()
            .unwrap_or(0);
        self.lyrics_offset_ms
            .saturating_add(track)
            .clamp(-LYRICS_OFFSET_LIMIT_MS, LYRICS_OFFSET_LIMIT_MS)
    }

    /// Sets the per-track part of the offset (clamped); 0 removes the entry.
    pub fn set_track_lyrics_offset(&mut self, track_key: &str, ms: i32) {
        let ms = ms.clamp(-LYRICS_OFFSET_LIMIT_MS, LYRICS_OFFSET_LIMIT_MS);
        if ms == 0 {
            self.lyrics_track_offsets.remove(track_key);
        } else if self.lyrics_track_offsets.contains_key(track_key)
            || self.lyrics_track_offsets.len() < LYRICS_TRACK_OFFSET_CAP
        {
            self.lyrics_track_offsets.insert(track_key.to_string(), ms);
        }
    }

    /// config.json is user-editable: keep numeric settings inside the ranges the UI allows
    /// (non-finite values fall back to the default).
    fn sanitize_ranges(&mut self) {
        self.volume = if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.0)
        } else {
            default_volume()
        };
        self.volume_scroll_step = if self.volume_scroll_step.is_finite() {
            self.volume_scroll_step.clamp(0.01, 0.5)
        } else {
            default_volume_scroll_step()
        };
        self.hero_height = self.hero_height.clamp(MIN_HERO_HEIGHT, MAX_HERO_HEIGHT);
    }

    /// config.json is user-editable: clamp offsets, drop zero entries, bound the map size.
    fn sanitize_lyrics_offsets(&mut self) {
        self.lyrics_offset_ms = self
            .lyrics_offset_ms
            .clamp(-LYRICS_OFFSET_LIMIT_MS, LYRICS_OFFSET_LIMIT_MS);
        self.lyrics_track_offsets.retain(|_, ms| *ms != 0);
        for ms in self.lyrics_track_offsets.values_mut() {
            *ms = (*ms).clamp(-LYRICS_OFFSET_LIMIT_MS, LYRICS_OFFSET_LIMIT_MS);
        }
        while self.lyrics_track_offsets.len() > LYRICS_TRACK_OFFSET_CAP {
            let Some(key) = self.lyrics_track_offsets.keys().next().cloned() else {
                break;
            };
            self.lyrics_track_offsets.remove(&key);
        }
    }
}

#[cfg(test)]
mod lyrics_offset_tests {
    use super::*;

    #[test]
    fn offset_sums_global_and_track_and_clamps() {
        let mut c = AppConfig::default();
        c.lyrics_offset_ms = 300;
        c.set_track_lyrics_offset("a", -100);
        assert_eq!(c.lyrics_offset_for("a"), 200);
        assert_eq!(c.lyrics_offset_for("other"), 300);
        c.lyrics_offset_ms = LYRICS_OFFSET_LIMIT_MS;
        c.set_track_lyrics_offset("a", LYRICS_OFFSET_LIMIT_MS);
        assert_eq!(c.lyrics_offset_for("a"), LYRICS_OFFSET_LIMIT_MS);
    }

    #[test]
    fn zero_removes_entry_and_setter_clamps() {
        let mut c = AppConfig::default();
        c.set_track_lyrics_offset("a", 99_999);
        assert_eq!(c.lyrics_track_offsets["a"], LYRICS_OFFSET_LIMIT_MS);
        c.set_track_lyrics_offset("a", 0);
        assert!(c.lyrics_track_offsets.is_empty());
    }

    #[test]
    fn sanitize_clamps_drops_zero_and_caps() {
        let mut c = AppConfig::default();
        c.lyrics_offset_ms = i32::MAX;
        c.lyrics_track_offsets.insert("zero".into(), 0);
        c.lyrics_track_offsets.insert("big".into(), -3_000_000);
        for i in 0..(LYRICS_TRACK_OFFSET_CAP + 50) {
            c.lyrics_track_offsets.insert(format!("k{i}"), 10);
        }
        c.sanitize_lyrics_offsets();
        assert_eq!(c.lyrics_offset_ms, LYRICS_OFFSET_LIMIT_MS);
        assert!(!c.lyrics_track_offsets.contains_key("zero"));
        assert!(c.lyrics_track_offsets.len() <= LYRICS_TRACK_OFFSET_CAP);
        if let Some(v) = c.lyrics_track_offsets.get("big") {
            assert_eq!(*v, -LYRICS_OFFSET_LIMIT_MS);
        }
    }

    #[test]
    fn sanitize_ranges_clamps_volume_and_hero() {
        let mut c = AppConfig::default();
        c.volume = 7.5;
        c.volume_scroll_step = f32::NAN;
        c.hero_height = 5;
        c.sanitize_ranges();
        assert_eq!(c.volume, 1.0);
        assert_eq!(c.volume_scroll_step, 0.05);
        assert_eq!(c.hero_height, MIN_HERO_HEIGHT);
        c.volume = -1.0;
        c.hero_height = 100_000;
        c.sanitize_ranges();
        assert_eq!(c.volume, 0.0);
        assert_eq!(c.hero_height, MAX_HERO_HEIGHT);
    }

    #[test]
    fn debug_redacts_credentials() {
        let mut c = AppConfig::default();
        c.relay_token = "super-secret-relay".into();
        c.lastfm_session_key = "sk-123".into();
        let mut s = MusicServer::new("n".into(), "http://x".into());
        s.access_token = Some("tok-abc".into());
        c.server = Some(s);
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("super-secret-relay"));
        assert!(!dbg.contains("sk-123"));
        assert!(!dbg.contains("tok-abc"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn track_key_strips_urlhex_suffix() {
        assert_eq!(lyrics_track_key("ytmusic:abc:urlhex_00ff"), "ytmusic:abc");
        assert_eq!(lyrics_track_key("/music/a.flac"), "/music/a.flac");
    }
}

#[cfg(test)]
mod eq_band_tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn upgrade_keeps_values_at_shared_frequencies() {
        let up = upgrade_legacy_bands([6.0, 4.5, 2.0, -0.5, -1.5]);
        assert!(close(up[3], 4.5)); // 250 Hz
        assert!(close(up[5], 2.0)); // 1 kHz
        assert!(close(up[7], -0.5)); // 4 kHz
        assert!(close(up[0], 6.0)); // 31 Hz: held at the 60 Hz value
        assert!(close(up[9], -1.5)); // 16 kHz: held at the 12 kHz value
        // 125 Hz lies between 60 Hz (6.0) and 250 Hz (4.5).
        assert!(up[2] < 6.0 && up[2] > 4.5);
    }

    #[test]
    fn flat_stays_flat() {
        assert_eq!(upgrade_legacy_bands([0.0; 5]), [0.0; EQ_BAND_COUNT]);
        assert_eq!(EqPreset::Flat.gains(), [0.0; EQ_BAND_COUNT]);
    }

    #[test]
    fn saved_five_band_settings_load_upgraded() {
        let json = r#"{"enabled":true,"preset":"Custom","bands":[1,2,3,4,5],"preamp_db":-1}"#;
        let eq: EqualizerSettings = serde_json::from_str(json).unwrap();
        assert!(eq.enabled);
        assert_eq!(eq.bands, upgrade_legacy_bands([1.0, 2.0, 3.0, 4.0, 5.0]));
    }

    #[test]
    fn ten_band_settings_roundtrip() {
        let mut eq = EqualizerSettings::default();
        eq.bands = std::array::from_fn(|i| i as f32 - 4.0);
        let back: EqualizerSettings =
            serde_json::from_str(&serde_json::to_string(&eq).unwrap()).unwrap();
        assert_eq!(back, eq);
    }

    #[test]
    fn odd_band_lists_fall_back_to_flat() {
        for bands in ["[1,2,3]", "[]", "\"x\""] {
            let json = format!(r#"{{"bands":{bands}}}"#);
            let eq: EqualizerSettings = serde_json::from_str(&json).unwrap();
            assert_eq!(eq.bands, [0.0; EQ_BAND_COUNT], "{bands}");
        }
    }

    #[test]
    fn missing_bands_default_flat() {
        let eq: EqualizerSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(eq.bands, [0.0; EQ_BAND_COUNT]);
    }
}

#[cfg(test)]
mod tests {
    use super::AppConfig;
    use std::path::PathBuf;

    #[test]
    fn config_deserializes_legacy_single_music_directory() {
        let json = r#"{
            "music_directory": "/music"
        }"#;

        let config: AppConfig = serde_json::from_str(json).unwrap();

        assert_eq!(config.music_directory, vec![PathBuf::from("/music")]);
    }

    #[test]
    fn config_deserializes_multiple_music_directories() {
        let json = r#"{
            "music_directory": ["/music", "/archive"]
        }"#;

        let config: AppConfig = serde_json::from_str(json).unwrap();

        assert_eq!(
            config.music_directory,
            vec![PathBuf::from("/music"), PathBuf::from("/archive")]
        );
    }

    #[test]
    fn prefer_explicit_defaults_to_true() {
        assert!(AppConfig::default().prefer_explicit);
        // Old config files without the key keep the new default.
        let config: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(config.prefer_explicit);
    }

    #[test]
    fn prefer_explicit_can_be_turned_off() {
        let config: AppConfig = serde_json::from_str(r#"{"prefer_explicit": false}"#).unwrap();
        assert!(!config.prefer_explicit);
    }

    fn keys(c: &AppConfig) -> Vec<&str> {
        c.home_sections.iter().map(|s| s.key.as_str()).collect()
    }

    fn legacy(keys: &[&str]) -> AppConfig {
        let mut c = AppConfig::default();
        c.home_sections_version = 0;
        c.home_sections = keys
            .iter()
            .map(|k| super::HomeSection {
                key: (*k).to_string(),
                enabled: true,
            })
            .collect();
        c
    }

    #[test]
    fn fresh_default_order_is_personal_first() {
        let c = AppConfig::default();
        assert_eq!(
            keys(&c),
            vec![
                "hero",
                "for_you",
                "continue_listening",
                "made_for_you",
                "top_artists",
                "new_releases",
                "listen_now"
            ]
        );
        let mut m = c.clone();
        m.migrate_home_sections();
        assert_eq!(m.home_sections, c.home_sections);
    }

    #[test]
    fn old_saved_list_gets_for_you_after_hero_and_generic_last() {
        let mut c = legacy(&[
            "hero",
            "continue_listening",
            "listen_now",
            "top_artists",
            "new_releases",
            "made_for_you",
            "recently_added",
            "playlists",
        ]);
        c.migrate_home_sections();
        assert_eq!(
            keys(&c),
            vec![
                "hero",
                "for_you",
                "continue_listening",
                "top_artists",
                "made_for_you",
                "listen_now",
                "new_releases"
            ]
        );
        assert_eq!(c.home_sections_version, super::HOME_SECTIONS_VERSION);
    }

    #[test]
    fn customised_order_is_preserved_and_for_you_inserted_once() {
        let mut c = legacy(&["hero", "listen_now", "top_artists"]);
        c.migrate_home_sections();
        let k = keys(&c);
        assert_eq!(&k[..4], &["hero", "for_you", "listen_now", "top_artists"]);
        assert_eq!(k.iter().filter(|x| **x == "for_you").count(), 1);
        assert_eq!(c.home_sections_version, super::HOME_SECTIONS_VERSION);
        let before = c.home_sections.clone();
        c.migrate_home_sections();
        assert_eq!(c.home_sections, before);
    }

    #[test]
    fn migration_is_idempotent_and_respects_later_customisation() {
        let mut c = legacy(&["hero", "listen_now", "top_artists"]);
        c.migrate_home_sections();
        // User moves listen_now to the top afterwards.
        let i = c.home_sections.iter().position(|s| s.key == "listen_now").unwrap();
        let s = c.home_sections.remove(i);
        c.home_sections.insert(0, s);
        let before = c.home_sections.clone();
        c.migrate_home_sections();
        assert_eq!(c.home_sections, before);
    }

    #[test]
    fn disabled_sections_stay_disabled() {
        let mut c = legacy(&["hero", "listen_now", "top_artists"]);
        c.home_sections[1].enabled = false;
        c.migrate_home_sections();
        let listen = c.home_sections.iter().find(|s| s.key == "listen_now").unwrap();
        assert!(!listen.enabled);
        assert!(c.home_sections.iter().any(|s| s.key == "for_you" && s.enabled));
    }

    #[test]
    fn empty_list_gets_the_default_order() {
        let mut c = legacy(&[]);
        c.migrate_home_sections();
        assert_eq!(keys(&c), super::HOME_SECTION_KEYS.to_vec());
        assert!(c.home_sections.iter().all(|s| s.enabled));
        assert_eq!(c.home_sections_version, super::HOME_SECTIONS_VERSION);
    }

    #[test]
    fn duplicate_keys_keep_the_first_entry() {
        let mut c = legacy(&["hero", "top_artists", "hero", "top_artists"]);
        c.home_sections[2].enabled = false;
        c.home_sections[1].enabled = false;
        c.migrate_home_sections();
        let k = keys(&c);
        assert_eq!(k.iter().filter(|x| **x == "hero").count(), 1);
        assert_eq!(k.iter().filter(|x| **x == "top_artists").count(), 1);
        assert!(c.home_sections.iter().find(|s| s.key == "hero").unwrap().enabled);
        assert!(!c.home_sections.iter().find(|s| s.key == "top_artists").unwrap().enabled);
    }

    #[test]
    fn unknown_keys_are_dropped() {
        let mut c = legacy(&["hero", "bogus", "playlists", ""]);
        c.migrate_home_sections();
        assert!(!keys(&c).iter().any(|k| *k == "bogus" || k.is_empty()));
        assert_eq!(c.home_sections.len(), super::HOME_SECTION_KEYS.len());
    }

    #[test]
    fn missing_hero_puts_for_you_first() {
        let mut c = legacy(&["top_artists", "listen_now"]);
        c.migrate_home_sections();
        let k = keys(&c);
        assert_eq!(&k[..2], &["for_you", "top_artists"]);
        assert_eq!(k.iter().filter(|x| **x == "for_you").count(), 1);
        assert!(k.contains(&"hero"));
    }

    #[test]
    fn saved_playlists_and_recently_added_are_dropped() {
        // Saved by 0.7.128 (v1) and 0.7.129 (v2, playlists first): both keys go,
        // the rest keeps its order and flags.
        for version in [1, 2] {
            let mut c = legacy(&[
                "playlists",
                "hero",
                "for_you",
                "top_artists",
                "recently_added",
                "continue_listening",
            ]);
            c.home_sections_version = version;
            c.home_sections[3].enabled = false;
            c.migrate_home_sections();
            let k = keys(&c);
            assert_eq!(&k[..4], &["hero", "for_you", "top_artists", "continue_listening"]);
            assert!(!k.contains(&"playlists") && !k.contains(&"recently_added"));
            assert!(!c.home_sections[2].enabled, "enabled flag survives");
            assert_eq!(c.home_sections_version, super::HOME_SECTIONS_VERSION);
        }
    }

    #[test]
    fn newer_stored_version_is_left_alone() {
        let mut c = AppConfig::default();
        c.home_sections_version = super::HOME_SECTIONS_VERSION + 5;
        let before = c.home_sections.clone();
        c.migrate_home_sections();
        assert_eq!(c.home_sections, before);
        assert_eq!(c.home_sections_version, super::HOME_SECTIONS_VERSION + 5);
        // A legacy-ordered list is not reordered either (version says it ran).
        let mut l = legacy(&[
            "hero",
            "continue_listening",
            "listen_now",
            "top_artists",
            "new_releases",
            "made_for_you",
            "recently_added",
            "playlists",
        ]);
        l.home_sections_version = super::HOME_SECTIONS_VERSION + 1;
        l.migrate_home_sections();
        assert_eq!(keys(&l)[2], "continue_listening");
        assert_eq!(keys(&l)[3], "listen_now");
    }
}

#[cfg(test)]
mod gapless_setting_tests {
    use super::*;

    #[test]
    fn gapless_is_on_by_default() {
        assert!(AppConfig::default().gapless);
    }

    #[test]
    fn config_saved_before_the_setting_existed_gets_gapless_on() {
        let c: AppConfig = serde_json::from_str("{}").expect("empty config parses");
        assert!(c.gapless);
    }

    #[test]
    fn explicit_off_survives_a_round_trip() {
        let mut c = AppConfig::default();
        c.gapless = false;
        let json = serde_json::to_string(&c).expect("serializes");
        let back: AppConfig = serde_json::from_str(&json).expect("parses");
        assert!(!back.gapless);
    }

    #[test]
    fn debug_output_lists_the_setting() {
        assert!(format!("{:?}", AppConfig::default()).contains("gapless: true"));
    }
}

#[cfg(test)]
mod window_option_tests {
    use super::AppConfig;

    #[test]
    fn tray_defaults_off_and_mini_player_defaults_on_top() {
        let c = AppConfig::default();
        assert!(!c.close_to_tray);
        assert!(c.mini_player_on_top);
    }

    #[test]
    fn old_config_without_window_options_gets_the_defaults() {
        let c: AppConfig = serde_json::from_str("{}").expect("empty object deserializes");
        assert!(!c.close_to_tray);
        assert!(c.mini_player_on_top);
        assert!(c.hardware_acceleration);
    }

    #[test]
    fn hardware_acceleration_defaults_on_and_round_trips_off() {
        assert!(AppConfig::default().hardware_acceleration);
        let c = AppConfig { hardware_acceleration: false, ..AppConfig::default() };
        let json = serde_json::to_string(&c).expect("serializes");
        let back: AppConfig = serde_json::from_str(&json).expect("deserializes");
        assert!(!back.hardware_acceleration);
    }
}
