//! Pure decisions the player controller makes for podcast / audiobook playback
//! (SP-H2): where to start, how far to rewind, which URL to stream, what the engine
//! should be told about the format. No signals, no IO — the controller
//! (`use_player_controller/spoken.rs`) feeds these with store values and acts on the answer.

use config::audiobook::BookProgress;
use config::podcast::{Chapter, Episode, EpisodeProgress};
use config::spoken::{MIN_RESUME_SECS, SpokenKind, SpokenRef};
use reader::audiobook::GlobalChapter;
use reader::podcast::state::{resume_position, rewound_position};
use reader::podcast::url_policy::check_media_url;

/// Seconds since the item was last listened to; 0 when it never was (no timestamp) or the
/// clock went backwards, so an unknown history never rewinds.
pub fn idle_secs(last_played_at: u64, now: u64) -> u64 {
    if last_played_at == 0 {
        0
    } else {
        now.saturating_sub(last_played_at)
    }
}

/// `position` minus the smart-rewind step for `idle` seconds away (when `enabled`).
pub fn with_smart_rewind(position_secs: u64, idle: u64, enabled: bool) -> u64 {
    if !enabled || position_secs == 0 {
        return position_secs;
    }
    let pos = u32::try_from(position_secs).unwrap_or(u32::MAX);
    u64::from(rewound_position(pos, idle))
}

/// Start position of a podcast episode: the saved resume position (0 for played / barely
/// started / almost finished episodes), rewound by how long the listener has been away.
pub fn podcast_start_secs(
    progress: Option<&EpisodeProgress>,
    duration_secs: Option<u32>,
    smart_rewind: bool,
    now: u64,
) -> u64 {
    let base = u64::from(resume_position(progress, duration_secs));
    let last = progress.map_or(0, |p| p.last_played_at);
    with_smart_rewind(base, idle_secs(last, now), smart_rewind)
}

/// Start position inside file `file_index` of a book: the saved offset when the saved
/// spot is in this very file (and the book is not finished), else 0.
pub fn book_start_secs(
    progress: Option<&BookProgress>,
    file_index: usize,
    smart_rewind: bool,
    now: u64,
) -> u64 {
    let Some(p) = progress else {
        return 0;
    };
    if p.finished
        || usize::try_from(p.file_index) != Ok(file_index)
        || p.offset_secs < MIN_RESUME_SECS
    {
        return 0;
    }
    with_smart_rewind(
        u64::from(p.offset_secs),
        idle_secs(p.last_played_at, now),
        smart_rewind,
    )
}

/// Duration for `record_position`'s "played" rule: `None` for unknown (0) and endless
/// (`u64::MAX`) lengths; huge values clamp.
pub fn progress_duration(duration_secs: u64) -> Option<u32> {
    if duration_secs == 0 || duration_secs == u64::MAX {
        None
    } else {
        Some(u32::try_from(duration_secs).unwrap_or(u32::MAX))
    }
}

/// File index of an audiobook reference (`None` for podcasts / non-numeric items).
pub fn file_index_of(r: &SpokenRef) -> Option<usize> {
    if r.kind != SpokenKind::Audiobook {
        return None;
    }
    r.item.parse().ok()
}

/// The stream URL of an episode if it passes the media URL policy (http/https, no
/// credentials, …). Feeds are untrusted, so this is checked again at play time.
pub fn podcast_media_url(episode: &Episode) -> Option<String> {
    check_media_url(&episode.enclosure_url).ok()
}

/// Container hint for the decoder from the enclosure MIME type, else from the URL's
/// extension (query and fragment ignored). `None` lets the decoder probe.
pub fn audio_extension_hint(mime: &str, url: &str) -> Option<&'static str> {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let by_mime = match mime.as_str() {
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg" => Some("mp3"),
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/aac" | "audio/x-aac" | "video/mp4" => {
            Some("m4a")
        }
        "audio/ogg" | "audio/vorbis" => Some("ogg"),
        "audio/opus" => Some("opus"),
        "audio/flac" | "audio/x-flac" => Some("flac"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("wav"),
        _ => None,
    };
    if by_mime.is_some() {
        return by_mime;
    }
    let path = url.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => Some("mp3"),
        "m4a" | "mp4" | "aac" => Some("m4a"),
        "ogg" | "oga" => Some("ogg"),
        "opus" => Some("opus"),
        "flac" => Some("flac"),
        "wav" => Some("wav"),
        _ => None,
    }
}

