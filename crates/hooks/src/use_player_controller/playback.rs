//! Starting playback of a queue entry on the in-process (cpal) engine.
//!
//! [`PlayerController::play_track_local_engine`] builds a [`PlayRequest`] and hands it to
//! one of three start paths: the offline cache (this file), a network stream
//! (`stream.rs`), or a plain local file (this file). Shared bookkeeping (transition start,
//! loading metadata, failure tails) lives here too so the paths stay in step.

use super::PlayerController;
use super::stream::StreamItem;
use dioxus::prelude::*;
use player::player::NowPlayingMeta;
use reader::Track;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use super::scrobbling;
#[cfg(not(target_arch = "wasm32"))]
use player::decoder::{self, OpenedSource};

/// Everything a start path needs to know about the track being started.
#[derive(Clone)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(super) struct PlayRequest {
    /// Play-order index of the track in the queue.
    pub(super) idx: usize,
    pub(super) track: Track,
    pub(super) use_crossfade: bool,
    pub(super) crossfade_duration: Duration,
    pub(super) restore_seek_secs: Option<u64>,
    pub(super) clear_pending_resume_on_success: bool,
    /// Duration/progress of the track being faded out, for the deferred crossfade UI.
    pub(super) outgoing_duration_secs: u64,
    pub(super) outgoing_progress_secs: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) replay_gain: config::ReplayGainInfo,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) album_context: bool,
    /// `play_generation` this request was issued under; results of older ones are dropped.
    pub(super) current_gen: usize,
}

impl PlayRequest {
    /// Now-playing metadata for this track. `duration_secs` is passed in because stream
    /// resolves can upgrade it past the (possibly 0) queue metadata.
    pub(super) fn now_playing_meta(
        &self,
        duration_secs: u64,
        artwork: Option<String>,
    ) -> NowPlayingMeta {
        NowPlayingMeta {
            title: self.track.title.clone(),
            artist: self.track.artist.clone(),
            album: self.track.album.clone(),
            duration: Duration::from_secs(duration_secs),
            artwork,
            #[cfg(not(target_arch = "wasm32"))]
            replay_gain: self.replay_gain,
            #[cfg(target_arch = "wasm32")]
            replay_gain: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            album_context: self.album_context,
            #[cfg(target_arch = "wasm32")]
            album_context: false,
        }
    }
}

impl PlayerController {
    /// The in-process (cpal) engine path of `play_track_no_history_with_transition`:
    /// resolve, open and start `idx`. Not built on Android, where ExoPlayer plays.
    pub(super) fn play_track_local_engine(
        &mut self,
        idx: usize,
        allow_crossfade: bool,
        current_gen: usize,
    ) {
        let Some(track) = self.get_track_at(idx) else {
            return;
        };
        let req = self.new_play_request(idx, track, allow_crossfade, current_gen);

        let path_str = req.track.path.to_string_lossy().to_string();
        let scheme = path_str
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_radio_item = scheme.as_str() == "radio";
        let is_soundcloud_item = scheme.as_str() == "soundcloud";
        let is_server_item = matches!(
            scheme.as_str(),
            "jellyfin" | "subsonic" | "custom" | "ytmusic" | "soundcloud"
        );

        if scheme == reader::spoken::PODCAST_PATH_SCHEME {
            self.play_podcast(req);
            return;
        }

        if !(is_server_item || is_radio_item) {
            self.play_local_file(req);
            return;
        }

        let mut parts = path_str.split(':').skip(1);
        let item = StreamItem {
            id: parts.next().unwrap_or("").to_string(),
            stream_id: parts.next().unwrap_or("").to_string(),
            is_radio_item,
            is_soundcloud_item,
            podcast: None,
        };

        // Check offline cache first
        #[cfg(not(target_arch = "wasm32"))]
        if is_server_item && self.try_play_offline(&req, &item.id) {
            return;
        }

        self.play_stream(req, item);
    }

