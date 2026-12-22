//! Timing rules for shrinking WebViews nobody is looking at.
//!
//! Pure (no WebView, no clock of its own) so the rules are unit-tested; the
//! callers in `webview_mem.rs` and `pot_minter.rs` feed in `Instant`s and act on
//! the answer.

use std::time::{Duration, Instant};

/// Main window hidden (tray) or minimized this long → ask WebView2 for the low
/// memory target. The delay keeps a quick minimize/restore from thrashing.
pub const MAIN_HIDDEN_LOW_AFTER: Duration = Duration::from_secs(10);
/// ... and this long → tell WebView2 the page is not visible, so it stops
/// drawing. Must come after the low memory target: a page that is already
/// invisible keeps its GPU memory (measured: 195 instead of 95 MB committed).
pub const MAIN_HIDDEN_PAGE_OFF_AFTER: Duration = Duration::from_secs(15);
/// PoToken minter without a mint request this long → low memory target.
pub const MINTER_IDLE_LOW_AFTER: Duration = Duration::from_secs(60);
/// PoToken minter without a mint request this long → drop its WebView entirely.
/// It is rebuilt on the next request or when the main window is shown again.
/// While music plays, look-ahead mints arrive every track, so this only fires
/// when nothing has been played for a while.
pub const MINTER_IDLE_TEARDOWN_AFTER: Duration = Duration::from_secs(15 * 60);

/// Tracks whether the main window has been out of sight long enough.
#[derive(Debug, Default)]
pub struct HiddenTracker {
    hidden_since: Option<Instant>,
    low: bool,
}

impl HiddenTracker {
    /// Feed the current visibility. Returns `Some(true)` when the WebView should
    /// switch to the low memory target, `Some(false)` when it should return to
    /// normal, `None` when nothing changes.
    pub fn step(&mut self, visible: bool, now: Instant) -> Option<bool> {
        if visible {
            self.hidden_since = None;
            if self.low {
                self.low = false;
                return Some(false);
            }
            return None;
        }
        let since = *self.hidden_since.get_or_insert(now);
        if !self.low && now.saturating_duration_since(since) >= MAIN_HIDDEN_LOW_AFTER {
            self.low = true;
            return Some(true);
        }
        None
    }

    /// Whether the page should count as visible. Call after [`Self::step`].
    pub fn page_shown(&self, now: Instant) -> bool {
        !(self.low
            && self.hidden_since.is_some_and(|since| {
                now.saturating_duration_since(since) >= MAIN_HIDDEN_PAGE_OFF_AFTER
            }))
    }

    #[cfg(test)]
    pub fn is_low(&self) -> bool {
        self.low
    }
}

/// What to do with an idle minter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleAction {
    Keep,
    Low,
    Teardown,
}

/// `busy` = a mint is queued or awaiting its reply; a busy minter is never shrunk.
pub fn minter_idle_action(idle_for: Duration, already_low: bool, busy: bool) -> IdleAction {
    if busy {
        IdleAction::Keep
    } else if idle_for >= MINTER_IDLE_TEARDOWN_AFTER {
        IdleAction::Teardown
    } else if idle_for >= MINTER_IDLE_LOW_AFTER && !already_low {
        IdleAction::Low
    } else {
        IdleAction::Keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn page_goes_off_after_the_low_target_and_comes_back_at_once() {
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        t.step(true, t0);
        assert!(t.page_shown(t0));
        t.step(false, t0);
        assert_eq!(t.step(false, t0 + secs(10)), Some(true));
        assert!(t.page_shown(t0 + secs(10)));
        t.step(false, t0 + secs(15));
        assert!(!t.page_shown(t0 + secs(15)));
        t.step(true, t0 + secs(16));
        assert!(t.page_shown(t0 + secs(16)));
    }

    #[test]
    fn page_never_goes_off_before_the_low_target_was_set() {
        // The event loop slept through both deadlines.
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        t.step(false, t0);
        assert!(t.page_shown(t0 + secs(60)));
    }

    #[test]
    fn visible_window_never_goes_low() {
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        assert_eq!(t.step(true, t0), None);
        assert_eq!(t.step(true, t0 + secs(3600)), None);
        assert!(!t.is_low());
    }

    #[test]
    fn hidden_goes_low_only_after_delay_and_only_once() {
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        assert_eq!(t.step(false, t0), None);
        assert_eq!(t.step(false, t0 + MAIN_HIDDEN_LOW_AFTER - secs(1)), None);
        assert_eq!(t.step(false, t0 + MAIN_HIDDEN_LOW_AFTER), Some(true));
        assert_eq!(t.step(false, t0 + MAIN_HIDDEN_LOW_AFTER + secs(60)), None);
        assert!(t.is_low());
    }

    #[test]
    fn showing_again_restores_normal_once() {
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        t.step(false, t0);
        t.step(false, t0 + MAIN_HIDDEN_LOW_AFTER);
        assert_eq!(t.step(true, t0 + secs(100)), Some(false));
        assert_eq!(t.step(true, t0 + secs(101)), None);
    }

    #[test]
    fn short_minimize_resets_the_delay() {
        let t0 = Instant::now();
        let mut t = HiddenTracker::default();
        t.step(false, t0);
        t.step(true, t0 + secs(5));
        // Hidden again: the clock starts over, 5 s of the earlier hide don't count.
        assert_eq!(t.step(false, t0 + secs(6)), None);
        assert_eq!(
            t.step(false, t0 + secs(6) + MAIN_HIDDEN_LOW_AFTER - secs(1)),
            None
        );
        assert_eq!(
            t.step(false, t0 + secs(6) + MAIN_HIDDEN_LOW_AFTER),
            Some(true)
        );
    }

    #[test]
    fn idle_minter_goes_low_then_is_torn_down() {
        assert_eq!(minter_idle_action(secs(0), false, false), IdleAction::Keep);
        assert_eq!(
            minter_idle_action(MINTER_IDLE_LOW_AFTER, false, false),
            IdleAction::Low
        );
        assert_eq!(
            minter_idle_action(MINTER_IDLE_LOW_AFTER, true, false),
            IdleAction::Keep
        );
        assert_eq!(
            minter_idle_action(MINTER_IDLE_TEARDOWN_AFTER, true, false),
            IdleAction::Teardown
        );
        assert_eq!(
            minter_idle_action(MINTER_IDLE_TEARDOWN_AFTER, false, false),
            IdleAction::Teardown
        );
    }

    #[test]
    fn busy_minter_is_never_shrunk() {
        assert_eq!(
            minter_idle_action(MINTER_IDLE_LOW_AFTER, false, true),
            IdleAction::Keep
        );
        assert_eq!(
            minter_idle_action(MINTER_IDLE_TEARDOWN_AFTER * 4, false, true),
            IdleAction::Keep
        );
    }
}
