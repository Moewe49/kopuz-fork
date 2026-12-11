//! Pure bookkeeping for gapless track chaining.
//!
//! The decoder thread keeps writing the next track into the SAME ring buffer, so a
//! track change is just a position in that sample stream: the *boundary*. Everything
//! here is plain arithmetic on sample counts so it can be tested without audio
//! hardware or symphonia.
//!
//! Units: "samples" are interleaved `f32` values as stored in the ring buffer
//! (`frames * channels`); boundaries are absolute sample counts since the session
//! started (or since the ring was last restarted).

use std::collections::VecDeque;

/// Samples that already left the ring buffer: everything written minus what is still
/// buffered. Counts samples dropped by a seek flush as consumed, which keeps later
/// boundaries correct.
pub fn consumed_samples(written: u64, buffered: u64) -> u64 {
    written.saturating_sub(buffered)
}

/// Duration of `samples` interleaved samples at the device format, in microseconds.
pub fn samples_to_micros(samples: u64, channels: usize, sample_rate: u32) -> u64 {
    if channels == 0 || sample_rate == 0 {
        return 0;
    }
    (u128::from(samples) * 1_000_000 / (channels as u128 * u128::from(sample_rate))) as u64
}

/// MEDIA time of `samples` interleaved output samples that were played at `speed`
/// (the audio callback and the gapless boundary use this: the ring holds output-time
/// audio, positions are reported in media time). At speed 1.0 this equals
/// [`samples_to_micros`].
pub fn samples_to_media_micros(samples: u64, channels: usize, sample_rate: u32, speed: f32) -> u64 {
    crate::speed::media_position_micros(0, samples_to_micros(samples, channels, sample_rate), speed)
}

/// A track change at an absolute sample position, carrying whatever the caller wants
/// to apply once playback reaches it (the new track's metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary<T> {
    /// Absolute sample count at which the new track's first sample sits.
    pub at: u64,
    pub item: T,
}

/// A boundary that playback has passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crossed<T> {
    pub item: T,
    /// Samples of the new track already played (`consumed - at`).
    pub past: u64,
}

/// Ordered list of track changes the decoder has written but playback has not reached.
#[derive(Debug)]
pub struct BoundaryTracker<T> {
    pending: VecDeque<Boundary<T>>,
}

impl<T> Default for BoundaryTracker<T> {
    fn default() -> Self {
        Self {
            pending: VecDeque::new(),
        }
    }
}

