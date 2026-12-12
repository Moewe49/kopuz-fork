//! Podcast / audiobook behaviour of the player controller (SP-H2): what is playing, where
//! to resume, smart rewind after a pause, writing progress, playback speed, artwork.
//! The decisions themselves are `crate::spoken_playback` and `crate::spoken_policy`; this file
//! only reads the controller/store state and applies the answers. Music tracks never reach
//! any of it (`spoken_ref` is `None`), so their behaviour is unchanged.
// Android plays through ExoPlayer: the engine-side helpers below are unused there.
#![cfg_attr(target_os = "android", allow(dead_code))]

use super::PlayerController;
use crate::spoken_playback as pb;
use crate::spoken_policy::{crossfade_seconds_for, effective_speed, kind_of};
use config::spoken::{SpokenKind, SpokenRef, clamp_speed};
use dioxus::prelude::*;
use reader::Track;
use reader::audiobook::chapters::{chapters_of, global_position, progress_at};
use reader::podcast::state::smart_rewind_secs;

impl PlayerController {
    /// The spoken reference of the track at play-order index `idx`.
    pub(super) fn spoken_kind_at(&self, idx: usize) -> Option<SpokenKind> {
        self.get_track_at(idx).as_ref().and_then(kind_of)
    }

    /// The spoken reference of the current queue entry.
    pub fn current_spoken_ref(&self) -> Option<SpokenRef> {
        self.current_track()
            .as_ref()
            .and_then(reader::spoken::spoken_ref)
    }

    /// Crossfade seconds for the move from the current entry to `next` (0 when either is
    /// spoken, else the configured value).
    pub(super) fn crossfade_seconds_to(&self, next: &Track) -> u8 {
        let current = self
            .current_track_snapshot
            .peek()
            .as_ref()
            .and_then(kind_of);
        crossfade_seconds_for(self.config.peek().crossfade_seconds, current, kind_of(next))
    }

