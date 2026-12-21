//! How long the Android engine loop may sleep.
//!
//! The loop used to poll every 120 ms for as long as the process lived. Everything
//! it reacts to now wakes it (commands, ExoPlayer events, setting changes), so all
//! that is left to compute is the next deadline. No Android here, so it is
//! unit-tested on every platform.

use std::future::Future;
use std::time::Duration;
use tokio::sync::Notify;

/// Look around this often even if nothing woke the loop: covers state that changes
/// without a notification (e.g. a queue edit that needs no command but makes the
/// playing song the last one, for which the radio is then fetched).
const FALLBACK: Duration = Duration::from_secs(5);

/// Shortest sleep, so an overdue deadline cannot turn the loop into a busy loop.
const MIN: Duration = Duration::from_millis(50);

/// How long to sleep if nothing wakes the loop: until the stall retry or the sleep
/// timer is due (both given as time from now), at most [`FALLBACK`].
pub fn timeout(stall_retry: Option<Duration>, sleep_timer: Option<Duration>) -> Duration {
    [stall_retry, sleep_timer]
        .into_iter()
        .flatten()
        .fold(FALLBACK, Duration::min)
        .max(MIN)
}

/// Sleep until a command (`wake`), a player event or `timeout`, whichever is first.
pub async fn wait(wake: &Notify, event: impl Future<Output = ()>, timeout: Duration) {
    tokio::select! {
        _ = wake.notified() => {}
        _ = event => {}
        _ = tokio::time::sleep(timeout) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const LONG: Duration = Duration::from_secs(30);

    fn block_on<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn the_nearest_deadline_wins() {
        let s = Duration::from_secs;
        assert_eq!(timeout(None, None), FALLBACK);
        assert_eq!(timeout(Some(s(12)), None), FALLBACK);
        assert_eq!(timeout(Some(s(3)), None), s(3));
        assert_eq!(timeout(Some(s(3)), Some(s(1))), s(1));
        assert_eq!(timeout(None, Some(s(3600))), FALLBACK);
    }

    #[test]
    fn an_overdue_deadline_does_not_spin() {
        assert_eq!(timeout(Some(Duration::ZERO), None), MIN);
        assert_eq!(timeout(None, Some(Duration::ZERO)), MIN);
    }

    #[test]
    fn a_wake_or_event_from_before_the_wait_is_not_lost() {
        let start = Instant::now();
        block_on(async {
            let (wake, events) = (Notify::new(), Notify::new());
            // The engine was busy when these arrived.
            wake.notify_one();
            wait(&wake, events.notified(), LONG).await;
            events.notify_one();
            wait(&wake, events.notified(), LONG).await;
        });
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_wake_consumed_by_neither_side_survives_the_other() {
        let start = Instant::now();
        block_on(async {
            let (wake, events) = (Notify::new(), Notify::new());
            wake.notify_one();
            events.notify_one();
            // Both pending: each wait may use up only one of them.
            wait(&wake, events.notified(), LONG).await;
            wait(&wake, events.notified(), LONG).await;
        });
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn times_out_when_nothing_happens() {
        let start = Instant::now();
        block_on(async {
            let (wake, events) = (Notify::new(), Notify::new());
            wait(&wake, events.notified(), Duration::from_millis(60)).await;
        });
        assert!(start.elapsed() >= Duration::from_millis(50));
    }
}
