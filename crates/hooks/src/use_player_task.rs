use crate::use_player_controller::PlayerController;
use config::AppConfig;
use config::MusicService;
use dioxus::prelude::*;
use server::jellyfin::JellyfinClient;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use discord_presence::Presence;

/// A position change larger than this between two 250ms ticks is a seek, not
/// playback advancing.
#[cfg(not(target_arch = "wasm32"))]
const SEEK_JUMP_SECS: u64 = 3;
/// Minimum seconds between seek-triggered presence pushes. Discord rate-limits
/// activity updates; dragging the scrubber must not burn that budget.
#[cfg(not(target_arch = "wasm32"))]
const SEEK_RESEND_COOLDOWN: u64 = 3;
/// How often the paused activity is re-sent while paused.
///
/// The paused activity carries no timestamps (the frozen position is in the
/// text, Discord shows a static 0:00 — it offers no way to pin a running bar;
/// see ungive/discord-music-presence 2.2.5: "'frozen' means stuck at 0:00").
/// So nothing needs re-anchoring; the re-send keeps the IPC connection in use
/// so it isn't recycled as idle mid-pause, retries a send that failed, and
/// delivers a pause that happened while the next track was loading. Discord
/// rate-limits activity updates to roughly five per twenty seconds.
#[cfg(not(target_arch = "wasm32"))]
const PAUSED_REANCHOR: u64 = 8;
#[cfg(not(target_arch = "wasm32"))]
use discord_presence::cover_art;

#[cfg(target_os = "macos")]
use player::systemint::set_background_handler;

#[cfg(target_os = "macos")]
use player::systemint::set_tokio_waker;

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
enum BgCmd {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
}

#[derive(Debug, Clone, PartialEq)]
struct JellyfinCacheKey {
    url: String,
    access_token: Option<String>,
    device_id: String,
    user_id: Option<String>,
}

static BG_CMD_TX: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<BgCmd>>> =
    std::sync::OnceLock::new();
static BG_CMD_RX: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Receiver<BgCmd>>> =
    std::sync::OnceLock::new();
static BG_NOTIFY: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();

/// Platforms whose media controls arrive on a foreign thread (macOS run loop,
/// Linux MPRIS, Android JNI) queue them here; Windows SMTC is awaited directly.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
fn init_bg_channel() {
    BG_CMD_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<BgCmd>();
        let _ = BG_CMD_RX.set(std::sync::Mutex::new(rx));
        std::sync::Mutex::new(tx)
    });
    BG_NOTIFY.get_or_init(tokio::sync::Notify::new);
}

#[allow(dead_code)]
fn send_bg_cmd(cmd: BgCmd) {
    if let Some(lock) = BG_CMD_TX.get()
        && let Ok(tx) = lock.lock()
    {
        let _ = tx.send(cmd);
    }
    // Instantly wake the tokio task so it processes the command
    // without waiting for the next 250ms poll tick.
    if let Some(notify) = BG_NOTIFY.get() {
        notify.notify_one();
    }
}

fn drain_bg_cmds() -> Vec<BgCmd> {
    let mut cmds = Vec::new();
    if let Some(lock) = BG_CMD_RX.get()
        && let Ok(rx) = lock.try_lock()
    {
        while let Ok(cmd) = rx.try_recv() {
            cmds.push(cmd);
        }
    }
    cmds
}

/// Tick of the player task while a track plays or loads.
const ACTIVE_TICK: std::time::Duration = std::time::Duration::from_millis(250);
/// Tick while nothing plays. Whatever has to happen at once (play, pause, a new track, a
/// queue edit, a media key) wakes the loop itself; this only paces the slow upkeep:
/// Discord re-sends, Jellyfin pings and reports, a setting that was toggled. Half of
/// [`PAUSED_REANCHOR`], so that re-send keeps its rhythm.
#[cfg(not(target_os = "android"))]
const IDLE_TICK: std::time::Duration = std::time::Duration::from_secs(4);
/// Shorter on Android: a paused ExoPlayer can still be moved from the notification.
#[cfg(target_os = "android")]
const IDLE_TICK: std::time::Duration = std::time::Duration::from_secs(1);

fn tick_interval(playing: bool, loading: bool, skipping: bool) -> std::time::Duration {
    if playing || loading || skipping {
        ACTIVE_TICK
    } else {
        IDLE_TICK
    }
}

/// Run the player task's next tick now. Any thread.
#[cfg(target_os = "android")]
pub(crate) fn wake_player_task() {
    if let Some(notify) = BG_NOTIFY.get() {
        notify.notify_one();
    }
}

#[inline]
fn nudge_event_loop() {
    #[cfg(target_os = "macos")]
    player::systemint::wake_run_loop();
}

/// A track heard through: bumps `listen_counts` and records the play, but only for
/// music. Spoken items (podcast episodes, audiobook files) never count as music
/// listens (`reader::spoken::counts_as_music_listen`, SP-H3).
/// Returns whether the play was counted.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn count_finished_play(
    config: &mut AppConfig,
    track_id: &str,
    track: &reader::models::Track,
) -> bool {
    if !reader::spoken::counts_as_music_listen(track) {
        return false;
    }
    *config.listen_counts.entry(track_id.to_string()).or_insert(0) += 1;
    record_play(config, track_id, track);
    true
}

/// Record a completed play with the metadata needed to use it later.
///
/// Reached only from the two end-of-track paths that already bump
/// `listen_counts`, both guarded by `!skip_in_progress` — so a skipped track is
/// never recorded, and a count here means the track was heard through.
///
/// Kept alongside `listen_counts` rather than replacing it: the activity page
/// reads that map, and a rename would be churn for no gain.
/// Desktop only: on Android plays are recorded by the exo engine itself.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn record_play(config: &mut AppConfig, track_id: &str, track: &reader::models::Track) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entry = config.play_history.entry(track_id.to_string()).or_default();
    // Refresh the metadata every time: a track first heard from search may get
    // better tags later, and the newest reading is the one worth keeping.
    entry.title = track.title.clone();
    entry.artist = track.artist.clone();
    entry.plays += 1;
    entry.last_played = now;
    // Timestamped log for the listening-stats view. One short line append.
    // `config` here is the AppConfig parameter, so the crate needs a leading `::`.
    ::config::plays::record(&::config::plays::event_now(
        track_id,
        &track.title,
        &track.artist,
        &track.album,
        track.duration,
    ));
}

/// A track the user left early: `(key, heard secs, duration secs)`.
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
type LeftEarly = (String, u64, u64);

/// Watches which track is current and how far it got, so a track change that
/// was not a finished play can be logged as a skip. Fed once per tick.
///
/// Android does this natively in `android_exo`; here it is the desktop path.
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
#[derive(Debug, Default)]
struct SkipWatch {
    path: Option<String>,
    /// Audio was seen playing for this track (a track that never started, e.g.
    /// a failed stream, is not a skip).
    started: bool,
    /// Finished (or died) on its own: recorded by the end-of-track paths.
    completed: bool,
    heard_secs: u64,
    dur_secs: u64,
}

