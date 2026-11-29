//! Read ReplayGain values (REPLAYGAIN_TRACK_GAIN etc.) from file tags.
//!
//! Opus R128_* tags are not exposed by lofty, so Opus files only get gain when they
//! also carry the classic REPLAYGAIN_* comments.

use config::ReplayGainInfo;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};
use std::path::Path;

/// Parse "-6.48 dB", "+3.1", "\"-2.0 dB\"" into dB. Rejects non-finite values.
pub fn parse_gain_db(raw: &str) -> Option<f32> {
    let cleaned = raw.trim().trim_matches('"').trim();
    let lower = cleaned.to_ascii_lowercase();
    let number = lower.strip_suffix("db").unwrap_or(&lower).trim();
    number.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Parse a linear peak; must be positive and finite.
pub fn parse_peak(raw: &str) -> Option<f32> {
    raw.trim()
        .trim_matches('"')
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// Extract ReplayGain values from an already-read tag.
pub fn from_tag(tag: &Tag) -> ReplayGainInfo {
    let gain = |key| tag.get_string(key).and_then(parse_gain_db);
    let peak = |key| tag.get_string(key).and_then(parse_peak);
    ReplayGainInfo {
        track_gain_db: gain(ItemKey::ReplayGainTrackGain),
        track_peak: peak(ItemKey::ReplayGainTrackPeak),
        album_gain_db: gain(ItemKey::ReplayGainAlbumGain),
        album_peak: peak(ItemKey::ReplayGainAlbumPeak),
    }
}

/// Read ReplayGain tags from a local audio file; empty when unreadable or untagged.
pub fn read(path: &Path) -> ReplayGainInfo {
    let Ok(probe) = Probe::open(path) else {
        return ReplayGainInfo::default();
    };
    let Ok(file) = probe.read() else {
        return ReplayGainInfo::default();
    };
    file.primary_tag()
        .or_else(|| file.first_tag())
        .map(from_tag)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::TagType;

    #[test]
    fn parses_gain_variants() {
        assert_eq!(parse_gain_db("-6.48 dB"), Some(-6.48));
        assert_eq!(parse_gain_db("+3.10 DB"), Some(3.1));
        assert_eq!(parse_gain_db("\"-2.0 dB\""), Some(-2.0));
        assert_eq!(parse_gain_db("1.5"), Some(1.5));
        assert_eq!(parse_gain_db("loud"), None);
        assert_eq!(parse_gain_db("NaN dB"), None);
    }

    #[test]
    fn parses_peaks() {
        assert_eq!(parse_peak("0.988"), Some(0.988));
        assert_eq!(parse_peak("0"), None);
        assert_eq!(parse_peak("-1"), None);
        assert_eq!(parse_peak("inf"), None);
    }

    #[test]
    fn reads_values_from_tag() {
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.insert_text(ItemKey::ReplayGainTrackGain, "-7.00 dB".into());
        tag.insert_text(ItemKey::ReplayGainTrackPeak, "0.95".into());
        tag.insert_text(ItemKey::ReplayGainAlbumGain, "-5.5 dB".into());
        let info = from_tag(&tag);
        assert_eq!(info.track_gain_db, Some(-7.0));
        assert_eq!(info.track_peak, Some(0.95));
        assert_eq!(info.album_gain_db, Some(-5.5));
        assert_eq!(info.album_peak, None);
    }

    #[test]
    fn missing_file_is_empty() {
        assert!(read(Path::new("/definitely/not/here.flac")).is_empty());
    }
}
