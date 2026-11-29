//! Sample-level application of a ReplayGain factor (desktop decoder thread).

/// Level above which boosted samples are soft-limited instead of hard clipping.
const KNEE: f32 = 0.9;

/// Soft-limit one sample: linear below the knee, tanh-shaped above, never beyond +-1.
fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let headroom = 1.0 - KNEE;
    let limited = KNEE + headroom * ((a - KNEE) / headroom).tanh();
    limited.copysign(x)
}

/// Multiply interleaved samples by `gain`. Attenuation is a plain multiply; boosts
/// that would exceed full scale go through the soft limiter.
pub fn apply_gain(samples: &mut [f32], gain: f32) {
    if !gain.is_finite() || (gain - 1.0).abs() < 1e-4 {
        return;
    }
    if gain < 1.0 {
        for s in samples {
            *s *= gain;
        }
    } else {
        for s in samples {
            *s = soft_limit(*s * gain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_and_invalid_gain_leave_samples_untouched() {
        let mut s = [0.5, -0.5];
        apply_gain(&mut s, 1.0);
        apply_gain(&mut s, f32::NAN);
        assert_eq!(s, [0.5, -0.5]);
    }

    #[test]
    fn attenuation_scales_linearly() {
        let mut s = [0.8, -0.4];
        apply_gain(&mut s, 0.5);
        assert_eq!(s, [0.4, -0.2]);
    }

    #[test]
    fn boost_never_exceeds_full_scale() {
        let mut s = [0.95, -1.0, 0.3];
        apply_gain(&mut s, 4.0);
        assert!(s.iter().all(|v| v.abs() <= 1.0));
        assert!((s[2] - 0.9).abs() < 0.1 && s[2] > 0.0);
        assert!(s[1] < 0.0);
    }
}