#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
impl SkipWatch {
    /// Report the tick's state. Returns the track that was just left early,
    /// if the current track changed and the old one counts as a skip.
    fn observe(
        &mut self,
        path: Option<&str>,
        playing: bool,
        progress_secs: u64,
        dur_secs: u64,
    ) -> Option<LeftEarly> {
        if self.path.as_deref() != path {
            let left = self.finish();
            // The first tick of a track still shows the previous track's
            // position/play state, so nothing is read from it.
            *self = Self {
                path: path.map(str::to_string),
                ..Self::default()
            };
            return left;
        }
        // Repeat-one, a single-track loop or the same path queued twice: the
        // path stays the same, so a finished pass that starts over again is a
        // fresh pass that can be skipped again.
        if self.completed && playing && progress_secs <= 1 {
            *self = Self {
                path: self.path.take(),
                ..Self::default()
            };
        }
        if self.path.is_some() && playing {
            self.started = true;
            // Furthest point reached, not the playhead: scrubbing back near the
            // start after listening a while must not turn the exit into a skip.
            self.heard_secs = self.heard_secs.max(progress_secs);
            self.dur_secs = dur_secs;
        }
        None
    }

    /// The current track ended on its own (natural end, crossfade, dead stream).
    fn mark_completed(&mut self) {
        self.completed = true;
    }

    fn finish(&self) -> Option<LeftEarly> {
        let path = self.path.as_ref()?;
        // Radio (`u64::MAX`) has no length to skip out of; 0 heard seconds is
        // indistinguishable from a stream that never produced sound.
        let skipped = self.started
            && !self.completed
            && self.heard_secs > 0
            && self.dur_secs != u64::MAX
            && ::config::plays::is_skip(self.heard_secs, self.dur_secs);
        skipped.then(|| (path.clone(), self.heard_secs, self.dur_secs))
    }
}

