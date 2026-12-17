//! Cuts (near-)silence off the start and end of a downloaded file with
//! ffmpeg. Stream copy only (`-c copy`): no re-encode, no quality loss; cuts
//! land on packet boundaries (~20 ms for Opus, ~26 ms for MP3).
//! Silence in the middle of a song is never touched.
//!
//! Only the audio stream is cut (ffmpeg can't write an Opus cover back);
//! tags and cover are saved with lofty first and written back afterwards.

use std::path::{Path, PathBuf};
use std::process::Command;

/// -50 dBFS for at least 1 s counts as silence (same as the player's trim).
const DETECT_FILTER: &str = "silencedetect=noise=-50dB:d=1";
/// Keep a hair of the silence so the first note's attack isn't clipped.
const PAD_SECS: f64 = 0.1;

/// Where to cut, from ffmpeg's silencedetect log: `(start, end)` in seconds.
/// `None` when there's no leading or trailing silence to remove.
pub fn trim_points(log: &str) -> Option<(f64, Option<f64>)> {
    let duration = log.lines().find_map(|l| {
        let t = l
            .trim()
            .strip_prefix("Duration:")?
            .split(',')
            .next()?
            .trim();
        let mut parts = t.split(':').map(|p| p.parse::<f64>().ok());
        let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
        Some(h * 3600.0 + m * 60.0 + s)
    })?;
    // (start, end) of each silent run; a run still open at EOF ends at `duration`.
    let mut runs: Vec<(f64, f64)> = Vec::new();
    let mut open: Option<f64> = None;
    for line in log.lines() {
        if let Some(v) = value_after(line, "silence_start:") {
            open = Some(v.max(0.0));
        } else if let Some(v) = value_after(line, "silence_end:") {
            runs.push((open.take().unwrap_or(0.0), v));
        }
    }
    if let Some(start) = open {
        runs.push((start, duration));
    }
    let lead = runs
        .first()
        .filter(|(s, e)| *s <= 0.05 && *e < duration)
        .map(|(_, e)| (e - PAD_SECS).max(0.0))
        .unwrap_or(0.0);
    let tail = runs
        .last()
        .filter(|(s, e)| *e >= duration - 0.05 && *s > lead)
        .map(|(s, _)| (s + PAD_SECS).min(duration));
    (lead > 0.0 || tail.is_some()).then_some((lead, tail))
}

