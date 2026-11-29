//! Shared outcome reporting for "add tracks to a playlist" actions, so every
//! page tells the user what actually happened: how many tracks were added, how
//! many were skipped because the playlist already held them, or what failed.

use dioxus::prelude::*;
use reader::PlaylistStore;
use std::collections::HashSet;
use std::future::Future;

/// Display name of a local or server playlist, empty if the id is unknown.
pub fn playlist_name(store: &PlaylistStore, playlist_id: &str) -> String {
    store
        .jellyfin_playlists
        .iter()
        .find(|p| p.id == playlist_id)
        .map(|p| p.name.clone())
        .or_else(|| {
            store
                .playlists
                .iter()
                .find(|p| p.id == playlist_id)
                .map(|p| p.name.clone())
        })
        .unwrap_or_default()
}

/// What a finished batch boils down to.
#[derive(Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Nothing,
    Failed(String),
    AlreadyHeld { count: usize },
    Added { added: usize, skipped: usize },
}

#[derive(Default)]
pub struct PlaylistAddTally {
    playlist_id: String,
    playlist_name: String,
    added: usize,
    skipped: usize,
    first_error: Option<String>,
    /// Server item ids already in the playlist (bare ids, not `service:id` paths).
    known: HashSet<String>,
    newly_added: Vec<String>,
}

impl PlaylistAddTally {
    /// For a local playlist; use with [`Self::record_counts`].
    pub fn local(playlist_name: impl Into<String>) -> Self {
        Self {
            playlist_name: playlist_name.into(),
            ..Self::default()
        }
    }

    /// For a server playlist; use with [`Self::add`].
    ///
    /// Duplicate detection relies on the playlist's track ids having been
    /// fetched. If they never were, nothing is known and everything is added,
    /// like before.
    pub fn for_server(store: &PlaylistStore, playlist_id: &str) -> Self {
        let known = store
            .jellyfin_playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| p.tracks.iter().cloned().collect())
            .unwrap_or_default();
        Self {
            playlist_id: playlist_id.to_string(),
            known,
            ..Self::local(playlist_name(store, playlist_id))
        }
    }

    pub fn record(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.added += 1,
            Err(e) => {
                self.first_error.get_or_insert(e);
            }
        }
    }

    pub fn record_counts(&mut self, (added, skipped): (usize, usize)) {
        self.added += added;
        self.skipped += skipped;
    }

    /// Runs `add` unless the playlist already holds `item_id`. The future is
    /// lazy, so a skipped one never touches the network.
    pub async fn add<F>(&mut self, item_id: &str, add: F)
    where
        F: Future<Output = Result<(), String>>,
    {
        if self.known.contains(item_id) {
            self.skipped += 1;
            return;
        }
        let result = add.await;
        if result.is_ok() {
            self.known.insert(item_id.to_string());
            self.newly_added.push(item_id.to_string());
        }
        self.record(result);
    }

    /// Mirrors successful server adds into the local store so repeated adds are
    /// deduplicated and the playlist view updates without a resync.
    pub fn sync_store(&self, mut store: Signal<PlaylistStore>) {
        if self.newly_added.is_empty() {
            return;
        }
        let mut store = store.write();
        if let Some(pl) = store
            .jellyfin_playlists
            .iter_mut()
            .find(|p| p.id == self.playlist_id)
        {
            for id in &self.newly_added {
                if !pl.tracks.contains(id) {
                    pl.tracks.push(id.clone());
                }
            }
        }
    }

    pub fn outcome(&self) -> AddOutcome {
        match (&self.first_error, self.added, self.skipped) {
            (Some(e), _, _) => AddOutcome::Failed(e.clone()),
            (None, 0, 0) => AddOutcome::Nothing,
            (None, 0, n) => AddOutcome::AlreadyHeld { count: n },
            (None, added, skipped) => AddOutcome::Added { added, skipped },
        }
    }

    /// Message for the outcome, or `None` if nothing was attempted.
    pub fn message(&self) -> Option<String> {
        let playlist = ("playlist", self.playlist_name.clone());
        match self.outcome() {
            AddOutcome::Nothing => None,
            AddOutcome::Failed(error) => {
                Some(i18n::t_with("playlist_add_failed", &[("error", error)]))
            }
            AddOutcome::AlreadyHeld { count } => {
                let key = if count == 1 {
                    "playlist_track_already_holds"
                } else {
                    "playlist_already_holds"
                };
                Some(i18n::t_with(key, &[playlist]))
            }
            AddOutcome::Added { added, skipped } => {
                let key = if added == 1 {
                    "playlist_track_added"
                } else {
                    "playlist_tracks_added"
                };
                let mut msg = i18n::t_with(key, &[("count", added.to_string()), playlist]);
                if skipped > 0 {
                    msg.push(' ');
                    msg.push_str(&i18n::t_with(
                        "playlist_tracks_skipped",
                        &[("count", skipped.to_string())],
                    ));
                }
                Some(msg)
            }
        }
    }

    pub fn report(&self) {
        if let Some(msg) = self.message() {
            crate::toast::show_toast(msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_attempted_has_no_message() {
        assert_eq!(PlaylistAddTally::default().outcome(), AddOutcome::Nothing);
        assert!(PlaylistAddTally::default().message().is_none());
    }

    #[test]
    fn only_skipped_is_already_held() {
        let mut t = PlaylistAddTally::default();
        t.record_counts((0, 3));
        assert_eq!(t.outcome(), AddOutcome::AlreadyHeld { count: 3 });
    }

    #[test]
    fn mixed_reports_both_counts() {
        let mut t = PlaylistAddTally::default();
        t.record_counts((2, 1));
        assert_eq!(
            t.outcome(),
            AddOutcome::Added {
                added: 2,
                skipped: 1
            }
        );
    }

    #[test]
    fn error_wins() {
        let mut t = PlaylistAddTally::default();
        t.record_counts((2, 1));
        t.record(Err("boom".into()));
        assert_eq!(t.outcome(), AddOutcome::Failed("boom".into()));
    }

    #[test]
    fn server_add_skips_known_ids_without_running_the_future() {
        let mut t = PlaylistAddTally::default();
        t.known.insert("a".into());
        let ran = std::cell::RefCell::new(Vec::new());
        block_on(async {
            t.add("a", async {
                ran.borrow_mut().push("a");
                Ok(())
            })
            .await;
            t.add("b", async {
                ran.borrow_mut().push("b");
                Ok(())
            })
            .await;
            t.add("b", async {
                ran.borrow_mut().push("b2");
                Ok(())
            })
            .await;
        });
        assert_eq!(*ran.borrow(), vec!["b"]);
        assert_eq!(
            t.outcome(),
            AddOutcome::Added {
                added: 1,
                skipped: 2
            }
        );
        assert_eq!(t.newly_added, vec!["b".to_string()]);
    }

    /// Minimal executor: these futures never actually suspend.
    fn block_on<F: Future<Output = ()>>(f: F) {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(f.as_mut().poll(&mut cx), Poll::Ready(())));
    }
}
