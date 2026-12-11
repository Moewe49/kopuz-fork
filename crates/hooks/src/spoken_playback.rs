//! Pure decisions the player controller makes for podcast / audiobook playback
//! (SP-H2): where to start, how far to rewind, which URL to stream, what the engine
//! should be told about the format. No signals, no IO — the controller
//! (`use_player_controller/spoken.rs`) feeds these with store values and acts on the answer.

use config::audiobook::BookProgress;
use config::podcast::{Episode, EpisodeProgress};
use config::spoken::{MIN_RESUME_SECS, SpokenKind, SpokenRef};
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
}
