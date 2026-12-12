//! Background upkeep for podcasts (SP-H5): periodic feed refresh, auto-download of new
//! episodes and auto-delete of played downloads.
//!
//! All decisions are pure functions ([`feeds_due`], [`pick_auto_downloads`],
//! [`pick_deletions`]) that are unit tested below; the task ([`use_spoken_tasks`]) is a
//! thin loop that asks them what to do and does it, one step at a time:
//!
//! * feeds are refreshed one after the other (at most [`MAX_REFRESH_PER_TICK`] per tick),
//! * downloads run one at a time (at most [`MAX_AUTO_DOWNLOADS_PER_FEED`] per feed and
//!   refresh),
//! * with "refresh manually" (interval 0) nothing is fetched at all.
//!
//! Only the active profile is touched. Every step re-checks that the profile did not
//! change meanwhile; results of a stale step are dropped. Files are only deleted when
//! [`downloaded_file_path`] yields a path that lies inside the download root.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use config::podcast::{Episode, EpisodeProgress, Subscription};
use config::spoken::{SpokenProgress, SpokenSettings};
use reader::podcast::merge::due_for_refresh;
use reader::podcast::paths::episode_file_name;
use reader::podcast::state::{auto_delete_policy, progress_key, should_delete_download};

use crate::use_spoken::{SpokenStore, downloaded_file_path};

/// Pause between two passes of the task.
pub const TICK_SECS: u64 = 15 * 60;
/// Delay before the first pass (lets the store load, keeps start-up quiet).
pub const START_DELAY_SECS: u64 = 30;
/// Feeds refreshed per pass at most (the rest follows in the next pass).
pub const MAX_REFRESH_PER_TICK: usize = 10;
/// Newest new episodes per feed that are downloaded automatically after one refresh.
pub const MAX_AUTO_DOWNLOADS_PER_FEED: usize = 3;
/// Size cap of one automatic download (same as the manual download).
pub const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

// ============================================================================
// Pure decisions
// ============================================================================

/// Ids of the feeds that should be refreshed now (`due_for_refresh`), in list order,
/// at most `limit`. Empty when the interval is 0 (manual only).
pub fn feeds_due(
    subs: &[Subscription],
    interval_hours: u32,
    now: u64,
    limit: usize,
) -> Vec<String> {
    subs.iter()
        .filter(|s| due_for_refresh(s, interval_hours, now))
        .take(limit)
        .map(|s| s.id.clone())
        .collect()
}

/// Which of the `new_ids` should be downloaded: only for feeds with `auto_download`,
/// only episodes that are in the list, have an enclosure URL, are not played and have
/// no download yet; newest first (the list order), at most `limit`.
pub fn pick_auto_downloads(
    sub: &Subscription,
    episodes: &[Episode],
    new_ids: &[String],
    progress: &SpokenProgress,
    limit: usize,
) -> Vec<Episode> {
    if !sub.auto_download {
        return Vec::new();
    }
    let wanted: HashSet<&str> = new_ids.iter().map(String::as_str).collect();
    episodes
        .iter()
        .filter(|ep| wanted.contains(ep.id.as_str()) && !ep.enclosure_url.is_empty())
        .filter(|ep| {
            progress
                .episodes
                .get(&progress_key(&sub.id, &ep.id))
                .is_none_or(|p| !p.played && p.download.is_none())
        })
        .take(limit)
        .cloned()
        .collect()
}

/// A downloaded file to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    pub feed_id: String,
    pub episode_id: String,
    pub path: PathBuf,
}

/// Downloads that `should_delete_download` wants gone now. A path is only returned when
/// `downloaded_file_path` accepts the recorded name and the result lies inside `root`.
pub fn pick_deletions(
    subs: &[Subscription],
    progress: &SpokenProgress,
    settings: &SpokenSettings,
    root: &Path,
    profile_id: &str,
    now: u64,
) -> Vec<Deletion> {
    let mut out = Vec::new();
    for sub in subs {
        let policy = auto_delete_policy(settings, sub);
        if !policy.enabled {
            continue;
        }
        let prefix = format!("spoken:podcast:{}:", sub.id);
        for (key, prog) in &progress.episodes {
            let Some(episode_id) = key.strip_prefix(&prefix) else {
                continue;
            };
            if !should_delete_download(prog, &policy, now) {
                continue;
            }
            let Some(path) = downloaded_file_path(root, profile_id, &sub.id, prog) else {
                continue;
            };
            if !path.starts_with(root) {
                continue;
            }
            out.push(Deletion {
                feed_id: sub.id.clone(),
                episode_id: episode_id.to_string(),
                path,
            });
        }
    }
    out.sort_by(|a, b| (&a.feed_id, &a.episode_id).cmp(&(&b.feed_id, &b.episode_id)));
    out
}

