//! Gapless hand-over on the in-process (cpal) engine.
//!
//! About [`LEAD_SECS`] before the playing track ends, the controller opens the next
//! queue entry and gives it to the engine with `Player::queue_next`. The engine chains
//! it into the running audio stream at natural EOF and wakes the player task, which calls
//! [`PlayerController::commit_gapless_advance`] to do the same bookkeeping a natural
//! transition does (queue index, history, scrobble, metadata) without calling `play()`.
//!
//! Only local files and offline-downloaded tracks qualify; streams still go through the
//! normal path. (Android plays through ExoPlayer and never builds this module.)
//!
//! The decisions are plain functions at the top of the file so they can be tested
//! without a virtual DOM or an audio device.

use super::{LoopMode, PlayerController, QueuedGapless};
use crate::spoken_policy::gapless_allowed_for;
use dioxus::{logger::tracing, prelude::*};
use player::decoder;
use player::player::NowPlayingMeta;
use reader::Track;
use std::time::Duration;

/// How long before the end of the playing track the next one is opened and queued.
pub(crate) const LEAD_SECS: u64 = 10;

/// What kind of source a queue path is, as far as gapless playback is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NextSource {
    /// A file on disk.
    Local,
    /// A server item (`jellyfin:<id>:…`); gapless only when an offline copy exists.
    Server { id: String },
    /// Live radio: never chained.
    Radio,
    /// Podcast episode (`podcast:<feed>:<episode>`): resolved to a file or a stream when it
    /// starts, never chained.
    Podcast,
}

/// Mirrors the scheme handling of `play_track_local_engine`.
pub(super) fn classify_source(path: &str) -> NextSource {
    let mut parts = path.split(':');
    let scheme = parts.next().unwrap_or_default().to_ascii_lowercase();
    match scheme.as_str() {
        "radio" => NextSource::Radio,
        "podcast" => NextSource::Podcast,
        "jellyfin" | "subsonic" | "custom" | "ytmusic" | "soundcloud" => NextSource::Server {
            id: parts.next().unwrap_or("").to_string(),
        },
        _ => NextSource::Local,
    }
}

/// Settings and mode that allow gapless chaining at all. "Repeat one" restarts the same
/// track through the normal path, and crossfade owns the transition when it is on.
pub(super) fn gapless_wanted(enabled: bool, crossfade_seconds: u8, loop_mode: LoopMode) -> bool {
    enabled && crossfade_seconds == 0 && loop_mode != LoopMode::Track
}

/// The track is known-length, not a stream, and within [`LEAD_SECS`] of its end.
pub(super) fn within_lead(duration_secs: u64, pos_secs: u64) -> bool {
    duration_secs > 0
        && duration_secs != u64::MAX
        && duration_secs.saturating_sub(pos_secs) <= LEAD_SECS
}

/// Play-order index that follows `current`, the way `play_next` picks it. `None` at the
/// end of a non-looping queue, for an empty queue and for "repeat one".
pub(super) fn next_play_index(
    current: usize,
    queue_len: usize,
    loop_mode: LoopMode,
) -> Option<usize> {
    if queue_len == 0 || loop_mode == LoopMode::Track {
        return None;
    }
    if current + 1 < queue_len {
        Some(current + 1)
    } else if loop_mode == LoopMode::Queue {
        Some(0)
    } else {
        None
    }
}

/// Whether the recorded hand-over still describes what would play next.
pub(super) fn queued_matches(
    queued: &QueuedGapless,
    generation: usize,
    current: usize,
    expected_next: Option<usize>,
    expected_path: Option<&str>,
) -> bool {
    queued.generation == generation
        && queued.current_idx == current
        && expected_next == Some(queued.next_idx)
        && expected_path == Some(queued.path.as_str())
}

/// Where the track the engine chained sits in the play order now. Prefers the expected
/// successor, then the next occurrence after `current`, then any occurrence — the queue
/// may have been edited after the engine already took the track.
pub(super) fn locate_queued(
    paths: &[String],
    current: usize,
    expected: Option<usize>,
    queued_path: &str,
) -> Option<usize> {
    if let Some(e) = expected
        && paths.get(e).is_some_and(|p| p == queued_path)
    {
        return Some(e);
    }
    paths
        .iter()
        .enumerate()
        .skip(current + 1)
        .find(|(_, p)| p.as_str() == queued_path)
        .map(|(i, _)| i)
        .or_else(|| paths.iter().position(|p| p == queued_path))
}

