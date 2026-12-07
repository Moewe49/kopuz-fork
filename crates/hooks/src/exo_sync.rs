//! How to bring ExoPlayer's playlist in line with an edited queue.
//!
//! On Android the native player plays from the engine's own copy of the queue
//! (`android_exo`), where every ExoPlayer item's `mediaId` is its index in that
//! copy. When the UI edits the queue — add, play next, a song-radio blend, a
//! drag in the queue view — the copy must follow, or the UI maps the playing
//! index onto a different song (wrong title, wrong length, a progress bar that
//! runs off the end).
//!
//! Re-resolving and replacing the whole upcoming window on every edit was too
//! coarse: it re-buffered work ExoPlayer already had, wiped the upcoming items
//! when one resolve failed, and trusted the UI's index, which lags the player by
//! up to a poll interval — so the playing song could be queued again behind
//! itself. This module decides the smallest correct change instead. It is pure
//! (no Android, no Dioxus), so it is unit-tested on every platform.

/// What the engine has to do with ExoPlayer after a queue edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPlan {
    /// Nothing ExoPlayer holds changed (e.g. songs appended past the resolved
    /// window). Adopt the new list; at most top the window up.
    Adopt { index: usize },
    /// Upcoming items from `from` on changed. Drop ExoPlayer's items with
    /// `mediaId >= from` and refill from there; everything before stays
    /// buffered and keeps its (still correct) `mediaId`.
    TrimFrom { index: usize, from: usize },
    /// The playing song now sits at a different index (an insert or move before
    /// it) or is gone: every `mediaId` would be stale. Restart the new list at
    /// `index`, at the current position.
    Restart { index: usize },
}

/// Plan the sync.
///
/// * `old` / `old_index` / `resolved_upto`: the engine's copy, the index it is
///   playing (authoritative — it follows ExoPlayer, the UI trails it) and the
///   highest index already handed to ExoPlayer.
/// * `new` / `ui_index`: the edited queue in play order and the index the UI
///   believes is playing, used only as the starting point of the search.
///
/// Items are compared by key (the track path), so duplicates are told apart by
/// position: the search prefers `ui_index`, then the nearest match after it,
/// then before it.
pub fn plan_sync<K: PartialEq>(
    old: &[K],
    old_index: usize,
    resolved_upto: usize,
    new: &[K],
    ui_index: usize,
) -> SyncPlan {
    let last = new.len().saturating_sub(1);
    let Some(current) = old.get(old_index) else {
        return SyncPlan::Restart {
            index: ui_index.min(last),
        };
    };
    let Some(index) = find_near(new, current, ui_index) else {
        // The playing song was removed (the UI, a poll behind, saw it as
        // "next"). Carry on with whatever now follows it — the song after it in
        // the old queue — rather than the UI's index, which would replay a song
        // that already finished. Songs removed before it shift that place left.
        let removed_before = old[..old_index].iter().filter(|k| !new.contains(k)).count();
        return SyncPlan::Restart {
            index: (old_index - removed_before).min(last),
        };
    };
    // Indices before the current item must not shift either, or ExoPlayer's
    // `mediaId`s for them (prev) point at other songs.
    if index != old_index || old[..old_index] != new[..old_index] {
        return SyncPlan::Restart { index };
    }
    let handed = resolved_upto.max(old_index);
    match (old_index + 1..=handed).find(|&k| old.get(k) != new.get(k)) {
        Some(from) => SyncPlan::TrimFrom { index, from },
        None => SyncPlan::Adopt { index },
    }
}