/// Episodes that must survive the per-feed limit while refreshing (downloaded, started
/// or played).
pub fn protected_ids(
    feed_id: &str,
    episodes: &[Episode],
    progress: &SpokenProgress,
) -> HashSet<String> {
    let touched = |p: &EpisodeProgress| p.download.is_some() || p.played || p.position_secs > 0;
    episodes
        .iter()
        .filter(|ep| {
            progress
                .episodes
                .get(&progress_key(feed_id, &ep.id))
                .is_some_and(touched)
        })
        .map(|ep| ep.id.clone())
        .collect()
}

// ============================================================================
// The task
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
mod runner {
    use std::time::Duration;

    use config::podcast::DownloadedFile;
    use config::spoken::SpokenPaths;
    use server::podcast::{RefreshOutcome, build_client, download_enclosure, refresh_feed};

    use dioxus::prelude::ReadableExt;

    use super::*;

    /// Is the store still showing `profile_id`, fully loaded?
    fn same_profile(store: &SpokenStore, profile_id: &str) -> bool {
        *store.loaded.peek() && store.profile_id() == profile_id
    }

    /// Refreshes one feed like the manual refresh. `Some(new episode ids)` when the
    /// result was stored, `None` when the profile changed or the feed is gone.
    async fn refresh_one(
        store: SpokenStore,
        client: &reqwest::Client,
        profile_id: &str,
        feed_id: &str,
    ) -> Option<Vec<String>> {
        let sub = store.subscription(feed_id)?;
        let existing = store
            .episodes
            .peek()
            .get(feed_id)
            .cloned()
            .unwrap_or_default();
        let protected = protected_ids(feed_id, &existing, &store.progress.peek());
        let outcome = refresh_feed(
            client,
            &sub,
            &existing,
            &protected,
            &store.settings(),
            config::plays::now_secs(),
        )
        .await;
        if !same_profile(&store, profile_id) || store.subscription(feed_id).is_none() {
            return None;
        }
        let (subscription, episodes, new_ids) = match outcome {
            RefreshOutcome::Updated {
                subscription,
                episodes,
                new_ids,
            } => (subscription, Some(episodes), new_ids),
            RefreshOutcome::NotModified { subscription } => (subscription, None, Vec::new()),
            RefreshOutcome::Failed {
                subscription,
                error,
            } => {
                tracing::debug!("spoken tasks: refresh failed: {error}");
                (subscription, None, Vec::new())
            }
        };
        store.update_subscriptions(|subs| {
            if let Some(slot) = subs.iter_mut().find(|s| s.id == subscription.id) {
                *slot = subscription;
            }
        });
        if let Some(episodes) = episodes {
            store.set_episodes(feed_id, episodes);
        }
        Some(new_ids)
    }

