//! Skips the SponsorBlock "Non-Music Section" parts (film intros/outros,
//! skits, silence) of YouTube music videos while streaming. Called once per
//! player tick with the current position; segments load lazily in the
//! background, and playback never waits for them.

use crate::use_player_controller::PlayerController;
use dioxus::prelude::*;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A seek on a stream can take a moment to show in the reported position;
/// don't fire the same jump again meanwhile.
const REPEAT_GUARD: Duration = Duration::from_secs(3);
/// A segment ending this close to the end of the track means the rest is
/// non-music: go to the next song instead of seeking to the very end.
const END_OF_TRACK_SECS: f64 = 1.5;

pub enum Action {
    SeekTo(f64),
    Next,
}

static LAST_JUMP: Mutex<Option<(String, u64, Instant)>> = Mutex::new(None);

/// Video id of a `ytmusic:<id>[:...]` track path.
fn video_id(path: &str) -> Option<&str> {
    path.strip_prefix("ytmusic:")?
        .split(':')
        .next()
        .filter(|id| !id.is_empty())
}

/// What to do at `pos_secs` of the current track, if anything.
pub fn check(ctrl: &PlayerController, pos_secs: f64) -> Option<Action> {
    if !ctrl.config.peek().skip_non_music.unwrap_or(true) || *ctrl.is_loading.peek() {
        return None;
    }
    let idx = ctrl.get_current_track_index()?;
    let path = ctrl
        .queue
        .peek()
        .get(idx)?
        .path
        .to_string_lossy()
        .to_string();
    let id = video_id(&path)?.to_string();
    let duration = *ctrl.current_song_duration.peek();
    let duration = (duration > 0 && duration != u64::MAX).then_some(duration as f64);

    let Some(segments) = ::server::sponsorblock::cached(&id) else {
        if ::server::sponsorblock::begin(&id) {
            spawn(async move {
                ::server::sponsorblock::fetch(&id, duration).await;
            });
        }
        return None;
    };
    let target = ::server::sponsorblock::skip_target(&segments, pos_secs)?;

    let key = (target * 1000.0) as u64;
    if let Ok(mut last) = LAST_JUMP.lock() {
        if let Some((last_id, last_key, at)) = last.as_ref()
            && *last_id == id
            && *last_key == key
            && at.elapsed() < REPEAT_GUARD
        {
            return None;
        }
        *last = Some((id, key, Instant::now()));
    }
    match duration {
        Some(d) if target >= d - END_OF_TRACK_SECS => Some(Action::Next),
        _ => Some(Action::SeekTo(target)),
    }
}

#[cfg(test)]
mod tests {
    use super::video_id;

    #[test]
    fn reads_video_id_from_track_paths() {
        assert_eq!(video_id("ytmusic:Bm5iA4Zupek"), Some("Bm5iA4Zupek"));
        assert_eq!(video_id("ytmusic:abc:urlhex_00ff"), Some("abc"));
        assert_eq!(video_id("C:/Music/song.flac"), None);
        assert_eq!(video_id("ytmusic:"), None);
    }
}
