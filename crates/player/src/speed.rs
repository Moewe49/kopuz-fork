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

/// Analysis/synthesis frame length in milliseconds (50 % overlap, Hann window).
const FRAME_MS: usize = 25;
/// Waveform-match search range around the nominal frame start, in milliseconds (+/-).
const SEARCH_MS: usize = 7;
/// Coarse search: only every `COARSE_LAG_STEP`-th lag is tried ...
const COARSE_LAG_STEP: i64 = 4;
/// ... and every `COARSE_STRIDE`-th sample of the overlap is correlated.
const COARSE_STRIDE: usize = 2;
/// Keeps the normalisation finite for silent candidates.
const ENERGY_EPS: f32 = 1e-9;

/// Pitch-preserving time stretcher for interleaved `f32` audio.
///
/// WSOLA: frames of `frame_len` samples are cut from the input at a hop of
/// `speed * hop` (nudged by up to `search` samples towards the best waveform
/// match with the continuation of the previous frame), Hann-windowed and
/// overlap-added at a fixed output hop of `hop` (= `frame_len / 2`). All channels
/// use the same offsets (the match is computed on the channel mix), so the stereo
/// image does not drift. Buffers are reused; the hot path does not allocate once
/// the vectors have grown to their working size.
pub struct Stretcher {
    channels: usize,
    sample_rate: u32,
    speed: f32,
    /// Frame length in frames (even).
    frame_len: usize,
    /// Output hop = `frame_len / 2`.
    hop: usize,
    /// Search radius in frames.
    search: usize,
    /// Periodic Hann window (sums to 1 at 50 % overlap).
    window: Vec<f32>,
    /// Window of the very first frame: its rising half is 1, so the stream starts at full level.
    first_window: Vec<f32>,
    /// Buffered input, interleaved. Frame `i` starts at `i * channels`.
    input: Vec<f32>,
    /// Channel mix of `input`, one value per frame (used for the match only).
    mono: Vec<f32>,
    /// Samples of an incomplete trailing frame.
    partial: Vec<f32>,
    /// Overlap-add accumulator, `frame_len` frames.
    ola: Vec<f32>,
    /// `true` once the first frame was emitted.
    started: bool,
    /// Start (in buffered frames) of the previous frame; may be negative after trimming.
    prev_start: i64,
    /// Nominal (unshifted) start of the previous frame, in buffered frames.
    nominal: f64,
    /// Output frames owed so far (`input / speed`), caps what `flush` may emit.
    owed_frames: f64,
    /// Output frames emitted since the last reset.
    emitted_frames: u64,
}

