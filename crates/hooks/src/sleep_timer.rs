//! Sleep timer state + driver. Lives in `hooks` (not the UI crate) so the
//! player task can see "end of track armed" to suppress crossfade, and so the
//! countdown keeps running whichever bottombar style is mounted.

use crate::use_player_controller::PlayerController;
use dioxus::prelude::*;

/// What the timer is waiting for.
#[derive(Clone, PartialEq, Debug)]
pub enum SleepAfter {
    /// Unix-seconds deadline.
    Deadline(u64),
    /// Pause when the current track changes. `armed` is the id of the track
    /// that was playing when armed; `None` until a track starts.
    EndOfTrack { armed: Option<String> },
    /// Pause when the current chapter of a podcast episode / audiobook file ends
    /// (chapters: `reader::audiobook::chapters` and the episode's `podcast:chapters`).
    /// Without chapters, and in the last chapter of a track, this is the end of the track.
    /// `armed` as for `EndOfTrack`.
    EndOfChapter { armed: Option<String> },
}

impl SleepAfter {
    /// The player task must stop (instead of advancing) when the current track ends.
    pub fn stops_at_track_end(&self) -> bool {
        matches!(
            self,
            SleepAfter::EndOfTrack { .. } | SleepAfter::EndOfChapter { .. }
        )
    }

    /// The same timer, armed on track `id` (only meaningful for the end-of-* variants).
    pub fn with_armed(&self, id: String) -> SleepAfter {
        match self {
            SleepAfter::EndOfChapter { .. } => SleepAfter::EndOfChapter { armed: Some(id) },
            SleepAfter::EndOfTrack { .. } => SleepAfter::EndOfTrack { armed: Some(id) },
            SleepAfter::Deadline(d) => SleepAfter::Deadline(*d),
        }
    }
}

/// How often the end-of-chapter timer looks at the position.
const CHAPTER_TICK_MS: u64 = 250;

/// `None` = timer off. Provided once in main.
#[derive(Clone, Copy)]
pub struct SleepTimerState(pub Signal<Option<SleepAfter>>);

/// Fade-out length before a deadline pause, desktop only.
#[cfg(not(target_os = "android"))]
const FADE_STEPS: u32 = 8;
#[cfg(not(target_os = "android"))]
const FADE_STEP_MS: u64 = 400;

/// Volume for fade step `step` (counting down from `steps - 1` to 0) of the
/// user's *current* volume.
#[cfg(not(target_os = "android"))]
fn fade_volume(current: f32, step: u32, steps: u32) -> f32 {
    current * step as f32 / steps.max(1) as f32
}

/// Media3 `MEDIA_ITEM_TRANSITION_REASON_REPEAT`.
pub const TRANSITION_REASON_REPEAT: i32 = 0;
/// Media3 `MEDIA_ITEM_TRANSITION_REASON_AUTO`.
pub const TRANSITION_REASON_AUTO: i32 = 1;

/// A transition caused by the track finishing, not by a skip, seek or queue
/// change.
pub fn transition_is_natural(reason: i32) -> bool {
    reason == TRANSITION_REASON_AUTO || reason == TRANSITION_REASON_REPEAT
}

/// Accumulates how long the current track was actually listened to, from
/// position ticks. A seek shows up as a position jump larger than the wall-clock
/// time since the previous tick, so it adds nothing (a seek-to-end is not a play).
#[derive(Debug)]
pub struct ListenTracker {
    listened_ms: i64,
    /// (position ms, was playing, when) of the previous tick.
    last: Option<(i64, bool, web_time::Instant)>,
}

/// Slack on top of the elapsed wall-clock time when judging a tick delta.
const TICK_SLACK_MS: i64 = 1_000;
/// Heard time needed when the duration is unknown.
const UNKNOWN_DURATION_MIN_MS: i64 = 30_000;

impl ListenTracker {
    pub const fn new() -> Self {
        Self {
            listened_ms: 0,
            last: None,
        }
    }

    pub fn reset(&mut self) {
        self.listened_ms = 0;
        self.last = None;
    }

