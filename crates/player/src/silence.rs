//! Skips (near-)silence at the start and end of a track while decoding, so
//! a song starts with the music and the next one follows as soon as the
//! music stops — for any source, no external data needed.
//!
//! Silence in the MIDDLE of a song is always kept: a silent run is only
//! dropped when it is the very start of the track or reaches its end.

use std::sync::atomic::{AtomicBool, Ordering};

/// Peak level below which audio counts as silence (-50 dBFS).
const SILENCE_PEAK: f32 = 0.003_162;
/// Shorter silent runs are left alone (natural breath before the first note,
/// a short fade tail).
const MIN_TRIM_SECS: f64 = 1.0;
/// A silent run is held back at most this long before it's played anyway, to
/// bound memory (60 s of 48 kHz stereo f32 ≈ 23 MB).
const MAX_PENDING_SECS: f64 = 60.0;

// Off in this crate's own tests so the engine tests see every sample.
static ENABLED: AtomicBool = AtomicBool::new(!cfg!(test));

/// Turns silence trimming on/off for tracks decoded from now on.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Per-track state, fed with each decoded, interleaved buffer.
pub struct SilenceTrimmer {
    enabled: bool,
    /// Still before the first audible sample of the track.
    leading: bool,
    /// Current run of silent samples not yet played.
    pending: Vec<f32>,
    samples_per_sec: f64,
}

/// What to do with one decoded buffer.
#[derive(Debug, Default, PartialEq)]
pub struct Trimmed {
    /// Samples to play now, in order.
    pub play: Vec<f32>,
    /// Leading silence just dropped, in seconds (advance the position by it).
    pub skipped_lead_secs: f64,
}

impl SilenceTrimmer {
    /// `trim_leading`: false for a track that starts mid-way (resume/seek) or
    /// is chained gaplessly behind another one.
    pub fn new(trim_leading: bool, channels: usize, sample_rate: u32) -> Self {
        Self {
            enabled: is_enabled(),
            leading: trim_leading,
            pending: Vec::new(),
            samples_per_sec: (channels.max(1) as f64) * f64::from(sample_rate.max(1)),
        }
    }

    fn pending_secs(&self) -> f64 {
        self.pending.len() as f64 / self.samples_per_sec
    }

    pub fn push(&mut self, samples: Vec<f32>) -> Trimmed {
        if !self.enabled {
            return Trimmed {
                play: samples,
                skipped_lead_secs: 0.0,
            };
        }
        let silent = samples.iter().all(|s| s.abs() < SILENCE_PEAK);
        if silent {
            self.pending.extend_from_slice(&samples);
            if self.pending_secs() > MAX_PENDING_SECS {
                // Too long to hold back: play it as it is, stop trimming the start.
                self.leading = false;
                return Trimmed {
                    play: std::mem::take(&mut self.pending),
                    skipped_lead_secs: 0.0,
                };
            }
            return Trimmed::default();
        }
        // Audible: the silent run before it was either the start of the track
        // (drop it if long enough) or a pause inside the song (always keep).
        let mut out = Trimmed::default();
        if self.leading && self.pending_secs() >= MIN_TRIM_SECS {
            out.skipped_lead_secs = self.pending_secs();
            self.pending.clear();
        }
        self.leading = false;
        out.play = std::mem::take(&mut self.pending);
        out.play.extend_from_slice(&samples);
        out
    }

    /// End of the track: a trailing silent run long enough is dropped,
    /// a short one is played.
    pub fn finish(&mut self) -> Vec<f32> {
        let pending = std::mem::take(&mut self.pending);
        if self.enabled && pending.len() as f64 / self.samples_per_sec >= MIN_TRIM_SECS {
            Vec::new()
        } else {
            pending
        }
    }

    /// A seek jumped elsewhere: the held-back silence is stale, and the track
    /// no longer starts from its beginning.
    pub fn reset_after_seek(&mut self) {
        self.pending.clear();
        self.leading = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 1 channel at 10 Hz: 10 samples = 1 s.
    fn t(lead: bool) -> SilenceTrimmer {
        let mut t = SilenceTrimmer::new(lead, 1, 10);
        t.enabled = true;
        t
    }
    fn quiet(n: usize) -> Vec<f32> {
        vec![0.001; n]
    }
    fn loud(n: usize) -> Vec<f32> {
        vec![0.5; n]
    }

    #[test]
    fn long_leading_silence_is_skipped() {
        let mut t = t(true);
        assert_eq!(t.push(quiet(30)), Trimmed::default());
        let out = t.push(loud(5));
        assert_eq!(out.play, loud(5));
        assert!((out.skipped_lead_secs - 3.0).abs() < 1e-9);
    }

    #[test]
    fn short_leading_silence_is_kept() {
        let mut t = t(true);
        t.push(quiet(5));
        let out = t.push(loud(2));
        assert_eq!(out.play.len(), 7);
        assert_eq!(out.skipped_lead_secs, 0.0);
    }

    #[test]
    fn silence_inside_the_song_is_always_kept() {
        let mut t = t(true);
        t.push(loud(5));
        assert!(t.push(quiet(40)).play.is_empty()); // held back, not dropped
        let out = t.push(loud(5));
        assert_eq!(out.play.len(), 45);
        assert_eq!(out.skipped_lead_secs, 0.0);
    }

    #[test]
    fn trailing_silence_is_dropped_short_tail_kept() {
        let mut t1 = t(true);
        t1.push(loud(5));
        t1.push(quiet(25));
        assert!(t1.finish().is_empty());

        let mut t2 = t(true);
        t2.push(loud(5));
        t2.push(quiet(4));
        assert_eq!(t2.finish().len(), 4);
    }

    #[test]
    fn no_leading_trim_after_seek_or_when_disabled_for_track() {
        let mut t1 = t(true);
        t1.push(quiet(30));
        t1.reset_after_seek();
        let out = t1.push(loud(1));
        assert_eq!((out.play.len(), out.skipped_lead_secs), (1, 0.0));

        let mut t2 = t(false);
        t2.push(quiet(30));
        assert_eq!(t2.push(loud(1)).play.len(), 31);
    }

    #[test]
    fn overlong_silence_is_released() {
        let mut t = t(true);
        let out = t.push(quiet(601));
        assert_eq!(out.play.len(), 601);
        assert_eq!(out.skipped_lead_secs, 0.0);
    }

    #[test]
    fn disabled_passes_everything_through() {
        let mut t = SilenceTrimmer::new(true, 1, 10);
        t.enabled = false;
        assert_eq!(t.push(quiet(30)).play.len(), 30);
        t.push(quiet(30));
        assert!(t.finish().is_empty()); // nothing was held
    }
}