fn value_after(line: &str, key: &str) -> Option<f64> {
    line.split(key)
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Trims `file` in place. `Ok(true)` when something was cut.
pub fn trim_file(ffmpeg: &Path, file: &Path) -> Result<bool, String> {
    let detect = hidden(Command::new(ffmpeg).args(["-hide_banner", "-nostats", "-i"]))
        .arg(file)
        .args(["-map", "0:a:0", "-af", DETECT_FILTER, "-f", "null", "-"])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let log = String::from_utf8_lossy(&detect.stderr);
    let Some((start, end)) = trim_points(&log) else {
        return Ok(false);
    };

    // Tags + embedded cover, restored onto the cut file below.
    let saved_tag = {
        use lofty::file::TaggedFileExt;
        lofty::probe::Probe::open(file)
            .ok()
            .and_then(|p| p.read().ok())
            .and_then(|t| t.primary_tag().cloned())
    };

    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("tmp");
    let tmp: PathBuf = file.with_extension(format!("kopuz-trim.{ext}"));
    let mut cut = Command::new(ffmpeg);
    hidden(&mut cut)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(file)
        .args(["-ss", &format!("{start:.3}")]);
    if let Some(end) = end {
        cut.args(["-to", &format!("{end:.3}")]);
    }
    let status = cut
        .args(["-map", "0:a:0", "-c", "copy", "-map_metadata", "0"])
        .args(["-map_metadata:s:a", "0:s:a"])
        .arg(&tmp)
        .status()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !status.success() || std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("ffmpeg trim failed ({status})"));
    }
    if let Some(tag) = saved_tag {
        use lofty::tag::TagExt;
        if let Err(e) = tag.save_to_path(&tmp, lofty::config::WriteOptions::default()) {
            // Keep the original rather than lose its cover/tags.
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("restore tags: {e}"));
        }
    }
    std::fs::rename(&tmp, file).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("replace {}: {e}", file.display())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::trim_points;

    const HEAD: &str = "  Duration: 00:04:20.50, start: 0.000000, bitrate: 130 kb/s\n";

    #[test]
    fn cuts_leading_and_trailing_silence() {
        let log = format!(
            "{HEAD}[silencedetect @ 0x1] silence_start: 0\n\
             [silencedetect @ 0x1] silence_end: 17.6 | silence_duration: 17.6\n\
             [silencedetect @ 0x1] silence_start: 120\n\
             [silencedetect @ 0x1] silence_end: 123 | silence_duration: 3\n\
             [silencedetect @ 0x1] silence_start: 255.2\n"
        );
        let (s, e) = trim_points(&log).unwrap();
        assert!((s - 17.5).abs() < 1e-9);
        assert!((e.unwrap() - 255.3).abs() < 1e-9);
    }

    #[test]
    fn trailing_run_closed_at_eof_counts() {
        let log = format!(
            "{HEAD}[silencedetect @ 0x1] silence_start: 258\n\
             [silencedetect @ 0x1] silence_end: 260.5 | silence_duration: 2.5\n"
        );
        assert_eq!(trim_points(&log).map(|(s, _)| s), Some(0.0));
        assert!(trim_points(&log).unwrap().1.is_some());
    }

    #[test]
    fn mid_song_silence_alone_is_left_alone() {
        let log = format!(
            "{HEAD}[silencedetect @ 0x1] silence_start: 100\n\
             [silencedetect @ 0x1] silence_end: 104 | silence_duration: 4\n"
        );
        assert_eq!(trim_points(&log), None);
        assert_eq!(trim_points(HEAD), None);
    }

    #[test]
    fn fully_silent_file_is_not_cut_to_nothing() {
        let log = format!("{HEAD}[silencedetect @ 0x1] silence_start: 0\n");
        assert_eq!(trim_points(&log), None);
    }

    #[test]
    fn no_duration_no_cut() {
        assert_eq!(trim_points("silence_start: 0\nsilence_end: 5\n"), None);
    }

    /// Manual end-to-end check with ffmpeg and a real tagged download:
    /// KOPUZ_TRIM_FFMPEG=… KOPUZ_TRIM_FILE=song.opus cargo test -p pages real_file -- --ignored
    /// Builds "3 s silence + song + 3 s silence" carrying the song's tags and
    /// cover, trims it, and checks length, tags and cover.
    #[test]
    #[ignore]
    fn real_file() {
        use lofty::file::{AudioFile, TaggedFileExt};
        use lofty::prelude::Accessor;
        use lofty::tag::TagExt;
        let ffmpeg = std::env::var("KOPUZ_TRIM_FFMPEG").unwrap();
        let src = std::path::PathBuf::from(std::env::var("KOPUZ_TRIM_FILE").unwrap());
        let padded = src.with_extension("padded.opus");
        let ok = std::process::Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=3",
                "-i",
            ])
            .arg(&src)
            .args([
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=3",
                "-filter_complex",
                "[0][1:a][2]concat=n=3:v=0:a=1",
                "-c:a",
                "libopus",
                "-b:a",
                "128k",
            ])
            .arg(&padded)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let read = |p: &std::path::Path| lofty::probe::Probe::open(p).unwrap().read().unwrap();
        let tag = read(&src).primary_tag().cloned().unwrap();
        tag.save_to_path(&padded, lofty::config::WriteOptions::default())
            .unwrap();
        let before = read(&padded);
        let (pics, title) = (
            before.primary_tag().unwrap().pictures().len(),
            before.primary_tag().unwrap().title().map(|t| t.to_string()),
        );
        let len_before = before.properties().duration().as_secs_f64();

        let cut = super::trim_file(std::path::Path::new(&ffmpeg), &padded);
        assert_eq!(cut, Ok(true));
        let after = read(&padded);
        let len_after = after.properties().duration().as_secs_f64();
        println!("{len_before:.2}s -> {len_after:.2}s, pictures {pics}, title {title:?}");
        assert!(len_before - len_after > 5.0);
        assert_eq!(after.primary_tag().unwrap().pictures().len(), pics);
        assert_eq!(
            after.primary_tag().unwrap().title().map(|t| t.to_string()),
            title
        );
        let _ = std::fs::remove_file(&padded);
    }
}
