//! Background prefetch of playlist/album track lists (and the first
//! track's stream URL) for Discover/Home cards, independent of mouse
//! hover so touch screens benefit too.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use dioxus::prelude::*;
use reader::models::Track;
use server::ytmusic::YouTubeMusicClient;
use server::ytmusic::discover::{DiscoverItem, DiscoverShelf};

/// Idle delay after a shelf appears before background prefetch starts.
const IDLE_DELAY: Duration = Duration::from_millis(1500);
/// Cards prefetched per shelf.
const CARDS_PER_SHELF: usize = 3;
/// Shelves prefetched per load window.
const SHELVES_PER_WINDOW: u64 = 4;
/// Window in which at most SHELVES_PER_WINDOW shelves are auto-prefetched.
const WINDOW: Duration = Duration::from_secs(20);
/// Max concurrent background requests.
const MAX_IN_FLIGHT: usize = 2;
/// Max time a click waits for an in-flight prefetch of the same id.
const WAIT_LIMIT: Duration = Duration::from_millis(1500);
const WAIT_STEP: Duration = Duration::from_millis(50);

static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_IN_FLIGHT);
static SHELF_SLOTS_USED: AtomicU64 = AtomicU64::new(0);
static WINDOW_START: Mutex<Option<Instant>> = Mutex::new(None);

fn pending() -> &'static Mutex<HashSet<String>> {
    static P: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Removes the id from the pending set on drop (also on task cancellation).
struct PendingGuard(String);

impl PendingGuard {
    fn claim(id: &str) -> Option<Self> {
        let mut set = pending().lock().ok()?;
        set.insert(id.to_string()).then(|| Self(id.to_string()))
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = pending().lock() {
            set.remove(&self.0);
        }
    }
}

/// True while a prefetch for `id` is running.
pub fn is_pending(id: &str) -> bool {
    pending().lock().map(|s| s.contains(id)).unwrap_or(false)
}

/// Waits up to ~1.5 s for an in-flight prefetch of `id` and returns the
/// cached tracks when it lands, or None (caller falls back to its own fetch).
pub async fn wait_for_pending(
    id: &str,
    cache: Signal<HashMap<String, Vec<Track>>>,
) -> Option<Vec<Track>> {
    let started = Instant::now();
    // The pending marker lives on through the first-track prewarm, but the
    // track list is usable the moment it is cached — don't wait for the rest.
    while is_pending(id) && !cache.peek().contains_key(id) && started.elapsed() < WAIT_LIMIT {
        tokio::time::sleep(WAIT_STEP).await;
    }
    cache.peek().get(id).filter(|t| !t.is_empty()).cloned()
}

fn first_video_id(tracks: &[Track]) -> Option<String> {
    let s = tracks.first()?.path.to_string_lossy().into_owned();
    let rest = s.strip_prefix("ytmusic:")?;
    Some(rest.split(':').next().unwrap_or(rest).to_string())
}

fn partial() -> &'static Mutex<HashSet<String>> {
    static P: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashSet::new()))
}

/// True while the cache holds only the first page of `id`'s tracks and the
/// rest is still being crawled.
pub fn is_partial(id: &str) -> bool {
    partial().lock().map(|s| s.contains(id)).unwrap_or(false)
}

fn set_partial(id: &str, on: bool) {
    if let Ok(mut s) = partial().lock() {
        if on {
            s.insert(id.to_string());
        } else {
            s.remove(id);
        }
    }
}

/// Fetches `id`'s tracks. A playlist's FIRST page is published to the cache
/// (marked partial) the moment it arrives: a 287-track playlist took ~2 s to
/// crawl, and a tap meanwhile waited out the whole crawl (measured 2.3 s).
async fn fetch_tracks(
    yt: &YouTubeMusicClient,
    id: &str,
    mut cache: Signal<HashMap<String, Vec<Track>>>,
) -> Result<Vec<Track>, String> {
    if id.starts_with("MPRE") {
        return yt.fetch_album_tracks(id).await;
    }
    let _partial_guard = PartialGuard {
        id: id.to_string(),
        cache,
    };
    let mut buf = Vec::new();
    let result = yt
        .stream_playlist_entries(id, |batch| {
            let first = buf.is_empty();
            buf.extend(batch);
            if first && !buf.is_empty() {
                set_partial(id, true);
                cache.write().insert(id.to_string(), buf.clone());
            }
        })
        .await;
    // Success: store the full list and clear the flag, so the guard leaves the
    // entry alone. Error or cancellation: the guard drops the first page.
    if result.is_ok() {
        cache.write().insert(id.to_string(), buf.clone());
        set_partial(id, false);
    }
    result.map(|()| buf)
}