    /// Whether the end-of-track crossfade may start for the track that plays next in queue
    /// order (the task starts it a few seconds early, so the check must match what
    /// `play_next` will actually do).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub fn crossfade_allowed_for_next(&self) -> bool {
        let current = *self.current_queue_index.peek();
        let next = super::gapless::next_play_index(
            current,
            self.queue.peek().len(),
            *self.loop_mode.peek(),
        );
        // Unknown successor: the old behaviour (the new-play request re-checks anyway).
        let Some(next) = next.and_then(|i| self.get_track_at(i)) else {
            return true;
        };
        self.crossfade_seconds_to(&next) > 0
    }

    /// The web engine has no crossfade at all.
    #[cfg(target_arch = "wasm32")]
    pub fn crossfade_allowed_for_next(&self) -> bool {
        false
    }

    // ---- resume ------------------------------------------------------------

    /// Where a spoken `track` should start. `pending` is the position the controller already
    /// wanted to restore (queue restore, resume after a lost engine session); without it the
    /// store decides. Smart rewind is applied in both cases. `None` = from the beginning
    /// (or not a spoken track: the caller keeps `pending` untouched then).
    pub(super) fn spoken_start_secs(&self, track: &Track, pending: Option<u64>) -> Option<u64> {
        let spoken = reader::spoken::spoken_ref(track)?;
        let settings = self.spoken.settings();
        let now = config::plays::now_secs();
        let secs = match spoken.kind {
            SpokenKind::Podcast => {
                let progress = self
                    .spoken
                    .episode_progress(&spoken.container, &spoken.item);
                match pending {
                    Some(p) => pb::with_smart_rewind(
                        p,
                        pb::idle_secs(progress.as_ref().map_or(0, |p| p.last_played_at), now),
                        settings.smart_rewind,
                    ),
                    None => pb::podcast_start_secs(
                        progress.as_ref(),
                        pb::progress_duration(track.duration),
                        settings.smart_rewind,
                        now,
                    ),
                }
            }
            SpokenKind::Audiobook => {
                let index = pb::file_index_of(&spoken)?;
                let progress = self.spoken.book_progress(&spoken.container);
                match pending {
                    Some(p) => pb::with_smart_rewind(
                        p,
                        pb::idle_secs(progress.as_ref().map_or(0, |p| p.last_played_at), now),
                        settings.smart_rewind,
                    ),
                    None => {
                        pb::book_start_secs(progress.as_ref(), index, settings.smart_rewind, now)
                    }
                }
            }
        };
        (secs > 0).then_some(secs)
    }

    // ---- progress ------------------------------------------------------------

    /// Writes the position of the current spoken entry into the store (throttled unless
    /// `force`: pause, track change, end of an item). Does nothing for music.
    pub fn record_spoken_progress(&self, force: bool) {
        let Some(track) = self.current_track() else {
            return;
        };
        let Some(spoken) = reader::spoken::spoken_ref(&track) else {
            return;
        };
        let position = *self.current_song_progress.peek();
        // 0 is the transient before a resume seek lands: never overwrite a saved position
        // with it.
        if position == 0 || *self.is_loading.peek() {
            return;
        }
        match spoken.kind {
            SpokenKind::Podcast => {
                let shown = *self.current_song_duration.peek();
                let duration =
                    pb::progress_duration(if shown > 0 { shown } else { track.duration });
                self.spoken.record_episode_position(
                    &spoken.container,
                    &spoken.item,
                    u32::try_from(position).unwrap_or(u32::MAX),
                    duration,
                    force,
                );
            }
            SpokenKind::Audiobook => {
                let (Some(index), Some(book)) = (
                    pb::file_index_of(&spoken),
                    self.spoken.book(&spoken.container),
                ) else {
                    return;
                };
                let prev = self
                    .spoken
                    .book_progress(&spoken.container)
                    .unwrap_or_default();
                let global =
                    global_position(&book, index, u32::try_from(position).unwrap_or(u32::MAX));
                let next = progress_at(&book, &prev, global, config::plays::now_secs());
                self.spoken
                    .set_book_progress(&spoken.container, next, force);
            }
        }
    }

    /// Pause: save the position for sure and remember when, for the rewind on resume.
    pub(super) fn spoken_on_pause(&mut self) {
        if self.current_spoken_ref().is_none() {
            return;
        }
        self.record_spoken_progress(true);
        self.spoken_paused_at.set(Some(config::plays::now_secs()));
    }

    /// Resume with a live engine session: step back a little depending on how long the pause
    /// was (`smart_rewind`). Also clears the pause stamp.
    #[cfg(not(target_os = "android"))]
    pub(super) fn spoken_rewind_on_resume(&mut self) {
        let paused_at = self.spoken_paused_at.peek().as_ref().copied();
        self.spoken_paused_at.set(None);
        let Some(paused_at) = paused_at else {
            return;
        };
        if self.current_spoken_ref().is_none() || !self.spoken.settings().smart_rewind {
            return;
        }
        let back = u64::from(smart_rewind_secs(
            config::plays::now_secs().saturating_sub(paused_at),
        ));
        if back == 0 {
            return;
        }
        let position = self.player.peek().get_position().as_secs();
        let target = position.saturating_sub(back);
        if self
            .player
            .write()
            .seek(std::time::Duration::from_secs(target))
        {
            self.current_song_progress.set(target);
        }
    }

    // ---- speed -----------------------------------------------------------------

    /// Speed a track should play at: its own remembered speed, else the show's, else the
    /// default; music always 1.0.
    pub(super) fn speed_for_track(&self, track: &Track) -> f32 {
        let spoken = reader::spoken::spoken_ref(track);
        let (item, show) = match &spoken {
            Some(r) if r.kind == SpokenKind::Podcast => (
                self.spoken
                    .episode_progress(&r.container, &r.item)
                    .and_then(|p| p.speed),
                self.spoken.subscription(&r.container).and_then(|s| s.speed),
            ),
            Some(r) => (
                self.spoken
                    .book_progress(&r.container)
                    .and_then(|p| p.speed),
                None,
            ),
            None => (None, None),
        };
        effective_speed(
            spoken.as_ref().map(|r| r.kind),
            item,
            show,
            &self.spoken.settings(),
        )
    }

    /// Tells the engine the speed for `track` (before it starts, so no re-anchor happens).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn apply_speed_for(&mut self, track: &Track) {
        let speed = self.speed_for_track(track);
        if (self.player.peek().speed() - speed).abs() > f32::EPSILON {
            self.player.write().set_speed(speed);
        }
    }

    /// The speed chip: sets the speed of the playing spoken item, remembers it for that
    /// episode / book and applies it right away. No-op for music.
    pub fn set_playback_speed(&mut self, speed: f32) {
        let Some(spoken) = self.current_spoken_ref() else {
            return;
        };
        let speed = clamp_speed(speed);
        #[cfg(not(target_arch = "wasm32"))]
        self.player.write().set_speed(speed);
        match spoken.kind {
            SpokenKind::Podcast => {
                let mut next = self
                    .spoken
                    .episode_progress(&spoken.container, &spoken.item)
                    .unwrap_or_default();
                next.speed = Some(speed);
                self.spoken
                    .set_episode_progress(&spoken.container, &spoken.item, next);
            }
            SpokenKind::Audiobook => {
                let mut next = self
                    .spoken
                    .book_progress(&spoken.container)
                    .unwrap_or_default();
                next.speed = Some(speed);
                self.spoken.set_book_progress(&spoken.container, next, true);
            }
        }
    }

    // ---- chapters ------------------------------------------------------------

    /// Chapter starts, in seconds inside the playing track (episode / book file), of the
    /// current spoken entry; empty for music or when there are none.
    pub fn current_chapter_starts(&self) -> Vec<u64> {
        let Some(spoken) = self.current_spoken_ref() else {
            return Vec::new();
        };
        match spoken.kind {
            SpokenKind::Podcast => self
                .spoken
                .episode(&spoken.container, &spoken.item)
                .map(|e| pb::podcast_chapter_starts(&e.chapters))
                .unwrap_or_default(),
            SpokenKind::Audiobook => {
                let (Some(index), Some(book)) = (
                    pb::file_index_of(&spoken),
                    self.spoken.book(&spoken.container),
                ) else {
                    return Vec::new();
                };
                pb::book_chapter_starts(&chapters_of(&book), index)
            }
        }
    }

    /// Fetches the `podcast:chapters` file of an episode that has none yet and keeps the
    /// result in the store. Fire and forget; every failure just means "no chapters".
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn fetch_podcast_chapters(&self, feed_id: &str, episode_id: &str) {
        let Some(episode) = self.spoken.episode(feed_id, episode_id) else {
            return;
        };
        let Some(url) = episode
            .chapters_url
            .clone()
            .filter(|_| episode.chapters.is_empty())
        else {
            return;
        };
        let store = self.spoken;
        let (feed_id, episode_id) = (feed_id.to_string(), episode_id.to_string());
        spawn(async move {
            let Ok(client) = ::server::podcast::build_client() else {
                return;
            };
            let chapters = ::server::podcast::fetch_chapters(&client, &url).await;
            store.set_episode_chapters(&feed_id, &episode_id, chapters);
        });
    }

    /// Speed the timers and the UI should count with: the engine's, 1.0 where there is none.
    pub fn effective_playback_speed(&self) -> f32 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.player.peek().speed()
        }
        #[cfg(target_arch = "wasm32")]
        {
            1.0
        }
    }

    // ---- artwork -----------------------------------------------------------------

    /// Cover for a spoken track: episode image, else the show's; the book's cover file.
    /// `None` for music (and when nothing is known).
    pub(super) fn spoken_cover_url(&self, track: &Track) -> Option<String> {
        let spoken = reader::spoken::spoken_ref(track)?;
        match spoken.kind {
            SpokenKind::Podcast => self
                .spoken
                .episode(&spoken.container, &spoken.item)
                .and_then(|e| e.image_url)
                .or_else(|| {
                    self.spoken
                        .subscription(&spoken.container)
                        .and_then(|s| s.image_url)
                })
                .filter(|u| !u.is_empty()),
            SpokenKind::Audiobook => self
                .spoken
                .book(&spoken.container)
                .and_then(|b| b.cover_path)
                .and_then(|p| utils::format_artwork_url(Some(&p)))
                .map(|u| u.as_ref().to_string()),
        }
    }
}
