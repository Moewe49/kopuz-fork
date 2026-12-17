//! Playing a track that has to be fetched over the network: internet radio and the
//! Jellyfin / Subsonic / YouTube Music / SoundCloud backends.
//!
//! Resolving is split in two. [`PlayerController::resolve_stream_source`] runs
//! synchronously and yields a URL (or a `__YT_PENDING:` / `__SC_PENDING:` sentinel for
//! backends that can only resolve asynchronously) plus the cover. The spawned task then
//! resolves sentinels, opens the source and starts the engine.

use super::PlayerController;
use super::playback::PlayRequest;
use super::scrobbling;
use config::{MusicServer, MusicService};
#[cfg(not(target_arch = "wasm32"))]
use dioxus::logger::tracing;
use dioxus::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
use ::server::ytmusic::{YtStreamInfo, player::AudioFormat};
#[cfg(not(target_arch = "wasm32"))]
use player::decoder::{self, OpenedSource};
#[cfg(not(target_arch = "wasm32"))]
use player::player::NowPlayingMeta;
#[cfg(not(target_arch = "wasm32"))]
use utils::range_source::ReResolver;

#[cfg(target_arch = "wasm32")]
use std::time::Duration;

/// What the queue entry's path (`scheme:id[:stream_id]`) says about the stream.
pub(super) struct StreamItem {
    pub(super) id: String,
    pub(super) stream_id: String,
    pub(super) is_radio_item: bool,
    pub(super) is_soundcloud_item: bool,
    /// Set for a podcast episode that is streamed (not downloaded).
    pub(super) podcast: Option<PodcastStream>,
}

/// A podcast enclosure that is streamed: the validated URL, its cover and the container
/// hint for the decoder.
pub(super) struct PodcastStream {
    pub(super) url: String,
    pub(super) cover_url: String,
    pub(super) extension: Option<&'static str>,
}

/// A stream URL that is ready to open, with what the resolve learned about it.
#[cfg(not(target_arch = "wasm32"))]
struct ResolvedStream {
    url: String,
    format: Option<AudioFormat>,
    user_agent: Option<String>,
    reresolve: Option<ReResolver>,
    /// Duration that ends up in `NowPlayingMeta`. Starts from the track's (possibly 0)
    /// metadata duration and gets upgraded to the real stream length once YT/SoundCloud
    /// resolve it — without this, a 0:00 search result kept meta.duration = 0, so the
    /// player clamped every seek back to the start (the "can't scrub" bug). The queue
    /// Track + UI signal were already backfilled; meta was the missing piece.
    duration_secs: u64,
}

impl PlayerController {
    /// Starts a radio / server track: resolve its URL, show it as loading, and spawn the
    /// task that opens and plays it.
    pub(super) fn play_stream(&mut self, req: PlayRequest, item: StreamItem) {
        let Some((stream_url, cover_url)) = self.resolve_stream_source(&req, &item) else {
            return;
        };

        if stream_url.is_empty() {
            self.fail_loading();
            return;
        }

        self.begin_transition(&req, false);

        // Physical queue slot for the metadata write-backs of the resolve — it indexes the
        // raw Vec, so the display/shuffle `idx` would hit the wrong track in shuffle.
        let phys_idx = self.get_queue_index(req.idx);

        self.show_loading_metadata(&req, &cover_url);
        self.is_loading.set(true);

        self.spawn_stream_playback(req, item, stream_url, cover_url, phys_idx);
    }

