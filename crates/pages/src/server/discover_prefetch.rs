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

async fn fetch_tracks(yt: &YouTubeMusicClient, id: &str) -> Result<Vec<Track>, String> {
    if id.starts_with("MPRE") {
        return yt.fetch_album_tracks(id).await;
    }
    let mut buf = Vec::new();
    yt.stream_playlist_entries(id, |batch| buf.extend(batch))
        .await?;
    Ok(buf)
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
    let Ok(tracks) = fetch_tracks(&yt, &id).await else {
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
