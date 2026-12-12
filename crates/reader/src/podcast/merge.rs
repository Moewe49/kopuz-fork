//! Merging a freshly fetched feed into what is stored, and deciding when to
//! refresh. Pure: the caller passes `now` and does the I/O.

use std::collections::HashSet;

use config::podcast::{Episode, Subscription};

use super::feed::ParsedFeed;
use super::ids::feed_id;
use super::url_policy::host_of;

/// Longest refresh interval after back-off (7 days).
pub const MAX_BACKOFF_SECS: u64 = 7 * 24 * 3600;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeResult {
    /// Newest first (`published` descending, `None` last, ties keep input order).
    pub episodes: Vec<Episode>,
    /// Ids that are in `fresh` but were not in `existing`, in `episodes` order.
    pub new_ids: Vec<String>,
    /// Ids that were in `existing` but are not in `episodes` any more.
    pub dropped_ids: Vec<String>,
}

/// Union of `existing` and `fresh`, keyed by `Episode::id`.
///
/// * An id in both: the FRESH metadata wins (titles and enclosures get corrected),
///   except `chapters`, which stay as stored when the fresh episode has none.
/// * An id only in `existing` stays (feeds only show their latest N; history is kept).
/// * Sorted as documented on [`MergeResult::episodes`].
/// * Then cut to `max_episodes` from the end, but episodes whose id is in
///   `protected` (downloaded, started, queued) are never dropped, even beyond the
///   limit; `max_episodes == 0` keeps only protected episodes.
/// * Duplicate ids inside one list: the first occurrence wins.
pub fn merge_episodes(
    existing: &[Episode],
    fresh: &[Episode],
    protected: &HashSet<String>,
    max_episodes: usize,
) -> MergeResult {
    // First occurrence of an id wins inside each list.
    let mut seen_existing: HashSet<&str> = HashSet::new();
    let existing_unique: Vec<&Episode> = existing
        .iter()
        .filter(|e| seen_existing.insert(e.id.as_str()))
        .collect();
    let mut seen_fresh: HashSet<&str> = HashSet::new();
    let fresh_unique: Vec<&Episode> = fresh
        .iter()
        .filter(|e| seen_fresh.insert(e.id.as_str()))
        .collect();

    // Input order: the fresh feed first (document order), then history that the
    // feed no longer shows. Fresh metadata wins; stored chapters survive.
    let mut merged: Vec<Episode> = Vec::with_capacity(fresh_unique.len() + existing_unique.len());
    for f in &fresh_unique {
        let mut ep = (*f).clone();
        if ep.chapters.is_empty()
            && let Some(old) = existing_unique.iter().find(|o| o.id == ep.id)
        {
            ep.chapters = old.chapters.clone();
        }
        merged.push(ep);
    }
    for old in &existing_unique {
        if !seen_fresh.contains(old.id.as_str()) {
            merged.push((*old).clone());
        }
    }

    // Stable sort: `published` descending, `None` last.
    merged.sort_by(|a, b| match (a.published, b.published) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    let episodes: Vec<Episode> = merged
        .into_iter()
        .enumerate()
        .filter(|(i, e)| *i < max_episodes || protected.contains(&e.id))
        .map(|(_, e)| e)
        .collect();

    let kept: HashSet<&str> = episodes.iter().map(|e| e.id.as_str()).collect();
    let new_ids: Vec<String> = episodes
        .iter()
        .filter(|e| seen_fresh.contains(e.id.as_str()) && !seen_existing.contains(e.id.as_str()))
        .map(|e| e.id.clone())
        .collect();
    let dropped_ids: Vec<String> = existing_unique
        .iter()
        .filter(|e| !kept.contains(e.id.as_str()))
        .map(|e| e.id.clone())
        .collect();

    MergeResult {
        episodes,
        new_ids,
        dropped_ids,
    }
}

/// A new subscription from a parsed feed. `feed_url` is the normalised URL;
/// `id = ids::feed_id(feed_url)`; `added_at = last_checked = last_success = now`;
/// `title` falls back to `url_policy::host_of(feed_url)` when the feed has none;
/// everything else comes from the feed, `fail_count` 0, no overrides.
pub fn subscription_from_feed(feed_url: &str, feed: &ParsedFeed, now: u64) -> Subscription {
    let title = if feed.title.is_empty() {
        host_of(feed_url).unwrap_or_default()
    } else {
        feed.title.clone()
    };
    Subscription {
        id: feed_id(feed_url),
        feed_url: feed_url.to_string(),
        title,
        author: feed.author.clone(),
        description: feed.description.clone(),
        image_url: feed.image_url.clone(),
        link: feed.link.clone(),
        language: feed.language.clone(),
        added_at: now,
        last_checked: now,
        last_success: now,
        etag: None,
        last_modified: None,
        fail_count: 0,
        auto_download: false,
        auto_delete_played: None,
        speed: None,
    }
}

/// HTTP validators to remember from a successful fetch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// `sub` after a successful refresh: channel fields replaced by the feed's but
/// only when the feed's value is non-empty (a feed that drops its title does not
/// blank ours); `last_checked = last_success = now`; `fail_count = 0`;
/// validators replaced by `validators` (both, even if `None`); `id`, `feed_url`,
/// `added_at` and the user's overrides untouched.
pub fn apply_refresh(
    sub: &Subscription,
    feed: &ParsedFeed,
    validators: Validators,
    now: u64,
) -> Subscription {
    let mut out = sub.clone();
    if !feed.title.is_empty() {
        out.title = feed.title.clone();
    }
    if !feed.author.is_empty() {
        out.author = feed.author.clone();
    }
    if !feed.description.is_empty() {
        out.description = feed.description.clone();
    }
    if !feed.language.is_empty() {
        out.language = feed.language.clone();
    }
    if feed.image_url.is_some() {
        out.image_url = feed.image_url.clone();
    }
    if feed.link.is_some() {
        out.link = feed.link.clone();
    }
    out.last_checked = now;
    out.last_success = now;
    out.fail_count = 0;
    out.etag = validators.etag;
    out.last_modified = validators.last_modified;
    out
}

/// Applies the result of a refresh (`fetched`, computed from a snapshot taken before the
/// request) onto the CURRENT store state: only channel fields, validators and counters
/// come from the fetch, the user's own settings (auto-download, auto-delete override,
/// speed, identity, added date) stay as they are now.
pub fn merge_refreshed_subscription(
    current: &Subscription,
    fetched: &Subscription,
) -> Subscription {
    Subscription {
        title: fetched.title.clone(),
        author: fetched.author.clone(),
        description: fetched.description.clone(),
        image_url: fetched.image_url.clone(),
        link: fetched.link.clone(),
        language: fetched.language.clone(),
        last_checked: fetched.last_checked,
        last_success: fetched.last_success,
        etag: fetched.etag.clone(),
        last_modified: fetched.last_modified.clone(),
        fail_count: fetched.fail_count,
        ..current.clone()
    }
}

/// The fetched episode list with chapters that were stored in the meantime (`current`)
/// kept for episodes the fetch delivers without chapters.
pub fn merge_refreshed_episodes(current: &[Episode], fetched: Vec<Episode>) -> Vec<Episode> {
    fetched
        .into_iter()
        .map(|mut ep| {
            if ep.chapters.is_empty()
                && let Some(known) = current.iter().find(|c| c.id == ep.id)
            {
                ep.chapters = known.chapters.clone();
            }
            ep
        })
        .collect()
}

/// `sub` after HTTP 304: `last_checked = last_success = now`, `fail_count = 0`,
/// everything else untouched.
pub fn apply_not_modified(sub: &Subscription, now: u64) -> Subscription {
    let mut out = sub.clone();
    out.last_checked = now;
    out.last_success = now;
    out.fail_count = 0;
    out
}

/// `sub` after a failed refresh: `last_checked = now`, `fail_count + 1`
/// (saturating), everything else (incl. `last_success`) untouched.
pub fn apply_failure(sub: &Subscription, now: u64) -> Subscription {
    let mut out = sub.clone();
    out.last_checked = now;
    out.fail_count = sub.fail_count.saturating_add(1);
    out
}

/// Is the feed due? `interval_hours == 0` -> never (manual only). Never checked
/// (`last_checked == 0`) -> always. Otherwise `now - last_checked >= wait`, where
/// `wait = interval_hours * 3600 * 2^min(fail_count, 4)` capped at
/// [`MAX_BACKOFF_SECS`]. A `last_checked` in the future counts as due.
pub fn due_for_refresh(sub: &Subscription, interval_hours: u32, now: u64) -> bool {
    if interval_hours == 0 {
        return false;
    }
    if sub.last_checked == 0 || sub.last_checked > now {
        return true;
    }
    let factor = 1u64 << sub.fail_count.min(4);
    let wait = u64::from(interval_hours)
        .saturating_mul(3600)
        .saturating_mul(factor)
        .min(MAX_BACKOFF_SECS);
    now - sub.last_checked >= wait
}

#[cfg(test)]
mod tests {

    #[test]
    fn refresh_merge_keeps_user_settings_and_takes_channel_fields() {
        let current = Subscription {
            id: "f".into(),
            auto_download: true,
            auto_delete_played: Some(true),
            speed: Some(1.5),
            added_at: 7,
            title: "old".into(),
            ..Default::default()
        };
        let fetched = Subscription {
            id: "f".into(),
            auto_download: false,
            auto_delete_played: None,
            speed: None,
            added_at: 1,
            title: "new".into(),
            etag: Some("e".into()),
            last_success: 99,
            fail_count: 0,
            ..Default::default()
        };
        let m = merge_refreshed_subscription(&current, &fetched);
        assert_eq!(m.title, "new");
        assert_eq!(m.etag.as_deref(), Some("e"));
        assert_eq!(m.last_success, 99);
        assert!(m.auto_download);
        assert_eq!(m.auto_delete_played, Some(true));
        assert_eq!(m.speed, Some(1.5));
        assert_eq!(m.added_at, 7);
    }

    #[test]
    fn refresh_merge_keeps_known_chapters() {
        let ch = vec![config::podcast::Chapter {
            start_ms: 0,
            title: "Intro".into(),
            ..Default::default()
        }];
        let current = vec![
            Episode {
                id: "a".into(),
                chapters: ch.clone(),
                ..Default::default()
            },
            Episode {
                id: "b".into(),
                ..Default::default()
            },
        ];
        let fetched = vec![
            Episode {
                id: "a".into(),
                title: "t".into(),
                ..Default::default()
            },
            Episode {
                id: "c".into(),
                ..Default::default()
            },
        ];
        let m = merge_refreshed_episodes(&current, fetched);
        assert_eq!(m[0].chapters, ch);
        assert_eq!(m[0].title, "t");
        assert!(m[1].chapters.is_empty());
    }
    use super::*;

    fn ep(id: &str, published: Option<i64>) -> Episode {
        Episode {
            id: id.into(),
            guid: format!("guid-{id}"),
            title: format!("title {id}"),
            published,
            enclosure_url: format!("https://a.example/{id}.mp3"),
            ..Default::default()
        }
    }

    fn ids(m: &MergeResult) -> Vec<&str> {
        m.episodes.iter().map(|e| e.id.as_str()).collect()
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    // ---- merge ---------------------------------------------------------------

    #[test]
    fn merge_into_empty_is_sorted_fresh() {
        let fresh = vec![
            ep("a", Some(1)),
            ep("b", Some(3)),
            ep("c", None),
            ep("d", Some(2)),
        ];
        let m = merge_episodes(&[], &fresh, &none(), 100);
        assert_eq!(ids(&m), ["b", "d", "a", "c"]);
        assert_eq!(m.new_ids, ["b", "d", "a", "c"]);
        assert!(m.dropped_ids.is_empty());
    }

    #[test]
    fn existing_history_is_kept_and_new_ids_are_reported() {
        let existing = vec![ep("old", Some(10)), ep("older", Some(5))];
        let fresh = vec![ep("new", Some(20)), ep("old", Some(10))];
        let m = merge_episodes(&existing, &fresh, &none(), 100);
        assert_eq!(ids(&m), ["new", "old", "older"]);
        assert_eq!(m.new_ids, ["new"]);
        assert!(m.dropped_ids.is_empty());
    }

    #[test]
    fn fresh_metadata_wins_but_fetched_chapters_survive() {
        let mut stored = ep("a", Some(1));
        stored.title = "old title".into();
        stored.chapters = vec![config::podcast::Chapter {
            start_ms: 0,
            title: "c".into(),
            ..Default::default()
        }];
        let mut fresh = ep("a", Some(1));
        fresh.title = "new title".into();
        fresh.enclosure_url = "https://a.example/moved.mp3".into();
        let m = merge_episodes(&[stored], &[fresh], &none(), 100);
        assert_eq!(m.episodes.len(), 1);
        assert_eq!(m.episodes[0].title, "new title");
        assert_eq!(m.episodes[0].enclosure_url, "https://a.example/moved.mp3");
        assert_eq!(m.episodes[0].chapters.len(), 1);
        assert!(m.new_ids.is_empty());
    }

    #[test]
    fn fresh_chapters_replace_stored_ones() {
        let mut stored = ep("a", Some(1));
        stored.chapters = vec![config::podcast::Chapter {
            start_ms: 0,
            title: "old".into(),
            ..Default::default()
        }];
        let mut fresh = ep("a", Some(1));
        fresh.chapters = vec![config::podcast::Chapter {
            start_ms: 5,
            title: "new".into(),
            ..Default::default()
        }];
        let m = merge_episodes(&[stored], &[fresh], &none(), 100);
        assert_eq!(m.episodes[0].chapters[0].title, "new");
    }

    #[test]
    fn truncates_oldest_first() {
        let fresh: Vec<Episode> = (1..=10).map(|i| ep(&format!("e{i}"), Some(i))).collect();
        let m = merge_episodes(&[], &fresh, &none(), 3);
        assert_eq!(ids(&m), ["e10", "e9", "e8"]);
        let existing_only = merge_episodes(&fresh, &[], &none(), 3);
        assert_eq!(existing_only.dropped_ids.len(), 7);
    }

    #[test]
    fn protected_episodes_survive_the_limit() {
        let fresh: Vec<Episode> = (1..=10).map(|i| ep(&format!("e{i}"), Some(i))).collect();
        let protected: HashSet<String> = ["e2".to_string(), "e5".to_string()].into();
        let m = merge_episodes(&[], &fresh, &protected, 3);
        assert_eq!(ids(&m), ["e10", "e9", "e8", "e5", "e2"]);
        let zero = merge_episodes(&[], &fresh, &protected, 0);
        assert_eq!(ids(&zero), ["e5", "e2"]);
    }

    #[test]
    fn duplicate_ids_in_one_list_first_wins() {
        let mut second = ep("a", Some(9));
        second.title = "second".into();
        let m = merge_episodes(&[], &[ep("a", Some(1)), second], &none(), 100);
        assert_eq!(m.episodes.len(), 1);
        assert_eq!(m.episodes[0].title, "title a");
    }

    #[test]
    fn equal_dates_keep_input_order() {
        let m = merge_episodes(
            &[],
            &[ep("x", Some(5)), ep("y", Some(5)), ep("z", Some(5))],
            &none(),
            10,
        );
        assert_eq!(ids(&m), ["x", "y", "z"]);
    }

    // ---- subscription updates ------------------------------------------------

    fn feed() -> ParsedFeed {
        ParsedFeed {
            title: "Show".into(),
            author: "Me".into(),
            description: "About".into(),
            image_url: Some("https://a.example/i.jpg".into()),
            link: Some("https://a.example/".into()),
            language: "en".into(),
            ..Default::default()
        }
    }

    #[test]
    fn new_subscription_from_feed() {
        let s = subscription_from_feed("https://example.com/feed.xml", &feed(), 1000);
        assert_eq!(
            s.id,
            crate::podcast::feed_id("https://example.com/feed.xml")
        );
        assert_eq!(s.feed_url, "https://example.com/feed.xml");
        assert_eq!(
            (s.title.as_str(), s.author.as_str(), s.language.as_str()),
            ("Show", "Me", "en")
        );
        assert_eq!(
            (s.added_at, s.last_checked, s.last_success, s.fail_count),
            (1000, 1000, 1000, 0)
        );
        assert_eq!(s.image_url.as_deref(), Some("https://a.example/i.jpg"));
        assert!(!s.auto_download);
        assert_eq!(s.auto_delete_played, None);
        assert_eq!(s.speed, None);
    }

    #[test]
    fn untitled_feed_gets_host_as_title() {
        let mut f = feed();
        f.title.clear();
        let s = subscription_from_feed("https://Pods.Example.com:8080/feed", &f, 1);
        assert_eq!(s.title, "pods.example.com");
    }

    #[test]
    fn refresh_keeps_user_settings_and_ignores_empty_fields() {
        let mut sub = subscription_from_feed("https://example.com/feed.xml", &feed(), 1000);
        sub.auto_download = true;
        sub.speed = Some(1.5);
        sub.fail_count = 3;
        let mut f = feed();
        f.title = "Renamed".into();
        f.author.clear();
        f.image_url = None;
        let v = Validators {
            etag: Some("\"x\"".into()),
            last_modified: None,
        };
        let s = apply_refresh(&sub, &f, v.clone(), 2000);
        assert_eq!(s.title, "Renamed");
        assert_eq!(s.author, "Me"); // empty in feed -> kept
        assert_eq!(s.image_url.as_deref(), Some("https://a.example/i.jpg"));
        assert_eq!(
            (s.last_checked, s.last_success, s.fail_count),
            (2000, 2000, 0)
        );
        assert_eq!(s.etag, v.etag);
        assert_eq!(s.last_modified, None);
        assert_eq!((s.id.as_str(), s.added_at), (sub.id.as_str(), 1000));
        assert!(s.auto_download);
        assert_eq!(s.speed, Some(1.5));
    }

    #[test]
    fn not_modified_and_failure() {
        let mut sub = subscription_from_feed("https://example.com/feed.xml", &feed(), 1000);
        sub.fail_count = 2;
        sub.etag = Some("e".into());
        let nm = apply_not_modified(&sub, 5000);
        assert_eq!(
            (nm.last_checked, nm.last_success, nm.fail_count),
            (5000, 5000, 0)
        );
        assert_eq!(nm.etag.as_deref(), Some("e"));
        let fail = apply_failure(&sub, 6000);
        assert_eq!(
            (fail.last_checked, fail.last_success, fail.fail_count),
            (6000, 1000, 3)
        );
        let mut max = sub.clone();
        max.fail_count = u32::MAX;
        assert_eq!(apply_failure(&max, 1).fail_count, u32::MAX);
    }

    // ---- scheduling ----------------------------------------------------------

    fn sub_checked(last_checked: u64, fail_count: u32) -> Subscription {
        Subscription {
            last_checked,
            fail_count,
            ..Default::default()
        }
    }

    const H: u64 = 3600;

    #[test]
    fn due_basic() {
        assert!(!due_for_refresh(&sub_checked(1000, 0), 0, 1_000_000)); // manual only
        assert!(due_for_refresh(&sub_checked(0, 0), 6, 1)); // never checked
        assert!(!due_for_refresh(&sub_checked(1000, 0), 6, 1000 + 6 * H - 1));
        assert!(due_for_refresh(&sub_checked(1000, 0), 6, 1000 + 6 * H));
    }

    #[test]
    fn due_backs_off_with_failures() {
        assert!(!due_for_refresh(&sub_checked(1000, 1), 6, 1000 + 11 * H));
        assert!(due_for_refresh(&sub_checked(1000, 1), 6, 1000 + 12 * H));
        assert!(!due_for_refresh(&sub_checked(1000, 2), 6, 1000 + 23 * H));
        assert!(due_for_refresh(&sub_checked(1000, 2), 6, 1000 + 24 * H));
        // factor stops growing at 2^4 = 16
        assert!(due_for_refresh(&sub_checked(1000, 4), 6, 1000 + 96 * H));
        assert!(due_for_refresh(&sub_checked(1000, 50), 6, 1000 + 96 * H));
        assert!(!due_for_refresh(&sub_checked(1000, 50), 6, 1000 + 95 * H));
    }

    #[test]
    fn due_backoff_is_capped_at_a_week() {
        assert!(!due_for_refresh(
            &sub_checked(1000, 10),
            24,
            1000 + MAX_BACKOFF_SECS - 1
        ));
        assert!(due_for_refresh(
            &sub_checked(1000, 10),
            24,
            1000 + MAX_BACKOFF_SECS
        ));
    }

    #[test]
    fn future_last_checked_is_due() {
        assert!(due_for_refresh(&sub_checked(5_000_000, 0), 6, 1000));
    }
}
