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
}

/// `None` = timer off. Provided once in main.
#[derive(Clone, Copy)]
pub struct SleepTimerState(pub Signal<Option<SleepAfter>>);

/// Fade-out length before a deadline pause, desktop only.
#[cfg(not(target_os = "android"))]
const FADE_STEPS: u32 = 8;
#[cfg(not(target_os = "android"))]
const FADE_STEP_MS: u64 = 400;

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
        SleepAfter::EndOfTrack { armed: None } => match current_track {
            Some(id) => SleepAction::Arm(id.to_string()),
            None => SleepAction::None,
        },
        SleepAfter::EndOfTrack { armed: Some(a) } => match current_track {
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
        _ => (0, false),
    };
    crate::android_exo::set_sleep(deadline, eot);
}

/// Pause, fading out first when a deadline expires on desktop.
async fn fire(mut ctrl: PlayerController, fade: bool) {
    #[cfg(not(target_os = "android"))]
    if fade && *ctrl.is_playing.peek() {
        let base = *ctrl.volume.peek();
        for step in (0..FADE_STEPS).rev() {
            if !*ctrl.is_playing.peek() {
                break; // user paused during the fade
            }
            let v = base * step as f32 / FADE_STEPS as f32;
            ctrl.player.write().set_volume(v);
            utils::sleep(std::time::Duration::from_millis(FADE_STEP_MS)).await;
        }
        if *ctrl.is_playing.peek() {
            ctrl.pause();
        }
        ctrl.player.write().set_volume(base);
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
            SleepAction::Arm(id) => state.set(Some(SleepAfter::EndOfTrack { armed: Some(id) })),
            SleepAction::Fire => {
                state.set(None);
                spawn(fire(ctrl, false));
            }
        }
        #[cfg(target_os = "android")]
        sync_android(&state.peek());
    });

    // Deadline watchdog.
    use_future(move || async move {
        loop {
            utils::sleep(std::time::Duration::from_secs(1)).await;
            let current = state.peek().clone();
            let Some(s) = current else { continue };
            #[cfg(target_os = "android")]
            if matches!(s, SleepAfter::Deadline(_)) && !crate::android_exo::sleep_armed() {
                // Engine thread already paused for us.
                state.set(None);
                continue;
            }
            if matches!(s, SleepAfter::Deadline(d) if now_secs() >= d) {
                state.set(None);
                fire(ctrl, true).await;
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