    /// Reads the resume/crossfade state for `track` and notes which queue position starts.
    fn new_play_request(
        &mut self,
        idx: usize,
        track: Track,
        allow_crossfade: bool,
        current_gen: usize,
    ) -> PlayRequest {
        let (pending_seek_secs, clear_pending_resume_on_success) = self.pending_resume_seek(&track);
        // Podcasts / audiobooks resume from the store (queue-restore positions are kept and
        // get the smart rewind too); music keeps the controller's own resume position.
        let restore_seek_secs = if reader::spoken::is_spoken(&track) {
            self.spoken_start_secs(&track, pending_seek_secs)
        } else {
            pending_seek_secs
        };
        // Crossfade configured seconds, or 0 when the outgoing or the incoming entry is spoken.
        let crossfade_secs = self.crossfade_seconds_to(&track);
        let use_crossfade = allow_crossfade
            && crossfade_secs > 0
            && self.should_crossfade()
            && restore_seek_secs.is_none_or(|secs| secs == 0);
        let outgoing_duration_secs = *self.current_song_duration.peek();
        let outgoing_progress_secs =
            (*self.current_song_progress.peek()).min(outgoing_duration_secs);
        if !use_crossfade {
            self.clear_pending_crossfade_ui();
        }
        let crossfade_duration = Duration::from_secs(u64::from(crossfade_secs));
        #[cfg(not(target_arch = "wasm32"))]
        let replay_gain = self.replay_gain_for(&track);
        #[cfg(not(target_arch = "wasm32"))]
        let album_context = self.album_context_at(idx);

        PlayRequest {
            idx,
            track,
            use_crossfade,
            crossfade_duration,
            restore_seek_secs,
            clear_pending_resume_on_success,
            outgoing_duration_secs,
            outgoing_progress_secs,
            #[cfg(not(target_arch = "wasm32"))]
            replay_gain,
            #[cfg(not(target_arch = "wasm32"))]
            album_context,
            current_gen,
        }
    }

    // ── shared bookkeeping ──────────────────────────────────────────────────

    /// Cuts the outgoing track unless this start is a crossfade. `set_queue_index` also
    /// moves the queue cursor to the new track (the stream path leaves that to
    /// [`Self::show_loading_metadata`]).
    pub(super) fn begin_transition(&mut self, req: &PlayRequest, set_queue_index: bool) {
        if req.use_crossfade {
            return;
        }
        if set_queue_index {
            self.current_queue_index.set(req.idx);
        }
        self.player.write().stop_for_transition();
        self.is_playing.set(false);
    }

    /// Shows the incoming track's title/cover while it loads (not during a crossfade,
    /// where the outgoing track stays on screen until the fade commits).
    pub(super) fn show_loading_metadata(&mut self, req: &PlayRequest, cover_url: &str) {
        if !req.use_crossfade {
            self.hydrate_current_track_metadata(req.idx, 0);
            self.current_song_cover_url.set(cover_url.to_string());
        }
    }

    /// Error tail: leave the loading state without touching `is_playing`.
    ///
    /// When the start was an automatic advance (`skip_in_progress`), the
    /// failure is flagged so the player task moves on to the next track
    /// instead of leaving the queue stranded on the failed one (stream URLs
    /// that expired while the app was backgrounded fail exactly here).
    pub(crate) fn fail_loading(&mut self) {
        if *self.skip_in_progress.peek() {
            AUTO_ADVANCE_FAILED.store(true, std::sync::atomic::Ordering::Release);
        }
        self.is_loading.set(false);
        self.skip_in_progress.set(false);
    }