    pub fn on_tick(&mut self, playing: bool, position_ms: i64, now: web_time::Instant) {
        if let Some((last_pos, was_playing, last_at)) = self.last {
            let delta = position_ms - last_pos;
            let elapsed = now.saturating_duration_since(last_at).as_millis() as i64;
            if playing && was_playing && (0..=elapsed + TICK_SLACK_MS).contains(&delta) {
                self.listened_ms += delta;
            }
        }
        self.last = Some((position_ms, playing, now));
    }

    pub fn listened_ms(&self) -> i64 {
        self.listened_ms
    }

    /// At least half the track (or 30s when its length is unknown) was heard.
    pub fn heard_enough(&self, duration_ms: i64) -> bool {
        if duration_ms > 0 {
            self.listened_ms * 2 >= duration_ms
        } else {
            self.listened_ms >= UNKNOWN_DURATION_MIN_MS
        }
    }
}

impl Default for ListenTracker {
    fn default() -> Self {
        Self::new()
    }
}

pub fn now_secs() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Whole minutes left, rounded up; 0 once the deadline has passed.
pub fn remaining_minutes(deadline: u64, now: u64) -> u64 {
    deadline.saturating_sub(now).div_ceil(60)
}

/// What the driver should do for the current state.
#[derive(Debug, PartialEq)]
pub enum SleepAction {
    None,
    /// Remember this track as the one to stop after.
    Arm(String),
    Fire,
}

pub fn next_action(state: &SleepAfter, current_track: Option<&str>, now: u64) -> SleepAction {
    match state {
        SleepAfter::Deadline(d) if now >= *d => SleepAction::Fire,
        SleepAfter::Deadline(_) => SleepAction::None,
        SleepAfter::EndOfTrack { armed: None } | SleepAfter::EndOfChapter { armed: None } => {
            match current_track {
                Some(id) => SleepAction::Arm(id.to_string()),
                None => SleepAction::None,
            }
        }
        SleepAfter::EndOfTrack { armed: Some(a) } | SleepAfter::EndOfChapter { armed: Some(a) } => match current_track {
            Some(id) if id != a => SleepAction::Fire,
            _ => SleepAction::None,
        },
    }
}

fn track_id(ctrl: &PlayerController) -> Option<String> {
    ctrl.current_track_snapshot
        .peek()
        .as_ref()
        .map(|t| t.path.to_string_lossy().into_owned())
}

#[cfg(target_os = "android")]
fn sync_android(state: &Option<SleepAfter>) {
    // ExoPlayer advances natively while the Dioxus loop is suspended, so the
    // engine thread enforces the timer itself.
    let (deadline, eot) = match state {
        Some(SleepAfter::Deadline(d)) => (*d, false),
        Some(SleepAfter::EndOfTrack { armed: Some(_) }) => (0, true),
        // The engine only knows "end of track"; the chapter boundary is enforced here.
        _ => (0, false),
    };
    crate::android_exo::set_sleep(deadline, eot);
}

/// Pause, fading out first when a deadline expires on desktop.
async fn fire(mut ctrl: PlayerController, fade: bool) {
    #[cfg(not(target_os = "android"))]
    if fade && *ctrl.is_playing.peek() {
        // Re-read the user's volume every step (they may move the slider) and
        // stop if a different track started: the fade belongs to this one.
        let generation = *ctrl.play_generation.peek();
        for step in (0..FADE_STEPS).rev() {
            if !*ctrl.is_playing.peek() || *ctrl.play_generation.peek() != generation {
                break; // user paused or changed track during the fade
            }
            let v = fade_volume(*ctrl.volume.peek(), step, FADE_STEPS);
            ctrl.player.write().set_volume(v);
            utils::sleep(std::time::Duration::from_millis(FADE_STEP_MS)).await;
        }
        if *ctrl.is_playing.peek() && *ctrl.play_generation.peek() == generation {
            ctrl.pause();
        }
        let restore = *ctrl.volume.peek();
        ctrl.player.write().set_volume(restore);
        return;
    }
    let _ = fade;
    if *ctrl.is_playing.peek() {
        ctrl.pause();
    }
}