/// Index of `key` in `items`, nearest to `start`: `start` itself, then forward,
/// then backward.
pub fn find_near<K: PartialEq>(items: &[K], key: &K, start: usize) -> Option<usize> {
    if items.get(start) == Some(key) {
        return Some(start);
    }
    let start = start.min(items.len());
    let forward = items[start..]
        .iter()
        .position(|k| k == key)
        .map(|p| start + p);
    forward.or_else(|| items[..start].iter().rposition(|k| k == key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appending_past_the_resolved_window_only_adopts() {
        let old = ["a", "b", "c"];
        let new = ["a", "b", "c", "d", "e"];
        assert_eq!(plan_sync(&old, 0, 2, &new, 0), SyncPlan::Adopt { index: 0 });
    }

    #[test]
    fn play_next_trims_from_the_slot_after_the_current_song() {
        let old = ["a", "b", "c", "d"];
        let new = ["a", "x", "b", "c", "d"];
        assert_eq!(
            plan_sync(&old, 0, 3, &new, 0),
            SyncPlan::TrimFrom { index: 0, from: 1 }
        );
    }

    #[test]
    fn a_blend_deep_in_the_window_keeps_the_items_before_it() {
        let old = ["a", "b", "c", "d", "e"];
        let new = ["a", "b", "c", "x", "d", "e"];
        assert_eq!(
            plan_sync(&old, 0, 4, &new, 0),
            SyncPlan::TrimFrom { index: 0, from: 3 }
        );
    }

    #[test]
    fn a_change_beyond_what_exoplayer_holds_only_adopts() {
        let old = ["a", "b", "c", "d", "e"];
        let new = ["a", "b", "c", "x", "d", "e"];
        // Only up to index 2 was handed over.
        assert_eq!(plan_sync(&old, 0, 2, &new, 0), SyncPlan::Adopt { index: 0 });
    }

    #[test]
    fn a_lagging_ui_index_is_corrected_to_the_engine_position() {
        // ExoPlayer already advanced to "b" (index 1); the UI still shows 0.
        let old = ["a", "b", "c"];
        let new = ["a", "b", "c", "d"];
        assert_eq!(plan_sync(&old, 1, 2, &new, 0), SyncPlan::Adopt { index: 1 });
    }

    #[test]
    fn a_lagging_ui_index_never_requeues_the_playing_song() {
        // Engine on "b"; the UI (still on "a") inserted "x" after "a".
        let old = ["a", "b", "c"];
        let new = ["a", "x", "b", "c"];
        // "b" moved from 1 to 2: every later mediaId shifts → restart at "b".
        assert_eq!(
            plan_sync(&old, 1, 2, &new, 0),
            SyncPlan::Restart { index: 2 }
        );
    }

    #[test]
    fn inserting_before_the_current_song_restarts_at_its_new_index() {
        let old = ["a", "b", "c"];
        let new = ["x", "a", "b", "c"];
        assert_eq!(
            plan_sync(&old, 1, 2, &new, 2),
            SyncPlan::Restart { index: 2 }
        );
    }

    #[test]
    fn swapping_two_played_songs_restarts_so_prev_stays_correct() {
        let old = ["a", "b", "c", "d"];
        let new = ["b", "a", "c", "d"];
        assert_eq!(
            plan_sync(&old, 2, 3, &new, 2),
            SyncPlan::Restart { index: 2 }
        );
    }

    #[test]
    fn removing_the_last_handed_song_trims_it() {
        let old = ["a", "b", "c"];
        let new = ["a", "b"];
        assert_eq!(
            plan_sync(&old, 0, 2, &new, 0),
            SyncPlan::TrimFrom { index: 0, from: 2 }
        );
    }

    #[test]
    fn duplicates_are_told_apart_by_position() {
        let old = ["a", "b", "a", "c"];
        let new = ["a", "b", "a", "x", "c"];
        // Playing the second "a" (index 2).
        assert_eq!(
            plan_sync(&old, 2, 3, &new, 2),
            SyncPlan::TrimFrom { index: 2, from: 3 }
        );
    }

    #[test]
    fn a_vanished_current_song_continues_with_the_song_after_it() {
        let old = ["a", "b", "c"];
        let new = ["a", "c"];
        assert_eq!(
            plan_sync(&old, 1, 2, &new, 1),
            SyncPlan::Restart { index: 1 }
        );
    }

    #[test]
    fn a_vanished_current_song_ignores_a_lagging_ui_index() {
        // Engine on "e" (4); the UI, still on "d" (3), removed "e" as "next".
        let old = ["a", "b", "c", "d", "e", "f"];
        let new = ["a", "b", "c", "d", "f"];
        // Must continue with "f" (new index 4), not replay "d".
        assert_eq!(
            plan_sync(&old, 4, 5, &new, 3),
            SyncPlan::Restart { index: 4 }
        );
    }

    #[test]
    fn a_vanished_current_song_accounts_for_removals_before_it() {
        // Playing "c" (2); "a" and "c" are removed, so "d" is now at index 1.
        let old = ["a", "b", "c", "d"];
        let new = ["b", "d"];
        assert_eq!(
            plan_sync(&old, 2, 3, &new, 0),
            SyncPlan::Restart { index: 1 }
        );
    }

    #[test]
    fn an_empty_engine_copy_restarts_clamped() {
        let old: [&str; 0] = [];
        let new = ["a", "b"];
        assert_eq!(
            plan_sync(&old, 0, 0, &new, 5),
            SyncPlan::Restart { index: 1 }
        );
    }
}
