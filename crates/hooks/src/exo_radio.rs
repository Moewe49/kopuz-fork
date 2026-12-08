//! Decisions behind the Android engine's ahead-of-time autoradio.
//!
//! When the playing item is the LAST one the engine knows about, ExoPlayer has
//! no next item: the car / notification Next does nothing, and once the song
//! ends the engine has to fetch a continuation from cold (an audible gap). The
//! engine therefore fetches the radio continuation while the last song is still
//! playing and APPENDS it behind the current item.
//!
//! The fetch itself is network + JNI and lives in `android_exo`; what is decided
//! here is pure (no Android, no Dioxus) so it is unit-tested on every platform:
//! when a fetch is due, whether a finished fetch may still be applied, and how
//! two pending UI queue updates combine.

/// A queue change the engine made on its own, for the UI driver to adopt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueUpdate<T> {
    /// The engine started over with this queue (end-of-queue fallback): the UI
    /// queue becomes exactly this and playback is at its first item.
    Replace(Vec<T>),
    /// The engine appended these items behind what it already had: the UI keeps
    /// its queue and its current song and just adds them.
    Append(Vec<T>),
}

/// Is `index` the final item of a `len`-long queue?
pub fn is_last(index: usize, len: usize) -> bool {
    len > 0 && index + 1 >= len
}

/// Signature of a queue's tail (length + last path). It changes whenever the
/// queue grows, shrinks or ends on another song, which is what invalidates a
/// fetch made for the old tail.
pub fn seed_key(len: usize, last_path: &str) -> String {
    format!("{len}:{last_path}")
}

/// What [`fetch_due`] decides on.
pub struct FetchState<'a> {
    /// Autoradio is switched on.
    pub enabled: bool,
    /// The engine has a live session (not stopped).
    pub session_active: bool,
    /// Index of the playing item and length of the engine's queue.
    pub index: usize,
    pub len: usize,
    /// [`seed_key`] of the current queue.
    pub key: &'a str,
    /// The tail a fetch was already started for, if any.
    pub attempted: Option<&'a str>,
    /// A fetch is running right now.
    pub inflight: bool,
}

/// Should a continuation fetch start now? Once per last-track: a tail that was
/// already fetched for (successfully or not) is not fetched again — the
/// end-of-queue fallback covers a failed fetch.
pub fn fetch_due(s: &FetchState<'_>) -> bool {
    s.enabled
        && s.session_active
        && !s.inflight
        && is_last(s.index, s.len)
        && s.attempted != Some(s.key)
}

/// May a finished fetch (made for `ready_key`) be appended to the queue as it is
/// now? Only if the tail is still the one it was fetched for and the playing
/// item is still the last — any queue edit in between changes the tail and so
/// wins over the fetch.
pub fn append_applicable(
    enabled: bool,
    ready_key: &str,
    now_key: &str,
    index: usize,
    len: usize,
) -> bool {
    enabled && ready_key == now_key && is_last(index, len)
}

/// Fold a new engine queue update into one the driver has not read yet.
/// A replace always wins over what came before (it restarted the queue); an
/// append extends whichever update is pending, so the driver sees one coherent
/// change however many happened between its ticks.
pub fn merge_ui_update<T>(
    pending: Option<QueueUpdate<T>>,
    incoming: QueueUpdate<T>,
) -> QueueUpdate<T> {
    match (pending, incoming) {
        (_, replace @ QueueUpdate::Replace(_)) => replace,
        (None, append) => append,
        (Some(QueueUpdate::Replace(mut q)), QueueUpdate::Append(extra)) => {
            q.extend(extra);
            QueueUpdate::Replace(q)
        }
        (Some(QueueUpdate::Append(mut q)), QueueUpdate::Append(extra)) => {
            q.extend(extra);
            QueueUpdate::Append(q)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state<'a>(
        index: usize,
        len: usize,
        key: &'a str,
        attempted: Option<&'a str>,
    ) -> FetchState<'a> {
        FetchState {
            enabled: true,
            session_active: true,
            index,
            len,
            key,
            attempted,
            inflight: false,
        }
    }

    #[test]
    fn last_item_detection() {
        assert!(is_last(0, 1));
        assert!(is_last(4, 5));
        assert!(!is_last(3, 5));
        assert!(!is_last(0, 0));
    }

    #[test]
    fn fetch_is_due_on_the_last_item() {
        assert!(fetch_due(&state(0, 1, "1:a", None)));
        assert!(fetch_due(&state(4, 5, "5:e", None)));
    }

    #[test]
    fn fetch_is_not_due_while_items_remain() {
        assert!(!fetch_due(&state(2, 5, "5:e", None)));
    }

    #[test]
    fn fetch_fires_once_per_tail() {
        assert!(!fetch_due(&state(4, 5, "5:e", Some("5:e"))));
        // The queue grew (radio appended / user added): a new tail is due again
        // once playback reaches its end.
        assert!(fetch_due(&state(6, 7, "7:g", Some("5:e"))));
    }

    #[test]
    fn fetch_respects_switches_and_inflight() {
        let mut s = state(0, 1, "1:a", None);
        s.enabled = false;
        assert!(!fetch_due(&s));
        let mut s = state(0, 1, "1:a", None);
        s.session_active = false;
        assert!(!fetch_due(&s));
        let mut s = state(0, 1, "1:a", None);
        s.inflight = true;
        assert!(!fetch_due(&s));
    }

    #[test]
    fn empty_queue_never_fetches() {
        assert!(!fetch_due(&state(0, 0, "0:", None)));
    }

    #[test]
    fn append_applies_to_the_tail_it_was_fetched_for() {
        assert!(append_applicable(true, "5:e", "5:e", 4, 5));
    }

    #[test]
    fn a_queue_edit_during_the_fetch_wins() {
        // Appended a song meanwhile: different length → drop the radio.
        assert!(!append_applicable(true, "5:e", "6:f", 4, 6));
        // Same length but a different last song.
        assert!(!append_applicable(true, "5:e", "5:x", 4, 5));
    }

    #[test]
    fn append_needs_the_last_item_and_autoradio() {
        assert!(!append_applicable(true, "5:e", "5:e", 2, 5));
        assert!(!append_applicable(false, "5:e", "5:e", 4, 5));
    }

    #[test]
    fn seed_key_tracks_length_and_tail() {
        assert_ne!(seed_key(3, "a"), seed_key(4, "a"));
        assert_ne!(seed_key(3, "a"), seed_key(3, "b"));
        assert_eq!(seed_key(3, "a"), seed_key(3, "a"));
    }

    #[test]
    fn append_extends_a_pending_append_or_replace() {
        use QueueUpdate::*;
        assert_eq!(merge_ui_update(None, Append(vec![1])), Append(vec![1]));
        assert_eq!(
            merge_ui_update(Some(Append(vec![1])), Append(vec![2])),
            Append(vec![1, 2])
        );
        assert_eq!(
            merge_ui_update(Some(Replace(vec![1])), Append(vec![2])),
            Replace(vec![1, 2])
        );
    }

    #[test]
    fn replace_supersedes_anything_pending() {
        use QueueUpdate::*;
        assert_eq!(
            merge_ui_update(Some(Append(vec![1])), Replace(vec![9])),
            Replace(vec![9])
        );
        assert_eq!(merge_ui_update(None, Replace(vec![9])), Replace(vec![9]));
    }
}
