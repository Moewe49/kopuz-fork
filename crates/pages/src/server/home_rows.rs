//! Pure selection and ranking behind the home "New releases" and "Recently
//! added" rows. No I/O and no UI here, so every decision is unit-testable;
//! `new_releases_fetch` does the network side and `home.rs` the rendering.

use reader::Album;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// How many tiles a row shows.
pub const ROW_LIMIT: usize = 12;

/// Albums remembered by the "recent" lists the servers hand out (Jellyfin
/// `DateCreated`, Subsonic `newest`). More than a row needs, so one sync that
/// brings in a handful of albums still orders them correctly.
pub const RECENT_LIST_SIZE: usize = 60;

/// Key an album under its provider and id only. Subsonic ids carry a cover tag
/// after the id that changes between syncs; the first two segments do not.
pub fn album_key(id: &str) -> String {
    let parts: Vec<&str> = id.split(':').collect();
    if parts.len() >= 2 && matches!(parts[0], "subsonic" | "custom" | "jellyfin") {
        format!("{}:{}", parts[0], parts[1])
    } else {
        id.to_string()
    }
}

fn is_unknown(value: &str, unknown: &str) -> bool {
    let v = value.trim().to_lowercase();
    v.is_empty() || v == unknown
}

fn is_usable_album(a: &Album) -> bool {
    !is_unknown(&a.title, "unknown album") && !is_unknown(&a.artist, "unknown artist")
}

// ---------------------------------------------------------------- recently added

/// Record when albums first appeared, returning the updated map.
///
/// `all` is every album now in the library, `recent` the ids the source lists
/// newest first (for YT: the order the liked songs came back in). Albums
/// already stamped keep their time. A new album gets `now`, nudged down by its
/// rank in `recent` so a batch of new arrivals keeps the source's order.
///
/// Albums not on the recent list always get 0 (known, not recent), on the first
/// run and later alike, so a bulk import of old albums cannot flood the row.
/// For YT only the newest like of an album's first appearance is stamped; later
/// likes of an already-known album do not move it (the row means "newest albums").
pub fn stamp_albums(
    current: &HashMap<String, u64>,
    all: &[String],
    recent: &[String],
    now: u64,
) -> HashMap<String, u64> {
    let rank: HashMap<&str, u64> = recent
        .iter()
        .enumerate()
        .rev() // first occurrence wins on duplicates
        .map(|(i, k)| (k.as_str(), i as u64))
        .collect();
    all.iter()
        .map(|key| {
            let stamp = match (current.get(key), rank.get(key.as_str())) {
                (Some(&t), _) => t,
                (None, Some(&r)) => now.saturating_sub(r),
                // Known to the library but not on the source's recent list: old
                // (e.g. a second music library, or albums that just became
                // visible), never "just added". A genuinely new album is on the
                // recent list.
                (None, None) => 0,
            };
            (key.clone(), stamp)
        })
        .collect()
}

/// The albums for "Recently added": newest stamp first, never-stamped ones
/// left out (they are old, not "recent"), one tile per title.
pub fn select_recently_added(
    albums: &[Album],
    added: &HashMap<String, u64>,
    limit: usize,
) -> Vec<Album> {
    let mut stamped: Vec<(u64, &Album)> = albums
        .iter()
        .filter(|a| is_usable_album(a))
        .filter_map(|a| {
            let t = *added.get(&album_key(&a.id))?;
            (t > 0).then_some((t, a))
        })
        .collect();
    // Stable sort: equal stamps keep library order.
    stamped.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut seen = HashSet::new();
    stamped
        .into_iter()
        .map(|(_, a)| a)
        .filter(|a| seen.insert(a.title.trim().to_lowercase()))
        .take(limit)
        .cloned()
        .collect()
}

// ---------------------------------------------------------------- new releases

/// A release that may go into the "New releases" row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Release {
    /// Library album id, or a YT `MPRE…` browse id.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<String>,
    pub year: u16,
}

/// Persisted YT result, so the row is stable between launches.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseCache {
    /// Last fetch attempt, successful or not; backs off failed/offline refetches.
    #[serde(default)]
    pub attempted_at: u64,
    /// Account the releases were built for; another account's are worse than none.
    pub source: String,
    pub fetched_at: u64,
    pub items: Vec<Release>,
}

/// How long a fetched set stays current. The row should not change on every
/// launch, and new releases appear on a scale of days.
pub const CACHE_TTL_SECS: u64 = 12 * 3600;

/// Wait after a fetch that yielded nothing, so offline launches and repeated
/// Home visits do not each fire a request burst.
pub const RETRY_BACKOFF_SECS: u64 = 90 * 60;