/// Drops a still-partial cache entry if the crawl never completes (task
/// cancelled when its shelf unmounts, or an error): a first page must never
/// outlive the crawl that would complete it.
struct PartialGuard {
    id: String,
    cache: Signal<HashMap<String, Vec<Track>>>,
}

impl Drop for PartialGuard {
    fn drop(&mut self) {
        if is_partial(&self.id) {
            set_partial(&self.id, false);
            if let Ok(mut c) = self.cache.try_write() {
                c.remove(&self.id);
            }
        }
    }
}

/// After a tap played the cached FIRST page of `id`, append the rest once the
/// crawl lands — only while the user is still on this playlist.
pub fn append_rest_when_complete(
    id: String,
    played: usize,
    cache: Signal<HashMap<String, Vec<Track>>>,
    mut ctrl: hooks::use_player_controller::PlayerController,
    now_playing: Signal<Option<String>>,
) {
    spawn(async move {
        let started = Instant::now();
        while is_partial(&id) && started.elapsed() < Duration::from_secs(120) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if is_partial(&id) || now_playing.peek().as_deref() != Some(id.as_str()) {
            return;
        }
        let rest: Vec<Track> = cache
            .peek()
            .get(&id)
            .map(|all| all.iter().skip(played).cloned().collect())
            .unwrap_or_default();
        if !rest.is_empty() {
            ctrl.add_to_queue(rest);
        }
    });
}

/// Fetches `id`'s track list into `cache` (skipped when cached or already
/// pending) and prewarms the first track's stream. `urgent` bypasses the
/// background in-flight gate (used for pointer-down on a card).
pub async fn prefetch_card(
    id: String,
    cookies: String,
    mut cache: Signal<HashMap<String, Vec<Track>>>,
    urgent: bool,
) {
    if cache.peek().contains_key(&id) {
        return;
    }
    // Permit first, claim second: "pending" must mean "running". A prefetch
    // still queued behind the gate used to look pending, so a click on that
    // card waited out the full 1.5 s and then fetched the list itself.
    let _permit = if urgent {
        None
    } else {
        GATE.acquire().await.ok()
    };
    if cache.peek().contains_key(&id) {
        return;
    }
    let Some(_guard) = PendingGuard::claim(&id) else {
        return;
    };
    let yt = YouTubeMusicClient::with_cookies(cookies);
    let Ok(tracks) = fetch_tracks(&yt, &id, cache).await else {
        return;
    };
    if tracks.is_empty() {
        return;
    }
    let first = first_video_id(&tracks);
    cache.write().insert(id, tracks);
    if let Some(vid) = first {
        yt.prewarm_stream(&vid).await;
    }
}

fn claim_shelf_slot() -> bool {
    let Ok(mut start) = WINDOW_START.lock() else {
        return false;
    };
    let now = Instant::now();
    if start.is_none_or(|s| now.duration_since(s) > WINDOW) {
        *start = Some(now);
        SHELF_SLOTS_USED.store(0, Ordering::Relaxed);
    }
    SHELF_SLOTS_USED.fetch_add(1, Ordering::Relaxed) < SHELVES_PER_WINDOW
}

fn card_ids(shelf: &DiscoverShelf) -> Vec<String> {
    shelf
        .items
        .iter()
        .filter_map(|item| match item {
            DiscoverItem::Playlist { playlist_id, .. } => Some(playlist_id.clone()),
            DiscoverItem::Album { browse_id, .. } => Some(browse_id.clone()),
            _ => None,
        })
        .take(CARDS_PER_SHELF)
        .collect()
}

/// Once per ShelfRow instance: after an idle delay, prefetch the first few
/// cards of this shelf, if the per-window shelf budget allows.
pub fn use_shelf_prefetch(
    shelf: &DiscoverShelf,
    config: Signal<config::AppConfig>,
    cache: Signal<HashMap<String, Vec<Track>>>,
) {
    let ids = card_ids(shelf);
    use_hook(move || {
        if ids.is_empty() {
            return;
        }
        spawn(async move {
            tokio::time::sleep(IDLE_DELAY).await;
            if !claim_shelf_slot() {
                return;
            }
            let cookies = config
                .peek()
                .server
                .as_ref()
                .and_then(|s| s.access_token.clone());
            let Some(cookies) = cookies else {
                return;
            };
            for id in ids {
                prefetch_card(id, cookies.clone(), cache, false).await;
            }
        });
    });
}
