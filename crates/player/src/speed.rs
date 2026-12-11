//! Playback-speed stage: a pitch-preserving time stretch (WSOLA) that sits
//! between the decoder/resampler and the ring buffer, so a podcast at 1.5×
//! does not sound like chipmunks. Pure DSP: no cpal, no symphonia, no threads —
//! testable without audio hardware.
//!
//! ## Where it plugs in (package `SP-P2`, Sonnet)
//! ```text
//! decode -> resample to device rate -> [Stretcher::process] -> ring buffer -> cpal callback (EQ, volume)
//! ```
//! * Speed 1.0 must cost nothing: `process` copies the input unchanged.
//! * The ring buffer then holds OUTPUT-time audio. The reported position must be
//!   MEDIA time: `media_position_micros(base, played_out_micros, speed)`, where `base`
//!   is the media position at the last seek/speed change. Changing the speed
//!   therefore re-anchors like a seek (the controller seeks to the current position
//!   with the new speed; the ring is flushed, `reset()` is called).
//! * Gapless boundaries and crossfade math stay in the output domain and need no
//!   change; spoken items disable both anyway (`hooks::spoken_policy`).
//!
//! ## Algorithm (suggested, any algorithm meeting the tests is fine)
//! WSOLA: analysis frame ≈ 20–30 ms with 50 % overlap, Hann window; the analysis hop
//! is `speed * synthesis_hop`; the next frame start is searched within ±(5–10 ms)
//! around the nominal position for the best waveform match (cross-correlation
//! against the continuation of the previous frame), overlap-added. Channels are
//! processed together (same offsets) so the stereo image does not drift.
//!
//! No third-party DSP crate is used: nothing suitable is in the lockfile, and the
//! C++-based ones would complicate the Android CI build.

use config::spoken::clamp_speed;

/// Pitch-preserving time stretcher for interleaved `f32` audio.
pub struct Stretcher {
    channels: usize,
    sample_rate: u32,
    speed: f32,
    // WSOLA state is added by SP-P1 (private fields only; the public API is fixed).
}

impl Stretcher {
    /// `channels >= 1` (0 is treated as 1). Starts at speed 1.0.
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        Self {
            channels: channels.max(1),
            sample_rate,
            speed: 1.0,
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Sets the speed, clamped with `config::spoken::clamp_speed` (0.5..=3.0, NaN -> 1.0).
    /// May be called between any two `process` calls; the stream stays continuous
    /// (no click, no restart).
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = clamp_speed(speed);
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// `true` when the stage does nothing (speed exactly 1.0).
    pub fn is_passthrough(&self) -> bool {
        self.speed == 1.0
    }

    /// Worst-case delay between feeding input and being able to read the matching
    /// output, in frames. Must not exceed `sample_rate / 5` (200 ms).
    pub fn latency_frames(&self) -> usize {
        todo!("SP-P1")
    }

    /// Feeds interleaved `input` (a trailing partial frame is kept until completed)
    /// and APPENDS whatever output is ready to `output`. Output frame count over a whole
    /// stream is about `input_frames / speed`. At speed 1.0 the output equals the input
    /// bit for bit and nothing is delayed.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        let _ = (input, output);
        todo!("SP-P1")
    }

    /// Emits everything still buffered (end of stream), then resets the state.
    pub fn flush(&mut self, output: &mut Vec<f32>) {
        let _ = output;
        todo!("SP-P1")
    }

    /// Drops all buffered audio without output (seek). The speed is kept.
    pub fn reset(&mut self) {
        todo!("SP-P1")
    }
}

/// Frames produced for `input_frames` at `speed` (clamped): `round(input_frames / speed)`.
pub fn expected_output_frames(input_frames: usize, speed: f32) -> usize {
    let _ = (input_frames, speed);
    todo!("SP-P1")
}

