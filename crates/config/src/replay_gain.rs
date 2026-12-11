//! ReplayGain / loudness normalization: settings and the pure gain math.
//! Tag reading lives in `reader`, applying the gain in `player` / the Android service.

use serde::{Deserialize, Serialize};

/// Hard bound on the total applied gain, whatever the tags claim.
const GAIN_LIMIT_DB: f32 = 15.0;
/// Final linear clamp; protects against absurd values from untrusted sources.
const MAX_LINEAR: f32 = 8.0;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
    /// Album gain while an album plays in order, track gain otherwise.
    Auto,
}

impl ReplayGainMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Track, Self::Album, Self::Auto];

    pub const fn value_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Track => "track",
            Self::Album => "album",
            Self::Auto => "auto",
        }
    }

    pub fn from_value_str(value: &str) -> Self {
        match value {
            "track" => Self::Track,
            "album" => Self::Album,
            "auto" => Self::Auto,
            _ => Self::Off,
        }
    }

    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Off => "replay_gain_mode_off",
            Self::Track => "replay_gain_mode_track",
            Self::Album => "replay_gain_mode_album",
            Self::Auto => "replay_gain_mode_auto",
        }
    }
}

/// Gain / peak values of one track as found in tags or server metadata.
/// Gains are in dB, peaks are linear sample peaks (1.0 = full scale).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct ReplayGainInfo {
    #[serde(default)]
    pub track_gain_db: Option<f32>,
    #[serde(default)]
    pub track_peak: Option<f32>,
    #[serde(default)]
    pub album_gain_db: Option<f32>,
    #[serde(default)]
    pub album_peak: Option<f32>,
}

impl ReplayGainInfo {
    pub fn is_empty(&self) -> bool {
        self.track_gain_db.is_none()
            && self.track_peak.is_none()
            && self.album_gain_db.is_none()
            && self.album_peak.is_none()
    }

    /// Per field, `self` wins and `other` fills the gaps.
    pub fn or(self, other: Self) -> Self {
        Self {
            track_gain_db: self.track_gain_db.or(other.track_gain_db),
            track_peak: self.track_peak.or(other.track_peak),
            album_gain_db: self.album_gain_db.or(other.album_gain_db),
            album_peak: self.album_peak.or(other.album_peak),
        }
    }
}

