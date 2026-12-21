//! Loading, building, caching and publishing the "For You" mixes.
//!
//! Split out of the home screen so the shelf can also trigger a forced rebuild
//! (the refresh button) through the same code path as the launch-time one.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use ::server::genres::ArtistGenres;
use ::server::mixes::{self, MixAction, MixSet};
use ::server::taste_mixes::{self, Heard};
use config::{AppConfig, MusicService, PlayRecord};
use dioxus::prelude::*;
use reader::{Library, models::Track};

/// What the mix shelf should show while it has no mixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixState {
    Idle,
    /// A fetch or build is in flight.
    Loading,
    /// Nothing to seed a mix from yet (no likes, too little history).
    NoHistory,
    /// There was history, but no mix came out of it (offline, bot gate, ...).
    Failed,
}

/// Global rather than a context: the pipeline outlives the home screen
/// (`spawn_forever`), and writing to a signal owned by a dropped scope panics.
pub static MIX_STATE: GlobalSignal<MixState> = Signal::global(|| MixState::Idle);

/// Genre families the listener plays, once enough of their artists are known to
/// tell; empty until then. The home screen hides YouTube's regional charts
/// (K-pop above all) from people who play none of it.
pub static PLAYED_FAMILIES: GlobalSignal<HashSet<&'static str>> = Signal::global(HashSet::new);

/// Artists with a known genre needed before anything is hidden on its account.
const ENOUGH_ARTISTS: usize = 8;

fn publish_families(heard: &[Heard], genres: &ArtistGenres) {
    let artists: HashSet<&str> = heard
        .iter()
        .map(|h| h.track.artist.as_str())
        .filter(|a| genres.get(a).is_some())
        .collect();
    let families = if artists.len() >= ENOUGH_ARTISTS {
        taste_mixes::known_families(heard, genres)
    } else {
        HashSet::new()
    };
    if *PLAYED_FAMILIES.peek() != families {
        *PLAYED_FAMILIES.write() = families;
    }
}

/// Only one pipeline at a time: a double tap on refresh, or a remount of the
/// home screen mid-build, must not fire a second burst of radio requests.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Releases `RUNNING` when its pipeline ends. A pipeline that started for a
/// profile that has since been left must not release the flag again: by then
/// `reset_mix_state` freed it and the new profile's pipeline may hold it.
struct RunningGuard {
    epoch: u64,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if config::services::epoch_is_current(self.epoch) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
}

/// Where the generated mixes live. Config rather than cache: they are cheap to
/// read and expensive to rebuild, so losing them to a cache clear would be a
/// visible, silent regression on next launch.
///
/// Android: `ProjectDirs` has no usable home there, so it would fall back to a
/// relative path that is neither writable nor stable, and the mixes would be
/// rebuilt on every launch. Use the app-internal files dir, like main.rs does
/// for config.json.
pub fn mixes_dir() -> std::path::PathBuf {
    #[cfg(target_os = "android")]
    {
        if let Some(files) = player::systemint::get_files_dir() {
            let dir = std::path::PathBuf::from(files).join("config");
            let _ = std::fs::create_dir_all(&dir);
            return dir;
        }
    }
    config::app_dirs()
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("./config"))
}

static MIXES_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn mixes_path_slot() -> &'static Mutex<Option<PathBuf>> {
    MIXES_PATH.get_or_init(|| Mutex::new(None))
}

/// Per-profile mixes file. Until set, the shared config dir is used.
pub fn set_mixes_path(path: PathBuf) {
    *mixes_path_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

pub fn mixes_path() -> std::path::PathBuf {
    mixes_path_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| mixes_dir().join("mixes.json"))
}

/// Looked-up artist genres, beside the mixes: which artists are in there says
/// what a profile listens to, so it is stored per profile like the mixes.
pub fn genres_path() -> std::path::PathBuf {
    mixes_path().with_file_name("artist_genres.json")
}

