//! Pure decision logic for the "no internet -> offline mode" switch.
//!
//! The monitor loop in `main.rs` only does I/O (probing, sleeping); everything that decides
//! *when* to declare the device offline lives here so it can be unit-tested.

use std::time::Duration;

/// Normal probe cadence while everything looks fine.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(30);
/// Quicker re-check after a failed probe, so a real outage is confirmed in ~15s
/// while a one-off hiccup (slow request, radio waking up) clears itself.
pub const RECHECK_INTERVAL: Duration = Duration::from_secs(7);
/// Consecutive failed probes (each already confirmed by independent
/// connectivity endpoints) required before switching to offline mode.
pub const FAILURE_THRESHOLD: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    None,
    WentOffline,
    CameOnline,
}

#[derive(Debug, Default, Clone)]
pub struct Connectivity {
    offline: bool,
    failures: u8,
    /// Set by "Keep server mode": the user overruled us, so failures are ignored
    /// until one probe succeeds again (no immediate re-trigger).
    suppressed: bool,
}

impl Connectivity {
    #[cfg(test)]
    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Feed one probe result (`true` = device has internet).
    pub fn record(&mut self, online: bool) -> Transition {
        if online {
            self.failures = 0;
            self.suppressed = false;
            if self.offline {
                self.offline = false;
                return Transition::CameOnline;
            }
            return Transition::None;
        }
        if self.suppressed || self.offline {
            return Transition::None;
        }
        self.failures = self.failures.saturating_add(1);
        if self.failures >= FAILURE_THRESHOLD {
            self.offline = true;
            return Transition::WentOffline;
        }
        Transition::None
    }

    /// The user pressed "Keep server mode".
    pub fn keep_server(&mut self) {
        self.offline = false;
        self.failures = 0;
        self.suppressed = true;
    }

    /// Forget partial failures (sleep/resume gap): results gathered around a
    /// suspend say nothing about the current network.
    pub fn discard_pending(&mut self) {
        self.failures = 0;
    }

    /// Full reset, used when monitoring is not applicable (e.g. no server).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Delay before the next probe.
    pub fn next_delay(&self) -> Duration {
        if self.failures > 0 && !self.offline {
            RECHECK_INTERVAL
        } else {
            PROBE_INTERVAL
        }
    }
}

/// A sleep that took far longer than requested means the machine was suspended
/// (laptop sleep, Android doze); the first probes after waking commonly fail.
pub fn is_resume_gap(elapsed: Duration, expected: Duration) -> bool {
    elapsed > expected * 2
}

/// Any HTTP response proves the request reached a server; only transport
/// errors/timeouts count as failure. 5xx/429/redirects are the service's business.
pub fn status_means_online(_status: u16) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_consecutive_failures_before_offline() {
        let mut c = Connectivity::default();
        assert_eq!(c.record(false), Transition::None);
        assert_eq!(c.record(false), Transition::None);
        assert_eq!(c.record(false), Transition::WentOffline);
        assert!(c.is_offline());
    }

    #[test]
    fn success_resets_failure_count() {
        let mut c = Connectivity::default();
        c.record(false);
        c.record(false);
        assert_eq!(c.record(true), Transition::None);
        assert_eq!(c.record(false), Transition::None);
        assert_eq!(c.record(false), Transition::None);
        assert!(!c.is_offline());
    }

    #[test]
    fn recovers_when_probe_succeeds() {
        let mut c = Connectivity::default();
        for _ in 0..FAILURE_THRESHOLD {
            c.record(false);
        }
        assert_eq!(c.record(true), Transition::CameOnline);
        assert!(!c.is_offline());
    }

    #[test]
    fn keep_server_does_not_retrigger_until_success() {
        let mut c = Connectivity::default();
        for _ in 0..FAILURE_THRESHOLD {
            c.record(false);
        }
        c.keep_server();
        assert!(!c.is_offline());
        for _ in 0..10 {
            assert_eq!(c.record(false), Transition::None);
        }
        assert!(!c.is_offline());
        // After a success the guard is lifted again.
        assert_eq!(c.record(true), Transition::None);
        for _ in 0..FAILURE_THRESHOLD - 1 {
            c.record(false);
        }
        assert_eq!(c.record(false), Transition::WentOffline);
    }

    #[test]
    fn rechecks_quickly_after_first_failure() {
        let mut c = Connectivity::default();
        assert_eq!(c.next_delay(), PROBE_INTERVAL);
        c.record(false);
        assert_eq!(c.next_delay(), RECHECK_INTERVAL);
        c.discard_pending();
        assert_eq!(c.next_delay(), PROBE_INTERVAL);
    }

    #[test]
    fn offline_state_probes_at_normal_cadence() {
        let mut c = Connectivity::default();
        for _ in 0..FAILURE_THRESHOLD {
            c.record(false);
        }
        assert_eq!(c.next_delay(), PROBE_INTERVAL);
    }

    #[test]
    fn reset_clears_everything() {
        let mut c = Connectivity::default();
        c.record(false);
        c.keep_server();
        c.reset();
        assert_eq!(c.next_delay(), PROBE_INTERVAL);
        for _ in 0..FAILURE_THRESHOLD {
            c.record(false);
        }
        assert!(c.is_offline());
    }

    #[test]
    fn detects_resume_gap() {
        assert!(!is_resume_gap(Duration::from_secs(31), PROBE_INTERVAL));
        assert!(is_resume_gap(Duration::from_secs(600), PROBE_INTERVAL));
        assert!(is_resume_gap(Duration::from_secs(40), RECHECK_INTERVAL));
    }

    #[test]
    fn any_http_status_counts_as_online() {
        for s in [200, 204, 302, 403, 429, 500, 503] {
            assert!(status_means_online(s));
        }
    }
}