    /// `(stream_url, cover_url)` for the item, or `None` when no source/server applies.
    fn resolve_stream_source(
        &self,
        req: &PlayRequest,
        item: &StreamItem,
    ) -> Option<(String, String)> {
        if let Some(podcast) = &item.podcast {
            Some((podcast.url.clone(), podcast.cover_url.clone()))
        } else if item.is_radio_item {
            self.station_registry
                .read()
                .get(&item.id)
                .and_then(|s| s.streams.iter().find(|st| st.id == item.stream_id))
                .map(|s| s.url.clone())
                .map(|stream_url| (stream_url, String::new()))
        } else if item.is_soundcloud_item {
            // SoundCloud resolves through yt-dlp asynchronously
            // (like YT), independent of any active server. The
            // cover is hex-encoded into the path, so decode it
            // synchronously for instant artwork. The sentinel
            // carries the whole path; the async spawn hands it to
            // server::soundcloud::resolve_path.
            let path_str = req.track.path.to_string_lossy();
            Some((
                format!("__SC_PENDING:{path_str}"),
                pending_stream_cover(req),
            ))
        } else {
            let conf = self.config.read();
            conf.server.as_ref().map(|server| match server.service {
                MusicService::Jellyfin => jellyfin_stream_source(server, req, &item.id),
                MusicService::Subsonic | MusicService::Custom => {
                    subsonic_stream_source(server, req, &item.id)
                }
                // YT can't resolve its stream URL synchronously (the
                // /player call is async + multi-client fallback). Tag
                // the URL with a sentinel that the async spawn below
                // recognises and replaces with the real URL. The
                // cover URL, however, is already encoded in the
                // track's path (`ytmusic:VID:urlhex_HEX`) so we
                // can produce it synchronously here so the
                // bottombar shows artwork immediately on click.
                MusicService::YtMusic => (
                    format!("__YT_PENDING:{}", item.id),
                    pending_stream_cover(req),
                ),
            })
        }
    }
}

/// Cover for backends whose path carries it hex-encoded (YT, SoundCloud).
fn pending_stream_cover(req: &PlayRequest) -> String {
    utils::jellyfin_image::track_cover_url_with_album_fallback(
        &req.track.path.to_string_lossy(),
        &req.track.album_id,
        "",
        None,
        800,
        90,
    )
    .unwrap_or_default()
}

fn jellyfin_stream_source(server: &MusicServer, req: &PlayRequest, id: &str) -> (String, String) {
    let mut stream_url = format!("{}/Audio/{}/stream?static=true", server.url, id);
    if let Some(token) = &server.access_token {
        stream_url.push_str(&format!("&api_key={}", token));
    }

    let cover_url = {
        let path_str = req.track.path.to_string_lossy();
        utils::jellyfin_image::track_cover_url_with_album_fallback(
            &path_str,
            &req.track.album_id,
            &server.url,
            server.access_token.as_deref(),
            800,
            90,
        )
        .unwrap_or_default()
    };

    (stream_url, cover_url)
}

fn subsonic_stream_source(server: &MusicServer, req: &PlayRequest, id: &str) -> (String, String) {
    if let (Some(password), Some(username)) = (&server.access_token, &server.user_id) {
        let remote = ::server::subsonic::SubsonicClient::new(&server.url, username, password);
        let stream_url = remote.stream_url(id).unwrap_or_default();
        let cover_url = utils::subsonic_image::subsonic_image_url_from_path(
            &req.track.path.to_string_lossy(),
            &server.url,
            server.access_token.as_deref(),
            800,
            90,
        )
        .or_else(|| remote.cover_art_url(id, Some(800)).ok())
        .unwrap_or_default();
        (stream_url, cover_url)
    } else {
        (String::new(), String::new())
    }
}

// ── native playback ─────────────────────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
impl PlayerController {
    fn spawn_stream_playback(
        &mut self,
        req: PlayRequest,
        item: StreamItem,
        stream_url: String,
        cover_url: String,
        phys_idx: Option<usize>,
    ) {
        let mut ctrl = *self;
        let is_radio_path = req.track.path.to_string_lossy().starts_with("radio:");
        let podcast_hint = item.podcast.as_ref().map(|p| p.extension);

        spawn(async move {
            let Some(resolved) = ctrl
                .resolve_pending_stream(&req, stream_url, phys_idx)
                .await
            else {
                return;
            };
            let ResolvedStream {
                url,
                format,
                user_agent,
                reresolve,
                duration_secs,
            } = resolved;

            // The user moved on while the URL was resolving: don't open a stream nobody
            // will play (a blocking network open per stale click).
            if *ctrl.play_generation.read() != req.current_gen {
                return;
            }
            let Some(opened) =
                open_stream_source(url, is_radio_path, format, user_agent, reresolve, podcast_hint)
                    .await
            else {
                // A stale open failure must not clear the newer track's loading state.
                if *ctrl.play_generation.read() == req.current_gen {
                    ctrl.fail_loading();
                }
                return;
            };
            if *ctrl.play_generation.read() == req.current_gen {
                ctrl.start_stream_playback(
                    &req,
                    &item,
                    opened,
                    duration_secs,
                    &cover_url,
                    is_radio_path,
                );
            }
        });
    }