pub fn use_player_task(ctrl: PlayerController) {
    #[cfg(not(target_arch = "wasm32"))]
    let presence: Option<Arc<Presence>> = use_context();
    let mut config: Signal<AppConfig> = use_context();

    #[cfg(not(target_arch = "wasm32"))]
    let mut last_title = use_signal(String::new);
    #[cfg(not(target_arch = "wasm32"))]
    let mut was_playing = use_signal(|| false);
    #[cfg(not(target_arch = "wasm32"))]
    let mut discord_cover_url: Signal<Option<String>> = use_signal(|| None);
    #[cfg(not(target_arch = "wasm32"))]
    let mut discord_cover_resolving_for = use_signal(String::new);
    #[cfg(not(target_arch = "wasm32"))]
    let mut discord_cover_sent = use_signal(|| false);
    // The elapsed position we last told Discord in a "now playing" update.
    // Discord derives its progress bar from that one timestamp and animates it
    // against the wall clock, so where the bar *currently* sits is
    // `last_sent_progress + (now − last_presence_send)`. Comparing the real
    // position to that predicted spot is how a seek is caught — and unlike a
    // tick-to-tick delta (the old approach), the divergence PERSISTS until we
    // re-send, so a seek is never lost just because it happened inside the
    // resend cooldown (which is exactly why scrubbing "did nothing" on Discord).
    #[cfg(not(target_arch = "wasm32"))]
    let mut last_sent_progress: Signal<u64> = use_signal(|| 0);
    // When the last activity was pushed. Discord rate-limits activity updates,
    // and dragging the scrubber would otherwise fire one per tick.
    #[cfg(not(target_arch = "wasm32"))]
    let mut last_presence_send: Signal<Option<web_time::Instant>> = use_signal(|| None);
    // True while the last presence update failed (Discord closed / not yet
    // started). Keeps retrying on later ticks — Presence itself throttles
    // reconnect attempts to one per 15s, so this is cheap.
    let mut discord_send_pending = use_signal(|| false);

    #[cfg(target_os = "macos")]
    use_hook(move || {
        let mut ctrl = ctrl;
        init_bg_channel();

        // let the CFRunLoopTimer heartbeat poke our tokio task so it
        // doesn't stall when macOS coalesces tokio::time::sleep
        set_tokio_waker(|| {
            if let Some(notify) = BG_NOTIFY.get() {
                notify.notify_one();
            }
        });

        set_background_handler(move |event| {
            use player::systemint::SystemEvent;
            let cmd = match event {
                SystemEvent::Play => BgCmd::Play,
                SystemEvent::Pause => BgCmd::Pause,
                SystemEvent::Toggle => BgCmd::Toggle,
                SystemEvent::Next => BgCmd::Next,
                SystemEvent::Prev => BgCmd::Prev,
            };
            send_bg_cmd(cmd);
            nudge_event_loop();
        });

        ctrl.player.write().set_finish_callback(|| {
            if let Some(notify) = BG_NOTIFY.get() {
                notify.notify_one();
            }
            player::systemint::wake_run_loop();
        });
    });

    #[cfg(target_os = "linux")]
    use_hook(move || {
        let mut ctrl = ctrl;
        init_bg_channel();
        ctrl.player.write().set_finish_callback(|| {
            if let Some(notify) = BG_NOTIFY.get() {
                notify.notify_one();
            }
        });
    });

    #[cfg(target_os = "linux")]
    use_future(move || {
        let mut ctrl = ctrl;
        async move {
            use player::systemint::{SystemEvent, poll_event};
            loop {
                let mut processed = false;
                while let Some(event) = poll_event() {
                    processed = true;
                    match event {
                        SystemEvent::Play => ctrl.resume(),
                        SystemEvent::Pause => ctrl.pause(),
                        SystemEvent::Toggle => ctrl.toggle(),
                        SystemEvent::Next => ctrl.play_next(),
                        SystemEvent::Prev => ctrl.play_prev(),
                    }
                }
                if !processed {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }
    });

    #[cfg(target_os = "windows")]
    use_future(move || {
        let mut ctrl = ctrl;
        async move {
            use player::systemint::{SystemEvent, wait_event};
            player::systemint::init();
            println!("[player_task] Starting Windows SMTC event loop");
            loop {
                match wait_event().await {
                    Some(SystemEvent::Play) => ctrl.resume(),
                    Some(SystemEvent::Pause) => ctrl.pause(),
                    Some(SystemEvent::Toggle) => ctrl.toggle(),
                    Some(SystemEvent::Next) => ctrl.play_next(),
                    Some(SystemEvent::Prev) => ctrl.play_prev(),
                    Some(SystemEvent::Seek(secs)) => {
                        ctrl.player
                            .write()
                            .seek(std::time::Duration::from_secs_f64(secs));
                    }
                    None => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }
    });

    // Android routes media-notification button taps through a JNI callback (no event
    // queue), so we register a background handler like macOS and let the shared loop
    // drain the resulting BgCmds. Track finishing also wakes the loop for auto-advance.
    #[cfg(target_os = "android")]
    use_hook(move || {
        let mut ctrl = ctrl;
        init_bg_channel();

        player::systemint::set_background_handler(move |event| {
            use player::systemint::SystemEvent;
            let cmd = match event {
                SystemEvent::Play => BgCmd::Play,
                SystemEvent::Pause => BgCmd::Pause,
                SystemEvent::Toggle => BgCmd::Toggle,
                SystemEvent::Next => BgCmd::Next,
                SystemEvent::Prev => BgCmd::Prev,
                SystemEvent::Stop => BgCmd::Pause,
            };
            send_bg_cmd(cmd);
        });

        ctrl.player.write().set_finish_callback(|| {
            if let Some(notify) = BG_NOTIFY.get() {
                notify.notify_one();
            }
            player::systemint::wake_run_loop();
        });
    });

    // A gapless track change happens inside the engine's decoder thread; wake the loop
    // below so the UI follows right away instead of on the next 250 ms tick.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    use_hook(move || {
        let mut ctrl = ctrl;
        ctrl.player.write().set_track_advanced_callback(|| {
            if let Some(notify) = BG_NOTIFY.get() {
                notify.notify_one();
            }
            #[cfg(target_os = "macos")]
            player::systemint::wake_run_loop();
        });
    });

    use_future(move || {
        let mut ctrl = ctrl;
        #[cfg(not(target_arch = "wasm32"))]
        let presence = presence.clone();
        let mut last_ping = web_time::Instant::now();
        let mut last_progress_report = web_time::Instant::now();
        #[cfg(not(target_arch = "wasm32"))]
        let mut last_discord_enabled = false;
        #[cfg(not(target_arch = "wasm32"))]
        let mut last_jellyfin_id: Option<String> = None;
        #[cfg(target_arch = "wasm32")]
        let mut last_jellyfin_id: Option<String> = None;
        #[cfg(target_os = "macos")]
        let mut last_now_playing_refresh = web_time::Instant::now();
        let mut last_lyrics_prefetch_track: Option<String> = None;
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        let mut last_stream_prefetch_track: Option<String> = None;
        // Dedup key for the ahead-of-time autoradio continuation fetch, so the
        // per-tick check spawns it once — keyed by (play generation, queue len)
        // so it re-arms only when the track or queue actually changes.
        #[cfg(not(target_os = "android"))]
        let mut autoradio_prefetched_for: Option<(usize, usize)> = None;

        async move {
            // The cpal engine's progress / crossfade / dead-stream bookkeeping.
            // Android advances in ExoPlayer and needs none of it.
            #[cfg(not(target_os = "android"))]
            let mut last_progress_secs: u64 = u64::MAX;
            let mut prev_playing = false;
            // Last whole-second position handed to the spoken-progress store.
            let mut last_spoken_progress_secs: u64 = u64::MAX;
            #[cfg(not(target_os = "android"))]
            let mut crossfade_triggered_for_gen: Option<usize> = None;
            // How many tracks in a row have "finished" almost the instant they
            // started — the signature of a stream that resolved but then 403'd on
            // the actual bytes, which YouTube does in waves. Each one auto-skips
            // to the next, so without a cap a bad wave burns through the whole
            // queue in seconds and hammers YouTube into rate-limiting, making it
            // worse. After a few, stop and say so instead.
            #[cfg(not(target_os = "android"))]
            let mut consecutive_dead_tracks: u32 = 0;
            // Which generation the cap halted on. A dead track keeps reporting
            // "complete" every tick, so without this latch the auto-skip would
            // fire again the instant after it stopped. Cleared the moment the
            // listener plays something new (a fresh generation).
            #[cfg(not(target_os = "android"))]
            let mut halted_on_gen: Option<usize> = None;
            // Watchdog for `is_loading` / `skip_in_progress`: a hung resolve or
            // open must not gate auto-advance forever.
            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
            let mut loading_since: Option<web_time::Instant> = None;
            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
            let mut fail_chain: u32 = 0;
            let mut last_recent_path: Option<String> = None;
            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
            let mut skip_watch = SkipWatch::default();
            #[cfg(not(target_arch = "wasm32"))]
            let bg_notify = BG_NOTIFY.get_or_init(tokio::sync::Notify::new);
            let mut jellyfin_client_cache: Option<(JellyfinCacheKey, Arc<JellyfinClient>)> = None;
            let watch = crate::SignalWatch::new();
            loop {
                // Subscribes to what must be acted on right away, so an idle player can
                // sleep for seconds: starting, stopping, another track, a queue edit.
                let interval = watch.track(|| {
                    let _ = ctrl.current_queue_index.read();
                    let _ = ctrl.queue.read();
                    tick_interval(
                        *ctrl.is_playing.read(),
                        *ctrl.is_loading.read(),
                        *ctrl.skip_in_progress.read(),
                    )
                });
                #[cfg(not(target_arch = "wasm32"))]
                tokio::select! {
                    _ = bg_notify.notified() => {},
                    _ = watch.changed() => {},
                    _ = tokio::time::sleep(interval) => {},
                }
                #[cfg(target_arch = "wasm32")]
                tokio::select! {
                    _ = watch.changed() => {},
                    _ = utils::sleep(interval) => {},
                }

                nudge_event_loop();

                for cmd in drain_bg_cmds() {
                    match cmd {
                        BgCmd::Play => ctrl.resume(),
                        BgCmd::Pause => ctrl.pause(),
                        BgCmd::Toggle => ctrl.toggle(),
                        BgCmd::Next => ctrl.play_next(),
                        BgCmd::Prev => ctrl.play_prev(),
                    }
                }

                // Android: playback + auto-advance + refill all run in the native
                // ExoPlayer engine thread (survives backgrounding). Here we only READ
                // its cached state and reconcile the UI Signals on the Dioxus thread.
                #[cfg(target_os = "android")]
                {
                    crate::android_exo::set_crossfade(config.peek().crossfade_seconds);
                    let update = crate::android_exo::take_ui_update();
                    // The engine changed the queue itself while we may have been
                    // suspended in the background.
                    match update.new_queue {
                        // It restarted on an autoradio continuation (the queue
                        // ended): adopt it as the UI queue before reconciling
                        // the index onto it.
                        Some(crate::exo_radio::QueueUpdate::Replace(new_queue)) => {
                            ctrl.queue.set(new_queue);
                            ctrl.shuffle.set(false);
                            ctrl.shuffle_order.set(Vec::new());
                            ctrl.current_queue_index.set(0);
                        }
                        // It appended the continuation behind the last song,
                        // which is still playing: keep the queue, the index and
                        // the shuffle order, just add the tracks. (`add_to_queue`
                        // also hands the engine the same list back — a no-op
                        // adopt there, since the engine already holds it.)
                        Some(crate::exo_radio::QueueUpdate::Append(extra)) => {
                            ctrl.add_to_queue(extra);
                        }
                        None => {}
                    }
                    if let Some(idx) = update.current_index {
                        eprintln!("[exo-driver] reconcile -> idx {idx}");
                        ctrl.reconcile_exo_current(idx);
                    }
                    // Write only on a real change. A Dioxus `set` always
                    // notifies, even with an equal value, so writing these every
                    // 250ms tick re-rendered the bottom bar, the fullscreen
                    // player and the Discover cards four times a second and
                    // re-ran the queue-snapshot effect (a full queue compare)
                    // just as often. Progress only moves once a second anyway.
                    if *ctrl.is_playing.peek() != update.playing {
                        ctrl.is_playing.set(update.playing);
                    }
                    let progress_secs = (update.position_ms / 1000).max(0) as u64;
                    if *ctrl.current_song_progress.peek() != progress_secs {
                        ctrl.current_song_progress.set(progress_secs);
                    }
                    // Skip non-music parts (film intros, skits) of music videos.
                    if update.playing {
                        match crate::skip_non_music::check(
                            &ctrl,
                            update.position_ms.max(0) as f64 / 1000.0,
                        ) {
                            Some(crate::skip_non_music::Action::SeekTo(secs)) => {
                                crate::android_exo::seek_ms((secs * 1000.0) as i64);
                            }
                            Some(crate::skip_non_music::Action::Next) => ctrl.play_next(),
                            None => {}
                        }
                    }
                    // The native engine hit the true end of the queue → continue
                    // with autoradio (seeded from the whole finished playlist).
                    // This runs on the Dioxus thread, so it only fires when the
                    // app is foregrounded — acceptable for end-of-queue.
                    if update.ended {
                        let last = *ctrl.current_queue_index.peek();
                        ctrl.try_start_autoradio(last);
                    }
                    // ExoPlayer is the only reliable duration source when the
                    // track metadata has none (YT search results) — without
                    // this the progress bar max stayed 0 and every seek
                    // clamped to 0:00. u64::MAX is the radio sentinel
                    // (seek disabled) — never overwrite it.
                    let dur_secs = (update.duration_ms / 1000).max(0) as u64;
                    if dur_secs > 0 {
                        let cur = *ctrl.current_song_duration.peek();
                        if cur != u64::MAX && cur != dur_secs {
                            ctrl.current_song_duration.set(dur_secs);
                        }
                        // Backfill the queue Track too, so the re-hydrate on
                        // the next auto-advance reconcile doesn't flash the
                        // duration back to 0. peek-first: taking the write
                        // lock every tick would dirty the queue Signal and
                        // re-render everything watching it.
                        if let Some(p) = ctrl.get_current_track_index() {
                            let needs_backfill = ctrl
                                .queue
                                .peek()
                                .get(p)
                                .map(|t| t.duration == 0)
                                .unwrap_or(false);
                            if needs_backfill && let Some(t) = ctrl.queue.write().get_mut(p) {
                                t.duration = dur_secs;
                            }
                        }
                    }
                }

                // The engine crossed into a track it chained gaplessly behind the one that
                // was playing (see `use_player_controller::gapless`). Same bookkeeping as a
                // natural transition, minus starting anything: the old track finished (so
                // it is neither a skip nor a dead stream), the new one already plays.
                #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                if ctrl.player.peek().take_track_advanced() > 0 {
                    skip_watch.mark_completed();
                    if let Some(done) = ctrl.commit_gapless_advance() {
                        let track_id = done.path.to_string_lossy().to_string();
                        let mut config_write = config.write();
                        count_finished_play(&mut config_write, &track_id, &done);
                    }
                    last_progress_secs = u64::MAX;
                    consecutive_dead_tracks = 0;
                    // End-of-track sleep timer armed too late to stop the chaining: stop
                    // right at the boundary, like the normal end-of-track path does.
                    let eot_timer = try_consume_context::<crate::sleep_timer::SleepTimerState>()
                        .filter(|s| {
                            s.0.peek()
                                .as_ref()
                                .is_some_and(crate::sleep_timer::SleepAfter::stops_at_track_end)
                        });
                    if let Some(mut s) = eot_timer {
                        s.0.set(None);
                        ctrl.pause();
                    }
                }

                let is_playing = *ctrl.is_playing.read();

                // A track change that was not a finished play is a skip.
                #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                {
                    // Spoken items are not watched: leaving an episode early is no music skip.
                    let path = ctrl
                        .get_track_at(*ctrl.current_queue_index.peek())
                        .filter(reader::spoken::counts_as_music_listen)
                        .map(|t| t.path.to_string_lossy().to_string());
                    let playing = is_playing && !*ctrl.is_loading.peek();
                    if let Some((id, heard, dur)) = skip_watch.observe(
                        path.as_deref(),
                        playing,
                        *ctrl.current_song_progress.peek(),
                        *ctrl.current_song_duration.peek(),
                    ) {
                        ::config::plays::record_skip(&::config::plays::skip_now(&id, heard, dur));
                    }
                }

                {
                    let current_path: Option<String> = {
                        let idx = *ctrl.current_queue_index.read();
                        ctrl.get_track_at(idx)
                            .filter(reader::spoken::counts_as_music_listen)
                            .map(|t| t.path.to_string_lossy().to_string())
                    };
                    if let Some(path) = current_path
                        && is_playing
                        && last_recent_path.as_ref() != Some(&path)
                    {
                        last_recent_path = Some(path.clone());
                        let is_server = path.starts_with("jellyfin:")
                            || path.starts_with("subsonic:")
                            || path.starts_with("ytmusic:");
                        let id = if is_server {
                            path.split(':').nth(1).unwrap_or(&path).to_string()
                        } else {
                            path.clone()
                        };
                        config.write().push_recent(id, is_server);
                    }
                }

                // Prefetch the NEXT track's stream URL so advancing songs (with
                // crossfade off) isn't a cold ~3s resolve — it's already cached
                // by the time the player asks for it. YT tracks only; local and
                // Jellyfin/Subsonic files don't go through the slow resolve.
                // Not on Android: the exo engine thread already keeps a resolved
                // look-ahead window, so this only raced it with a duplicate
                // resolve — run on the UI executor, parsing YouTube's player
                // JSON on the thread that should be drawing.
                #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                if let Some(next) = ctrl.get_track_at(*ctrl.current_queue_index.read() + 1) {
                    let next_path = next.path.to_string_lossy().to_string();
                    if next_path.starts_with("ytmusic:")
                        && last_stream_prefetch_track.as_ref() != Some(&next_path)
                    {
                        last_stream_prefetch_track = Some(next_path.clone());
                        if let Some(vid) = next_path
                            .split(':')
                            .nth(1)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                        {
                            let token = config
                                .read()
                                .server
                                .as_ref()
                                .and_then(|s| s.access_token.clone())
                                .unwrap_or_default();
                            spawn(async move {
                                let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(token);
                                yt.prewarm_stream(&vid).await;
                            });
                        }
                    }
                }

                let lyrics_prefetch = {
                    let current_idx = *ctrl.current_queue_index.read();
                    ctrl.get_track_at(current_idx + 1)
                };

                if let Some(next_track) = lyrics_prefetch {
                    let next_track_key = next_track.path.to_string_lossy().to_string();
                    if last_lyrics_prefetch_track.as_ref() != Some(&next_track_key) {
                        last_lyrics_prefetch_track = Some(next_track_key);
                        // no word-sync lookups for a track that is not playing yet (mobile data, battery)
                        let settings = crate::lyrics::LyricsSettings {
                            word_sync: false,
                            ..crate::lyrics::LyricsSettings::from_config(&config.read())
                        };
                        let lyrics_track = crate::lyrics::LyricsTrack::from_track(&next_track);

                        // A failed prefetch is not cached, so the lyrics view retries.
                        spawn(async move {
                            let _ = crate::lyrics::load(&lyrics_track, &settings).await;
                        });
                    }
                }

                // Android has no Discord; force-disable so the cover-art resolution and
                // presence updates below are all skipped (the Presence context is None too).
                #[cfg(target_os = "android")]
                let discord_enabled = false;
                #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
                let discord_enabled = config.read().discord_presence.unwrap_or(true);
                #[cfg(not(target_arch = "wasm32"))]
                let discord_paused_enabled = config.read().discord_presence_paused.unwrap_or(true);
                let pos = ctrl.player.read().get_position();
                let mut defer_player_progress = false;

                // Same switch drives the engine's own leading/trailing silence trim
                // (any source, no external data). Cheap atomic store per tick.
                #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                player::silence::set_enabled(config.peek().skip_non_music.unwrap_or(true));

                // Skip non-music parts (film intros, skits) of music videos.
                #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                if *ctrl.is_playing.peek() && ctrl.pending_crossfade_ui.peek().is_none() {
                    match crate::skip_non_music::check(&ctrl, pos.as_secs_f64()) {
                        Some(crate::skip_non_music::Action::SeekTo(secs)) => {
                            let seeked = ctrl
                                .player
                                .write()
                                .seek(std::time::Duration::from_secs_f64(secs));
                            if seeked {
                                ctrl.current_song_progress.set(secs as u64);
                            }
                        }
                        Some(crate::skip_non_music::Action::Next) => ctrl.play_next(),
                        None => {}
                    }
                }

                let pending_crossfade_ui = ctrl.pending_crossfade_ui.read().clone();
                if let Some(pending) = pending_crossfade_ui {
                    let crossfade_elapsed_secs = pos.as_secs();
                    if crossfade_elapsed_secs >= pending.switch_after_secs {
                        if ctrl.commit_pending_crossfade_ui(crossfade_elapsed_secs) {
                            #[cfg(not(target_os = "android"))]
                            {
                                last_progress_secs = u64::MAX;
                            }
                        }
                    } else {
                        let display_progress = pending
                            .outgoing_progress_secs
                            .saturating_add(crossfade_elapsed_secs)
                            .min(pending.outgoing_duration_secs);
                        // A `set` notifies even with an equal value: only once a second.
                        if *ctrl.current_song_progress.peek() != display_progress {
                            ctrl.current_song_progress.set(display_progress);
                        }
                        defer_player_progress = true;
                    }
                }

                let jellyfin_info = {
                    let conf = config.read();
                    conf.server.clone().map(|s| (s, conf.device_id.clone()))
                };

                if let Some((server, device_id)) = jellyfin_info
                    && server.service == MusicService::Jellyfin
                {
                    let key = JellyfinCacheKey {
                        url: server.url.clone(),
                        access_token: server.access_token,
                        device_id: device_id.clone(),
                        user_id: server.user_id,
                    };

                    let remote = match &jellyfin_client_cache {
                        Some((cached_key, cached_client)) if cached_key == &key => {
                            cached_client.clone()
                        }
                        _ => {
                            let client = Arc::new(JellyfinClient::new(
                                &key.url,
                                key.access_token.as_deref(),
                                &key.device_id,
                                key.user_id.as_deref(),
                            ));
                            jellyfin_client_cache = Some((key, client.clone()));
                            client
                        }
                    };

                    if last_ping.elapsed().as_secs() >= 30 {
                        let remote = remote.clone();
                        spawn(async move {
                            let _ = remote.ping().await;
                        });
                        last_ping = web_time::Instant::now();
                    }

                    let track = {
                        let current_idx = *ctrl.current_queue_index.read();
                        ctrl.get_track_at(current_idx)
                    };

                    if let Some(track) = track {
                        let path_str = track.path.to_string_lossy();
                        if path_str.starts_with("jellyfin:") {
                            let parts: Vec<&str> = path_str.split(':').collect();
                            if let Some(id) = parts.get(1) {
                                let current_id = id.to_string();

                                if last_jellyfin_id.as_ref() != Some(&current_id) {
                                    if let Some(old_id) = last_jellyfin_id {
                                        let remote = remote.clone();
                                        spawn(async move {
                                            let _ = remote
                                                .report_playback_stopped(
                                                    &old_id,
                                                    pos.as_micros() as u64 * 10,
                                                )
                                                .await;
                                        });
                                    }
                                    let remote = remote.clone();
                                    let current_id_clone = current_id.clone();
                                    spawn(async move {
                                        let _ =
                                            remote.report_playback_start(&current_id_clone).await;
                                    });
                                    last_jellyfin_id = Some(current_id.clone());
                                }

                                if last_progress_report.elapsed().as_secs() >= 5
                                    || is_playing != prev_playing
                                {
                                    let ticks = pos.as_micros() as u64 * 10;
                                    let remote = remote.clone();
                                    let current_id_clone = current_id.clone();
                                    spawn(async move {
                                        let _ = remote
                                            .report_playback_progress(
                                                &current_id_clone,
                                                ticks,
                                                !is_playing,
                                            )
                                            .await;
                                    });
                                    last_progress_report = web_time::Instant::now();
                                }
                            }
                        } else if let Some(old_id) = last_jellyfin_id.take() {
                            let remote = remote.clone();
                            spawn(async move {
                                let _ = remote
                                    .report_playback_stopped(&old_id, pos.as_micros() as u64 * 10)
                                    .await;
                            });
                        }
                    } else if let Some(old_id) = last_jellyfin_id.take() {
                        let remote = remote.clone();
                        spawn(async move {
                            let _ = remote
                                .report_playback_stopped(&old_id, pos.as_micros() as u64 * 10)
                                .await;
                        });
                    }
                }

                #[cfg(target_os = "macos")]
                if last_now_playing_refresh.elapsed().as_secs() >= 10 {
                    player::systemint::refresh_now_playing();
                    last_now_playing_refresh = web_time::Instant::now();
                }

                // Podcast / audiobook: write the position into the store (it throttles the
                // disk writes). Once per displayed second; music returns immediately.
                if is_playing {
                    let shown = *ctrl.current_song_progress.peek();
                    if shown != last_spoken_progress_secs {
                        last_spoken_progress_secs = shown;
                        ctrl.record_spoken_progress(false);
                    }
                }

                #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                {
                    const LOADING_TIMEOUT_SECS: u64 = 40;
                    const MAX_FAIL_CHAIN: u32 = 3;
                    if *ctrl.is_loading.peek() || *ctrl.skip_in_progress.peek() {
                        let since = *loading_since.get_or_insert_with(web_time::Instant::now);
                        if since.elapsed().as_secs() >= LOADING_TIMEOUT_SECS {
                            loading_since = None;
                            ctrl.fail_loading();
                        }
                    } else {
                        loading_since = None;
                    }

                    if is_playing && pos.as_secs() >= 3 {
                        fail_chain = 0;
                    }
                    if is_playing {
                        ctrl.player.write().recover_output_if_broken();
                    }
                    if crate::use_player_controller::playback::AUTO_ADVANCE_FAILED
                        .swap(false, std::sync::atomic::Ordering::AcqRel)
                    {
                        fail_chain += 1;
                        if fail_chain >= MAX_FAIL_CHAIN {
                            fail_chain = 0;
                            ctrl.pause();
                            ctrl.playback_error.set(Some(
                                "Playback keeps failing — stopped instead of skipping through the whole queue."
                                    .to_string(),
                            ));
                        } else {
                            ctrl.play_next();
                        }
                        nudge_event_loop();
                    }
                }

                if is_playing {
                    #[cfg(not(target_os = "android"))]
                    let duration = *ctrl.current_song_duration.read();
                    #[cfg(not(target_os = "android"))]
                    let pos_secs = pos.as_secs().min(duration);
                    #[cfg(not(target_os = "android"))]
                    let current_gen = *ctrl.play_generation.read();

                    // Ahead-of-time autoradio: when the LAST queued track is
                    // nearing its end and autoradio is on, fetch the
                    // continuation now and append it, so the queue never runs
                    // dry — playback flows straight in instead of stopping for a
                    // cold fetch (the several-second gap when you start a single
                    // song). The end-of-queue path in `play_next` stays as the
                    // fallback if the fetch is slower than the remaining time.
                    #[cfg(not(target_os = "android"))]
                    {
                        use crate::use_player_controller::LoopMode;
                        // ~8s fetch + a tick + ~3s first-track prewarm fits well
                        // inside this lead.
                        const AUTORADIO_PREFETCH_LEAD_SECS: u64 = 30;
                        let qlen = ctrl.queue.peek().len();
                        let idx = *ctrl.current_queue_index.read();
                        let is_last = qlen > 0 && idx + 1 >= qlen;
                        let loop_none = *ctrl.loop_mode.read() == LoopMode::None;
                        let is_endless = duration == u64::MAX;
                        let remaining = duration.saturating_sub(pos_secs);
                        // duration == 0 means length is still unknown; prefetch
                        // right away rather than never firing for that track.
                        let near_end = duration == 0
                            || (duration > 0 && remaining <= AUTORADIO_PREFETCH_LEAD_SECS);
                        if config.read().autoradio
                            && ctrl.current_spoken_ref().is_none()
                            && loop_none
                            && is_last
                            && !is_endless
                            && near_end
                            && autoradio_prefetched_for != Some((current_gen, qlen))
                        {
                            autoradio_prefetched_for = Some((current_gen, qlen));
                            ctrl.prefetch_autoradio();
                        }
                    }
                    // On Android the position comes from ExoPlayer (set above), not the
                    // idle cpal stream — don't overwrite it with the stale cpal position.
                    #[cfg(not(target_os = "android"))]
                    if !defer_player_progress && pos_secs != last_progress_secs {
                        last_progress_secs = pos_secs;
                        ctrl.current_song_progress.set(pos_secs);
                    }

                    // While a crossfade is running the UI still shows the
                    // OUTGOING song, but `pos` already counts the incoming one
                    // from 0. Presence used to read that jump as a seek and
                    // re-send the old title at 0:00 with the old length, so
                    // Discord showed the finished song restarting for the whole
                    // crossfade. Discord's bar for the outgoing song simply runs
                    // on; the commit after the crossfade changes the title and
                    // sends the new song through the normal song-change path.
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(ref p) = presence
                        && !defer_player_progress
                    {
                        let title = ctrl.current_song_title.read().clone();
                        let artist = ctrl.current_song_artist.read().clone();
                        let album = ctrl.current_song_album.read().clone();
                        let duration = *ctrl.current_song_duration.read();
                        let progress = if duration == u64::MAX {
                            0
                        } else {
                            pos.as_secs()
                        };

                        let song_key = format!("{}|{}|{}", title, artist, album);

                        if discord_enabled && song_key != *discord_cover_resolving_for.peek() {
                            discord_cover_resolving_for.set(song_key.clone());
                            discord_cover_sent.set(false);

                            let (mbid, track_path) = {
                                let idx = *ctrl.current_queue_index.read();
                                let t = ctrl.get_track_at(idx);
                                (
                                    t.as_ref().and_then(|t| t.musicbrainz_release_id.clone()),
                                    t.map(|t| t.path.to_string_lossy().into_owned()),
                                )
                            };
                            // A source with a correct public cover (YouTube
                            // thumbnail) is used as-is — no artist/album guessing,
                            // which is what showed the WRONG cover.
                            if let Some(direct) =
                                track_path.as_deref().and_then(cover_art::direct_cover_url)
                            {
                                discord_cover_url.set(Some(direct));
                            } else {
                                discord_cover_url.set(None);
                                let artist_c = artist.clone();
                                let album_c = album.clone();
                                let song_key_for_spawn = song_key.clone();
                                spawn(async move {
                                    let resolved = cover_art::resolve_cover_art_url(
                                        mbid.as_deref(),
                                        &artist_c,
                                        &album_c,
                                    )
                                    .await;
                                    if *discord_cover_resolving_for.peek() == song_key_for_spawn {
                                        discord_cover_url.set(resolved);
                                    }
                                });
                            }
                        }

                        if discord_enabled {
                            let song_changed = title != *last_title.peek();
                            let resumed = !*was_playing.peek();
                            let toggled_on = !last_discord_enabled;
                            let cover_just_resolved =
                                discord_cover_url.peek().is_some() && !*discord_cover_sent.peek();
                            // A previously failed send keeps retrying so the
                            // status appears as soon as Discord launches —
                            // not only on the next song change.
                            let retry_pending = *discord_send_pending.peek();
                            // Re-anchor the bar when the real position has
                            // drifted from where Discord is currently drawing it
                            // (predicted from the last timestamp we sent). That
                            // catches a seek AND a stall/buffer, and because the
                            // drift persists until we re-send, a seek inside the
                            // resend cooldown isn't lost — it fires as soon as the
                            // cooldown clears. Radio has no real position
                            // (`progress` is pinned to 0), so it never seeks.
                            let seeked = duration != u64::MAX
                                && last_presence_send.peek().is_some_and(|t| {
                                    let since = t.elapsed().as_secs();
                                    let predicted = last_sent_progress.peek().saturating_add(since);
                                    since >= SEEK_RESEND_COOLDOWN
                                        && pos.as_secs().abs_diff(predicted) > SEEK_JUMP_SECS
                                });

                            if song_changed
                                || resumed
                                || toggled_on
                                || cover_just_resolved
                                || retry_pending
                                || seeked
                            {
                                last_title.set(title.clone());

                                let resolved = discord_cover_url.read().clone();
                                let cover_ref = if let Some(ref url) = resolved {
                                    Some(url.as_str())
                                } else {
                                    None
                                };

                                let result = p.set_now_playing(
                                    &title, &artist, &album, progress, duration, cover_ref,
                                );
                                let sent = result.is_ok();
                                if let Err(ref e) = result {
                                    // Retries run every tick while Discord is
                                    // unreachable; warn on the first failure
                                    // only (Presence logs the real reason).
                                    if retry_pending {
                                        tracing::debug!("[discord] playing update failed: {e}");
                                    } else {
                                        tracing::warn!("[discord] playing update failed: {e}");
                                    }
                                } else {
                                    tracing::info!(
                                        "[discord] playing sent at {progress}s/{duration}s (seek={seeked})"
                                    );
                                }
                                last_presence_send.set(Some(web_time::Instant::now()));
                                // Remember the position we told Discord, so the
                                // next tick can predict where the bar sits and
                                // detect a seek away from it.
                                last_sent_progress.set(progress);
                                discord_send_pending.set(!sent);

                                if sent && resolved.is_some() {
                                    discord_cover_sent.set(true);
                                }
                            }
                        } else if last_discord_enabled {
                            let _ = p.clear_activity();
                            discord_send_pending.set(false);
                        }
                    }

                    // Android advances natively via ExoPlayer — skip the cpal-based
                    // crossfade + end-of-track auto-skip (the idle cpal stream would
                    // otherwise report "complete" and spam play_next).
                    #[cfg(not(target_os = "android"))]
                    {
                        let remaining_secs = duration.saturating_sub(pos_secs);
                        // Crossfading would bleed the next track in before the
                        // end-of-track sleep timer pauses it.
                        let sleep_eot =
                            try_consume_context::<crate::sleep_timer::SleepTimerState>()
                                .is_some_and(|s| {
                                    s.0.peek().as_ref().is_some_and(
                                        crate::sleep_timer::SleepAfter::stops_at_track_end,
                                    )
                                });
                        // Keep the next local track queued in the engine for a gapless
                        // hand-over (a no-op unless the setting and the mode allow it).
                        #[cfg(not(target_arch = "wasm32"))]
                        ctrl.maintain_gapless(pos_secs, duration, sleep_eot);

                        let should_crossfade = !sleep_eot
                            && duration > 0
                            && pos_secs < duration
                            && ctrl.should_crossfade()
                            && ctrl.crossfade_allowed_for_next()
                            && ctrl.has_next_track()
                            && remaining_secs <= config.read().crossfade_seconds as u64
                            && crossfade_triggered_for_gen != Some(current_gen);

                        if should_crossfade
                            && !*ctrl.is_loading.read()
                            && !*ctrl.skip_in_progress.read()
                        {
                            crossfade_triggered_for_gen = Some(current_gen);
                            ctrl.skip_in_progress.set(true);
                            skip_watch.mark_completed();
                            {
                                let mut config_write = config.write();
                                let idx = *ctrl.current_queue_index.peek();
                                if let Some(track) = ctrl.get_track_at(idx) {
                                    let track_id = track.path.to_string_lossy().to_string();
                                    count_finished_play(&mut config_write, &track_id, &track);
                                }
                            }
                            ctrl.play_next_with_crossfade();
                            nudge_event_loop();
                            prev_playing = is_playing;
                            #[cfg(not(target_arch = "wasm32"))]
                            {
                                was_playing.set(is_playing);
                                last_discord_enabled = discord_enabled;
                            }
                            continue;
                        }

                        let is_radio = duration == u64::MAX;
                        let should_skip = if is_radio {
                            false
                        } else {
                            ctrl.player.read().is_playback_complete()
                                || (duration > 0 && pos.as_secs() >= duration.saturating_add(5))
                        };

                        // Already halted the cascade on this track: leave it
                        // stopped until the listener plays something new.
                        if should_skip && halted_on_gen == Some(current_gen) {
                            // do nothing
                        } else if should_skip
                            && !*ctrl.is_loading.read()
                            && !*ctrl.skip_in_progress.read()
                        {
                            ctrl.skip_in_progress.set(true);
                            // Whatever happens next (finish, dead stream, sleep
                            // stop) the listener did not skip this track.
                            skip_watch.mark_completed();

                            // A track that "completed" in the first few seconds of
                            // a song that is really minutes long did not finish —
                            // its stream died. Count those; a real finish resets.
                            const MAX_DEAD_TRACKS: u32 = 3;
                            let played = pos.as_secs();
                            let died_early = duration > 5 && played < 3;
                            if died_early {
                                consecutive_dead_tracks += 1;
                            } else {
                                consecutive_dead_tracks = 0;
                            }

                            if died_early && consecutive_dead_tracks >= MAX_DEAD_TRACKS {
                                // Stop, rather than skip through the whole queue.
                                halted_on_gen = Some(current_gen);
                                consecutive_dead_tracks = 0;
                                ctrl.pause();
                                ctrl.playback_error.set(Some(
                                    "Playback keeps failing — YouTube is refusing these streams right now. \
                                     Stopped so it does not skip through your whole queue. \
                                     Give it a minute, or sign in again under Settings → Media Servers."
                                        .to_string(),
                                ));
                                ctrl.skip_in_progress.set(false);
                                nudge_event_loop();
                            } else {
                                // A real finish is worth recording; a dead track is
                                // not a play and must not inflate the counts that
                                // drive recommendations.
                                if !died_early {
                                    if !is_radio && duration > 0 && last_progress_secs != duration {
                                        last_progress_secs = duration;
                                        ctrl.current_song_progress.set(duration);
                                    }
                                    let mut config_write = config.write();
                                    let _q = ctrl.queue.peek();
                                    let idx = *ctrl.current_queue_index.peek();
                                    if let Some(track) = ctrl.get_track_at(idx) {
                                        let track_id = track.path.to_string_lossy().to_string();
                                        count_finished_play(&mut config_write, &track_id, &track);
                                    }
                                }
                                // End-of-track sleep: stop here instead of advancing
                                // (also covers loop-one and the last track), and
                                // disarm so it can't pause a later, unrelated track.
                                let eot_timer = try_consume_context::<
                                    crate::sleep_timer::SleepTimerState,
                                >()
                                .filter(|s| {
                                    s.0.peek().as_ref().is_some_and(
                                        crate::sleep_timer::SleepAfter::stops_at_track_end,
                                    )
                                });
                                if let Some(mut s) = eot_timer {
                                    s.0.set(None);
                                    ctrl.skip_in_progress.set(false);
                                    ctrl.pause();
                                } else {
                                    ctrl.play_next();
                                }
                                nudge_event_loop();
                            }
                        }
                    }
                } else {
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(ref p) = presence {
                        // Send on the play→pause edge, when Discord was just
                        // switched on while paused, AND while a previous send is
                        // still pending.
                        //
                        // That last case is the fix: the *playing* path already
                        // retried a failed send via `discord_send_pending`, the
                        // paused path fired exactly once and swallowed the
                        // result. One lost send — Discord restarting, the pipe
                        // reconnecting — left the PLAYING activity sitting on the
                        // profile, so the track never showed as paused and its
                        // timer kept counting up. Nothing ever corrected it,
                        // because the edge had already passed.
                        let just_paused = *was_playing.peek();
                        let toggled_on = discord_enabled && !last_discord_enabled;
                        let retry_pending = *discord_send_pending.peek();
                        // Re-anchor the frozen bar. See [`PAUSED_REANCHOR`] —
                        // without this the bar drifts away from the paused
                        // position for as long as the pause lasts.
                        let reanchor = last_presence_send
                            .peek()
                            .is_none_or(|t| t.elapsed().as_secs() >= PAUSED_REANCHOR);

                        if discord_enabled && discord_paused_enabled {
                            let title = ctrl.current_song_title.read().clone();
                            // Not while the next track is loading: playback is
                            // only stopped for the switch, and announcing
                            // "⏸ 0:00" flashed a pause on Discord at every skip.
                            // A real pause is still sent once loading ends, by
                            // the periodic re-send below.
                            let loading = *ctrl.is_loading.peek();
                            if (just_paused || toggled_on || retry_pending || reanchor)
                                && !title.is_empty()
                                && !loading
                            {
                                let artist = ctrl.current_song_artist.read().clone();
                                let album = ctrl.current_song_album.read().clone();
                                let resolved = discord_cover_url.read().clone();
                                // The position is frozen into the text, so it
                                // has to be the position at the moment of the
                                // pause — `pos`, read this tick.
                                let dur = *ctrl.current_song_duration.read();
                                match p.set_paused(
                                    &title,
                                    &artist,
                                    &album,
                                    pos.as_secs(),
                                    dur,
                                    resolved.as_deref(),
                                ) {
                                    Ok(()) => {
                                        if !reanchor || just_paused {
                                            tracing::info!(
                                                "[discord] paused sent for \"{title}\" at {}s",
                                                pos.as_secs()
                                            );
                                        }
                                        last_presence_send.set(Some(web_time::Instant::now()));
                                        discord_send_pending.set(false);
                                    }
                                    Err(e) => {
                                        // Kept pending so the next tick retries.
                                        if retry_pending {
                                            tracing::debug!("[discord] paused update failed: {e}");
                                        } else {
                                            tracing::warn!("[discord] paused update failed: {e}");
                                        }
                                        discord_send_pending.set(true);
                                    }
                                }
                            }
                        } else if just_paused || (!discord_enabled && last_discord_enabled) {
                            // Presence off, or "show while paused" off — take the
                            // playing activity down rather than leaving it running.
                            let _ = p.clear_activity();
                            discord_send_pending.set(false);
                        }
                    }
                }

                // Nothing to hear: let the audio device sleep (after a failed load or at
                // the end of the queue it would keep running on silence).
                #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                if !*ctrl.is_playing.peek()
                    && !*ctrl.is_loading.peek()
                    && !*ctrl.skip_in_progress.peek()
                {
                    ctrl.player.peek().suspend_idle_output();
                }

                prev_playing = is_playing;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    was_playing.set(is_playing);
                    last_discord_enabled = discord_enabled;
                }
            }
        }
    });
}