    /// Hands an opened source to the engine: crossfade into it, or replace the current one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn engine_play(
        &mut self,
        req: &PlayRequest,
        (source, hint): OpenedSource,
        meta: NowPlayingMeta,
    ) -> Result<(), String> {
        // Before the session starts, so the speed is part of it (music: back to 1.0).
        self.apply_speed_for(&req.track);
        if req.use_crossfade {
            self.player
                .write()
                .crossfade_to(source, meta, hint, req.crossfade_duration)
        } else {
            self.player.write().play(source, meta, hint)
        }
    }

    /// Success tail shared by the offline and stream paths: volume, resume seek, and the
    /// progress/crossfade UI. `seek_updates_progress` mirrors each path's historic behavior.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn apply_started_state(&mut self, req: &PlayRequest, seek_updates_progress: bool) {
        self.player.write().set_volume(*self.volume.peek());
        if let Some(seek_secs) = req.restore_seek_secs
            && seek_secs > 0
        {
            let accepted = self.player.write().seek(Duration::from_secs(seek_secs));
            if accepted && seek_updates_progress {
                self.current_song_progress.set(seek_secs);
            }
        }
        if req.use_crossfade {
            self.schedule_pending_crossfade_ui(
                req.idx,
                req.outgoing_duration_secs,
                req.outgoing_progress_secs,
            );
        } else {
            self.current_song_progress.set(0);
        }
    }

    // ── offline cache ───────────────────────────────────────────────────────

    /// Path of the downloaded copy of server track `id`, if it exists and is usable.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn offline_path_for(&mut self, id: &str) -> Option<std::path::PathBuf> {
        let local = self
            .config
            .read()
            .offline_tracks
            .get(id)
            .map(std::path::PathBuf::from)
            .filter(|p| p.exists())?;
        // Evict stale entries saved with the wrong ".audio"/".bin" fallback
        let bad_ext = matches!(
            local.extension().and_then(|e| e.to_str()),
            Some("audio") | Some("bin")
        );
        if bad_ext {
            let _ = std::fs::remove_file(&local);
            self.config.write().offline_tracks.remove(id);
            return None;
        }
        Some(local)
    }

    /// Plays the offline copy of server track `id` when there is one. Returns whether it
    /// took over; `false` leaves everything untouched so the stream path can run.
    #[cfg(not(target_arch = "wasm32"))]
    fn try_play_offline(&mut self, req: &PlayRequest, id: &str) -> bool {
        let Some(local_path) = self.offline_path_for(id) else {
            return false;
        };
        let Ok(opened) = decoder::open_file(&local_path) else {
            return false;
        };

        self.begin_transition(req, true);
        let cover_url = self.cover_url_for_track(&req.track);
        self.show_loading_metadata(req, &cover_url);
        self.is_loading.set(true);

        let mut ctrl = *self;
        let req = req.clone();
        spawn(async move {
            if *ctrl.play_generation.read() == req.current_gen {
                ctrl.start_offline_playback(&req, opened, cover_url);
            }
        });
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_offline_playback(
        &mut self,
        req: &PlayRequest,
        opened: OpenedSource,
        cover_url: String,
    ) {
        let meta = req.now_playing_meta(req.track.duration, Some(cover_url));
        if let Err(e) = self.engine_play(req, opened, meta) {
            eprintln!("Offline playback error: {e}");
            self.fail_loading();
            return;
        }
        self.apply_started_state(req, false);
        self.is_playing.set(true);
        self.is_loading.set(false);
        self.skip_in_progress.set(false);

        if req.clear_pending_resume_on_success {
            self.clear_pending_resume();
        }
    }

    // ── local file ──────────────────────────────────────────────────────────

    // Local files are not supported on web.
    #[cfg(target_arch = "wasm32")]
    fn play_local_file(&mut self, _req: PlayRequest) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn play_local_file(&mut self, req: PlayRequest) {
        if !req.use_crossfade {
            self.current_queue_index.set(req.idx);
        }
        let Ok(opened) = decoder::open_file(&req.track.path) else {
            // Missing/unreadable file: surface it instead of leaving the UI stuck.
            self.report_local_failure(format!("Could not open \"{}\"", req.track.title));
            return;
        };

        let artwork = self
            .spoken_cover_url(&req.track)
            .or_else(|| self.album_cover_path(&req.track));
        let meta = req.now_playing_meta(req.track.duration, artwork);
        if let Err(e) = self.engine_play(&req, opened, meta) {
            eprintln!("Playback error: {e}");
            self.report_local_failure(format!("Could not play \"{}\"", req.track.title));
            return;
        }
        self.player.write().set_volume(*self.volume.peek());

        self.skip_in_progress.set(false);

        if !req.use_crossfade {
            self.hydrate_current_track_metadata(req.idx, 0);
        } else {
            self.schedule_pending_crossfade_ui(
                req.idx,
                req.outgoing_duration_secs,
                req.outgoing_progress_secs,
            );
        }

        self.is_playing.set(true);

        if let Some(seek_secs) = req.restore_seek_secs
            && seek_secs > 0
        {
            self.apply_restore_seek(seek_secs);
        }
        if req.clear_pending_resume_on_success {
            self.clear_pending_resume();
        }
        // Audiobook files are real files but never music listens.
        if reader::spoken::counts_as_music_listen(&req.track) {
            spawn(scrobbling::scrobble_local_track(
                self.config,
                self.play_generation,
                req.track,
                req.current_gen,
            ));
        }
    }

    // ── podcast episodes ────────────────────────────────────────────────────

    /// `podcast:<feed>:<episode>`: the downloaded file when there is one, else the enclosure
    /// URL as a seekable stream. Anything unresolvable ends in a visible error.
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    fn play_podcast(&mut self, mut req: PlayRequest) {
        let Some((feed_id, episode_id)) =
            reader::spoken::parse_podcast_path(&req.track.path.to_string_lossy())
        else {
            self.report_podcast_failure(&req, "This episode reference is invalid.");
            return;
        };

        // Chapters come from a separate JSON file, fetched once per episode.
        #[cfg(not(target_arch = "wasm32"))]
        self.fetch_podcast_chapters(&feed_id, &episode_id);

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = self.spoken.downloaded_file(&feed_id, &episode_id) {
            // The queue keeps the `podcast:` path; only this start plays the file.
            req.track.path = file;
            self.play_local_file(req);
            return;
        }

        let Some(episode) = self.spoken.episode(&feed_id, &episode_id) else {
            self.report_podcast_failure(&req, "This episode is no longer in the subscription.");
            return;
        };
        let Some(url) = crate::spoken_playback::podcast_media_url(&episode) else {
            self.report_podcast_failure(&req, "This episode has no playable address.");
            return;
        };
        let cover_url = self.spoken_cover_url(&req.track).unwrap_or_default();
        let item = StreamItem {
            id: episode_id,
            stream_id: String::new(),
            is_radio_item: false,
            is_soundcloud_item: false,
            podcast: Some(super::stream::PodcastStream {
                url,
                cover_url,
                extension: crate::spoken_playback::audio_extension_hint(
                    &episode.enclosure_type,
                    &episode.enclosure_url,
                ),
            }),
        };
        self.play_stream(req, item);
    }

    fn report_podcast_failure(&mut self, req: &PlayRequest, message: &str) {
        self.playback_error
            .set(Some(format!("Could not play \"{}\": {message}", req.track.title)));
        self.is_playing.set(false);
        self.fail_loading();
    }

    /// Cover file of `track`'s album in the library, for local-file artwork.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn album_cover_path(&self, track: &Track) -> Option<String> {
        let lib = self.library.peek();
        lib.albums
            .iter()
            .find(|a| a.id == track.album_id)
            .and_then(|a| {
                a.cover_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
            })
    }

    /// Error tail of the local-file path: show `message` and stop.
    #[cfg(not(target_arch = "wasm32"))]
    fn report_local_failure(&mut self, message: String) {
        self.playback_error.set(Some(message));
        self.is_playing.set(false);
        self.fail_loading();
    }
}

/// Set by [`fail_loading`] when an automatic advance failed to start the next
/// track; consumed by the player task, which then skips onward (bounded).
pub(crate) static AUTO_ADVANCE_FAILED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