    /// Replaces a `__YT_PENDING:` / `__SC_PENDING:` sentinel with the real stream; any
    /// other URL passes through. `None` means the failure was already reported.
    async fn resolve_pending_stream(
        &mut self,
        req: &PlayRequest,
        stream_url: String,
        phys_idx: Option<usize>,
    ) -> Option<ResolvedStream> {
        if let Some(video_id) = stream_url.strip_prefix("__YT_PENDING:") {
            self.resolve_youtube_stream(req, video_id, phys_idx).await
        } else if let Some(sc_path) = stream_url.strip_prefix("__SC_PENDING:") {
            self.resolve_soundcloud_stream(req, sc_path, phys_idx).await
        } else {
            Some(ResolvedStream {
                url: stream_url,
                format: None,
                user_agent: None,
                reresolve: None,
                duration_secs: req.track.duration,
            })
        }
    }

    async fn resolve_youtube_stream(
        &mut self,
        req: &PlayRequest,
        video_id: &str,
        phys_idx: Option<usize>,
    ) -> Option<ResolvedStream> {
        let cookies = self
            .config
            .peek()
            .server
            .as_ref()
            .and_then(|s| s.access_token.clone());
        let Some(cookies) = cookies else {
            self.playback_error.set(Some(
                "YouTube Music isn't signed in. Open Settings → YouTube Music → Re-sign in."
                    .to_string(),
            ));
            self.fail_loading();
            return None;
        };
        // Captured for the mid-playback URL-expiry recovery
        // closure, before `cookies` moves into the client.
        let reresolve = youtube_reresolver(video_id, cookies.clone());
        let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(cookies);
        match yt.get_stream(video_id).await {
            Ok(info) => {
                // Stale-resolve guard: don't stamp duration / mutate
                // queue if the user has clicked another track while
                // we were awaiting get_stream. Otherwise a slow
                // resolver for track A scribbles A's duration on
                // whatever sits at idx now.
                let duration_secs = self
                    .stamp_resolved_duration(req, phys_idx, info.duration_secs)
                    .unwrap_or(req.track.duration);
                self.stamp_youtube_details(req, phys_idx, &info);
                Some(ResolvedStream {
                    url: info.url,
                    format: Some(info.format),
                    user_agent: Some(info.user_agent),
                    reresolve: Some(reresolve),
                    duration_secs,
                })
            }
            Err(e) => {
                self.report_resolve_failure(
                    req,
                    "YT Music stream URL fetch failed",
                    "YouTube Music",
                    &e,
                );
                None
            }
        }
    }

    /// SoundCloud: resolve the progressive/HLS audio URL
    /// through yt-dlp. Same stale-resolve guard as YT.
    async fn resolve_soundcloud_stream(
        &mut self,
        req: &PlayRequest,
        sc_path: &str,
        phys_idx: Option<usize>,
    ) -> Option<ResolvedStream> {
        match ::server::soundcloud::resolve_path(sc_path).await {
            Ok(info) => {
                let duration_secs = self
                    .stamp_resolved_duration(req, phys_idx, info.duration_secs)
                    .unwrap_or(req.track.duration);
                Some(ResolvedStream {
                    url: info.url,
                    format: Some(info.format),
                    user_agent: Some(info.user_agent),
                    reresolve: None,
                    duration_secs,
                })
            }
            Err(e) => {
                self.report_resolve_failure(
                    req,
                    "SoundCloud stream fetch failed",
                    "SoundCloud",
                    &e,
                );
                None
            }
        }
    }

    /// Error tail of an async resolve. Same guard as above: a stale error must NOT post a
    /// banner for or clear is_loading on the user's new track.
    fn report_resolve_failure(&mut self, req: &PlayRequest, log: &str, service: &str, e: &str) {
        if *self.play_generation.read() != req.current_gen {
            return;
        }
        eprintln!("{log}: {e}");
        self.playback_error
            .set(Some(format!("{service} couldn't load this track:\n{e}")));
        self.fail_loading();
    }

