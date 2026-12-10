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
/// Cards prefetched per shelf: what a phone shows plus a scroll or two. Only
/// first pages are fetched, so this costs one request per card.
const CARDS_PER_SHELF: usize = 6;
/// Of those, cards whose first track's stream is also resolved ahead.
const PREWARM_PER_SHELF: usize = 3;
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

/// The cache now holds `id`'s complete list (stored by another path).
pub fn mark_complete(id: &str) {
    set_partial(id, false);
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

/// How much of a playlist a fetch reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// One browse request: enough to start playback. Prefetches use this, so
    /// many cards can be warmed for the price one full crawl used to cost.
    FirstPage,
    /// Every continuation page (completes a list after a tap).
    Full,
}

/// Fetches `id`'s tracks to `depth`. A playlist's first page is published to
/// the cache the moment it arrives, marked partial until the full list is in.
/// Albums are always complete in one request.
async fn fetch_tracks(
    yt: &YouTubeMusicClient,
    id: &str,
    mut cache: Signal<HashMap<String, Vec<Track>>>,
    depth: Depth,
) -> Result<Vec<Track>, String> {
    if id.starts_with("MPRE") {
        return yt.fetch_album_tracks(id).await;
    }
    let first_page = tokio::sync::Notify::new();
    let mut buf = Vec::new();
    let complete = {
        let crawl = yt.stream_playlist_entries(id, |batch| {
            let first = buf.is_empty();
            buf.extend(batch);
            if first && !buf.is_empty() {
                set_partial(id, true);
                cache.write().insert(id.to_string(), buf.clone());
                first_page.notify_one();
            }
        });
        tokio::pin!(crawl);
        match depth {
            Depth::Full => Some(crawl.await),
            // Stop after the first page: dropping the crawl cancels the next
            // continuation request. A one-page playlist finishes first.
            Depth::FirstPage => tokio::select! {
                biased;
                r = &mut crawl => Some(r),
                _ = first_page.notified() => None,
            },
        }
    };
    match complete {
        Some(Ok(())) => {
            cache.write().insert(id.to_string(), buf.clone());
            set_partial(id, false);
            Ok(buf)
        }
        Some(Err(e)) => Err(e),
        None => Ok(buf),
    }
}

/// After a tap played the cached FIRST page of `id`: crawl the full list (or
/// wait for a crawl already running) and append what follows the played
/// part — only while the user is still on this playlist.
pub fn append_rest_when_complete(
    id: String,
    played: usize,
    cookies: Option<String>,
    cache: Signal<HashMap<String, Vec<Track>>>,
    mut ctrl: hooks::use_player_controller::PlayerController,
    now_playing: Signal<Option<String>>,
) {
    spawn(async move {
        if !is_pending(&id)
            && let Some(cookies) = cookies
            && let Some(_guard) = PendingGuard::claim(&id)
        {
            let yt = YouTubeMusicClient::with_cookies(cookies);
            if fetch_tracks(&yt, &id, cache, Depth::Full).await.is_err() {
                return;
            }
        }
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

/// Fetches the first page of `id`'s tracks into `cache` (skipped when cached
/// or already pending) and, with `prewarm`, resolves the first track's stream.
/// `urgent` bypasses the background in-flight gate (pointer-down on a card).
pub async fn prefetch_card(
    id: String,
    cookies: String,
    cache: Signal<HashMap<String, Vec<Track>>>,
    urgent: bool,
    prewarm: bool,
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
    let Ok(tracks) = fetch_tracks(&yt, &id, cache, Depth::FirstPage).await else {
        return;
    };
    if prewarm && let Some(vid) = first_video_id(&tracks) {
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
            for (i, id) in ids.into_iter().enumerate() {
                prefetch_card(id, cookies.clone(), cache, false, i < PREWARM_PER_SHELF).await;
            }
        });
    });
}