// ---- chapters ----------------------------------------------------------------

/// Sorted, de-duplicated chapter starts of a podcast episode, in whole seconds.
pub fn podcast_chapter_starts(chapters: &[Chapter]) -> Vec<u64> {
    let mut starts: Vec<u64> = chapters.iter().map(|c| c.start_ms / 1000).collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// Chapter starts (seconds from the start of THAT FILE) of the book chapters that lie in
/// file `file_index`. Chapters never span files (`reader::audiobook::chapters_of`).
pub fn book_chapter_starts(chapters: &[GlobalChapter], file_index: usize) -> Vec<u64> {
    let mut starts: Vec<u64> = chapters
        .iter()
        .filter(|c| c.file_index == file_index)
        .map(|c| u64::from(c.offset_in_file_secs))
        .collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// Where the chapter containing `pos_secs` ends: the first chapter start after it, else the
/// end of the track (`duration_secs`; for an unknown duration, `u64::MAX`).
pub fn chapter_end_secs(starts: &[u64], pos_secs: u64, duration_secs: u64) -> u64 {
    let end = if duration_secs == 0 {
        u64::MAX
    } else {
        duration_secs
    };
    starts
        .iter()
        .copied()
        .find(|&s| s > pos_secs)
        .map_or(end, |s| s.min(end))
}

/// The end-of-chapter sleep timer pauses slightly BEFORE the boundary: one timer tick of
/// media time (`tick_ms * speed`) ahead, so the next chapter is never audible.
pub fn chapter_end_reached(position_ms: u64, end_ms: u64, speed: f32, tick_ms: u64) -> bool {
    let speed = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };
    let lead = (tick_ms as f64 * f64::from(speed)) as u64;
    position_ms.saturating_add(lead) >= end_ms
}

/// The end-of-chapter timer's decision for one tick. `false` for items without chapters
/// and for the LAST chapter of a track: there the track end (which the player task already
/// handles for the end-of-track timer) is the chapter end.
pub fn pause_at_chapter_end(
    starts: &[u64],
    position_ms: u64,
    duration_secs: u64,
    speed: f32,
    tick_ms: u64,
) -> bool {
    if starts.is_empty() {
        return false;
    }
    let end = chapter_end_secs(starts, position_ms / 1000, duration_secs);
    if end == u64::MAX || (duration_secs > 0 && end >= duration_secs) {
        return false;
    }
    chapter_end_reached(position_ms, end.saturating_mul(1000), speed, tick_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn ep_progress(position: u32, played: bool, last_played_at: u64) -> EpisodeProgress {
        EpisodeProgress {
            position_secs: position,
            played,
            last_played_at,
            ..Default::default()
        }
    }

    #[test]
    fn idle_is_zero_without_history_or_after_clock_jump() {
        assert_eq!(idle_secs(0, NOW), 0);
        assert_eq!(idle_secs(NOW + 100, NOW), 0);
        assert_eq!(idle_secs(NOW - 90, NOW), 90);
    }

    #[test]
    fn rewind_follows_the_idle_time_and_can_be_disabled() {
        assert_eq!(with_smart_rewind(1000, 5, true), 1000);
        assert_eq!(with_smart_rewind(1000, 30, true), 997);
        assert_eq!(with_smart_rewind(1000, 300, true), 992);
        assert_eq!(with_smart_rewind(1000, 7200, true), 970);
        assert_eq!(with_smart_rewind(1000, 7200, false), 1000);
        assert_eq!(with_smart_rewind(10, 7200, true), 0, "never below zero");
        assert_eq!(with_smart_rewind(0, 7200, true), 0);
    }

    #[test]
    fn podcast_without_progress_starts_at_zero() {
        assert_eq!(podcast_start_secs(None, Some(3600), true, NOW), 0);
    }

    #[test]
    fn podcast_resumes_and_rewinds_after_a_long_break() {
        let p = ep_progress(1200, false, NOW - 3 * 3600);
        assert_eq!(podcast_start_secs(Some(&p), Some(3600), true, NOW), 1170);
        assert_eq!(podcast_start_secs(Some(&p), Some(3600), false, NOW), 1200);
    }

    #[test]
    fn podcast_resume_just_after_a_short_pause_does_not_rewind() {
        let p = ep_progress(1200, false, NOW - 4);
        assert_eq!(podcast_start_secs(Some(&p), Some(3600), true, NOW), 1200);
    }

    #[test]
    fn played_or_barely_started_or_nearly_finished_episodes_start_at_zero() {
        assert_eq!(
            podcast_start_secs(
                Some(&ep_progress(1200, true, NOW - 999)),
                Some(3600),
                true,
                NOW
            ),
            0
        );
        assert_eq!(
            podcast_start_secs(
                Some(&ep_progress(3, false, NOW - 999)),
                Some(3600),
                true,
                NOW
            ),
            0
        );
        assert_eq!(
            podcast_start_secs(
                Some(&ep_progress(3590, false, NOW - 999)),
                Some(3600),
                true,
                NOW
            ),
            0
        );
    }

    #[test]
    fn book_resumes_only_in_the_saved_file() {
        let p = BookProgress {
            file_index: 2,
            offset_secs: 500,
            last_played_at: NOW - 3 * 3600,
            ..Default::default()
        };
        assert_eq!(book_start_secs(Some(&p), 2, true, NOW), 470);
        assert_eq!(book_start_secs(Some(&p), 2, false, NOW), 500);
        assert_eq!(book_start_secs(Some(&p), 1, true, NOW), 0);
        assert_eq!(book_start_secs(Some(&p), 3, true, NOW), 0);
        assert_eq!(book_start_secs(None, 0, true, NOW), 0);
    }

    #[test]
    fn finished_or_barely_started_book_file_starts_at_zero() {
        let done = BookProgress {
            file_index: 0,
            offset_secs: 500,
            finished: true,
            ..Default::default()
        };
        assert_eq!(book_start_secs(Some(&done), 0, true, NOW), 0);
        let fresh = BookProgress {
            file_index: 0,
            offset_secs: 2,
            ..Default::default()
        };
        assert_eq!(book_start_secs(Some(&fresh), 0, true, NOW), 0);
    }

    #[test]
    fn progress_duration_ignores_unknown_and_endless() {
        assert_eq!(progress_duration(0), None);
        assert_eq!(progress_duration(u64::MAX), None);
        assert_eq!(progress_duration(3600), Some(3600));
        assert_eq!(progress_duration(u64::from(u32::MAX) + 10), Some(u32::MAX));
    }

    #[test]
    fn file_index_only_for_audiobooks() {
        assert_eq!(file_index_of(&SpokenRef::audiobook("book", 7)), Some(7));
        assert_eq!(file_index_of(&SpokenRef::podcast("feed", "ep")), None);
    }

    fn episode(url: &str) -> Episode {
        Episode {
            id: "e".into(),
            enclosure_url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn media_url_goes_through_the_policy_again() {
        assert!(podcast_media_url(&episode("https://example.com/a.mp3")).is_some());
        assert!(podcast_media_url(&episode("javascript:alert(1)")).is_none());
        assert!(podcast_media_url(&episode("file:///etc/passwd")).is_none());
        assert!(podcast_media_url(&episode("https://user:pw@example.com/a.mp3")).is_none());
        assert!(podcast_media_url(&episode("")).is_none());
    }

    #[test]
    fn extension_hint_prefers_mime_then_url() {
        assert_eq!(
            audio_extension_hint("audio/mpeg", "https://x/y"),
            Some("mp3")
        );
        assert_eq!(
            audio_extension_hint("Audio/MP4; charset=x", "https://x/y"),
            Some("m4a")
        );
        assert_eq!(
            audio_extension_hint("", "https://x/ep.ogg?token=1#t"),
            Some("ogg")
        );
        assert_eq!(
            audio_extension_hint("application/octet-stream", "https://x/ep.mp3"),
            Some("mp3")
        );
        assert_eq!(audio_extension_hint("", "https://x/episode"), None);
        assert_eq!(audio_extension_hint("", ""), None);
    }

    fn chap(ms: u64) -> Chapter {
        Chapter {
            start_ms: ms,
            ..Default::default()
        }
    }

    #[test]
    fn podcast_chapter_starts_are_sorted_unique_seconds() {
        let list = [chap(600_000), chap(0), chap(600_400), chap(90_000)];
        assert_eq!(podcast_chapter_starts(&list), vec![0, 90, 600]);
        assert!(podcast_chapter_starts(&[]).is_empty());
    }

    fn gc(file_index: usize, offset: u32) -> GlobalChapter {
        GlobalChapter {
            title: String::new(),
            start_secs: 0,
            end_secs: 0,
            file_index,
            offset_in_file_secs: offset,
        }
    }

    #[test]
    fn book_chapter_starts_only_cover_the_playing_file() {
        let list = [gc(0, 0), gc(0, 300), gc(1, 0), gc(1, 120)];
        assert_eq!(book_chapter_starts(&list, 0), vec![0, 300]);
        assert_eq!(book_chapter_starts(&list, 1), vec![0, 120]);
        assert!(book_chapter_starts(&list, 2).is_empty());
    }

    #[test]
    fn chapter_end_is_the_next_start_or_the_track_end() {
        let starts = [0, 300, 900];
        assert_eq!(chapter_end_secs(&starts, 10, 1200), 300);
        assert_eq!(chapter_end_secs(&starts, 299, 1200), 300);
        assert_eq!(
            chapter_end_secs(&starts, 300, 1200),
            900,
            "on a start = inside it"
        );
        assert_eq!(chapter_end_secs(&starts, 950, 1200), 1200);
        assert_eq!(chapter_end_secs(&[], 10, 1200), 1200);
        assert_eq!(
            chapter_end_secs(&starts, 950, 0),
            u64::MAX,
            "unknown length"
        );
        assert_eq!(
            chapter_end_secs(&[5000], 10, 1200),
            1200,
            "chapter past the end"
        );
    }

    #[test]
    fn chapter_end_is_reached_one_tick_early_scaled_by_speed() {
        assert!(!chapter_end_reached(299_000, 300_000, 1.0, 250));
        assert!(!chapter_end_reached(299_700, 300_000, 1.0, 250));
        assert!(chapter_end_reached(299_750, 300_000, 1.0, 250));
        assert!(chapter_end_reached(299_500, 300_000, 2.0, 250));
        assert!(!chapter_end_reached(299_400, 300_000, 2.0, 250));
        assert!(
            chapter_end_reached(300_500, 300_000, 1.0, 250),
            "already past"
        );
        assert!(
            !chapter_end_reached(0, u64::MAX, 3.0, 250),
            "unknown end never fires"
        );
        assert!(
            chapter_end_reached(299_750, 300_000, f32::NAN, 250),
            "bad speed counts as 1.0"
        );
    }

    #[test]
    fn pause_decision_ignores_chapterless_items_and_the_last_chapter() {
        let starts = [0, 300, 900];
        assert!(!pause_at_chapter_end(&[], 299_900, 1200, 1.0, 250));
        assert!(!pause_at_chapter_end(&starts, 100_000, 1200, 1.0, 250));
        assert!(pause_at_chapter_end(&starts, 299_800, 1200, 1.0, 250));
        assert!(pause_at_chapter_end(&starts, 899_800, 1200, 1.0, 250));
        // last chapter ends with the track: the end-of-track path owns it
        assert!(!pause_at_chapter_end(&starts, 1_199_900, 1200, 1.0, 250));
        // unknown length: the last chapter has no end we could aim at
        assert!(!pause_at_chapter_end(&starts, 1_000_000, 0, 1.0, 250));
    }
}