impl PlayerController {
    /// Called every player-task tick while a local-engine track plays. Keeps exactly one
    /// next track queued in the engine when gapless applies, and takes it back when
    /// something that decides "what plays next" changed.
    pub(crate) fn maintain_gapless(&mut self, pos_secs: u64, duration_secs: u64, sleep_eot: bool) {
        let (enabled, crossfade) = {
            let config = self.config.peek();
            (config.gapless, config.crossfade_seconds)
        };
        let loop_mode = *self.loop_mode.peek();
        let generation = *self.play_generation.peek();
        let current = *self.current_queue_index.peek();
        let queue_len = self.queue.peek().len();
        let expected_next = next_play_index(current, queue_len, loop_mode);
        let expected_path = expected_next
            .and_then(|idx| self.get_track_at(idx))
            .map(|t| Self::track_key(&t));
        // Never chain into or out of a podcast / audiobook (progress, speed and resume are
        // set up per item when it starts).
        let wanted = !sleep_eot
            && gapless_wanted(enabled, crossfade, loop_mode)
            && gapless_allowed_for(
                enabled,
                self.spoken_kind_at(current),
                expected_next.and_then(|idx| self.spoken_kind_at(idx)),
            );

        let recorded = self.gapless_queued.peek().clone();
        if let Some(queued) = recorded {
            let still_current = wanted
                && queued_matches(
                    &queued,
                    generation,
                    current,
                    expected_next,
                    expected_path.as_deref(),
                );
            if still_current {
                // A queued track the engine no longer holds (seek, session restart, failed
                // open) is dropped here so it can be queued again; a failed attempt stays
                // recorded so it is not retried every tick.
                if queued.skipped || self.player.peek().has_queued_next() {
                    return;
                }
            } else {
                let retracted = self.player.peek().clear_queued_next();
                // If the engine already chained it the record stays, so the commit can
                // still find the right queue entry.
                if !retracted && self.player.peek().has_queued_next() {
                    return;
                }
            }
            self.gapless_queued.set(None);
        }

        if !wanted
            || !within_lead(duration_secs, pos_secs)
            || *self.is_loading.peek()
            || *self.skip_in_progress.peek()
        {
            return;
        }
        let (Some(next_idx), Some(path)) = (expected_next, expected_path) else {
            return;
        };
        let Some(track) = self.get_track_at(next_idx) else {
            return;
        };

        let queued = self.queue_next_in_engine(next_idx, &track, current, generation, &path);
        self.gapless_queued.set(Some(queued));
    }

    /// Opens `track` and hands it to the engine. The returned record is `skipped` when the
    /// track does not qualify (stream, no offline copy, unreadable) or the engine refused.
    fn queue_next_in_engine(
        &mut self,
        next_idx: usize,
        track: &Track,
        current: usize,
        generation: usize,
        path: &str,
    ) -> QueuedGapless {
        let record = |skipped: bool| QueuedGapless {
            generation,
            current_idx: current,
            next_idx,
            path: path.to_string(),
            skipped,
        };

        let (file, artwork) = match classify_source(path) {
            NextSource::Radio | NextSource::Podcast => return record(true),
            NextSource::Local => (Some(track.path.clone()), self.album_cover_path(track)),
            NextSource::Server { id } => (
                self.offline_path_for(&id),
                Some(self.cover_url_for_track(track)),
            ),
        };
        let Some(file) = file else {
            return record(true);
        };
        let opened = match decoder::open_file(&file) {
            Ok(opened) => opened,
            Err(e) => {
                tracing::warn!("gapless: cannot open {}: {e}", file.display());
                return record(true);
            }
        };

        let meta = NowPlayingMeta {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration: Duration::from_secs(track.duration),
            artwork,
            replay_gain: self.replay_gain_for(track),
            album_context: self.album_context_at(next_idx),
        };
        let (source, hint) = opened;
        match self.player.peek().queue_next(source, meta, hint) {
            Ok(()) => record(false),
            Err(e) => {
                tracing::debug!("gapless: engine refused the next track: {e}");
                record(true)
            }
        }
    }