    /// Runs `f` on the track in physical queue slot `phys_idx`, if there still is one.
    fn with_physical_track(&self, phys_idx: Option<usize>, f: impl FnOnce(&mut reader::Track)) {
        let mut queue = self.queue;
        if let Some(p) = phys_idx
            && let Some(t) = queue.write().get_mut(p)
        {
            f(t);
        }
    }

    /// Writes a resolved stream duration back to the queue track and (if it is still the
    /// current one) the UI signal. Returns it when stamped — i.e. the resolve is still
    /// current and carried a real duration.
    fn stamp_resolved_duration(
        &mut self,
        req: &PlayRequest,
        phys_idx: Option<usize>,
        duration_secs: Option<u64>,
    ) -> Option<u64> {
        if *self.play_generation.read() == req.current_gen
            && let Some(secs) = duration_secs
            && secs > 0
        {
            self.with_physical_track(phys_idx, |t| t.duration = secs);
            if *self.current_queue_index.peek() == req.idx {
                self.current_song_duration.set(secs);
            }
            return Some(secs);
        }
        None
    }

    /// Records the YT codec and bitrate for the quality readout (YT tracks carry no
    /// format metadata), on the queue track and the current-track snapshot.
    fn stamp_youtube_details(
        &mut self,
        req: &PlayRequest,
        phys_idx: Option<usize>,
        info: &YtStreamInfo,
    ) {
        // Record the resolved codec so the quality readout can
        // show it (YT tracks carry no format metadata).
        if *self.play_generation.read() == req.current_gen {
            let label = info.format.label().to_string();
            self.with_physical_track(phys_idx, |t| t.format = label.clone());
            if *self.current_queue_index.peek() == req.idx
                && let Some(s) = self.current_track_snapshot.write().as_mut()
            {
                s.format = label;
            }
        }
        // Surface the resolved stream bitrate (kbps) for the
        // debug readout — 128 anon vs ~270 Premium. Write it
        // back onto the queue Track too (YT tracks carry no
        // bitrate metadata), so a re-hydrate doesn't reset it.
        if *self.play_generation.read() == req.current_gen
            && let Some(bps) = info.bitrate
        {
            let kbps = (bps / 1000) as u16;
            self.with_physical_track(phys_idx, |t| t.bitrate = kbps);
            if *self.current_queue_index.peek() == req.idx {
                self.current_song_bitrate.set(kbps);
                if let Some(s) = self.current_track_snapshot.write().as_mut() {
                    s.bitrate = kbps;
                }
            }
        }
    }

    /// Success tail of a stream start: engine hand-off, UI state, radio now-playing
    /// metadata, and (for non-radio tracks) scrobbling + OS artwork.
    fn start_stream_playback(
        &mut self,
        req: &PlayRequest,
        item: &StreamItem,
        opened: OpenedSource,
        duration_secs: u64,
        cover_url: &str,
        is_radio_path: bool,
    ) {
        let meta = req.now_playing_meta(duration_secs, Some(cover_url.to_string()));
        if let Err(e) = self.engine_play(req, opened, meta) {
            eprintln!("Playback error: {e}");
            self.fail_loading();
            return;
        }
        self.apply_started_state(req, true);
        if req.clear_pending_resume_on_success {
            self.clear_pending_resume();
        }
        self.is_loading.set(false);
        self.is_playing.set(true);
        self.skip_in_progress.set(false);

        self.start_radio_metadata(item, is_radio_path);
        // Don't scrobble if the track is a radio item or a podcast episode
        if !is_radio_path {
            if item.podcast.is_none() {
                spawn(scrobbling::scrobble_server_track(
                    self.config,
                    self.play_generation,
                    req.track.clone(),
                    item.id.clone(),
                    req.current_gen,
                ));
            }
            if !cover_url.is_empty() {
                self.spawn_cover_artwork_refresh(req, cover_url, duration_secs);
            }
        }
    }

