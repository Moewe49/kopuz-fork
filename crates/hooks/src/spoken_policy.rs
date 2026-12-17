//! What changes when the playing item is spoken word (podcast / audiobook)
//! instead of music. Pure decisions, no signals: the controller and the player
//! task ask these functions and act on the answer, so the rules stay testable
//! and live in one place.
//!
//! * No gapless chaining and no crossfade into or out of a spoken item.
//! * Spoken items never count as music listens: no `listen_counts`,
//!   `play_history`, `recently_played`, `plays.jsonl`, scrobble, Discord "now
//!   playing" track-count, For You / smart-playlist input.
//! * Position is saved while playing (`reader::podcast::state::SaveThrottle`).
//! * Playback speed applies only to spoken items; music always plays at 1.0.

use config::spoken::{SpokenKind, SpokenSettings, clamp_speed};
use reader::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackPolicy {
    /// May this item be chained gaplessly to the next one?
    pub allow_gapless: bool,
    /// May this item crossfade with its neighbours?
    pub allow_crossfade: bool,
    /// Does finishing it count as a music play (stats, history, For You)?
    pub count_as_music_listen: bool,
    /// Send it to Last.fm / ListenBrainz?
    pub scrobble: bool,
    /// Persist the position while playing?
    pub track_progress: bool,
    /// Show speed and skip controls?
    pub speed_controls: bool,
}

/// `None` = music (or anything that is not spoken). Music: gapless, crossfade, listen
/// counting and scrobbling on; progress tracking and speed controls off. Spoken (either
/// kind): the exact opposite.
pub fn policy_for(kind: Option<SpokenKind>) -> PlaybackPolicy {
    let spoken = kind.is_some();
    PlaybackPolicy {
        allow_gapless: !spoken,
        allow_crossfade: !spoken,
        count_as_music_listen: !spoken,
        scrobble: !spoken,
        track_progress: spoken,
        speed_controls: spoken,
    }
}

/// Spoken kind of a queue track (`reader::spoken::spoken_ref`), `None` for music.
pub fn kind_of(track: &Track) -> Option<SpokenKind> {
    reader::spoken::spoken_ref(track).map(|r| r.kind)
}

/// Playback speed for an item: music -> 1.0 always. Spoken -> the item's own remembered
/// speed, else the show's (`Subscription::speed`), else `settings.default_speed`,
/// run through `clamp_speed`.
pub fn effective_speed(
    kind: Option<SpokenKind>,
    item_speed: Option<f32>,
    show_speed: Option<f32>,
    settings: &SpokenSettings,
) -> f32 {
    if kind.is_none() {
        return 1.0;
    }
    let speed = item_speed.or(show_speed).unwrap_or(settings.default_speed);
    clamp_speed(speed)
}

/// Crossfade length to use for the transition `current -> next`: 0 if either side is
/// spoken, else `configured`.
pub fn crossfade_seconds_for(
    configured: u8,
    current: Option<SpokenKind>,
    next: Option<SpokenKind>,
) -> u8 {
    if current.is_some() || next.is_some() {
        0
    } else {
        configured
    }
}

/// Whether gapless chaining is allowed for `current -> next`: the user setting must be on
/// AND neither side may be spoken. (The existing `gapless_wanted` still decides about
/// crossfade/loop mode; this is an additional gate.)
pub fn gapless_allowed_for(
    enabled: bool,
    current: Option<SpokenKind>,
    next: Option<SpokenKind>,
) -> bool {
    enabled && current.is_none() && next.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::spoken::clamp_speed;
    use std::path::PathBuf;

    fn track(path: &str, album_id: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: album_id.into(),
            title: "t".into(),
            artist: "a".into(),
            album: "al".into(),
            duration: 100,
            khz: 0,
            bitrate: 0,
            bit_depth: 0,
            format: String::new(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: vec![],
            replay_gain: Default::default(),
        }
    }

    const PODCAST: Option<SpokenKind> = Some(SpokenKind::Podcast);
    const BOOK: Option<SpokenKind> = Some(SpokenKind::Audiobook);

    #[test]
    fn music_policy() {
        let p = policy_for(None);
        assert!(p.allow_gapless && p.allow_crossfade && p.count_as_music_listen && p.scrobble);
        assert!(!p.track_progress && !p.speed_controls);
    }

    #[test]
    fn spoken_policy_is_the_opposite_for_both_kinds() {
        for kind in [PODCAST, BOOK] {
            let p = policy_for(kind);
            assert!(
                !p.allow_gapless && !p.allow_crossfade && !p.count_as_music_listen && !p.scrobble,
                "{kind:?}"
            );
            assert!(p.track_progress && p.speed_controls, "{kind:?}");
        }
    }

    #[test]
    fn kind_of_tracks() {
        assert_eq!(kind_of(&track("podcast:feed:ep", "")), PODCAST);
        assert_eq!(kind_of(&track("/b/x.mp3", "spoken:book:book1:0")), BOOK);
        assert_eq!(kind_of(&track("/m/x.flac", "album-1")), None);
        assert_eq!(kind_of(&track("radio:abc", "")), None);
    }

    #[test]
    fn speed_resolution_order() {
        let mut s = SpokenSettings::default();
        s.default_speed = 1.25;
        assert_eq!(effective_speed(PODCAST, Some(2.0), Some(1.5), &s), 2.0);
        assert_eq!(effective_speed(PODCAST, None, Some(1.5), &s), 1.5);
        assert_eq!(effective_speed(BOOK, None, None, &s), 1.25);
    }

    #[test]
    fn speed_is_clamped_and_music_is_always_one() {
        let s = SpokenSettings::default();
        assert_eq!(effective_speed(PODCAST, Some(9.0), None, &s), 3.0);
        assert_eq!(
            effective_speed(PODCAST, Some(0.1), None, &s),
            clamp_speed(0.1)
        );
        assert_eq!(effective_speed(None, Some(2.0), Some(2.0), &s), 1.0);
    }

    #[test]
    fn crossfade_is_off_next_to_spoken_items() {
        assert_eq!(crossfade_seconds_for(6, None, None), 6);
        assert_eq!(crossfade_seconds_for(6, PODCAST, None), 0);
        assert_eq!(crossfade_seconds_for(6, None, BOOK), 0);
        assert_eq!(crossfade_seconds_for(6, PODCAST, PODCAST), 0);
        assert_eq!(crossfade_seconds_for(0, None, None), 0);
    }

    #[test]
    fn gapless_is_off_next_to_spoken_items() {
        assert!(gapless_allowed_for(true, None, None));
        assert!(!gapless_allowed_for(false, None, None));
        assert!(!gapless_allowed_for(true, PODCAST, None));
        assert!(!gapless_allowed_for(true, None, BOOK));
        assert!(!gapless_allowed_for(true, BOOK, BOOK));
    }
}