    async fn download_one(
        store: SpokenStore,
        client: &reqwest::Client,
        profile_id: &str,
        feed_id: &str,
        ep: &Episode,
    ) {
        let Some(dir) = SpokenPaths::download_dir(&store.download_root(), profile_id, feed_id)
        else {
            return;
        };
        let file_name = episode_file_name(ep);
        let dest = dir.join(&file_name);
        let result = download_enclosure(
            client,
            &ep.enclosure_url,
            &dest,
            MAX_DOWNLOAD_BYTES,
            &|_, _| {},
        )
        .await;
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::debug!("spoken tasks: auto download failed: {e}");
                return;
            }
        };
        // Profile switched or unsubscribed meanwhile: do not leave the file behind.
        if !same_profile(&store, profile_id) || store.subscription(feed_id).is_none() {
            let _ = std::fs::remove_file(&dest);
            return;
        }
        let prev = store.episode_progress(feed_id, &ep.id).unwrap_or_default();
        store.set_episode_progress(
            feed_id,
            &ep.id,
            EpisodeProgress {
                download: Some(DownloadedFile {
                    file_name,
                    bytes,
                    downloaded_at: config::plays::now_secs(),
                }),
                ..prev
            },
        );
    }

    async fn delete_played(store: SpokenStore, profile_id: &str) {
        let subs = store.subscriptions.peek().clone();
        let progress = store.progress.peek().clone();
        let root = store.download_root();
        let now = config::plays::now_secs();
        let deletions = pick_deletions(&subs, &progress, &store.settings(), &root, profile_id, now);
        for d in deletions {
            if !same_profile(&store, profile_id) {
                return;
            }
            let path = d.path.clone();
            let removed = tokio::task::spawn_blocking(move || match std::fs::remove_file(&path) {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            })
            .await
            .unwrap_or(false);
            if !removed || !same_profile(&store, profile_id) {
                continue;
            }
            // Re-read: the progress may have moved on while the file was removed.
            if let Some(current) = store.episode_progress(&d.feed_id, &d.episode_id) {
                store.set_episode_progress(
                    &d.feed_id,
                    &d.episode_id,
                    EpisodeProgress {
                        download: None,
                        ..current
                    },
                );
            }
        }
    }

    /// One pass: delete, refresh what is due, download what is new.
    async fn tick(store: SpokenStore) {
        if !*store.loaded.peek() {
            return;
        }
        let profile_id = store.profile_id();
        delete_played(store, &profile_id).await;

        let settings = store.settings();
        let due = feeds_due(
            &store.subscriptions.peek(),
            settings.refresh_interval_hours,
            config::plays::now_secs(),
            MAX_REFRESH_PER_TICK,
        );
        if due.is_empty() {
            return;
        }
        let Ok(client) = build_client() else {
            return;
        };
        for feed_id in due {
            if !same_profile(&store, &profile_id) {
                return;
            }
            let Some(new_ids) = refresh_one(store, &client, &profile_id, &feed_id).await else {
                continue;
            };
            let Some(sub) = store.subscription(&feed_id) else {
                continue;
            };
            let episodes = store
                .episodes
                .peek()
                .get(&feed_id)
                .cloned()
                .unwrap_or_default();
            let picks = pick_auto_downloads(
                &sub,
                &episodes,
                &new_ids,
                &store.progress.peek(),
                MAX_AUTO_DOWNLOADS_PER_FEED,
            );
            for ep in picks {
                if !same_profile(&store, &profile_id) {
                    return;
                }
                download_one(store, &client, &profile_id, &feed_id, &ep).await;
            }
        }
    }

    pub async fn run(store: SpokenStore) {
        tokio::time::sleep(Duration::from_secs(START_DELAY_SECS)).await;
        loop {
            tick(store).await;
            tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
        }
    }
}

/// Starts the background upkeep for the lifetime of the calling component (the root).
/// Call once, after `use_spoken`.
#[cfg(not(target_arch = "wasm32"))]
pub fn use_spoken_tasks(store: SpokenStore) {
    use_future(move || async move { runner::run(store).await });
}

/// Web build: no background work.
#[cfg(target_arch = "wasm32")]
pub fn use_spoken_tasks(_store: SpokenStore) {}

#[cfg(not(target_arch = "wasm32"))]
use dioxus::prelude::use_future;

#[cfg(test)]
mod tests {
    use super::*;
    use config::podcast::DownloadedFile;

    const NOW: u64 = 1_000_000;
    const H: u64 = 3600;

    fn sub(id: &str) -> Subscription {
        Subscription {
            id: id.into(),
            ..Default::default()
        }
    }

    fn ep(id: &str) -> Episode {
        Episode {
            id: id.into(),
            enclosure_url: format!("https://example.com/{id}.mp3"),
            ..Default::default()
        }
    }

    fn played_download(name: &str, played_at: Option<u64>) -> EpisodeProgress {
        EpisodeProgress {
            played: true,
            played_at,
            download: Some(DownloadedFile {
                file_name: name.into(),
                bytes: 1,
                downloaded_at: 0,
            }),
            ..Default::default()
        }
    }

    fn progress_of(feed: &str, ep_id: &str, p: EpisodeProgress) -> SpokenProgress {
        let mut sp = SpokenProgress::default();
        sp.episodes.insert(progress_key(feed, ep_id), p);
        sp
    }

    #[test]
    fn manual_interval_refreshes_nothing() {
        let subs = vec![sub("a"), sub("b")];
        assert!(feeds_due(&subs, 0, NOW, 10).is_empty());
    }

    #[test]
    fn due_feeds_are_limited_and_in_order() {
        let mut fresh = sub("fresh");
        fresh.last_checked = NOW - 1;
        let subs = vec![sub("a"), fresh, sub("b"), sub("c")];
        assert_eq!(feeds_due(&subs, 6, NOW, 2), vec!["a", "b"]);
        assert_eq!(feeds_due(&subs, 6, NOW, 10), vec!["a", "b", "c"]);
        let mut old = sub("old");
        old.last_checked = NOW - 6 * H;
        assert_eq!(feeds_due(&[old], 6, NOW, 10), vec!["old"]);
    }