    /// Replaces the previous radio metadata task: radio streams carry no tags, so a
    /// provider pushes now-playing info into the UI signals for as long as it plays.
    fn start_radio_metadata(&mut self, item: &StreamItem, is_radio_path: bool) {
        self.cancel_radio_task();
        if !is_radio_path {
            return;
        }
        let Some(provider) = self.station_registry.read().create_provider(&item.id) else {
            tracing::warn!("[radio] No metadata provider for station: {}", item.id);
            return;
        };
        let mut ctrl = *self;
        let stream_id = item.stream_id.clone();
        let task = spawn(async move {
            use radio::provider::RadioMetadataProvider;
            let mut rx = provider.start(&stream_id);
            while let Some(meta) = rx.recv().await {
                ctrl.current_song_title.set(meta.title.clone());
                ctrl.current_song_artist.set(meta.artist.clone());
                ctrl.current_song_album.set(meta.station.clone());
                ctrl.current_song_cover_url
                    .set(meta.cover_url.unwrap_or_default());
            }
        });
        self.radio_task.set(Some(task));
    }

    /// Downloads the remote cover to a temp file and swaps it into the OS now-playing
    /// metadata (the engine was started with the remote URL, which media keys can't use).
    ///
    /// `duration_secs` is the resolved length the engine was started with: `req.track`
    /// still carries the queue metadata, which is 0 for many search results, and a 0 here
    /// made the engine clamp every seek to the track start.
    fn spawn_cover_artwork_refresh(&self, req: &PlayRequest, cover_url: &str, duration_secs: u64) {
        let mut ctrl = *self;
        let cover_url = cover_url.to_string();
        let track = req.track.clone();
        let current_gen = req.current_gen;

        spawn(async move {
            // One file per cover URL (purged at startup), so
            // replays reuse it instead of leaking a new file.
            let file_path = utils::temp_cover::path_for_url(&cover_url);
            let cached = tokio::fs::try_exists(&file_path).await.unwrap_or(false);
            let ready = cached || {
                let client = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                match client.get(&cover_url).send().await {
                    Ok(response) => match response.bytes().await {
                        Ok(bytes) => tokio::fs::write(&file_path, bytes).await.is_ok(),
                        Err(_) => false,
                    },
                    Err(_) => false,
                }
            };

            if ready && *ctrl.play_generation.read() == current_gen {
                let path_str = file_path.to_string_lossy().to_string();
                let new_meta = NowPlayingMeta {
                    title: track.title,
                    artist: track.artist,
                    album: track.album,
                    duration: std::time::Duration::from_secs(duration_secs),
                    artwork: Some(path_str),
                    replay_gain: Default::default(),
                    album_context: false,
                };
                ctrl.player.write().update_metadata(new_meta);
            }
        });
    }
}

/// Recovery closure for mid-track URL expiry:
/// re-resolve a FRESH stream URL on a 403 from
/// the range source. Runs on the playback
/// thread, so it uses the captured runtime
/// handle to block on the async resolve.
#[cfg(not(target_arch = "wasm32"))]
fn youtube_reresolver(video_id: &str, cookies: String) -> ReResolver {
    let vid = video_id.to_string();
    let handle = tokio::runtime::Handle::current();
    Box::new(move || {
        let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(cookies.clone());
        handle.block_on(async { yt.get_stream_fresh(&vid).await.ok().map(|i| i.url) })
    })
}

/// Opens the resolved URL on a blocking thread. `None` when that fails.
#[cfg(not(target_arch = "wasm32"))]
async fn open_stream_source(
    url: String,
    is_radio: bool,
    format: Option<AudioFormat>,
    user_agent: Option<String>,
    reresolve: Option<ReResolver>,
    podcast: Option<Option<&'static str>>,
) -> Option<OpenedSource> {
    let open = tokio::task::spawn_blocking(move || {
        open_stream_blocking(url, is_radio, format, user_agent, reresolve, podcast)
    });
    // A half-dead connection (sleep, network change) must not leave the
    // player in the loading state forever.
    let source_res = tokio::time::timeout(std::time::Duration::from_secs(30), open)
        .await
        .ok()?;
    source_res.ok().and_then(|opened| opened.ok())
}