impl ReleaseCache {
    /// True when an attempt for this account was made recently enough to skip.
    pub fn in_backoff(&self, source: &str, now: u64) -> bool {
        self.source == source && now.saturating_sub(self.attempted_at) < RETRY_BACKOFF_SECS
    }

    pub fn is_fresh(&self, source: &str, now: u64) -> bool {
        self.source == source
            && !self.items.is_empty()
            && now.saturating_sub(self.fetched_at) < CACHE_TTL_SECS
    }
}

/// Split a credit like "A, B & C" or "A feat. B" into single artists.
fn split_artists(credit: &str) -> Vec<String> {
    credit
        .replace(" & ", ",")
        .replace(" feat. ", ",")
        .replace(" ft. ", ",")
        .replace(" x ", ",")
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Weight of one liked track, and of one completed play, in an artist's score.
const LIKE_WEIGHT: f32 = 1.0;
const PLAY_WEIGHT: f32 = 0.5;
/// A binge on one track must not drown out everything else.
const PLAY_CAP: u64 = 20;

/// Artist affinity from likes (artist per liked track) and plays
/// ((artist, completed plays) per played track). Keys are lower-cased names.
pub fn artist_affinity<'a>(
    liked_artists: impl IntoIterator<Item = &'a str>,
    plays: impl IntoIterator<Item = (&'a str, u64)>,
) -> HashMap<String, f32> {
    let mut out: HashMap<String, f32> = HashMap::new();
    for credit in liked_artists {
        for name in split_artists(credit) {
            *out.entry(name).or_default() += LIKE_WEIGHT;
        }
    }
    for (credit, n) in plays {
        for name in split_artists(credit) {
            *out.entry(name).or_default() += PLAY_WEIGHT * n.min(PLAY_CAP) as f32;
        }
    }
    out
}

/// Affinity of a credit: its best-liked artist.
pub fn credit_affinity(affinity: &HashMap<String, f32>, credit: &str) -> f32 {
    split_artists(credit)
        .iter()
        .filter_map(|n| affinity.get(n))
        .fold(0.0, |m, &v| m.max(v))
}

/// The `n` best-liked artists, strongest first (ties by name, so the lookup
/// set is stable between runs).
pub fn top_artists(affinity: &HashMap<String, f32>, n: usize) -> Vec<String> {
    let mut v: Vec<(&String, f32)> = affinity.iter().map(|(k, &s)| (k, s)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    v.into_iter().take(n).map(|(k, _)| k.clone()).collect()
}

/// Calendar year (UTC) of a unix timestamp. Civil-from-days, so no date crate
/// is needed for one number.
pub fn year_from_secs(secs: u64) -> u16 {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let year = yoe + era * 400 + i64::from(mp >= 10);
    year.clamp(0, i64::from(u16::MAX)) as u16
}

/// Release years we call "new": this year and last. Tiles only carry a year,
/// so "the last 12 months" is approximated at year granularity.
pub fn is_recent_year(year: u16, now_year: u16) -> bool {
    year != 0 && year >= now_year.saturating_sub(1) && year <= now_year.saturating_add(1)
}

/// Pull the release year out of a YT tile subtitle such as
/// "Album • 2026", "Single • Artist • 2025" or "2024".
pub fn parse_year(subtitle: &str) -> Option<u16> {
    subtitle.split('•').rev().find_map(|part| {
        let p = part.trim();
        (p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    })
}

/// The artist in an explore-page subtitle ("Single • Artist • 2025" or the
/// yearless "Album • Artist"), if it carries one. Artist-page subtitles
/// ("Album • 2026") have none; the caller knows the artist.
pub fn parse_subtitle_artist(subtitle: &str) -> Option<String> {
    let parts: Vec<&str> = subtitle.split('•').map(str::trim).collect();
    if parts.len() < 2 {
        return None;
    }
    let candidate = parts[1];
    // Two parts: the second is the artist unless it is the year.
    let is_year = parts.len() == 2 && parse_year(candidate).is_some();
    (!candidate.is_empty() && !is_year).then(|| candidate.to_string())
}

/// Rank candidates: usable, recent, one per title; best-liked artist first,
/// then newest year. Zero-affinity releases still qualify (YT's own new
/// releases top the row up) but sort behind anything the listener likes.
pub fn rank_releases(
    candidates: Vec<Release>,
    affinity: &HashMap<String, f32>,
    now_year: u16,
    limit: usize,
) -> Vec<Release> {
    let mut scored: Vec<(f32, Release)> = candidates
        .into_iter()
        .filter(|r| {
            !is_unknown(&r.title, "unknown album")
                && !is_unknown(&r.artist, "unknown artist")
                && is_recent_year(r.year, now_year)
        })
        .map(|r| (credit_affinity(affinity, &r.artist), r))
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.year.cmp(&a.1.year))
            .then_with(|| a.1.title.cmp(&b.1.title))
    });
    let mut seen = HashSet::new();
    scored
        .into_iter()
        .map(|(_, r)| r)
        .filter(|r| seen.insert(r.title.trim().to_lowercase()))
        .take(limit)
        .collect()
}