impl Stretcher {
    /// `channels >= 1` (0 is treated as 1). Starts at speed 1.0.
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let channels = channels.max(1);
        let rate = sample_rate as usize;
        let frame_len = (rate * FRAME_MS / 1000).max(16) & !1;
        let hop = frame_len / 2;
        let search = (rate * SEARCH_MS / 1000).max(2);
        let window: Vec<f32> = (0..frame_len)
            .map(|n| {
                0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / frame_len as f64).cos() as f32
            })
            .collect();
        let first_window: Vec<f32> = window
            .iter()
            .enumerate()
            .map(|(n, w)| if n < hop { 1.0 } else { *w })
            .collect();
        Self {
            channels,
            sample_rate,
            speed: 1.0,
            frame_len,
            hop,
            search,
            window,
            first_window,
            input: Vec::new(),
            mono: Vec::new(),
            partial: Vec::new(),
            ola: vec![0.0; frame_len * channels],
            started: false,
            prev_start: 0,
            nominal: 0.0,
            owed_frames: 0.0,
            emitted_frames: 0,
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
        if self.is_passthrough() {
            return 0;
        }
        let speed = f64::from(self.speed);
        let needed_input = speed * self.hop as f64 + (self.search + self.frame_len) as f64;
        (needed_input / speed).ceil() as usize + self.hop
    }

    /// Feeds interleaved `input` (a trailing partial frame is kept until completed)
    /// and APPENDS whatever output is ready to `output`. Output frame count over a whole
    /// stream is about `input_frames / speed`. At speed 1.0 the output equals the input
    /// bit for bit and nothing is delayed.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.is_passthrough() {
            if self.has_state() {
                // Speed returned to 1.0 mid-stream: drain what the stretcher still holds.
                let pending = std::mem::take(&mut self.partial);
                self.flush(output);
                output.extend_from_slice(&pending);
            }
            output.extend_from_slice(input);
            return;
        }
        let ch = self.channels;
        let mut rest = input;
        if !self.partial.is_empty() {
            let take = (ch - self.partial.len()).min(rest.len());
            self.partial.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.partial.len() == ch {
                let frame = std::mem::take(&mut self.partial);
                self.push_frames(&frame);
                self.partial = frame;
                self.partial.clear();
            }
        }
        let whole = rest.len() / ch * ch;
        self.push_frames(&rest[..whole]);
        self.partial.extend_from_slice(&rest[whole..]);
        self.advance(output);
        self.trim();
    }

    /// Emits everything still buffered (end of stream), then resets the state.
    pub fn flush(&mut self, output: &mut Vec<f32>) {
        let real_len = self.mono.len() as i64;
        if real_len == 0 && !self.started {
            self.reset();
            return;
        }
        let start_len = output.len();
        let emitted_before = self.emitted_frames;
        let frame_len = self.frame_len as i64;
        let search = self.search as i64;
        let ch = self.channels;
        loop {
            if !self.started {
                self.pad_to(frame_len);
                self.emit_frame(0, true, output);
                self.started = true;
                self.prev_start = 0;
                self.nominal = 0.0;
                continue;
            }
            let next = self.nominal + self.hop_in();
            if next >= real_len as f64 {
                break;
            }
            let c0 = (next.round() as i64).max(0);
            self.pad_to(c0 + search + frame_len);
            let c = self.best_start(c0);
            self.emit_frame(c, false, output);
            self.prev_start = c;
            self.nominal = next;
        }
        // Never emit more than the input is worth (the last frame overshoots).
        let cap = self.owed_frames.round().max(0.0) as u64;
        let allowed = cap.saturating_sub(emitted_before) as usize;
        let emitted = (output.len() - start_len) / ch;
        if emitted > allowed {
            output.truncate(start_len + allowed * ch);
        }
        self.reset();
    }

    /// Drops all buffered audio without output (seek). The speed is kept.
    pub fn reset(&mut self) {
        self.input.clear();
        self.mono.clear();
        self.partial.clear();
        self.ola.fill(0.0);
        self.started = false;
        self.prev_start = 0;
        self.nominal = 0.0;
        self.owed_frames = 0.0;
        self.emitted_frames = 0;
    }

    fn has_state(&self) -> bool {
        self.started || !self.mono.is_empty() || !self.partial.is_empty()
    }

    /// Analysis hop at the current speed, in input frames.
    fn hop_in(&self) -> f64 {
        f64::from(self.speed) * self.hop as f64
    }

    fn push_frames(&mut self, frames: &[f32]) {
        let ch = self.channels;
        let scale = 1.0 / ch as f32;
        self.input.extend_from_slice(frames);
        self.mono.extend(
            frames
                .chunks_exact(ch)
                .map(|f| f.iter().sum::<f32>() * scale),
        );
        self.owed_frames += (frames.len() / ch) as f64 / f64::from(self.speed);
    }

    /// Zero-extends the buffered input to at least `frames` frames (flush only).
    fn pad_to(&mut self, frames: i64) {
        let frames = frames.max(0) as usize;
        if self.mono.len() < frames {
            self.mono.resize(frames, 0.0);
            self.input.resize(frames * self.channels, 0.0);
        }
    }

    /// Emits every frame the buffered input allows.
    fn advance(&mut self, output: &mut Vec<f32>) {
        let frame_len = self.frame_len as i64;
        let search = self.search as i64;
        loop {
            let available = self.mono.len() as i64;
            if !self.started {
                if available < frame_len {
                    break;
                }
                self.emit_frame(0, true, output);
                self.started = true;
                self.prev_start = 0;
                self.nominal = 0.0;
                continue;
            }
            let next = self.nominal + self.hop_in();
            let c0 = (next.round() as i64).max(0);
            if c0 + search + frame_len > available {
                break;
            }
            let c = self.best_start(c0);
            self.emit_frame(c, false, output);
            self.prev_start = c;
            self.nominal = next;
        }
    }

    /// Drops input that no later frame or match can touch.
    fn trim(&mut self) {
        if !self.started {
            return;
        }
        let next = (self.nominal + self.hop_in()).round() as i64;
        let keep_from = (self.prev_start + self.hop as i64).min(next - self.search as i64);
        let drop = (keep_from.max(0) as usize).min(self.mono.len());
        if drop == 0 {
            return;
        }
        self.input.drain(..drop * self.channels);
        self.mono.drain(..drop);
        self.prev_start -= drop as i64;
        self.nominal -= drop as f64;
    }

    /// Frame start within `c0 +/- search` whose beginning best matches the natural
    /// continuation of the previous frame. Ties and silence keep the nominal start.
    fn best_start(&self, c0: i64) -> i64 {
        let hop = self.hop;
        let target_start = self.prev_start + hop as i64;
        let Some(target) = usize::try_from(target_start)
            .ok()
            .and_then(|s| self.mono.get(s..s + hop))
        else {
            return c0;
        };
        let search = self.search as i64;
        let lo = (-search).max(-c0);
        let hi = search;
        if lo > hi {
            return c0;
        }
        let score = |lag: i64, stride: usize| -> f32 {
            let Ok(start) = usize::try_from(c0 + lag) else {
                return f32::NEG_INFINITY;
            };
            let Some(seg) = self.mono.get(start..start + hop) else {
                return f32::NEG_INFINITY;
            };
            let (mut dot, mut energy) = (0.0f32, 0.0f32);
            for i in (0..hop).step_by(stride) {
                dot += target[i] * seg[i];
                energy += seg[i] * seg[i];
            }
            dot / (energy + ENERGY_EPS).sqrt()
        };

        // Coarse pass.
        let mut coarse_lag = 0i64.clamp(lo, hi);
        let mut best = score(coarse_lag, COARSE_STRIDE);
        let first = lo.div_euclid(COARSE_LAG_STEP) + i64::from(lo.rem_euclid(COARSE_LAG_STEP) != 0);
        let last = hi.div_euclid(COARSE_LAG_STEP);
        for k in first..=last {
            let lag = k * COARSE_LAG_STEP;
            let s = score(lag, COARSE_STRIDE);
            if s > best {
                best = s;
                coarse_lag = lag;
            }
        }
        // Fine pass around the coarse winner, full resolution.
        let centre = coarse_lag;
        let mut best_lag = centre;
        let mut best = score(centre, 1);
        for lag in (centre - COARSE_LAG_STEP + 1).max(lo)..=(centre + COARSE_LAG_STEP - 1).min(hi) {
            if lag == centre {
                continue;
            }
            let s = score(lag, 1);
            if s > best {
                best = s;
                best_lag = lag;
            }
        }
        c0 + best_lag
    }

    /// Windows the input frame at `start`, overlap-adds it and emits one output hop.
    fn emit_frame(&mut self, start: i64, first: bool, output: &mut Vec<f32>) {
        let ch = self.channels;
        let window = if first {
            &self.first_window
        } else {
            &self.window
        };
        let range = usize::try_from(start)
            .ok()
            .map(|s| s * ch..(s + self.frame_len) * ch);
        if let Some(seg) = range.and_then(|r| self.input.get(r)) {
            for ((acc, sample), w) in self
                .ola
                .chunks_exact_mut(ch)
                .zip(seg.chunks_exact(ch))
                .zip(window.iter())
            {
                for (a, s) in acc.iter_mut().zip(sample) {
                    *a += w * s;
                }
            }
        }
        let out_len = self.hop * ch;
        output.extend_from_slice(&self.ola[..out_len]);
        self.ola.copy_within(out_len.., 0);
        let keep = self.ola.len() - out_len;
        self.ola[keep..].fill(0.0);
        self.emitted_frames += self.hop as u64;
    }
}

/// Frames produced for `input_frames` at `speed` (clamped): `round(input_frames / speed)`.
pub fn expected_output_frames(input_frames: usize, speed: f32) -> usize {
    (input_frames as f64 / f64::from(clamp_speed(speed))).round() as usize
}

/// Media position after `out_micros_since_base` microseconds of OUTPUT audio were
/// played since the position was anchored at `base_micros`:
/// `base + round(out * speed)`, speed clamped, saturating (never overflows).
pub fn media_position_micros(base_micros: u64, out_micros_since_base: u64, speed: f32) -> u64 {
    let media = (out_micros_since_base as f64 * f64::from(clamp_speed(speed))).round() as u64;
    base_micros.saturating_add(media)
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