/// Media position after `out_micros_since_base` microseconds of OUTPUT audio were
/// played since the position was anchored at `base_micros`:
/// `base + round(out * speed)`, speed clamped, saturating (never overflows).
pub fn media_position_micros(base_micros: u64, out_micros_since_base: u64, speed: f32) -> u64 {
    let _ = (base_micros, out_micros_since_base, speed);
    todo!("SP-P1")
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    fn sine(freq: f32, secs: f32, channels: usize) -> Vec<f32> {
        let frames = (secs * RATE as f32) as usize;
        let mut v = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let s = 0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / RATE as f32).sin();
            for _ in 0..channels {
                v.push(s);
            }
        }
        v
    }

    fn run(speed: f32, input: &[f32], channels: usize, chunk_frames: usize) -> Vec<f32> {
        let mut st = Stretcher::new(channels, RATE);
        st.set_speed(speed);
        let mut out = Vec::new();
        for c in input.chunks(chunk_frames * channels) {
            st.process(c, &mut out);
        }
        st.flush(&mut out);
        out
    }

    fn positive_zero_crossings(x: &[f32]) -> usize {
        x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    // ---- pure helpers (SP-P1) -------------------------------------------------

    #[test]
    fn expected_frames() {
        assert_eq!(expected_output_frames(44_100, 2.0), 22_050);
        assert_eq!(expected_output_frames(44_100, 0.5), 88_200);
        assert_eq!(expected_output_frames(44_100, 1.0), 44_100);
        assert_eq!(expected_output_frames(0, 2.0), 0);
        assert_eq!(expected_output_frames(10, 3.0), 3);
        assert_eq!(expected_output_frames(44_100, 10.0), 14_700); // clamped to 3.0
        assert_eq!(expected_output_frames(44_100, f32::NAN), 44_100);
    }

    #[test]
    fn media_position() {
        assert_eq!(media_position_micros(0, 1_000_000, 2.0), 2_000_000);
        assert_eq!(media_position_micros(5_000_000, 1_000_000, 1.0), 6_000_000);
        assert_eq!(media_position_micros(5_000_000, 1_000_000, 0.5), 5_500_000);
        assert_eq!(media_position_micros(7, 0, 3.0), 7);
        assert_eq!(media_position_micros(0, 1_000_000, 10.0), 3_000_000); // clamped
        assert_eq!(media_position_micros(u64::MAX - 1, u64::MAX, 3.0), u64::MAX); // saturates
    }

    // ---- setters (implemented, must keep passing) -----------------------------

    #[test]
    fn set_speed_clamps() {
        let mut st = Stretcher::new(2, RATE);
        assert_eq!(st.speed(), 1.0);
        assert!(st.is_passthrough());
        st.set_speed(10.0);
        assert_eq!(st.speed(), 3.0);
        st.set_speed(0.1);
        assert_eq!(st.speed(), 0.5);
        st.set_speed(f32::NAN);
        assert_eq!(st.speed(), 1.0);
        assert_eq!(Stretcher::new(0, RATE).channels(), 1);
    }

    // ---- contract tests (SP-P1) -----------------------------------------------

    #[test]
    fn speed_one_is_bit_exact_identity() {
        let input = sine(440.0, 1.0, 2);
        let out = run(1.0, &input, 2, 1000);
        assert_eq!(out, input);
        let one_shot = run(1.0, &input, 2, 1_000_000);
        assert_eq!(one_shot, input);
    }

    #[test]
    fn speed_one_has_no_delay() {
        let mut st = Stretcher::new(1, RATE);
        let mut out = Vec::new();
        st.process(&[0.1, 0.2, 0.3], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3]);
    }

    #[test]
    fn output_length_matches_speed() {
        let input = sine(440.0, 5.0, 1);
        for speed in [0.5f32, 0.75, 1.25, 1.5, 2.0, 3.0] {
            let out = run(speed, &input, 1, 1024);
            let expected = expected_output_frames(input.len(), speed);
            let tolerance = (expected / 50).max(2048); // 2 %, at least ~46 ms
            assert!(
                out.len().abs_diff(expected) <= tolerance,
                "speed {speed}: got {} frames, expected {expected} +/- {tolerance}",
                out.len()
            );
        }
    }

    #[test]
    fn chunk_size_does_not_change_the_length_much() {
        let input = sine(440.0, 3.0, 1);
        let a = run(1.5, &input, 1, 256).len();
        let b = run(1.5, &input, 1, 4096).len();
        let c = run(1.5, &input, 1, 1_000_000).len();
        assert!(
            a.abs_diff(c) <= 1024 && b.abs_diff(c) <= 1024,
            "{a} {b} {c}"
        );
    }

    #[test]
    fn pitch_is_preserved() {
        let input = sine(440.0, 10.0, 1);
        for speed in [0.5f32, 1.5, 2.0, 3.0] {
            let out = run(speed, &input, 1, 2048);
            let skip = RATE as usize / 2; // drop 0.5 s at both ends
            let mid = &out[skip..out.len() - skip];
            let secs = mid.len() as f32 / RATE as f32;
            let freq = positive_zero_crossings(mid) as f32 / secs;
            assert!(
                (freq - 440.0).abs() <= 440.0 * 0.03,
                "speed {speed}: {freq} Hz"
            );
        }
    }

    #[test]
    fn level_is_preserved_and_does_not_clip() {
        let input = sine(220.0, 6.0, 1);
        let in_rms = rms(&input);
        for speed in [0.5f32, 1.5, 2.0, 3.0] {
            let out = run(speed, &input, 1, 2048);
            let skip = RATE as usize / 2;
            let mid = &out[skip..out.len() - skip];
            let r = rms(mid);
            assert!(
                (r - in_rms).abs() <= in_rms * 0.15,
                "speed {speed}: rms {r} vs {in_rms}"
            );
            let peak = mid.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak <= 0.55, "speed {speed}: peak {peak}");
        }
    }

    #[test]
    fn stereo_channels_stay_independent() {
        let mono = sine(330.0, 3.0, 1);
        let mut input = Vec::with_capacity(mono.len() * 2);
        for s in &mono {
            input.push(*s);
            input.push(0.0); // right channel silent
        }
        let out = run(1.5, &input, 2, 1024);
        assert_eq!(out.len() % 2, 0);
        let right_peak = out
            .iter()
            .skip(1)
            .step_by(2)
            .fold(0.0f32, |m, v| m.max(v.abs()));
        let left_peak = out.iter().step_by(2).fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(right_peak < 1e-4, "right channel leaked: {right_peak}");
        assert!(left_peak > 0.3, "left channel lost: {left_peak}");
    }

    #[test]
    fn changing_speed_mid_stream_is_click_free() {
        let input = sine(220.0, 4.0, 1);
        let half = input.len() / 2;
        let mut st = Stretcher::new(1, RATE);
        let mut out = Vec::new();
        st.set_speed(1.0);
        for c in input[..half].chunks(1024) {
            st.process(c, &mut out);
        }
        st.set_speed(2.0);
        for c in input[half..].chunks(1024) {
            st.process(c, &mut out);
        }
        st.flush(&mut out);
        let max_step = out
            .windows(2)
            .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(max_step < 0.2, "discontinuity of {max_step}"); // a 220 Hz, 0.5-amplitude sine moves < 0.05 per sample
        let expected =
            expected_output_frames(half, 1.0) + expected_output_frames(input.len() - half, 2.0);
        assert!(
            out.len().abs_diff(expected) <= 4096,
            "{} vs {expected}",
            out.len()
        );
    }

    #[test]
    fn silence_stays_silent_and_finite() {
        let out = run(2.0, &vec![0.0; 44_100], 1, 1024);
        assert!(!out.is_empty());
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 1e-6));
    }

    #[test]
    fn empty_and_tiny_inputs_do_not_panic() {
        let mut st = Stretcher::new(2, RATE);
        st.set_speed(3.0);
        let mut out = Vec::new();
        st.process(&[], &mut out);
        st.flush(&mut out);
        assert!(out.is_empty());
        st.process(&[0.1, 0.2, 0.3], &mut out); // 1.5 frames
        st.process(&[0.4], &mut out);
        st.flush(&mut out);
        assert_eq!(out.len() % 2, 0);
        let short = run(3.0, &sine(440.0, 0.01, 1), 1, 100); // shorter than one analysis frame
        assert!(short.len() <= 441);
    }

    #[test]
    fn reset_drops_buffered_audio() {
        let mut st = Stretcher::new(1, RATE);
        st.set_speed(2.0);
        let mut out = Vec::new();
        st.process(&sine(440.0, 0.05, 1), &mut out);
        let before = out.len();
        st.reset();
        st.flush(&mut out);
        assert_eq!(out.len(), before); // nothing left to flush after reset
        assert_eq!(st.speed(), 2.0); // speed survives a seek
    }

    #[test]
    fn output_is_deterministic() {
        let input = sine(440.0, 2.0, 2);
        assert_eq!(run(1.7, &input, 2, 777), run(1.7, &input, 2, 777));
    }

    #[test]
    fn latency_is_bounded_and_output_keeps_up() {
        let mut st = Stretcher::new(1, RATE);
        st.set_speed(2.0);
        assert!(st.latency_frames() <= RATE as usize / 5);
        let input = sine(440.0, 1.0, 1);
        let mut out = Vec::new();
        for c in input.chunks(4096) {
            st.process(c, &mut out);
        }
        let expected = expected_output_frames(input.len(), 2.0);
        assert!(
            out.len() + st.latency_frames() + 2048 >= expected,
            "{} + latency vs {expected}",
            out.len()
        );
    }
}