#[cfg(test)]
mod tick_tests {
    use super::*;

    #[test]
    fn only_an_idle_player_ticks_slowly() {
        assert_eq!(tick_interval(true, false, false), ACTIVE_TICK);
        assert_eq!(tick_interval(false, true, false), ACTIVE_TICK);
        assert_eq!(tick_interval(false, false, true), ACTIVE_TICK);
        assert_eq!(tick_interval(false, false, false), IDLE_TICK);
        // The paused Discord activity is re-sent on an idle tick.
        assert_eq!(PAUSED_REANCHOR % IDLE_TICK.as_secs(), 0);
    }
}

#[cfg(test)]
mod skip_watch_tests {
    use super::*;

    fn tick(w: &mut SkipWatch, path: &str, secs: u64, dur: u64) -> Option<LeftEarly> {
        w.observe(Some(path), true, secs, dur)
    }

    #[test]
    fn leaving_early_is_a_skip() {
        let mut w = SkipWatch::default();
        assert_eq!(tick(&mut w, "a", 0, 200), None);
        assert_eq!(tick(&mut w, "a", 1, 200), None);
        assert_eq!(tick(&mut w, "a", 12, 200), None);
        assert_eq!(tick(&mut w, "b", 0, 180), Some(("a".to_string(), 12, 200)));
    }