#[cfg(not(target_arch = "wasm32"))]
fn open_stream_blocking(
    url: String,
    is_radio: bool,
    format: Option<AudioFormat>,
    user_agent: Option<String>,
    reresolve: Option<ReResolver>,
    podcast: Option<Option<&'static str>>,
) -> std::io::Result<OpenedSource> {
    if is_radio {
        let stream = utils::stream_buffer::StreamBuffer::with_user_agent(url, true, user_agent);
        Ok(decoder::from_stream_with_hint(stream, "ogg"))
    } else if let Some(extension) = podcast {
        // Podcast episode: seekable HTTP ranges (resume position, skip buttons). Hosts
        // without Range support fall back to the linear reader below.
        match utils::range_source::RangeStreamSource::new(url.clone(), user_agent.clone(), None) {
            Ok(range) => {
                let len = Some(range.total_size());
                let (source, mut hint) = decoder::from_stream_with_len(range, len);
                if let Some(ext) = extension {
                    hint.with_extension(ext);
                }
                Ok((source, hint))
            }
            Err(e) => {
                tracing::debug!("podcast: no range support ({e}), reading linearly");
                let stream =
                    utils::stream_buffer::StreamBuffer::with_user_agent(url, false, user_agent);
                stream.wait_for_total_size();
                let len = stream.known_total_size();
                let (source, mut hint) = decoder::from_stream_with_len(stream, len);
                if let Some(ext) = extension {
                    hint.with_extension(ext);
                }
                Ok((source, hint))
            }
        }
    } else if let Some(fmt) = format {
        // YT: HTTP Range-backed source. Symphonia
        // can seek freely (Matroska Cues at the
        // end, scrub anywhere) and startup probes
        // only fetch the ~512 KiB they need.
        //
        // Used for EVERY YouTube stream, including the
        // pot-less fallback. Routing that fallback to
        // the linear reader instead was a mistake and
        // made things strictly worse — measured against
        // a live URL:
        //
        //   plain GET              -> 403
        //   Range bytes=0-524287   -> 206
        //   Range mid-file / tail  -> 403
        //
        // googlevideo refuses an open-ended GET, so the
        // linear reader got nothing at all, on every
        // track. The range reader at least receives the
        // opening 512 KB.
        let range = utils::range_source::RangeStreamSource::new(url, user_agent, reresolve)?;
        let len = Some(range.total_size());
        let (source, mut hint) = decoder::from_stream_with_len(range, len);
        hint.with_extension(fmt.extension());
        Ok((source, hint))
    } else {
        let stream = utils::stream_buffer::StreamBuffer::with_user_agent(url, false, user_agent);
        stream.wait_for_total_size();
        let len = stream.known_total_size();
        Ok(decoder::from_stream_with_len(stream, len))
    }
}

// ── web playback ────────────────────────────────────────────────────────────

#[cfg(target_arch = "wasm32")]
impl PlayerController {
    fn spawn_stream_playback(
        &mut self,
        req: PlayRequest,
        item: StreamItem,
        stream_url: String,
        cover_url: String,
        _phys_idx: Option<usize>,
    ) {
        let mut ctrl = *self;
        spawn(async move {
            // A newer play owns the loading state now: leave it alone.
            if *ctrl.play_generation.read() != req.current_gen {
                return;
            }
            let meta = req.now_playing_meta(req.track.duration, Some(cover_url));

            let started = {
                let mut player = ctrl.player.write();
                player.play_url(stream_url, meta);
                player.set_volume(*ctrl.volume.peek());
                if let Some(seek_secs) = req.restore_seek_secs {
                    if seek_secs > 0 && player.can_resume() {
                        if player.seek(Duration::from_secs(seek_secs)) {
                            ctrl.current_song_progress.set(seek_secs);
                        }
                    }
                }
                player.can_resume()
            };
            if started && req.clear_pending_resume_on_success {
                ctrl.clear_pending_resume();
            }
            ctrl.is_loading.set(false);
            ctrl.is_playing.set(started);
            ctrl.skip_in_progress.set(false);

            if started && !item.is_radio_item && item.podcast.is_none() {
                spawn(scrobbling::scrobble_server_track(
                    ctrl.config,
                    ctrl.play_generation,
                    req.track.clone(),
                    item.id.clone(),
                    req.current_gen,
                ));
            }
        });
    }
}