/// Jellyfin/Subsonic: library albums released this or last year, as
/// candidates for [`rank_releases`]. Albums without a year are not "new".
pub fn library_candidates(
    albums: &[Album],
    cover: impl Fn(&Album) -> Option<String>,
) -> Vec<Release> {
    albums
        .iter()
        .filter(|a| a.year != 0)
        .map(|a| Release {
            id: a.id.clone(),
            title: a.title.clone(),
            artist: a.artist.clone(),
            cover: cover(a),
            year: a.year,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: &str, title: &str, artist: &str, year: u16) -> Album {
        Album {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            genre: String::new(),
            year,
            cover_path: None,
            manual_cover: false,
        }
    }

    fn rel(id: &str, title: &str, artist: &str, year: u16) -> Release {
        Release {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            cover: None,
            year,
        }
    }

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn album_key_drops_subsonic_cover_tag() {
        assert_eq!(album_key("subsonic:42:urlhex_ab"), "subsonic:42");
        assert_eq!(album_key("jellyfin:abc"), "jellyfin:abc");
        assert_eq!(album_key("MPREb_xyz"), "MPREb_xyz");
    }

    #[test]
    fn first_run_stamps_only_recent_list() {
        let out = stamp_albums(
            &HashMap::new(),
            &keys(&["a", "b", "c"]),
            &keys(&["b", "a"]),
            1000,
        );
        assert_eq!(out["b"], 1000);
        assert_eq!(out["a"], 999);
        assert_eq!(out["c"], 0);
    }

    #[test]
    fn later_run_stamps_new_albums_now_and_keeps_old() {
        let mut cur = HashMap::new();
        cur.insert("a".to_string(), 500);
        cur.insert("b".to_string(), 0);
        let out = stamp_albums(
            &cur,
            &keys(&["a", "b", "n1", "n2"]),
            &keys(&["n2", "n1"]),
            2000,
        );
        assert_eq!(out["a"], 500);
        assert_eq!(out["b"], 0);
        assert_eq!(out["n2"], 2000);
        assert_eq!(out["n1"], 1999);
    }

    #[test]
    fn new_album_missing_from_recent_list_is_not_recent() {
        let mut cur = HashMap::new();
        cur.insert("a".to_string(), 5);
        let out = stamp_albums(&cur, &keys(&["a", "z"]), &[], 2000);
        assert_eq!(out["z"], 0);
    }

    #[test]
    fn stamp_drops_albums_no_longer_in_library() {
        let mut cur = HashMap::new();
        cur.insert("gone".to_string(), 9);
        let out = stamp_albums(&cur, &keys(&["a"]), &[], 10);
        assert!(!out.contains_key("gone"));
    }

    #[test]
    fn recently_added_is_newest_first_and_skips_unstamped() {
        let albums = vec![
            album("jellyfin:1", "Old", "X", 2000),
            album("jellyfin:2", "Mid", "X", 2001),
            album("jellyfin:3", "New", "X", 2002),
            album("jellyfin:4", "Never", "X", 2003),
        ];
        let mut added = HashMap::new();
        added.insert("jellyfin:1".to_string(), 0);
        added.insert("jellyfin:2".to_string(), 50);
        added.insert("jellyfin:3".to_string(), 90);
        let out = select_recently_added(&albums, &added, 12);
        let titles: Vec<_> = out.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["New", "Mid"]);
    }

    #[test]
    fn recently_added_empty_when_nothing_stamped() {
        let albums = vec![album("jellyfin:1", "A", "X", 2000)];
        assert!(select_recently_added(&albums, &HashMap::new(), 12).is_empty());
    }

    #[test]
    fn recently_added_skips_unknown_dedupes_and_limits() {
        let albums = vec![
            album("a", "Same", "X", 0),
            album("b", "same", "X", 0),
            album("c", "Unknown Album", "X", 0),
            album("d", "Other", "Unknown Artist", 0),
            album("e", "Third", "X", 0),
        ];
        let added: HashMap<String, u64> = ["a", "b", "c", "d", "e"]
            .iter()
            .enumerate()
            .map(|(i, k)| (k.to_string(), 100 - i as u64))
            .collect();
        let out = select_recently_added(&albums, &added, 1);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
        let all = select_recently_added(&albums, &added, 12);
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn affinity_counts_likes_and_capped_plays_per_artist() {
        let a = artist_affinity(["Alpha", "Alpha & Beta"], [("Beta", 1u64), ("Gamma", 1000)]);
        assert_eq!(a["alpha"], 2.0);
        assert_eq!(a["beta"], 1.5);
        assert_eq!(a["gamma"], 10.0); // 1000 plays capped at 20 * 0.5
    }

    #[test]
    fn credit_affinity_takes_best_artist_of_a_credit() {
        let a = artist_affinity(["Alpha"], []);
        assert_eq!(credit_affinity(&a, "Zed, Alpha"), 1.0);
        assert_eq!(credit_affinity(&a, "Zed"), 0.0);
    }

    #[test]
    fn top_artists_orders_by_score_then_name() {
        let a = artist_affinity(["b", "a", "c", "c"], []);
        assert_eq!(top_artists(&a, 2), ["c", "a"]);
    }

    #[test]
    fn year_from_unix_seconds() {
        assert_eq!(year_from_secs(0), 1970);
        assert_eq!(year_from_secs(1_767_225_599), 2025); // 2025-12-31T23:59:59Z
        assert_eq!(year_from_secs(1_767_225_600), 2026); // 2026-01-01T00:00:00Z
        assert_eq!(year_from_secs(951_782_400), 2000); // 2000-02-29
    }

    #[test]
    fn recent_year_window() {
        assert!(is_recent_year(2026, 2026));
        assert!(is_recent_year(2025, 2026));
        assert!(!is_recent_year(2024, 2026));
        assert!(!is_recent_year(0, 2026));
    }

    #[test]
    fn two_part_explore_subtitle_yields_artist_unless_year() {
        assert_eq!(
            parse_subtitle_artist("Single • Some Artist").as_deref(),
            Some("Some Artist")
        );
        assert_eq!(parse_subtitle_artist("Album • 2026"), None);
        assert_eq!(parse_subtitle_artist("Album"), None);
    }

    #[test]
    fn backoff_applies_per_source_and_expires() {
        let c = ReleaseCache {
            source: "s".into(),
            attempted_at: 1000,
            ..Default::default()
        };
        assert!(c.in_backoff("s", 1000 + RETRY_BACKOFF_SECS - 1));
        assert!(!c.in_backoff("s", 1000 + RETRY_BACKOFF_SECS));
        assert!(!c.in_backoff("other", 1001));
    }

    #[test]
    fn parses_year_and_artist_from_subtitles() {
        assert_eq!(parse_year("Album • 2026"), Some(2026));
        assert_eq!(parse_year("Single • Some Artist • 2025"), Some(2025));
        assert_eq!(parse_year("2024"), Some(2024));
        assert_eq!(parse_year("Single • Artist"), None);
        assert_eq!(
            parse_subtitle_artist("Single • Some Artist • 2025").as_deref(),
            Some("Some Artist")
        );
        assert_eq!(parse_subtitle_artist("Album • 2026"), None);
    }

    #[test]
    fn rank_prefers_liked_artists_then_year_and_drops_old() {
        let a = artist_affinity(["Liked"], []);
        let out = rank_releases(
            vec![
                rel("1", "Stranger New", "Stranger", 2026),
                rel("2", "Liked Last Year", "Liked", 2025),
                rel("3", "Liked Ancient", "Liked", 2019),
                rel("4", "Liked Now", "Liked", 2026),
                rel("5", "Nameless", "Unknown Artist", 2026),
                rel("6", "No Year", "Liked", 0),
            ],
            &a,
            2026,
            12,
        );
        let ids: Vec<_> = out.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["4", "2", "1"]);
    }

    #[test]
    fn rank_dedupes_titles_and_limits() {
        let out = rank_releases(
            vec![
                rel("1", "Dup", "A", 2026),
                rel("2", "dup", "B", 2026),
                rel("3", "Other", "C", 2026),
            ],
            &HashMap::new(),
            2026,
            2,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, "1");
    }

    #[test]
    fn library_candidates_skip_yearless_albums() {
        let albums = vec![album("a", "A", "X", 2026), album("b", "B", "X", 0)];
        let c = library_candidates(&albums, |_| None);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, "a");
    }

    #[test]
    fn cache_freshness_depends_on_age_source_and_content() {
        let c = ReleaseCache {
            source: "s".into(),
            fetched_at: 1000,
            items: vec![rel("1", "T", "A", 2026)],
            ..Default::default()
        };
        assert!(c.is_fresh("s", 1000 + CACHE_TTL_SECS - 1));
        assert!(!c.is_fresh("s", 1000 + CACHE_TTL_SECS));
        assert!(!c.is_fresh("other", 1001));
        let empty = ReleaseCache { items: vec![], ..c };
        assert!(!empty.is_fresh("s", 1001));
    }
}