    /// Drops a queued/recorded hand-over because the queue, shuffle or loop mode changed.
    /// Cheap when nothing is queued.
    pub(super) fn invalidate_gapless_local(&mut self) {
        if self.gapless_queued.peek().is_none() {
            return;
        }
        let retracted = self.player.peek().clear_queued_next();
        if retracted || !self.player.peek().has_queued_next() {
            self.gapless_queued.set(None);
        }
    }

    /// The engine crossed into the chained track: advance the controller to it the way a
    /// natural transition would, without starting anything. Returns the track that just
    /// finished (for play counts), or `None` when the new index could not be determined.
    pub(crate) fn commit_gapless_advance(&mut self) -> Option<Track> {
        let current = *self.current_queue_index.peek();
        let finished = self.get_track_at(current);
        let loop_mode = *self.loop_mode.peek();
        let expected = next_play_index(current, self.queue.peek().len(), loop_mode);
        let recorded = self.gapless_queued.peek().clone();

        let next_idx = match &recorded {
            Some(queued) => {
                locate_queued(&self.play_order_paths(), current, expected, &queued.path)
                    .or(expected)
            }
            None => expected,
        };
        let Some(next_idx) = next_idx else {
            tracing::warn!("gapless: engine advanced but there is no next queue entry");
            return finished;
        };

        self.history.with_mut(|h| {
            if h.last() != Some(&current) {
                h.push(current);
                super::trim_history(h);
            }
        });
        self.play_generation.with_mut(|g| *g += 1);
        let generation = *self.play_generation.peek();
        self.gapless_queued.set(None);
        self.playback_error.set(None);
        self.clear_pending_resume();
        self.clear_pending_crossfade_ui();
        self.skip_in_progress.set(false);

        let progress_secs = self.player.peek().get_position().as_secs();
        self.hydrate_current_track_metadata(next_idx, progress_secs);

        if let Some(track) = self.get_track_at(next_idx)
            && classify_source(&Self::track_key(&track)) == NextSource::Local
        {
            spawn(super::scrobbling::scrobble_local_track(
                self.config,
                self.play_generation,
                track,
                generation,
            ));
        }
        finished
    }