/// Forget the in-memory mix state (profile switch). Also frees the "one
/// pipeline at a time" flag: a build still running for the old profile is
/// stale (it checks the profile epoch before every write) and must not keep
/// the new profile's home screen from building its own.
pub fn reset_mix_state() {
    RUNNING.store(false, Ordering::SeqCst);
    *MIX_STATE.write() = MixState::Idle;
    PLAYED_FAMILIES.write().clear();
}

/// Record a mix set on disk, whoever built it.
///
/// Written through a temporary file and renamed: a plain `write` truncates the
/// file first, so a crash or full disk mid-write would leave neither the old
/// mixes nor the new ones. The rename is atomic on every platform this ships
/// to; the worst a crash can do is leave a stray `.tmp`.
fn write_mixes(text: &str) {
    let path = mixes_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, text) {
        tracing::warn!("could not record the mixes: {e}");
        return;
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        tracing::warn!("could not replace the mixes file: {e}");
        let _ = std::fs::remove_file(&tmp);
    }
}

fn save(set: &MixSet) {
    if let Ok(text) = serde_json::to_string(set) {
        write_mixes(&text);
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A YouTube video id is 11 URL-safe characters. Favorites are one list for
/// every service, so a Jellyfin GUID left over from an earlier login must not
/// be spent as a radio seed.
fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Keys of everything a mix should not offer: liked and recently played.
fn exclusions(likes: &[String], recent: &[String]) -> HashSet<String> {
    let mut out: HashSet<String> = likes.iter().cloned().collect();
    for entry in recent {
        out.insert(entry.clone());
        if let Some(id) = entry.split(':').nth(1) {
            out.insert(id.to_string());
        }
    }
    out
}

/// Play counts per YouTube video id. Keys look like `ytmusic:<id>:urlhex_...`.
fn yt_plays(conf: &AppConfig) -> Vec<(String, u64)> {
    conf.listen_counts
        .iter()
        .filter_map(|(k, &n)| {
            let mut parts = k.split(':');
            (parts.next()? == "ytmusic").then(|| parts.next().map(|id| (id.to_string(), n)))?
        })
        .collect()
}

/// The video id inside a history key (`ytmusic:<id>:urlhex_...`).
fn yt_id(key: &str) -> Option<&str> {
    let mut parts = key.split(':');
    (parts.next()? == "ytmusic").then(|| parts.next())?
}

/// Everything played or liked on YouTube Music, with how much it counts.
///
/// The play history carries artist and title, so a song counts even when it
/// was never added to the library. Likes come from the library.
fn heard_songs(
    history: &HashMap<String, PlayRecord>,
    library: &[Track],
    likes: &[String],
    now: u64,
) -> Vec<Heard> {
    let liked: HashSet<&str> = likes.iter().map(String::as_str).collect();
    let mut by_id: HashMap<&str, (Track, u64, u64)> = HashMap::new();
    for (key, record) in history {
        let Some(id) = yt_id(key) else { continue };
        if record.artist.trim().is_empty() || record.title.trim().is_empty() {
            continue;
        }
        let entry = by_id.entry(id).or_insert_with(|| {
            let mut track = mixes::track_from(id, &record.artist, &record.title, "");
            // The key is a full path, artwork included.
            track.path = PathBuf::from(key);
            (track, 0, 0)
        });
        entry.1 += record.plays;
        entry.2 = entry.2.max(record.last_played);
    }
    let paths: Vec<(String, &Track)> = library
        .iter()
        .map(|t| (t.path.to_string_lossy().into_owned(), t))
        .collect();
    for (path, track) in &paths {
        let Some(id) = yt_id(path) else { continue };
        if let Some(entry) = by_id.get_mut(id) {
            // The library knows more about a song: its album, its length.
            entry.0 = (*track).clone();
        } else if liked.contains(id) {
            by_id.insert(id, ((*track).clone(), 0, 0));
        }
    }
    let mut out: Vec<Heard> = by_id
        .into_iter()
        .filter(|(_, (t, ..))| reader::candidates::reject(&t.title).is_none())
        .map(|(id, (track, plays, last))| Heard {
            weight: taste_mixes::heard_weight(plays, last, liked.contains(id), now),
            track,
        })
        .collect();
    // Hash order would make ties, and with them the shelf, differ per launch.
    out.sort_by(|a, b| a.track.path.cmp(&b.track.path));
    out
}

/// Load the mixes from disk, run the load/decide/fetch/build/publish sequence.
///
/// `likes` are the liked video ids; `force` rebuilds now, ignoring the
/// 24-hour cache and the relay (a manual refresh must change the shelf).
pub fn start(
    mut mixes: Signal<MixSet>,
    config: Signal<AppConfig>,
    library: Signal<Library>,
    likes: Vec<String>,
    force: bool,
) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let epoch = config::services::current_epoch();
    let guard = RunningGuard { epoch };

    let conf = config.peek();
    let source = conf
        .server
        .as_ref()
        .map(|s| format!("{}|{}", s.url, s.user_id.clone().unwrap_or_default()))
        .unwrap_or_default();

    if !force && let Ok(text) = std::fs::read_to_string(mixes_path())
        && let Ok(set) = serde_json::from_str::<MixSet>(&text)
        // Another account's mixes are worse than none. Sets from before this
        // field existed carry no source and are kept.
        && (set.source.is_empty() || set.source == source)
    {
        mixes.set(set);
    }
    let now = now_secs();
    // What the shelf must agree with: the version of the vectors on disk, or 0
    // when nothing has been analysed. A set built from different vectors is out
    // of date however recently it was made.
    let vectors_version =
        reader::vectors::VectorStore::load(&mixes_dir().join("style_vectors.bin"), 400)
            .map(|s| {
                if s.is_empty() {
                    0
                } else {
                    reader::vectors::FEATURE_VERSION
                }
            })
            .unwrap_or(0);
    // Normalised here, at the point of use, so an address typed without a
    // scheme still parses even if the settings Test button was never pressed.
    let relay = relay::RelayConfig {
        url: relay::normalise_url(&conf.relay_url),
        token: conf.relay_token.clone(),
    };
    let is_yt = conf
        .server
        .as_ref()
        .map(|s| s.service == MusicService::YtMusic)
        .unwrap_or(false);
    // Seeds: top plays plus a daily draw of likes. The day number varies the
    // draw across days but keeps one day's shelf stable. Someone who presses
    // refresh wants to see something else, so that draws anew.
    let seed = if force { now } else { now / 86_400 };
    let likes: Vec<String> = if is_yt {
        likes.into_iter().filter(|id| is_video_id(id)).collect()
    } else {
        Vec::new()
    };
    let anchors: Vec<String> = if is_yt {
        let mut anchors = mixes::pick_anchors(&yt_plays(&conf), &likes, seed);
        anchors.truncate(DIRECTION_ANCHORS);
        anchors
    } else {
        Vec::new()
    };
    let heard = if is_yt {
        heard_songs(
            &conf.play_history,
            &library.peek().jellyfin_tracks,
            &likes,
            now,
        )
    } else {
        Vec::new()
    };
    publish_families(&heard, &ArtistGenres::load(&genres_path()));
    let exclude = exclusions(&likes, &conf.recently_played_server);
    let cookies = conf
        .server
        .as_ref()
        .and_then(|s| s.access_token.clone())
        .unwrap_or_default();
    drop(conf);

    if is_yt && anchors.is_empty() && mixes.peek().mixes.is_empty() {
        *MIX_STATE.write() = MixState::NoHistory;
    }

    // `spawn_forever`, not `spawn`: building takes several paced requests, and
    // a scope-bound task is cancelled the moment the listener leaves the home
    // screen, which would start it again from scratch on the way back.
    dioxus::core::spawn_forever(async move {
        let _guard = guard;
        run(
            epoch,
            mixes,
            relay,
            vectors_version,
            taste_mixes::Input {
                heard,
                anchors,
                measured: None,
                exclude,
                cookies,
                now,
                seed,
            },
            source,
            force,
        )
        .await;
    });
}

/// Anchors for the artist directions. Each costs a radio request, and the genre
/// mixes need up to sixteen more.
const DIRECTION_ANCHORS: usize = 6;

async fn run(
    epoch: u64,
    mut mixes: Signal<MixSet>,
    relay: relay::RelayConfig,
    vectors_version: u8,
    mut input: taste_mixes::Input,
    source: String,
    force: bool,
) {
    let now = input.now;
    let has_anchors = !input.anchors.is_empty();
    // The branching lives in `mixes::decide`, where it can be tested. A device
    // with no vectors reads, a device with vectors authors. A forced refresh
    // skips it: it has to build, not ask the relay for the set it already has.
    // The pipeline spans several awaits. If the active profile changes meanwhile,
    // everything it still holds (mix file path, signal, relay answers) belongs
    // to the profile that was left: it must not record or show any of it.
    let stale = move || !config::services::epoch_is_current(epoch);
    let mut action = if force {
        MixAction::Build
    } else {
        mixes::decide(&mixes.peek(), now, vectors_version, relay.is_configured())
    };

    if let MixAction::Fetch { have } = action {
        if mixes.peek().mixes.is_empty() {
            *MIX_STATE.write() = MixState::Loading;
        }
        let fetched = relay::client::get(&relay, relay::KEY_MIXES, have).await;
        if stale() {
            return;
        }
        let delivered = match fetched {
            // Already current, and that answer cost a few hundred bytes.
            Ok(relay::Fetched::Unchanged) => true,
            Ok(relay::Fetched::Value(stored)) => {
                match serde_json::from_slice::<MixSet>(&stored.bytes) {
                    Ok(mut set) => {
                        set.relay_version = stored.version;
                        // The desktop's source tag belongs to the desktop; this
                        // device's own is what its launch-time check compares.
                        set.source = source.clone();
                        save(&set);
                        mixes.set(set);
                        true
                    }
                    Err(e) => {
                        tracing::warn!("relay: not a mix set: {e}");
                        false
                    }
                }
            }
            Ok(relay::Fetched::Missing) => false,
            Err(e) => {
                tracing::warn!("relay: {e}");
                false
            }
        };
        if delivered {
            *MIX_STATE.write() = MixState::Idle;
            return;
        }
        // Nothing published yet, or the relay is out of reach (on a phone that
        // has just left the flat, by far the more common). Decide again with it
        // ruled out: a device already holding the desktop's measured mixes
        // keeps them; only a device with nothing to show falls through to
        // building.
        action = mixes::decide(&mixes.peek(), now, vectors_version, false);
    }

    if action == MixAction::Build && has_anchors {
        *MIX_STATE.write() = MixState::Loading;
        // Analysed audio when there is any: it groups tracks by what they sound
        // like and costs no requests. It supplies the directions; the daily and
        // genre mixes are built the same way with or without it.
        let vectors = mixes_dir().join("style_vectors.bin");
        let labels_path = mixes_dir().join("style_meta.json");
        input.measured = reader::vectors::VectorStore::load(&vectors, 400)
            .ok()
            .filter(|store| !store.is_empty())
            .map(|store| {
                let labels = mixes::load_labels(&labels_path);
                mixes::from_vectors(&store, &labels, now, 42).mixes
            })
            .filter(|m| !m.is_empty());

        // Read before the first await: after a profile switch this path would
        // name the other profile's file.
        let genres_file = genres_path();
        let mut artist_genres = ArtistGenres::load(&genres_file);
        let heard = input.heard.clone();
        let set_of = |list: Vec<mixes::Mix>, generated: u64| MixSet {
            mixes: list,
            generated,
            feature_version: vectors_version,
            relay_version: 0,
            source: source.clone(),
            recipe: mixes::RECIPE,
        };
        // An empty shelf is filled as soon as there is something to show. One
        // that has mixes is left alone until the new set is complete, so tiles
        // do not move about while somebody is reaching for one. A partial set
        // is not recorded, and generated 0 marks it as unfinished.
        let was_empty = mixes.peek().mixes.is_empty();
        let list = taste_mixes::build(input, &mut artist_genres, |partial, known| {
            if stale() {
                return false;
            }
            known.save(&genres_file);
            if was_empty && !partial.is_empty() {
                mixes.set(set_of(partial, 0));
            }
            true
        })
        .await;
        let Some(list) = list else { return };
        if stale() {
            return;
        }
        artist_genres.save(&genres_file);
        publish_families(&heard, &artist_genres);
        let built = set_of(list, now);
        if built.mixes.is_empty() && !mixes.peek().mixes.is_empty() {
            // A build that came back empty (offline, throttled) must not wipe a
            // working shelf. Dated so that it is tried again within the hour.
            tracing::warn!("mix build produced nothing; keeping the current mixes");
            let mut kept = mixes.peek().clone();
            kept.generated = now.saturating_sub(mixes::REFRESH_SECS - mixes::RETRY_SECS);
            kept.feature_version = vectors_version;
            kept.recipe = mixes::RECIPE;
            save(&kept);
            mixes.set(kept);
        } else {
            // Written even when empty. An unrecorded attempt is an attempt that
            // repeats on every single visit to this screen.
            save(&built);
            mixes.set(built);
        }
    }
    *MIX_STATE.write() = if mixes.peek().mixes.is_empty() && has_anchors {
        MixState::Failed
    } else if mixes.peek().mixes.is_empty() {
        MixState::NoHistory
    } else {
        MixState::Idle
    };

    // Publish, decoupled from building. `should_publish` keeps radio guesses,
    // empty sets and phones out of it, and stops an unchanged set going up
    // twice. The returned version is written back so the next launch knows this
    // set is already up there.
    if mixes::should_publish(&mixes.peek(), vectors_version, relay.is_configured()) {
        let held = mixes.peek().clone();
        if let Ok(text) = serde_json::to_string(&held) {
            let put = relay::client::put(&relay, relay::KEY_MIXES, text.as_bytes()).await;
            if stale() {
                return;
            }
            match put {
                Ok(stored) => {
                    let mut confirmed = held;
                    confirmed.relay_version = stored.version;
                    save(&confirmed);
                    mixes.set(confirmed);
                    tracing::info!("mixes published to the relay as version {}", stored.version);
                }
                Err(e) => tracing::warn!("relay: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_eleven_char_url_safe_ids_seed_a_radio() {
        assert!(is_video_id("dQw4w9WgXcQ"));
        assert!(is_video_id("a-b_c-d_e-f"));
        assert!(!is_video_id("0123456789abcdef0123456789abcdef"));
        assert!(!is_video_id(""));
        assert!(!is_video_id("has space!!"));
    }

    fn play(artist: &str, plays: u64) -> PlayRecord {
        PlayRecord {
            title: "Song".into(),
            artist: artist.into(),
            plays,
            last_played: 1_000,
        }
    }

    #[test]
    fn heard_songs_come_from_plays_and_likes_and_keep_their_artwork() {
        let history = HashMap::from([
            ("ytmusic:aaaaaaaaaaa:urlhex_61".to_string(), play("A", 4)),
            ("/music/local.flac".to_string(), play("Local", 9)),
            ("ytmusic:bbbbbbbbbbb".to_string(), play("", 9)),
        ]);
        let library = vec![
            mixes::track_from("ccccccccccc", "Liked", "Loved", ""),
            mixes::track_from("ddddddddddd", "Just There", "Saved", ""),
        ];
        let heard = heard_songs(&history, &library, &["ccccccccccc".into()], 1_000);
        let artists: Vec<&str> = heard.iter().map(|h| h.track.artist.as_str()).collect();
        assert_eq!(artists, ["A", "Liked"]);
        assert_eq!(
            heard[0].track.path,
            PathBuf::from("ytmusic:aaaaaaaaaaa:urlhex_61")
        );
        assert!(heard[0].weight > heard[1].weight);
    }

    #[test]
    fn exclusions_cover_likes_and_the_id_inside_recent_keys() {
        let ex = exclusions(
            &["liked1".into()],
            &["ytmusic:abc:xyz".into(), "plain".into()],
        );
        assert!(ex.contains("liked1"));
        assert!(ex.contains("abc"));
        assert!(ex.contains("plain"));
    }
}