    #[test]
    fn leaving_late_or_after_completion_is_not() {
        let mut w = SkipWatch::default();
        tick(&mut w, "a", 0, 200);
        tick(&mut w, "a", 120, 200);
        assert_eq!(tick(&mut w, "b", 0, 200), None, "heard 60 %");
        tick(&mut w, "b", 0, 200);
        tick(&mut w, "b", 5, 200);
        w.mark_completed();
        assert_eq!(tick(&mut w, "c", 0, 200), None, "ended on its own");
    }

    #[test]
    fn never_started_or_radio_is_not_a_skip() {
        let mut w = SkipWatch::default();
        w.observe(Some("a"), false, 0, 200);
        w.observe(Some("a"), false, 0, 200);
        assert_eq!(w.observe(Some("b"), false, 0, 200), None);
        tick(&mut w, "b", 0, 200);
        assert_eq!(tick(&mut w, "c", 0, 200), None, "heard 0 s");
        tick(&mut w, "c", 0, u64::MAX);
        tick(&mut w, "c", 3, u64::MAX);
        assert_eq!(tick(&mut w, "d", 0, 200), None, "radio");
    }

    #[test]
    fn scrubbing_back_after_listening_is_not_a_skip() {
        let mut w = SkipWatch::default();
        tick(&mut w, "a", 0, 200);
        tick(&mut w, "a", 150, 200);
        tick(&mut w, "a", 5, 200);
        assert_eq!(tick(&mut w, "b", 0, 200), None, "furthest point was 75 %");
    }