impl<T> BoundaryTracker<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that the track described by `item` starts at sample `at`.
    ///
    /// Boundaries must be pushed in non-decreasing order (the decoder only ever writes
    /// forward); an out-of-order one is clamped up so the queue stays sorted.
    pub fn push(&mut self, at: u64, item: T) {
        let at = self.pending.back().map_or(at, |last| at.max(last.at));
        self.pending.push_back(Boundary { at, item });
    }

    /// Number of boundaries written but not yet reached.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Newest boundary's item (the track the decoder is writing right now).
    pub fn newest(&self) -> Option<&T> {
        self.pending.back().map(|b| &b.item)
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    /// Pops every boundary `consumed` has reached, oldest first. A boundary is crossed
    /// once `consumed >= at`, i.e. the first sample of the new track has been played.
    pub fn take_crossed(&mut self, consumed: u64) -> Vec<Crossed<T>> {
        let mut crossed = Vec::new();
        while self.pending.front().is_some_and(|b| consumed >= b.at) {
            if let Some(b) = self.pending.pop_front() {
                crossed.push(Crossed {
                    item: b.item,
                    past: consumed - b.at,
                });
            }
        }
        crossed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumed_is_written_minus_buffered() {
        assert_eq!(consumed_samples(1000, 300), 700);
        assert_eq!(consumed_samples(1000, 0), 1000);
        assert_eq!(consumed_samples(1000, 1000), 0);
    }

    #[test]
    fn consumed_never_underflows() {
        assert_eq!(consumed_samples(10, 50), 0);
    }

    #[test]
    fn micros_stereo_44100() {
        // One second of stereo audio = 88_200 samples.
        assert_eq!(samples_to_micros(88_200, 2, 44_100), 1_000_000);
        assert_eq!(samples_to_micros(44_100, 2, 44_100), 500_000);
        assert_eq!(samples_to_micros(0, 2, 44_100), 0);
    }

    #[test]
    fn micros_does_not_overflow_on_long_sessions() {
        // Ten hours of 8-channel 192 kHz audio.
        let samples = 10 * 3600 * 192_000_u64 * 8;
        assert_eq!(
            samples_to_micros(samples, 8, 192_000),
            10 * 3600 * 1_000_000
        );
    }

    #[test]
    fn media_micros_at_speed_one_equals_output_micros() {
        for samples in [0u64, 1, 441, 88_200, 123_456_789] {
            assert_eq!(
                samples_to_media_micros(samples, 2, 44_100, 1.0),
                samples_to_micros(samples, 2, 44_100)
            );
        }
    }

    #[test]
    fn media_micros_scales_with_speed() {
        // One second of stereo output = 88_200 samples.
        assert_eq!(samples_to_media_micros(88_200, 2, 44_100, 2.0), 2_000_000);
        assert_eq!(samples_to_media_micros(88_200, 2, 44_100, 0.5), 500_000);
        assert_eq!(samples_to_media_micros(88_200, 2, 44_100, 1.5), 1_500_000);
        // Out-of-range speeds are clamped like everywhere else.
        assert_eq!(samples_to_media_micros(88_200, 2, 44_100, 10.0), 3_000_000);
        assert_eq!(
            samples_to_media_micros(88_200, 2, 44_100, f32::NAN),
            1_000_000
        );
    }

    #[test]
    fn media_micros_degenerate_format_is_zero() {
        assert_eq!(samples_to_media_micros(100, 0, 44_100, 2.0), 0);
        assert_eq!(samples_to_media_micros(100, 2, 0, 2.0), 0);
    }

    #[test]
    fn media_position_adds_up_across_callbacks() {
        // 100 callbacks of 512 stereo frames at 1.5x must land within a few microseconds
        // of the exact value (truncation is per callback).
        let per_callback = samples_to_media_micros(512 * 2, 2, 48_000, 1.5);
        let exact = 100.0 * 512.0 / 48_000.0 * 1.5 * 1_000_000.0;
        assert!((per_callback as f64 * 100.0 - exact).abs() < 400.0);
    }

    #[test]
    fn micros_degenerate_format_is_zero() {
        assert_eq!(samples_to_micros(100, 0, 44_100), 0);
        assert_eq!(samples_to_micros(100, 2, 0), 0);
    }

    #[test]
    fn nothing_crossed_before_the_boundary() {
        let mut t = BoundaryTracker::new();
        t.push(1000, "b");
        assert!(t.take_crossed(0).is_empty());
        assert!(t.take_crossed(999).is_empty());
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn crossed_exactly_at_the_boundary_with_zero_past() {
        let mut t = BoundaryTracker::new();
        t.push(1000, "b");
        let crossed = t.take_crossed(1000);
        assert_eq!(crossed, vec![Crossed { item: "b", past: 0 }]);
        assert!(t.is_empty());
    }

    #[test]
    fn past_counts_samples_beyond_the_boundary() {
        let mut t = BoundaryTracker::new();
        t.push(1000, "b");
        let crossed = t.take_crossed(1480);
        assert_eq!(crossed.len(), 1);
        assert_eq!(crossed[0].past, 480);
    }

    #[test]
    fn a_boundary_is_reported_only_once() {
        let mut t = BoundaryTracker::new();
        t.push(1000, "b");
        assert_eq!(t.take_crossed(1100).len(), 1);
        assert!(t.take_crossed(1200).is_empty());
    }

    #[test]
    fn several_boundaries_cross_in_order_each_with_its_own_past() {
        let mut t = BoundaryTracker::new();
        t.push(1000, "b");
        t.push(1500, "c");
        t.push(4000, "d");
        let crossed = t.take_crossed(1600);
        assert_eq!(
            crossed,
            vec![
                Crossed {
                    item: "b",
                    past: 600
                },
                Crossed {
                    item: "c",
                    past: 100
                },
            ]
        );
        assert_eq!(t.len(), 1);
        assert_eq!(t.newest(), Some(&"d"));
    }

    #[test]
    fn out_of_order_push_is_clamped_to_stay_sorted() {
        let mut t = BoundaryTracker::new();
        t.push(2000, "b");
        t.push(1500, "c");
        let crossed = t.take_crossed(2000);
        assert_eq!(crossed.len(), 2);
        assert_eq!(crossed[1].past, 0);
    }

    #[test]
    fn clear_drops_everything() {
        let mut t = BoundaryTracker::new();
        t.push(10, 1);
        t.push(20, 2);
        t.clear();
        assert!(t.is_empty());
        assert_eq!(t.newest(), None);
        assert!(t.take_crossed(u64::MAX).is_empty());
    }

    /// End to end on the arithmetic: a decoder writes 3 s + 2 s of 44.1 kHz stereo into
    /// a 2 s ring; the callback has drained 1 s of the second track.
    #[test]
    fn position_after_the_boundary_matches_played_audio() {
        let (channels, rate) = (2usize, 44_100u32);
        let per_second = u64::from(rate) * channels as u64;
        let mut t = BoundaryTracker::new();
        let written_first_track = 3 * per_second;
        t.push(written_first_track, "second");
        let written_total = 5 * per_second;
        let buffered = per_second; // one second still in the ring
        let consumed = consumed_samples(written_total, buffered);
        let crossed = t.take_crossed(consumed);
        assert_eq!(crossed.len(), 1);
        assert_eq!(
            samples_to_micros(crossed[0].past, channels, rate),
            1_000_000
        );
    }
}
