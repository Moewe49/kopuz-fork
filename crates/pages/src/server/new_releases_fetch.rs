//! Network and disk side of the YT "New releases" row. The decisions (what
//! counts as new, ranking, freshness) live in `home_rows`.

use ::server::ytmusic::YouTubeMusicClient;
use ::server::ytmusic::discover::{DiscoverHome, DiscoverItem};

use super::home_rows::{
    Release, ReleaseCache, is_recent_year, parse_subtitle_artist, parse_year, top_artists,
};
use super::mix_pipeline::mixes_dir;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Artists whose own pages are looked up. Each costs a search and a browse, so
/// the cap is what keeps this from being a request storm.
const MAX_ARTIST_LOOKUPS: usize = 8;
/// Gap between artist lookups.
const LOOKUP_PACING: Duration = Duration::from_millis(600);
/// Candidates kept on disk; ranking trims to the row size at display time.
const MAX_CACHED: usize = 80;

fn cache_path() -> std::path::PathBuf {
    mixes_dir().join("new_releases.json")
}

/// The cached set, whatever its age. Freshness is the caller's question.
pub fn load_cache() -> ReleaseCache {
    std::fs::read_to_string(cache_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Temp file + rename, like the mixes: a crash mid-write must not leave a
/// truncated cache that then fails to parse.
fn save_cache(cache: &ReleaseCache) {
    let Ok(text) = serde_json::to_string(cache) else {
        return;
    };
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, text) {
        tracing::warn!("could not record new releases: {e}");
        return;
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Album tiles from a browse response. `artist` is used when the tile's own
/// subtitle names none (artist pages); `default_year` stands in when YT shows
/// no year, which on its own new-releases carousel means "this year".
fn releases_from(
    home: &DiscoverHome,
    artist: Option<&str>,
    default_year: Option<u16>,
    now_year: u16,
) -> Vec<Release> {
    home.shelves
        .iter()
        .flat_map(|s| s.items.iter())
        .filter_map(|item| {
            let DiscoverItem::Album {
                browse_id,
                title,
                subtitle,
                thumbnail,
                ..
            } = item
            else {
                return None;
            };
            let year = parse_year(subtitle).or(default_year)?;
            let artist = parse_subtitle_artist(subtitle).or_else(|| artist.map(str::to_string))?;
            is_recent_year(year, now_year).then(|| Release {
                id: browse_id.clone(),
                title: title.clone(),
                artist,
                cover: thumbnail.clone(),
                year,
            })
        })
        .collect()
}

/// Build the candidate set: YT's own fresh releases plus the recent albums and
/// singles of the listener's top artists. Best effort — a failed request just
/// contributes nothing.
async fn fetch_candidates(
    yt: &YouTubeMusicClient,
    affinity: &HashMap<String, f32>,
    now_year: u16,
) -> Vec<Release> {
    let mut out = Vec::new();
    if let Ok(home) = yt.discover_explore().await {
        out.extend(releases_from(&home, None, Some(now_year), now_year));
    }
    for name in top_artists(affinity, MAX_ARTIST_LOOKUPS) {
        tokio::time::sleep(LOOKUP_PACING).await;
        let Ok(Some(channel)) = yt.resolve_artist_channel_id(&name).await else {
            continue;
        };
        let Ok(page) = yt.fetch_artist(&channel).await else {
            continue;
        };
        let as_home = DiscoverHome {
            shelves: page.sections,
            continuation: None,
        };
        // No default year here: an artist page lists their whole back catalogue,
        // so a tile without a year must not pass as new.
        out.extend(releases_from(&as_home, Some(&page.name), None, now_year));
    }
    out.truncate(MAX_CACHED);
    out
}

/// Set while a refresh runs, so remounting Home does not start a second one.
static REFRESHING: AtomicBool = AtomicBool::new(false);

/// Like [`load_or_refresh`], but the work runs on its own task. A Dioxus
/// `spawn` is dropped with its component, which cancelled the fetch before it
/// could save; a plain tokio task survives navigation.
pub async fn refresh_detached(
    cookies: String,
    source: String,
    affinity: HashMap<String, f32>,
) -> Vec<Release> {
    if REFRESHING.swap(true, Ordering::AcqRel) {
        return load_cache().items;
    }
    // Released on drop so a panic inside the refresh cannot leave the flag set
    // and silently disable every later refresh.
    struct RefreshGuard;
    impl Drop for RefreshGuard {
        fn drop(&mut self) {
            REFRESHING.store(false, Ordering::Release);
        }
    }
    let handle = tokio::spawn(async move {
        let _guard = RefreshGuard;
        load_or_refresh(cookies, source, affinity).await
    });
    handle.await.unwrap_or_default()
}

/// Return the persisted releases, refetching in the background when they are
/// older than the TTL. On a failed refetch the old set stays — a stale row
/// beats an empty one.
pub async fn load_or_refresh(
    cookies: String,
    source: String,
    affinity: HashMap<String, f32>,
) -> Vec<Release> {
    let cached = load_cache();
    let now = now_secs();
    if cached.is_fresh(&source, now) {
        return cached.items;
    }
    if cached.in_backoff(&source, now) {
        return cached.items;
    }
    // One refresh at a time, and detached from the page: leaving Home must not
    // cancel a burst that takes many seconds (see `refresh_detached`).
    let yt = YouTubeMusicClient::with_cookies(cookies);
    let now_year = super::home_rows::year_from_secs(now);
    let items = fetch_candidates(&yt, &affinity, now_year).await;
    if items.is_empty() {
        // Record the failed attempt so offline launches back off instead of
        // repeating the burst; the old set (same account only) stays visible.
        let kept = if cached.source == source {
            cached.items
        } else {
            Vec::new()
        };
        save_cache(&ReleaseCache {
            source,
            attempted_at: now,
            fetched_at: cached.fetched_at,
            items: kept.clone(),
        });
        return kept;
    }
    save_cache(&ReleaseCache {
        source,
        attempted_at: now,
        fetched_at: now,
        items: items.clone(),
    });
    items
}
