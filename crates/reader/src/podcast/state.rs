//! Episode state transitions and resume logic. All functions take the previous
//! state and return a new one (no mutation); `now` is always passed in.
//!
//! Vocabulary (see also `config::spoken` constants):
//! * `Played` – finished or marked played; resuming starts from 0.
//! * `InProgress` – not played and the saved position is >= `MIN_RESUME_SECS`.
//! * `Unplayed` – everything else (no entry, or position < `MIN_RESUME_SECS`).

use std::collections::HashMap;

use config::podcast::{Episode, EpisodeProgress, Subscription};
use config::spoken::{
    MIN_RESUME_SECS, PLAYED_TAIL_SECS, PROGRESS_SAVE_INTERVAL_SECS, SpokenRef, SpokenSettings,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeStatus {
    Unplayed,
    InProgress,
    Played,
}

/// Status from the stored progress (`None` = never touched).
pub fn episode_status(progress: Option<&EpisodeProgress>) -> EpisodeStatus {
    match progress {
        None => EpisodeStatus::Unplayed,
        Some(p) if p.played => EpisodeStatus::Played,
        Some(p) if p.position_secs >= MIN_RESUME_SECS => EpisodeStatus::InProgress,
        Some(_) => EpisodeStatus::Unplayed,
    }
}

/// Progress after a position update from the player.
///
/// * `last_played_at = now`; `position_secs = position_secs` — except when the
///   duration is known and `position_secs + PLAYED_TAIL_SECS >= duration`: then the
///   episode becomes played: `played = true`, `played_at` = the previous one if it
///   had one, else `now`, `position_secs = 0`.
/// * An already played episode stays played (a replay never un-plays it); its
///   position is stored as given (except for the end rule above).
/// * `download` and `speed` of `prev` are kept.
/// * `duration_secs == None` or `Some(0)`: no end rule (live/unknown length).
pub fn record_position(
    prev: Option<&EpisodeProgress>,
    position_secs: u32,
    duration_secs: Option<u32>,
    now: u64,
) -> EpisodeProgress {
    let base = prev.cloned().unwrap_or_default();
    let at_end = is_within_tail(position_secs, duration_secs);
    let (played, played_at, position) = if at_end {
        (true, base.played_at.or(Some(now)), 0)
    } else {
        (base.played, base.played_at, position_secs)
    };
    EpisodeProgress {
        position_secs: position,
        played,
        played_at,
        last_played_at: now,
        ..base
    }
}

/// "Mark as played": `played = true`, `played_at` kept if set else `now`,
/// `position_secs = 0`, `last_played_at` unchanged, download/speed kept.
pub fn mark_played(prev: Option<&EpisodeProgress>, now: u64) -> EpisodeProgress {
    let base = prev.cloned().unwrap_or_default();
    EpisodeProgress {
        position_secs: 0,
        played: true,
        played_at: base.played_at.or(Some(now)),
        ..base
    }
}

/// "Mark as unplayed": `played = false`, `played_at = None`, `position_secs = 0`;
/// download/speed/`last_played_at` kept.
pub fn mark_unplayed(prev: Option<&EpisodeProgress>) -> EpisodeProgress {
    let base = prev.cloned().unwrap_or_default();
    EpisodeProgress {
        position_secs: 0,
        played: false,
        played_at: None,
        ..base
    }
}

/// Where to start playing. Played -> 0. Saved position below `MIN_RESUME_SECS` -> 0.
/// Known duration and the position within `PLAYED_TAIL_SECS` of the end -> 0.
/// Otherwise the saved position. `None` (no entry) -> 0.
pub fn resume_position(progress: Option<&EpisodeProgress>, duration_secs: Option<u32>) -> u32 {
    let Some(p) = progress else {
        return 0;
    };
    if p.played
        || p.position_secs < MIN_RESUME_SECS
        || is_within_tail(p.position_secs, duration_secs)
    {
        return 0;
    }
    p.position_secs
}

/// Seconds to step back after a pause, so the listener catches the thread again:
/// paused < 10 s -> 0; < 60 s -> 3; < 600 s -> 8; < 3600 s -> 15; longer -> 30.
pub fn smart_rewind_secs(paused_for_secs: u64) -> u32 {
    match paused_for_secs {
        0..10 => 0,
        10..60 => 3,
        60..600 => 8,
        600..3600 => 15,
        _ => 30,
    }
}

/// `position_secs - smart_rewind_secs(paused_for_secs)`, never below 0.
pub fn rewound_position(position_secs: u32, paused_for_secs: u64) -> u32 {
    position_secs.saturating_sub(smart_rewind_secs(paused_for_secs))
}

/// Decides when the player task writes `progress.json`: at most every
/// `PROGRESS_SAVE_INTERVAL_SECS` while playing, plus whenever the caller says so
/// (pause, seek, track change, app exit) via [`force`](Self::force).
#[derive(Debug, Clone, Default)]
pub struct SaveThrottle {
    last_save: Option<u64>,
}

impl SaveThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` when a save is due: nothing saved yet, `PROGRESS_SAVE_INTERVAL_SECS`
    /// elapsed since the last one, or `now` is earlier than the last save (clock
    /// went backwards). Returning `true` records `now` as the last save.
    pub fn due(&mut self, now: u64) -> bool {
        let is_due = match self.last_save {
            None => true,
            Some(last) => now < last || now - last >= PROGRESS_SAVE_INTERVAL_SECS,
        };
        if is_due {
            self.last_save = Some(now);
        }
        is_due
    }

    /// Record that the caller saved at `now` anyway.
    pub fn force(&mut self, now: u64) {
        self.last_save = Some(now);
    }
}

/// Effective auto-delete settings of one feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoDeletePolicy {
    pub enabled: bool,
    pub grace_secs: u64,
}

/// The feed's own `auto_delete_played` overrides the global setting;
/// `grace_secs = auto_delete_grace_hours * 3600` (global).
pub fn auto_delete_policy(settings: &SpokenSettings, sub: &Subscription) -> AutoDeletePolicy {
    AutoDeletePolicy {
        enabled: sub
            .auto_delete_played
            .unwrap_or(settings.auto_delete_played),
        grace_secs: u64::from(settings.auto_delete_grace_hours) * 3600,
    }
}

/// Should the downloaded file of this episode be removed now? Only when the policy is
/// enabled, a download exists, the episode is played and `played_at + grace_secs <= now`
/// (`played_at == None` on a played episode counts as long ago).
pub fn should_delete_download(
    progress: &EpisodeProgress,
    policy: &AutoDeletePolicy,
    now: u64,
) -> bool {
    if !policy.enabled || progress.download.is_none() || !progress.played {
        return false;
    }
    progress
        .played_at
        .is_none_or(|at| at.saturating_add(policy.grace_secs) <= now)
}

/// The known duration ends within `PLAYED_TAIL_SECS` of `position_secs`
/// (`None` / `Some(0)` = unknown length, never).
fn is_within_tail(position_secs: u32, duration_secs: Option<u32>) -> bool {
    duration_secs.is_some_and(|d| d > 0 && position_secs.saturating_add(PLAYED_TAIL_SECS) >= d)
}

/// Number of episodes of `feed_id` that are not played. `progress` is
/// `SpokenProgress::episodes`, keyed by `SpokenRef::podcast(feed_id, ep.id).to_key()`.
pub fn unplayed_count(
    feed_id: &str,
    episodes: &[Episode],
    progress: &HashMap<String, EpisodeProgress>,
) -> usize {
    episodes
        .iter()
        .filter(|ep| {
            !progress
                .get(&progress_key(feed_id, &ep.id))
                .is_some_and(|p| p.played)
        })
        .count()
}

/// Key into `SpokenProgress::episodes`.
pub fn progress_key(feed_id: &str, episode_id: &str) -> String {
    SpokenRef::podcast(feed_id, episode_id).to_key()
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::podcast::DownloadedFile;

    const NOW: u64 = 1_800_000_000;

    fn prog(position: u32, played: bool) -> EpisodeProgress {
        EpisodeProgress {
            position_secs: position,
            played,
            played_at: played.then_some(NOW - 100),
            ..Default::default()
        }
    }

    fn downloaded() -> Option<DownloadedFile> {
        Some(DownloadedFile {
            file_name: "x.mp3".into(),
            bytes: 10,
            downloaded_at: 1,
        })
    }

    // ---- status --------------------------------------------------------------

    #[test]
    fn status_values() {
        assert_eq!(episode_status(None), EpisodeStatus::Unplayed);
        assert_eq!(
            episode_status(Some(&prog(0, false))),
            EpisodeStatus::Unplayed
        );
        assert_eq!(
            episode_status(Some(&prog(4, false))),
            EpisodeStatus::Unplayed
        );
        assert_eq!(
            episode_status(Some(&prog(5, false))),
            EpisodeStatus::InProgress
        );
        assert_eq!(
            episode_status(Some(&prog(900, false))),
            EpisodeStatus::InProgress
        );
        assert_eq!(
            episode_status(Some(&prog(900, true))),
            EpisodeStatus::Played
        );
        assert_eq!(episode_status(Some(&prog(0, true))), EpisodeStatus::Played);
    }

    // ---- record_position -----------------------------------------------------

    #[test]
    fn record_position_midway() {
        let p = record_position(None, 120, Some(3600), NOW);
        assert_eq!(
            (p.position_secs, p.played, p.played_at, p.last_played_at),
            (120, false, None, NOW)
        );
    }

    #[test]
    fn record_position_keeps_download_and_speed() {
        let prev = EpisodeProgress {
            download: downloaded(),
            speed: Some(1.5),
            ..Default::default()
        };
        let p = record_position(Some(&prev), 60, Some(3600), NOW);
        assert_eq!(p.download, prev.download);
        assert_eq!(p.speed, Some(1.5));
    }

    #[test]
    fn record_position_near_end_marks_played_and_resets_position() {
        let p = record_position(None, 3571, Some(3600), NOW); // 29 s left
        assert!(p.played);
        assert_eq!(p.played_at, Some(NOW));
        assert_eq!(p.position_secs, 0);
        let edge = record_position(None, 3570, Some(3600), NOW); // exactly 30 s left
        assert!(edge.played);
        let before = record_position(None, 3569, Some(3600), NOW); // 31 s left
        assert!(!before.played);
        assert_eq!(before.position_secs, 3569);
    }

    #[test]
    fn record_position_keeps_original_played_at() {
        let prev = EpisodeProgress {
            played: true,
            played_at: Some(42),
            ..Default::default()
        };
        let p = record_position(Some(&prev), 3590, Some(3600), NOW);
        assert_eq!(p.played_at, Some(42));
    }

    #[test]
    fn replaying_a_played_episode_does_not_unplay_it() {
        let prev = prog(0, true);
        let p = record_position(Some(&prev), 200, Some(3600), NOW);
        assert!(p.played);
        assert_eq!(p.played_at, prev.played_at);
        assert_eq!(p.position_secs, 200);
        assert_eq!(p.last_played_at, NOW);
    }

    #[test]
    fn unknown_or_zero_duration_has_no_end_rule() {
        let p = record_position(None, 99_999, None, NOW);
        assert!(!p.played);
        assert_eq!(p.position_secs, 99_999);
        let z = record_position(None, 5, Some(0), NOW);
        assert!(!z.played);
    }

    #[test]
    fn short_episode_under_the_tail_is_played_at_once() {
        // 20 s clip: position 0 + 30 >= 20
        let p = record_position(None, 0, Some(20), NOW);
        assert!(p.played);
    }

    // ---- mark_* --------------------------------------------------------------

    #[test]
    fn mark_played_sets_flags() {
        let prev = EpisodeProgress {
            position_secs: 500,
            last_played_at: 7,
            speed: Some(2.0),
            download: downloaded(),
            ..Default::default()
        };
        let p = mark_played(Some(&prev), NOW);
        assert!(p.played);
        assert_eq!(
            (p.played_at, p.position_secs, p.last_played_at),
            (Some(NOW), 0, 7)
        );
        assert_eq!(p.speed, Some(2.0));
        assert_eq!(p.download, prev.download);
        assert!(mark_played(None, NOW).played);
        let again = mark_played(Some(&p), NOW + 50);
        assert_eq!(again.played_at, Some(NOW));
    }

    #[test]
    fn mark_unplayed_clears() {
        let prev = EpisodeProgress {
            played: true,
            played_at: Some(1),
            position_secs: 9,
            last_played_at: 5,
            speed: Some(1.25),
            download: downloaded(),
        };
        let p = mark_unplayed(Some(&prev));
        assert!(!p.played);
        assert_eq!(
            (p.played_at, p.position_secs, p.last_played_at),
            (None, 0, 5)
        );
        assert_eq!(p.speed, Some(1.25));
        assert_eq!(p.download, prev.download);
        assert_eq!(mark_unplayed(None), EpisodeProgress::default());
    }

    // ---- resume --------------------------------------------------------------

    #[test]
    fn resume_rules() {
        assert_eq!(resume_position(None, Some(3600)), 0);
        assert_eq!(resume_position(Some(&prog(900, false)), Some(3600)), 900);
        assert_eq!(resume_position(Some(&prog(900, false)), None), 900);
        assert_eq!(resume_position(Some(&prog(4, false)), Some(3600)), 0);
        assert_eq!(resume_position(Some(&prog(900, true)), Some(3600)), 0);
        assert_eq!(resume_position(Some(&prog(3575, false)), Some(3600)), 0); // within tail
        assert_eq!(resume_position(Some(&prog(3569, false)), Some(3600)), 3569);
        assert_eq!(resume_position(Some(&prog(900, false)), Some(0)), 900);
    }

    #[test]
    fn smart_rewind_table() {
        for (paused, want) in [
            (0, 0),
            (9, 0),
            (10, 3),
            (59, 3),
            (60, 8),
            (599, 8),
            (600, 15),
            (3599, 15),
            (3600, 30),
            (999_999, 30),
        ] {
            assert_eq!(smart_rewind_secs(paused), want, "paused {paused}");
        }
    }

    #[test]
    fn rewound_position_never_below_zero() {
        assert_eq!(rewound_position(100, 120), 92);
        assert_eq!(rewound_position(5, 7200), 0);
        assert_eq!(rewound_position(100, 3), 100);
        assert_eq!(rewound_position(0, 3600), 0);
    }

    // ---- throttle ------------------------------------------------------------

    #[test]
    fn save_throttle_intervals() {
        let mut t = SaveThrottle::new();
        assert!(t.due(1000)); // first call
        assert!(!t.due(1001));
        assert!(!t.due(1009));
        assert!(t.due(1010));
        assert!(!t.due(1011));
    }

    #[test]
    fn save_throttle_force_resets_the_window() {
        let mut t = SaveThrottle::new();
        assert!(t.due(1000));
        t.force(1008);
        assert!(!t.due(1015)); // 7 s after the forced save
        assert!(t.due(1018));
    }

    #[test]
    fn save_throttle_survives_clock_going_backwards() {
        let mut t = SaveThrottle::new();
        assert!(t.due(5000));
        assert!(t.due(4000)); // earlier than the last save -> save and restart the window
        assert!(!t.due(4005));
    }

    // ---- auto delete ---------------------------------------------------------

    fn sub_with(override_: Option<bool>) -> Subscription {
        Subscription {
            auto_delete_played: override_,
            ..Default::default()
        }
    }

    #[test]
    fn auto_delete_policy_resolution() {
        let mut s = SpokenSettings::default();
        s.auto_delete_played = false;
        s.auto_delete_grace_hours = 2;
        assert_eq!(
            auto_delete_policy(&s, &sub_with(None)),
            AutoDeletePolicy {
                enabled: false,
                grace_secs: 7200
            }
        );
        assert_eq!(
            auto_delete_policy(&s, &sub_with(Some(true))),
            AutoDeletePolicy {
                enabled: true,
                grace_secs: 7200
            }
        );
        s.auto_delete_played = true;
        assert_eq!(auto_delete_policy(&s, &sub_with(None)).enabled, true);
        assert_eq!(
            auto_delete_policy(&s, &sub_with(Some(false))).enabled,
            false
        );
    }

    #[test]
    fn delete_only_played_downloaded_and_past_grace() {
        let on = AutoDeletePolicy {
            enabled: true,
            grace_secs: 3600,
        };
        let mut p = EpisodeProgress {
            played: true,
            played_at: Some(NOW - 3600),
            download: downloaded(),
            ..Default::default()
        };
        assert!(should_delete_download(&p, &on, NOW));
        p.played_at = Some(NOW - 3599);
        assert!(!should_delete_download(&p, &on, NOW));
        p.played_at = Some(NOW - 7200);
        p.played = false;
        assert!(!should_delete_download(&p, &on, NOW));
        p.played = true;
        p.download = None;
        assert!(!should_delete_download(&p, &on, NOW));
        p.download = downloaded();
        assert!(!should_delete_download(
            &p,
            &AutoDeletePolicy {
                enabled: false,
                grace_secs: 0
            },
            NOW
        ));
        p.played_at = None;
        assert!(should_delete_download(&p, &on, NOW)); // unknown played_at = long ago
    }

    // ---- counting ------------------------------------------------------------

    #[test]
    fn unplayed_count_uses_progress_entries() {
        let episodes: Vec<Episode> = ["a", "b", "c", "d"]
            .iter()
            .map(|id| Episode {
                id: id.to_string(),
                ..Default::default()
            })
            .collect();
        let mut progress = HashMap::new();
        progress.insert(progress_key("feed1", "a"), prog(0, true));
        progress.insert(progress_key("feed1", "b"), prog(300, false));
        progress.insert(progress_key("other", "c"), prog(0, true)); // other feed: ignored
        assert_eq!(unplayed_count("feed1", &episodes, &progress), 3); // b, c, d
        assert_eq!(unplayed_count("feed1", &[], &progress), 0);
    }

    #[test]
    fn progress_key_is_the_spoken_ref_key() {
        assert_eq!(progress_key("f", "e"), "spoken:podcast:f:e");
    }
}