    #[test]
    fn repeat_one_starts_a_fresh_pass_that_can_be_skipped() {
        let mut w = SkipWatch::default();
        tick(&mut w, "a", 0, 200);
        tick(&mut w, "a", 199, 200);
        w.mark_completed();
        // Same path loops back to the start (repeat-one).
        tick(&mut w, "a", 0, 200);
        tick(&mut w, "a", 8, 200);
        assert_eq!(tick(&mut w, "b", 0, 200), Some(("a".to_string(), 8, 200)));
    }

    #[test]
    fn pause_keeps_heard_and_queue_end_counts() {
        let mut w = SkipWatch::default();
        tick(&mut w, "a", 0, 0);
        tick(&mut w, "a", 20, 0);
        w.observe(Some("a"), false, 0, 0);
        assert_eq!(w.observe(None, false, 0, 0), Some(("a".to_string(), 20, 0)));
    }
}

#[cfg(all(test, not(any(target_arch = "wasm32", target_os = "android"))))]
mod stats_gate_tests {
    use super::*;
    use config::podcast::{Episode, Subscription};
    use std::path::PathBuf;

    fn podcast_track() -> reader::models::Track {
        let sub = Subscription {
            id: "feed1".into(),
            ..Default::default()
        };
        let ep = Episode {
            id: "ep1".into(),
            title: "Episode".into(),
            ..Default::default()
        };
        reader::spoken::episode_track(&sub, &ep)
    }

    fn music_track() -> reader::models::Track {
        let mut t = podcast_track();
        t.path = PathBuf::from("/music/a.flac");
        t.album_id = "album-1".into();
        t
    }

    #[test]
    fn podcast_does_not_count() {
        let mut config = AppConfig::default();
        let track = podcast_track();
        let id = track.path.to_string_lossy().to_string();
        assert!(!count_finished_play(&mut config, &id, &track));
        assert!(config.listen_counts.is_empty());
        assert!(config.play_history.is_empty());
    }

    #[test]
    fn music_counts_once_per_finish() {
        let mut config = AppConfig::default();
        let track = music_track();
        let id = track.path.to_string_lossy().to_string();
        assert!(count_finished_play(&mut config, &id, &track));
        assert!(count_finished_play(&mut config, &id, &track));
        assert_eq!(config.listen_counts.get(&id), Some(&2));
        assert_eq!(config.play_history.get(&id).map(|e| e.plays), Some(2));
    }
}