/// Whether a track plays as part of its album: it shares a real album id with its
/// previous or next neighbour in play order. Remote streams carry a thumbnail in
/// the album id (YouTube, SoundCloud), which says nothing about an album.
pub fn album_context(album_id: &str, prev: Option<&str>, next: Option<&str>) -> bool {
    let real =
        |id: &str| !id.is_empty() && !id.starts_with("ytmusic:") && !id.starts_with("soundcloud:");
    real(album_id) && [prev, next].into_iter().flatten().any(|n| n == album_id)
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ReplayGainSettings {
    #[serde(default)]
    pub mode: ReplayGainMode,
    /// Cap the gain so a known peak does not exceed full scale.
    #[serde(default = "default_true")]
    pub prevent_clipping: bool,
    #[serde(default)]
    pub preamp_db: f32,
    /// Gain used for tracks without any ReplayGain data (also applies to streams
    /// that carry none). Only used when the mode is not Off.
    #[serde(default)]
    pub fallback_gain_db: f32,
}

impl Default for ReplayGainSettings {
    fn default() -> Self {
        Self {
            mode: ReplayGainMode::Off,
            prevent_clipping: true,
            preamp_db: 0.0,
            fallback_gain_db: 0.0,
        }
    }
}

fn valid_gain(v: Option<f32>) -> Option<f32> {
    v.filter(|g| g.is_finite())
}

fn valid_peak(v: Option<f32>) -> Option<f32> {
    v.filter(|p| p.is_finite() && *p > 0.0)
}

impl ReplayGainSettings {
    /// Linear gain factor for a track. `album_context` is true when the track is
    /// being played as part of its album (used by `Auto`). Returns 1.0 when Off.
    pub fn linear_gain(&self, info: ReplayGainInfo, album_context: bool) -> f32 {
        let use_album = match self.mode {
            ReplayGainMode::Off => return 1.0,
            ReplayGainMode::Track => false,
            ReplayGainMode::Album => true,
            ReplayGainMode::Auto => album_context,
        };

        let track_gain = valid_gain(info.track_gain_db);
        let album_gain = valid_gain(info.album_gain_db);
        let (gain_db, peak) = if use_album {
            match (album_gain, track_gain) {
                (Some(g), _) => (Some(g), valid_peak(info.album_peak)),
                (None, Some(g)) => (Some(g), valid_peak(info.track_peak)),
                (None, None) => (None, None),
            }
        } else {
            match (track_gain, album_gain) {
                (Some(g), _) => (Some(g), valid_peak(info.track_peak)),
                (None, Some(g)) => (Some(g), valid_peak(info.album_peak)),
                (None, None) => (None, None),
            }
        };

        // Non-finite settings (NaN/inf) count as 0 dB so the result can never be NaN.
        let finite_or_zero = |v: f32| if v.is_finite() { v } else { 0.0 };
        let total_db = (gain_db.unwrap_or_else(|| finite_or_zero(self.fallback_gain_db))
            + finite_or_zero(self.preamp_db))
        .clamp(-GAIN_LIMIT_DB, GAIN_LIMIT_DB);
        let mut linear = 10f32.powf(total_db / 20.0);
        if self.prevent_clipping
            && let Some(peak) = peak
        {
            linear = linear.min(1.0 / peak);
        }
        linear.clamp(0.0, MAX_LINEAR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(mode: ReplayGainMode) -> ReplayGainSettings {
        ReplayGainSettings {
            mode,
            ..Default::default()
        }
    }

    fn info() -> ReplayGainInfo {
        ReplayGainInfo {
            track_gain_db: Some(-6.0),
            track_peak: Some(0.8),
            album_gain_db: Some(-3.0),
            album_peak: Some(0.9),
        }
    }

    fn db(linear: f32) -> f32 {
        20.0 * linear.log10()
    }

    #[test]
    fn off_is_unity() {
        assert_eq!(settings(ReplayGainMode::Off).linear_gain(info(), true), 1.0);
    }

    #[test]
    fn track_and_album_pick_their_gain() {
        let t = settings(ReplayGainMode::Track).linear_gain(info(), true);
        let a = settings(ReplayGainMode::Album).linear_gain(info(), false);
        assert!((db(t) + 6.0).abs() < 0.01);
        assert!((db(a) + 3.0).abs() < 0.01);
    }

    #[test]
    fn auto_follows_album_context() {
        let s = settings(ReplayGainMode::Auto);
        assert!((db(s.linear_gain(info(), true)) + 3.0).abs() < 0.01);
        assert!((db(s.linear_gain(info(), false)) + 6.0).abs() < 0.01);
    }

    #[test]
    fn falls_back_between_album_and_track() {
        let only_track = ReplayGainInfo {
            track_gain_db: Some(-4.0),
            ..Default::default()
        };
        let s = settings(ReplayGainMode::Album);
        assert!((db(s.linear_gain(only_track, true)) + 4.0).abs() < 0.01);
    }

    #[test]
    fn untagged_uses_fallback_and_preamp() {
        let s = ReplayGainSettings {
            mode: ReplayGainMode::Track,
            fallback_gain_db: -2.0,
            preamp_db: -1.0,
            ..Default::default()
        };
        assert!((db(s.linear_gain(ReplayGainInfo::default(), false)) + 3.0).abs() < 0.01);
    }

    #[test]
    fn prevent_clipping_caps_at_peak() {
        let i = ReplayGainInfo {
            track_gain_db: Some(6.0),
            track_peak: Some(0.9),
            ..Default::default()
        };
        let mut s = settings(ReplayGainMode::Track);
        let capped = s.linear_gain(i, false);
        assert!((capped - 1.0 / 0.9).abs() < 1e-4);
        s.prevent_clipping = false;
        assert!(s.linear_gain(i, false) > capped);
    }

    #[test]
    fn rejects_absurd_values() {
        let i = ReplayGainInfo {
            track_gain_db: Some(f32::NAN),
            album_gain_db: Some(200.0),
            ..Default::default()
        };
        let s = ReplayGainSettings {
            prevent_clipping: false,
            ..settings(ReplayGainMode::Album)
        };
        assert!(s.linear_gain(i, true) <= 10f32.powf(GAIN_LIMIT_DB / 20.0) + 1e-3);
        let nan_only = ReplayGainInfo {
            track_gain_db: Some(f32::NAN),
            ..Default::default()
        };
        assert_eq!(s.linear_gain(nan_only, false), 1.0);
    }

    #[test]
    fn non_finite_settings_never_yield_nan() {
        let s = ReplayGainSettings {
            mode: ReplayGainMode::Track,
            preamp_db: f32::NAN,
            fallback_gain_db: f32::INFINITY,
            ..Default::default()
        };
        assert_eq!(s.linear_gain(ReplayGainInfo::default(), false), 1.0);
    }

    #[test]
    fn old_config_without_fields_deserializes() {
        let s: ReplayGainSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, ReplayGainSettings::default());
        assert!(s.prevent_clipping);
    }

    #[test]
    fn album_context_needs_matching_neighbour() {
        assert!(album_context("a", Some("a"), None));
        assert!(album_context("a", Some("x"), Some("a")));
        assert!(!album_context("a", Some("b"), Some("c")));
        assert!(!album_context("", Some(""), Some("")));
        assert!(!album_context("ytmusic:_:x", Some("ytmusic:_:x"), None));
    }

    #[test]
    fn info_or_fills_gaps() {
        let a = ReplayGainInfo {
            track_gain_db: Some(-1.0),
            ..Default::default()
        };
        let b = ReplayGainInfo {
            track_gain_db: Some(-9.0),
            album_gain_db: Some(-2.0),
            ..Default::default()
        };
        let m = a.or(b);
        assert_eq!(m.track_gain_db, Some(-1.0));
        assert_eq!(m.album_gain_db, Some(-2.0));
    }
}