    /// Queue paths in play order (shuffle-aware), without cloning the tracks.
    fn play_order_paths(&self) -> Vec<String> {
        let queue = self.queue.peek();
        if *self.shuffle.peek() {
            self.shuffle_order
                .peek()
                .iter()
                .filter_map(|&i| queue.get(i))
                .map(Self::track_key)
                .collect()
        } else {
            queue.iter().map(Self::track_key).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(generation: usize, current: usize, next: usize, path: &str) -> QueuedGapless {
        QueuedGapless {
            generation,
            current_idx: current,
            next_idx: next,
            path: path.to_string(),
            skipped: false,
        }
    }

    #[test]
    fn local_paths_including_windows_drive_letters_qualify() {
        assert_eq!(classify_source("/music/a.flac"), NextSource::Local);
        assert_eq!(classify_source("C:\\Music\\a.flac"), NextSource::Local);
        assert_eq!(classify_source("D:/Music/a.flac"), NextSource::Local);
    }

    #[test]
    fn server_items_carry_their_id_for_the_offline_lookup() {
        assert_eq!(
            classify_source("jellyfin:abc123:extra"),
            NextSource::Server {
                id: "abc123".into()
            }
        );
        assert_eq!(
            classify_source("YTMusic:vid:x"),
            NextSource::Server { id: "vid".into() }
        );
        assert_eq!(
            classify_source("subsonic:42"),
            NextSource::Server { id: "42".into() }
        );
        assert_eq!(
            classify_source("custom:7"),
            NextSource::Server { id: "7".into() }
        );
    }

    #[test]
    fn podcasts_are_never_chained() {
        assert_eq!(classify_source("podcast:feed1:ep1"), NextSource::Podcast);
        assert_eq!(classify_source("Podcast:feed1:ep1"), NextSource::Podcast);
    }

    #[test]
    fn radio_is_never_chained() {
        assert_eq!(classify_source("radio:station:stream"), NextSource::Radio);
    }

    #[test]
    fn gapless_needs_setting_on_crossfade_off_and_no_repeat_one() {
        assert!(gapless_wanted(true, 0, LoopMode::None));
        assert!(gapless_wanted(true, 0, LoopMode::Queue));
        assert!(!gapless_wanted(false, 0, LoopMode::None));
        assert!(!gapless_wanted(true, 3, LoopMode::None));
        assert!(!gapless_wanted(true, 0, LoopMode::Track));
    }

    #[test]
    fn lead_window_opens_ten_seconds_before_the_end() {
        assert!(!within_lead(200, 100));
        assert!(!within_lead(200, 189));
        assert!(within_lead(200, 190));
        assert!(within_lead(200, 199));
        assert!(within_lead(200, 200));
        // Short tracks are inside the window from the start.
        assert!(within_lead(8, 0));
    }

    #[test]
    fn lead_window_ignores_unknown_length_and_radio() {
        assert!(!within_lead(0, 0));
        assert!(!within_lead(u64::MAX, 5));
    }

    #[test]
    fn position_past_the_duration_stays_inside_the_window() {
        assert!(within_lead(100, 140));
    }

    #[test]
    fn next_index_follows_play_next() {
        assert_eq!(next_play_index(0, 3, LoopMode::None), Some(1));
        assert_eq!(next_play_index(1, 3, LoopMode::None), Some(2));
        assert_eq!(next_play_index(2, 3, LoopMode::None), None);
    }

    #[test]
    fn next_index_wraps_only_when_the_queue_loops() {
        assert_eq!(next_play_index(2, 3, LoopMode::Queue), Some(0));
        assert_eq!(next_play_index(0, 1, LoopMode::Queue), Some(0));
        assert_eq!(next_play_index(0, 1, LoopMode::None), None);
    }

    #[test]
    fn repeat_one_and_empty_queue_have_no_gapless_next() {
        assert_eq!(next_play_index(0, 3, LoopMode::Track), None);
        assert_eq!(next_play_index(0, 0, LoopMode::None), None);
    }

    #[test]
    fn record_matches_only_the_state_it_was_made_for() {
        let q = queued(4, 1, 2, "b.flac");
        assert!(queued_matches(&q, 4, 1, Some(2), Some("b.flac")));
        // A new play generation (manual skip / new track) invalidates it.
        assert!(!queued_matches(&q, 5, 1, Some(2), Some("b.flac")));
        // The current position moved.
        assert!(!queued_matches(&q, 4, 2, Some(3), Some("b.flac")));
        // The track after the current one is a different file now (queue edit).
        assert!(!queued_matches(&q, 4, 1, Some(2), Some("x.flac")));
        // Loop mode change removed the successor.
        assert!(!queued_matches(&q, 4, 1, None, None));
    }

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn located_at_the_expected_successor() {
        let p = paths(&["a", "b", "c"]);
        assert_eq!(locate_queued(&p, 0, Some(1), "b"), Some(1));
    }

    #[test]
    fn located_after_a_queue_edit_moved_it() {
        // "b" was queued after "a", then "x" was inserted right behind "a".
        let p = paths(&["a", "x", "b", "c"]);
        assert_eq!(locate_queued(&p, 0, Some(1), "b"), Some(2));
    }

    #[test]
    fn located_prefers_the_occurrence_after_the_current_track() {
        let p = paths(&["b", "a", "b"]);
        assert_eq!(locate_queued(&p, 1, Some(2), "b"), Some(2));
        assert_eq!(locate_queued(&p, 1, None, "b"), Some(2));
    }

    #[test]
    fn located_by_wrapping_when_nothing_follows() {
        let p = paths(&["b", "a"]);
        assert_eq!(locate_queued(&p, 1, None, "b"), Some(0));
    }

    #[test]
    fn missing_track_is_not_located() {
        let p = paths(&["a", "c"]);
        assert_eq!(locate_queued(&p, 0, Some(1), "b"), None);
        assert_eq!(locate_queued(&[], 0, None, "b"), None);
    }
}