/// Call once at the app root, after the controller and `SleepTimerState`
/// context exist.
pub fn use_sleep_timer_driver(ctrl: PlayerController) {
    let mut state = use_context::<SleepTimerState>().0;

    // Track changes (end-of-track) and every state change.
    use_effect(move || {
        let current = state.read().clone();
        let _ = ctrl.current_track_snapshot.read();
        let _ = ctrl.current_queue_index.read();
        let Some(s) = current else {
            #[cfg(target_os = "android")]
            sync_android(&None);
            return;
        };
        match next_action(&s, track_id(&ctrl).as_deref(), now_secs()) {
            SleepAction::None => {}
            SleepAction::Arm(id) => state.set(Some(s.with_armed(id))),
            SleepAction::Fire => {
                // The track changed under an armed end-of-track timer. On
                // Android the engine enforces it (pause-at-end), so a change
                // it did not consume is a manual skip: follow the new track.
                #[cfg(target_os = "android")]
                if s.stops_at_track_end() {
                    if crate::android_exo::sleep_armed() {
                        if let Some(id) = track_id(&ctrl) {
                            state.set(Some(s.with_armed(id)));
                        }
                    } else {
                        state.set(None); // engine already fired and paused
                    }
                    sync_android(&state.peek());
                    return;
                }
                state.set(None);
                spawn(fire(ctrl, false));
            }
        }
        #[cfg(target_os = "android")]
        sync_android(&state.peek());
    });

    // Deadline watchdog (and, at a finer tick, the end-of-chapter check).
    use_future(move || async move {
        // Chapter starts of the armed track, looked up once (the book lookup is not free).
        let mut chapter_cache: Option<(String, Vec<u64>)> = None;
        let mut tick_ms: u64 = 1000;
        // The state the engine was last seen holding armed. "Not armed" only
        // means "fired" for a state it had actually been armed with: a fresh
        // timer is pushed to the engine by the effect above, which may not
        // have run yet.
        #[cfg(target_os = "android")]
        let mut engine_armed_for: Option<SleepAfter> = None;
        let watch = crate::SignalWatch::new();
        loop {
            // No timer set (nearly always): sleep until there is one.
            if state.peek().is_none() {
                #[cfg(target_os = "android")]
                {
                    engine_armed_for = None;
                }
                watch.until(|| state.read().is_some()).await;
            }
            utils::sleep(std::time::Duration::from_millis(tick_ms)).await;
            let current = state.peek().clone();
            tick_ms = if matches!(current, Some(SleepAfter::EndOfChapter { armed: Some(_) })) {
                CHAPTER_TICK_MS
            } else {
                chapter_cache = None;
                1000
            };
            let Some(s) = current else {
                #[cfg(target_os = "android")]
                {
                    engine_armed_for = None;
                }
                continue;
            };
            #[cfg(target_os = "android")]
            {
                if crate::android_exo::sleep_armed() {
                    engine_armed_for = Some(s.clone());
                } else if engine_armed_for.as_ref() == Some(&s) {
                    // Engine thread already paused for us.
                    engine_armed_for = None;
                    state.set(None);
                    continue;
                }
            }
            if matches!(s, SleepAfter::Deadline(d) if now_secs() >= d) {
                state.set(None);
                fire(ctrl, true).await;
            } else if let SleepAfter::EndOfChapter { armed: Some(id) } = &s
                && track_id(&ctrl).as_deref() == Some(id.as_str())
                && *ctrl.is_playing.peek()
            {
                if chapter_cache.as_ref().map(|(c, _)| c) != Some(id) {
                    chapter_cache = Some((id.clone(), ctrl.current_chapter_starts()));
                }
                let starts = chapter_cache.as_ref().map_or(&[][..], |(_, s)| s.as_slice());
                let position_ms = (ctrl.displayed_progress_secs_f64().max(0.0) * 1000.0) as u64;
                if crate::spoken_playback::pause_at_chapter_end(
                    starts,
                    position_ms,
                    *ctrl.current_song_duration.peek(),
                    ctrl.effective_playback_speed(),
                    CHAPTER_TICK_MS,
                ) {
                    state.set(None);
                    chapter_cache = None;
                    fire(ctrl, false).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_rounds_up_and_saturates() {
        assert_eq!(remaining_minutes(160, 100), 1);
        assert_eq!(remaining_minutes(161, 100), 2);
        assert_eq!(remaining_minutes(100, 200), 0);
    }

    #[test]
    fn deadline_fires_at_or_after() {
        let s = SleepAfter::Deadline(100);
        assert_eq!(next_action(&s, None, 99), SleepAction::None);
        assert_eq!(next_action(&s, None, 100), SleepAction::Fire);
    }

    #[test]
    fn natural_transitions_are_auto_and_repeat_only() {
        assert!(transition_is_natural(TRANSITION_REASON_AUTO));
        assert!(transition_is_natural(TRANSITION_REASON_REPEAT));
        assert!(!transition_is_natural(2)); // seek
        assert!(!transition_is_natural(3)); // playlist changed
    }

    #[test]
    fn listen_tracker_counts_continuous_playback() {
        let t0 = web_time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut l = ListenTracker::new();
        for i in 0..=10u64 {
            l.on_tick(true, i as i64 * 500, t0 + ms(i * 500));
        }
        assert_eq!(l.listened_ms(), 5_000);
        assert!(!l.heard_enough(0));
        assert!(l.heard_enough(10_000));
        assert!(!l.heard_enough(10_002));
    }

    #[test]
    fn listen_tracker_ignores_seeks_and_pauses() {
        let t0 = web_time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut l = ListenTracker::new();
        l.on_tick(true, 0, t0);
        l.on_tick(true, 500, t0 + ms(500));
        // seek to the end of a 200s track
        l.on_tick(true, 199_500, t0 + ms(1_000));
        assert_eq!(l.listened_ms(), 500);
        assert!(!l.heard_enough(200_000));
        // backwards seek
        l.on_tick(true, 1_000, t0 + ms(1_500));
        assert_eq!(l.listened_ms(), 500);
        // paused ticks add nothing
        l.on_tick(false, 1_000, t0 + ms(2_000));
        l.on_tick(false, 1_000, t0 + ms(2_500));
        assert_eq!(l.listened_ms(), 500);
        l.reset();
        assert_eq!(l.listened_ms(), 0);
    }

    #[test]
    fn listen_tracker_counts_throttled_background_ticks() {
        let t0 = web_time::Instant::now();
        let mut l = ListenTracker::new();
        l.on_tick(true, 0, t0);
        // engine thread asleep for 60s, next tick reports 60s of progress
        l.on_tick(true, 60_000, t0 + std::time::Duration::from_secs(60));
        assert_eq!(l.listened_ms(), 60_000);
        assert!(l.heard_enough(0));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn fade_scales_current_volume() {
        assert_eq!(fade_volume(0.8, 0, 8), 0.0);
        assert!((fade_volume(0.8, 4, 8) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn end_of_chapter_arms_then_fires_on_track_change() {
        let s = SleepAfter::EndOfChapter { armed: None };
        assert_eq!(next_action(&s, None, 0), SleepAction::None);
        assert_eq!(next_action(&s, Some("a"), 0), SleepAction::Arm("a".into()));
        let s = s.with_armed("a".into());
        assert_eq!(
            s,
            SleepAfter::EndOfChapter {
                armed: Some("a".into())
            }
        );
        assert_eq!(next_action(&s, Some("a"), 0), SleepAction::None);
        assert_eq!(next_action(&s, Some("b"), 0), SleepAction::Fire);
    }

    #[test]
    fn only_the_end_of_variants_stop_at_a_track_end() {
        assert!(SleepAfter::EndOfTrack { armed: None }.stops_at_track_end());
        assert!(SleepAfter::EndOfChapter { armed: None }.stops_at_track_end());
        assert!(!SleepAfter::Deadline(5).stops_at_track_end());
        assert_eq!(
            SleepAfter::Deadline(5).with_armed("x".into()),
            SleepAfter::Deadline(5)
        );
    }

    #[test]
    fn end_of_track_arms_then_fires_on_change() {
        let s = SleepAfter::EndOfTrack { armed: None };
        assert_eq!(next_action(&s, None, 0), SleepAction::None);
        assert_eq!(next_action(&s, Some("a"), 0), SleepAction::Arm("a".into()));
        let s = SleepAfter::EndOfTrack {
            armed: Some("a".into()),
        };
        assert_eq!(next_action(&s, Some("a"), 0), SleepAction::None);
        assert_eq!(next_action(&s, Some("b"), 0), SleepAction::Fire);
    }
}