    #[test]
    fn auto_download_needs_the_flag() {
        let s = sub("a");
        let eps = vec![ep("1")];
        let none = pick_auto_downloads(&s, &eps, &["1".into()], &SpokenProgress::default(), 3);
        assert!(none.is_empty());
    }

    #[test]
    fn auto_download_picks_only_new_unplayed_undownloaded_newest_first() {
        let mut s = sub("a");
        s.auto_download = true;
        let eps = vec![ep("5"), ep("4"), ep("3"), ep("2"), ep("1"), {
            let mut e = ep("0");
            e.enclosure_url.clear();
            e
        }];
        let new_ids: Vec<String> = ["5", "4", "3", "2", "0"].map(String::from).into();
        let mut progress = progress_of("a", "4", played_download("x.mp3", None));
        progress
            .episodes
            .insert(progress_key("a", "3"), EpisodeProgress::default());
        let picked = pick_auto_downloads(&s, &eps, &new_ids, &progress, 2);
        let ids: Vec<&str> = picked.iter().map(|e| e.id.as_str()).collect();
        // "4" is played+downloaded, "1" is not new, "0" has no URL; limit 2.
        assert_eq!(ids, vec!["5", "3"]);
    }

    #[test]
    fn deletion_respects_policy_grace_and_feed_override() {
        let root = Path::new("/dl");
        let progress = progress_of("a", "1", played_download("e.mp3", Some(NOW - 2 * H)));
        let subs = vec![sub("a")];
        let mut settings = SpokenSettings::default();

        // Disabled globally.
        assert!(pick_deletions(&subs, &progress, &settings, root, "default", NOW).is_empty());

        // Enabled, grace passed.
        settings.auto_delete_played = true;
        settings.auto_delete_grace_hours = 1;
        let d = pick_deletions(&subs, &progress, &settings, root, "default", NOW);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].episode_id, "1");
        assert_eq!(d[0].path, root.join("default").join("a").join("e.mp3"));

        // Grace not over.
        settings.auto_delete_grace_hours = 3;
        assert!(pick_deletions(&subs, &progress, &settings, root, "default", NOW).is_empty());

        // Feed override switches it off / on.
        settings.auto_delete_grace_hours = 0;
        let mut off = sub("a");
        off.auto_delete_played = Some(false);
        assert!(pick_deletions(&[off], &progress, &settings, root, "default", NOW).is_empty());
        settings.auto_delete_played = false;
        let mut on = sub("a");
        on.auto_delete_played = Some(true);
        assert_eq!(
            pick_deletions(&[on], &progress, &settings, root, "default", NOW).len(),
            1
        );
    }

    #[test]
    fn deletion_never_leaves_the_download_root() {
        let root = Path::new("/dl");
        let mut settings = SpokenSettings::default();
        settings.auto_delete_played = true;
        let subs = vec![sub("a")];
        for bad in ["../x.mp3", "..", "a/b.mp3", "/etc/passwd", "c:\\x.mp3", ""] {
            let progress = progress_of("a", "1", played_download(bad, None));
            assert!(
                pick_deletions(&subs, &progress, &settings, root, "default", NOW).is_empty(),
                "{bad}"
            );
        }
        // A bad profile id gives no path either.
        let progress = progress_of("a", "1", played_download("e.mp3", None));
        assert!(pick_deletions(&subs, &progress, &settings, root, "..", NOW).is_empty());
        // Progress of an unsubscribed feed is ignored.
        let other = progress_of("zzz", "1", played_download("e.mp3", None));
        assert!(pick_deletions(&subs, &other, &settings, root, "default", NOW).is_empty());
    }

    #[test]
    fn unplayed_downloads_are_kept() {
        let root = Path::new("/dl");
        let mut settings = SpokenSettings::default();
        settings.auto_delete_played = true;
        let mut p = played_download("e.mp3", None);
        p.played = false;
        let progress = progress_of("a", "1", p);
        assert!(pick_deletions(&[sub("a")], &progress, &settings, root, "default", NOW).is_empty());
    }

    #[test]
    fn protected_ids_cover_touched_episodes() {
        let eps = vec![ep("1"), ep("2"), ep("3")];
        let mut progress = progress_of("a", "1", played_download("e.mp3", None));
        progress.episodes.insert(
            progress_key("a", "2"),
            EpisodeProgress {
                position_secs: 5,
                ..Default::default()
            },
        );
        let ids = protected_ids("a", &eps, &progress);
        assert!(ids.contains("1") && ids.contains("2") && !ids.contains("3"));
    }
}
