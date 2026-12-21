//! Android playback engine — drives the native ExoPlayer MediaSessionService
//! (see `player::systemint::android` + `PlaybackService.kt`).
//!
//! On Android the real playback runs in ExoPlayer so it survives the Activity
//! being Stopped (the wry/Dioxus loop + the old cpal auto-advance are suspended
//! in the background). Rust keeps the queue model + resolves stream URLs.
//!
//! A DEDICATED OS-thread ("exo engine") owns everything that must keep working
//! regardless of the Dioxus executor: it resolves URLs, feeds ExoPlayer a rolling
//! look-ahead window, and — crucially — **drains ExoPlayer's own events and
//! refills the window itself**, so auto-advance never dead-stops even if the
//! Dioxus driver loop is asleep. It also caches playback state (index / playing /
//! position) into lock-free atomics. The Dioxus driver only *reads* that state
//! (`take_ui_update`) to reconcile the UI Signals — it is never on the critical
//! path for playback. Nothing here touches a Dioxus Signal.
//!
//! See docs/android-exoplayer-background-playback-plan.md.

use player::systemint::{self, ExoEvent};
use reader::models::Track;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::exo_idle;
use crate::exo_radio::{self, QueueUpdate};
use crate::sleep_timer::{ListenTracker, transition_is_natural};

/// ExoPlayer's MEDIA_ITEM_TRANSITION_REASON_SEEK (seekToNext/Previous, seekTo(item)).
const TRANSITION_REASON_SEEK: i32 = 2;

/// Upcoming tracks kept resolved ahead of the current one in ExoPlayer's
/// playlist. Bigger = more resilient to a refill hiccup / a background stall
/// (so ExoPlayer has more buffered songs to keep playing through it); smaller =
/// faster start (each resolve is a network call).
///
/// This window is the app's ONLY defence against Android's background rules.
/// Every YouTube stream-resolve path ultimately needs something the OS suspends
/// once the Activity stops — the PO-token minter WebView, and the sig/n decipher
/// solver that runs in the UI WebView — so a refill attempted while backgrounded
/// can simply fail. Pre-resolving deep while still foregrounded (googlevideo
/// URLs stay valid for hours) is what lets a screen-off session play on. 20
/// tracks is roughly an hour of audio; the fill runs behind the fast-started
/// first song and flushes in chunks, so it costs no start latency.
const WINDOW_AHEAD: usize = 20;

/// How many resolved items to hand ExoPlayer at a time while filling the window.
/// Small enough that a deep fill starts feeding the player within seconds, big
/// enough not to cross the JNI boundary per track.
const FLUSH_EVERY: usize = 3;

/// Attempts a single look-ahead slot gets before it is written off as genuinely
/// unplayable (region-locked / removed) and skipped for good.
const MAX_RESOLVE_ATTEMPTS: u32 = 3;

/// How many slots a refill resolves at once (one "wave"). The resolves of a wave
/// overlap on the network; the waves themselves still run one after another and
/// in queue order, so everything that depended on the old strictly-sequential
/// pass (stop at the first failure, per-slot attempts, the generation checks)
/// is evaluated per wave, in slot order.
///
/// A deep fill used to resolve its 20 slots one at a time — ~0.6s each, 11s in
/// which the engine loop could not even look at a car's Next key.
const RESOLVE_CONCURRENCY: usize = 4;

/// How many slots a refill may resolve before it starts pacing: the first wave.
///
/// Enough to get audio out and a couple of tracks queued behind it; everything
/// past that can afford to wait. See [`RESOLVE_SPACING`].
const BURST_FREE: usize = RESOLVE_CONCURRENCY;

/// Gap between waves once a refill is past [`BURST_FREE`].
///
/// A cold start filled the whole look-ahead window as fast as it could — 20
/// tracks, each trying a PO-token mint, ANDROID_VR, TVHTML5 and the bare
/// clients before settling. That is on the order of a hundred requests to
/// YouTube inside five seconds, which reads as exactly what it looks like:
/// YouTube answered "Sign in to confirm you're not a bot" for every single
/// track, and a freshly started app played nothing at all. An instance that had
/// been running for a few minutes was fine on the same account, because tapping
/// a song there costs *one* resolve.
///
/// The window is a latency optimisation. Spending eight seconds on it instead
/// of five costs nothing anyone can hear; tripping the bot check costs
/// playback entirely.
const RESOLVE_SPACING: std::time::Duration = std::time::Duration::from_millis(500);

/// Canonical queue mirror — plain data, owned by the engine thread. Never a Signal.
struct Mirror {
    tracks: Vec<Track>,
    /// Index in `tracks` of the currently-playing track.
    index: usize,
    /// Highest `tracks` index already handed to ExoPlayer.
    resolved_upto: usize,
    cookies: Option<String>,
    /// `offline_tracks` snapshot from the config: id → downloaded file path,
    /// keyed the same way the rest of the app keys it (`path.split(':')[1]`).
    /// A downloaded track resolves to a local file, which needs no network, no
    /// PO token and no decipher — the one playback path Android's background
    /// restrictions cannot touch.
    offline: HashMap<String, String>,
    /// Per-slot failed-resolve counter, so a transient failure is retried on the
    /// next pass while a dead track is eventually skipped. Cleared with `tracks`.
    attempts: HashMap<usize, u32>,
}

fn mirror() -> &'static Mutex<Mirror> {
    static M: OnceLock<Mutex<Mirror>> = OnceLock::new();
    M.get_or_init(|| {
        Mutex::new(Mirror {
            tracks: Vec::new(),
            index: 0,
            resolved_upto: 0,
            cookies: None,
            offline: HashMap::new(),
            attempts: HashMap::new(),
        })
    })
}

/// Bumped whenever the queue is replaced (`play` / `reorder_upcoming`). A deep
/// window fill checks it between tracks and bails when it goes stale, so tapping
/// a new song never waits behind a fill that is already irrelevant.
static QUEUE_GEN: AtomicU64 = AtomicU64::new(0);

/// How far the fast-start scan walks looking for a playable track before it
/// gives up and lets the stall retry handle it.
const MAX_FAST_START_SCAN: usize = 12;
/// Gap between stall retries, and how many to make (≈4 min of trying).
const STALL_RETRY_SECS: u64 = 12;
const MAX_STALL_RETRIES: u32 = 20;

/// `(when to retry, attempt number)` while playback is stalled on a queue whose
/// tracks currently refuse to resolve. `None` = not stalled.
fn stall_retry() -> &'static Mutex<Option<(std::time::Instant, u32)>> {
    static S: OnceLock<Mutex<Option<(std::time::Instant, u32)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

fn next_retry_at() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(STALL_RETRY_SECS)
}

/// Schedule the next stall retry and return its attempt number.
fn arm_stall_retry() -> u32 {
    let mut s = stall_retry().lock().unwrap_or_else(|e| e.into_inner());
    let attempt = match *s {
        Some((_, n)) => n + 1,
        None => 1,
    };
    *s = Some((next_retry_at(), attempt));
    attempt
}

/// A stall retry is armed (nothing playable; the retry restarts the queue).
fn stall_pending() -> bool {
    stall_retry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

fn clear_stall_retry() {
    *stall_retry().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// True once the pending stall retry is due (and re-arms it, so a retry that
/// itself hangs can't spin the engine loop).
fn stall_retry_due() -> bool {
    let mut s = stall_retry().lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, n)) = *s else { return false };
    if at > std::time::Instant::now() {
        return false;
    }
    *s = Some((next_retry_at(), n));
    true
}

/// Time until the armed stall retry is due, if one is armed.
fn stall_retry_in() -> Option<std::time::Duration> {
    let s = stall_retry().lock().unwrap_or_else(|e| e.into_inner());
    s.map(|(at, _)| at.saturating_duration_since(std::time::Instant::now()))
}

/// (media_id, consecutive-error count) for the currently-failing track, so a
/// dead video is retried once then skipped instead of looping forever.
fn err_tracker() -> &'static Mutex<(String, u32)> {
    static T: OnceLock<Mutex<(String, u32)>> = OnceLock::new();
    T.get_or_init(|| Mutex::new((String::new(), 0)))
}

/// A queue change the engine made itself — either the end-of-queue autoradio
/// restart (replace) or the ahead-of-time continuation (append) — handed to the
/// Dioxus driver so the UI follows. Behind a lock because it carries owned
/// `Track`s, not a scalar.
fn new_queue_slot() -> &'static Mutex<Option<QueueUpdate<Track>>> {
    static Q: OnceLock<Mutex<Option<QueueUpdate<Track>>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(None))
}

/// Queue `update` for the driver, folding it into one it has not read yet.
fn push_ui_queue_update(update: QueueUpdate<Track>) {
    let mut slot = new_queue_slot().lock().unwrap_or_else(|e| e.into_inner());
    let merged = exo_radio::merge_ui_update(slot.take(), update);
    *slot = Some(merged);
}

/// A UI queue edit is being applied to the mirror. An appended continuation the
/// driver has not adopted yet is based on the queue from BEFORE that edit, so
/// the edit wins: the continuation is dropped from the mirror with the rest of
/// the old tail and must not reach the UI either (it would then show songs the
/// engine no longer has). Re-arms the ahead fetch for the edited queue.
fn discard_pending_ui_append() {
    let mut slot = new_queue_slot().lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*slot, Some(QueueUpdate::Append(_))) {
        *slot = None;
        *radio_prefetch_attempted()
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Hand the driver an appended continuation it has not adopted yet, so the UI
/// queue can take it BEFORE a UI edit is planned against the mirror (which
/// already holds it). Leaving it pending would make [`sync_queue`] discard it
/// and plan the edit against a queue without it — a restart that cuts the song
/// when the engine has already moved into the continuation. A pending `Replace`
/// stays where it is.
pub fn take_pending_ui_append() -> Option<Vec<Track>> {
    let mut slot = new_queue_slot().lock().unwrap_or_else(|e| e.into_inner());
    match slot.take() {
        Some(QueueUpdate::Append(extra)) => Some(extra),
        other => {
            *slot = other;
            None
        }
    }
}

/// A new queue was started (`play` / `reorder_upcoming`): whatever the engine had
/// prepared for the OLD queue — a continuation the driver has not adopted, the
/// finished prefetch, the "fetched for this tail" mark — must not follow the
/// user into the new one (the old list's radio would be appended behind it).
fn forget_radio_for_old_queue() {
    *new_queue_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    *prefetched_radio().lock().unwrap_or_else(|e| e.into_inner()) = None;
    *radio_prefetch_attempted()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether end-of-queue autoradio is enabled (mirrors config.autoradio). Set by
/// the controller so the engine can start the continuation itself — on its own
/// thread, which keeps running in the background (the Dioxus driver doesn't).
static AUTORADIO_ON: AtomicBool = AtomicBool::new(true);

pub fn set_autoradio(on: bool) {
    if AUTORADIO_ON.swap(on, Ordering::AcqRel) != on {
        // Already on the last song: the engine fetches the continuation now.
        ENGINE_WAKE.notify_one();
    }
}

fn replay_gain_settings() -> &'static Mutex<config::ReplayGainSettings> {
    static S: OnceLock<Mutex<config::ReplayGainSettings>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(config::ReplayGainSettings::default()))
}

/// Mirror of `config.replay_gain`. Applies to items resolved from now on; items
/// already queued in ExoPlayer keep their gain until they are refilled.
pub fn set_replay_gain(settings: config::ReplayGainSettings) {
    *replay_gain_settings()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = settings;
}

/// ReplayGain factor for the item at mirror position `index`, or `None` when
/// normalization is off. Attenuation only: the service cannot boost above the
/// user volume, so factors above 1 are reported as 1.
fn replay_gain_factor(track: &Track, index: usize, local_file: Option<&str>) -> Option<f32> {
    let settings = *replay_gain_settings()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if settings.mode == config::ReplayGainMode::Off {
        return None;
    }
    let mut info = track.replay_gain;
    if info.is_empty()
        && let Some(path) = local_file
    {
        info = reader::replaygain::read(std::path::Path::new(path));
    }
    let album_context = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        let album_of = |i: usize| m.tracks.get(i).map(|t| t.album_id.as_str());
        config::album_context(
            &track.album_id,
            index.checked_sub(1).and_then(album_of),
            album_of(index + 1),
        )
    };
    Some(settings.linear_gain(info, album_context).min(1.0))
}

// --- Shared playback state: engine writes, the Dioxus driver reads. ----------
static CUR_INDEX: AtomicUsize = AtomicUsize::new(0);
static INDEX_DIRTY: AtomicBool = AtomicBool::new(false);
static PLAYING: AtomicBool = AtomicBool::new(false);
static POSITION_MS: AtomicI64 = AtomicI64::new(0);
/// When [`POSITION_MS`] was last written by a position report, in ms since
/// [`clock_base`]; lets [`position_secs_f64`] extrapolate between reports.
static POSITION_AT_MS: AtomicI64 = AtomicI64::new(0);
/// Never extrapolate further than this past the last report: ExoPlayer reports
/// every 500ms (1.5s while the app is hidden, `POSITION_TICK_HIDDEN_MS` in
/// PlaybackService.kt), but the engine thread can sit on a report while it resolves.
const MAX_POSITION_EXTRAPOLATE_MS: i64 = 1_500;

fn clock_base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn clock_ms() -> i64 {
    i64::try_from(clock_base().elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// Record a playback position and when it was taken (see [`position_secs_f64`]).
fn set_position_ms(ms: i64) {
    POSITION_AT_MS.store(clock_ms(), Ordering::Release);
    POSITION_MS.store(ms, Ordering::Release);
}

/// Playback position in seconds with sub-second precision, for the synced
/// lyrics. The UI's own `current_song_progress` is whole seconds, and the cpal
/// player the desktop reads from never runs on Android, so lyrics sat on 0:00.
pub fn position_secs_f64() -> f64 {
    let pos = POSITION_MS.load(Ordering::Acquire).max(0);
    let since = if PLAYING.load(Ordering::Acquire) {
        (clock_ms() - POSITION_AT_MS.load(Ordering::Acquire)).clamp(0, MAX_POSITION_EXTRAPOLATE_MS)
    } else {
        0
    };
    (pos + since) as f64 / 1000.0
}
/// How much of the current track was actually heard (see [`ListenTracker`]).
static LISTEN: Mutex<ListenTracker> = Mutex::new(ListenTracker::new());
/// ExoPlayer's authoritative media duration — the ONLY reliable source when
/// track metadata has none (e.g. YT search results). 0 = not yet known.
static DURATION_MS: AtomicI64 = AtomicI64::new(0);
/// One-shot: the whole queue TRULY ended (not an under-fill the engine can
/// recover). The driver drains it to start autoradio on the Dioxus thread.
static ENDED_DIRTY: AtomicBool = AtomicBool::new(false);

/// A snapshot for the UI to reconcile. `current_index` is `Some` only when the
/// playing track changed since the last read; `ended` is `true` once when the
/// queue finished (→ the driver starts autoradio).
pub struct UiUpdate {
    pub current_index: Option<usize>,
    pub playing: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub ended: bool,
    /// The engine changed the queue itself: it restarted on an autoradio
    /// continuation (`Replace` — the driver adopts it as the new UI queue) or
    /// appended one behind the last track (`Append` — the driver adds it and
    /// keeps the current song).
    pub new_queue: Option<QueueUpdate<Track>>,
}

/// Read the latest playback state (called by the Dioxus driver on its thread).
pub fn take_ui_update() -> UiUpdate {
    let current_index = if INDEX_DIRTY.swap(false, Ordering::AcqRel) {
        Some(CUR_INDEX.load(Ordering::Acquire))
    } else {
        None
    };
    let new_queue = new_queue_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    UiUpdate {
        current_index,
        playing: PLAYING.load(Ordering::Acquire),
        // Hidden, the reports are sparser; the driver still skips non-music parts
        // by this position, so fill the gaps instead of acting late.
        position_ms: if systemint::ui_visible() {
            POSITION_MS.load(Ordering::Acquire)
        } else {
            (position_secs_f64() * 1000.0) as i64
        },
        duration_ms: DURATION_MS.load(Ordering::Acquire),
        ended: ENDED_DIRTY.swap(false, Ordering::AcqRel),
        new_queue,
    }
}

fn set_current_index(i: usize) {
    CUR_INDEX.store(i, Ordering::Release);
    INDEX_DIRTY.store(true, Ordering::Release);
    crate::use_player_task::wake_player_task();
}

/// Record play/pause, and wake the UI driver (it ticks slowly while paused) when it
/// changes, e.g. from the notification or a headset.
fn set_playing(playing: bool) {
    if PLAYING.swap(playing, Ordering::AcqRel) != playing {
        crate::use_player_task::wake_player_task();
    }
}

enum Cmd {
    /// Resolve the current + look-ahead window and start playback at `position_ms`.
    PlayFrom { position_ms: i64 },
    /// A URL went stale (403) — re-resolve the window fresh and restart it.
    Reresolve { position_ms: i64 },
    /// Shuffle toggled: keep the current track playing, only swap the UPCOMING
    /// items to the new play order (no re-buffer of the current song).
    ReorderUpcoming { generation: u64 },
    /// A queue edit appended past what ExoPlayer holds: top the window up.
    Refill { generation: u64 },
    /// A queue edit changed upcoming items from `from` on: drop ExoPlayer's
    /// items with `mediaId >= from` and refill from there.
    /// `old` is the queue (paths) the trim was planned against: the command can
    /// run seconds later, and if ExoPlayer has moved past `from` by then its
    /// current item's `mediaId` only means something in that old numbering.
    TrimRefill {
        from: usize,
        generation: u64,
        old: std::sync::Arc<Vec<std::path::PathBuf>>,
    },
    /// App start: warm the resolver (visitor_data, youtubei TLS, tier memo) on
    /// the engine's own runtime, so the first tap does not pay for it.
    Prewarm { cookies: Option<String> },
}

/// The queue generation a command was issued for. Edits bump [`QUEUE_GEN`] on
/// the caller's thread, so a burst of edits (or an edit followed by a new
/// `play`) leaves older commands queued behind the newest state; each of them
/// used to run a full paced window pass (~10s) before the next could start.
/// They are skipped instead.
fn stale(generation: u64) -> bool {
    generation != QUEUE_GEN.load(Ordering::Acquire)
}

/// A shuffle reorder has swapped the mirror to the new order, but ExoPlayer
/// still holds the old-order upcoming items until the reorder's first batch is
/// sent. Set by [`reorder_upcoming`], cleared in [`send_items`]. While set, a
/// queue edit must trim everything after the current item, not just from the
/// first changed slot.
static REPLACE_PENDING: AtomicBool = AtomicBool::new(false);

/// Wakes the engine loop the moment a command is queued or something else it looks
/// at changes (autoradio switch, sleep timer, a finished radio fetch); ExoPlayer's
/// events wake it through [`systemint::exo_event_ready`]. The loop does not poll, so
/// anything new it should react to at once has to notify. `notify_one` stores a
/// permit when nobody is waiting, so a command sent while the engine is busy is
/// never missed.
static ENGINE_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Queue a command for the engine thread and wake it immediately.
fn send_cmd(cmd: Cmd) {
    let _ = engine_tx().send(cmd);
    ENGINE_WAKE.notify_one();
}

fn engine_tx() -> &'static Sender<Cmd> {
    static TX: OnceLock<Sender<Cmd>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let _ = std::thread::Builder::new()
            .name("kopuz-exo-engine".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        eprintln!("[exo] engine runtime: {e}");
                        return;
                    }
                };
                eprintln!("[exo] engine thread started");
                // ONE block_on for the engine's whole life, so this runtime is
                // driven continuously. It used to block_on each command and
                // then `thread::sleep` between them — and a current_thread
                // runtime only does I/O while a block_on is running. The
                // HTTP connections it opened sit in the process-wide reqwest
                // pool (`innertube::http_client`), so any request from another
                // runtime (the UI's song-radio fetch, a duplicate resolve)
                // that drew one of them while the engine was idle hung until
                // its 30s timeout — measured: every youtubei call after the
                // first one failed with "error sending request", sockets idle
                // with empty queues. See reqwest#2501.
                rt.block_on(async move {
                    loop {
                        while let Ok(cmd) = rx.try_recv() {
                            handle_cmd(cmd).await;
                        }
                        let events = coalesce_events(systemint::take_exo_events());
                        // A transition handled before the batch's error must not
                        // start a full refill first (measured 13 s at 0:00).
                        ERROR_IN_BATCH.store(
                            events.iter().any(|e| matches!(e, ExoEvent::Error { .. })),
                            Ordering::Release,
                        );
                        for ev in events {
                            let is_error = matches!(ev, ExoEvent::Error { .. });
                            if is_error {
                                ERROR_IN_BATCH.store(false, Ordering::Release);
                            }
                            handle_event(ev).await;
                        }
                        ERROR_IN_BATCH.store(false, Ordering::Release);
                        // Playback stalled because nothing would resolve (almost
                        // always: the app was backgrounded, so the minter/decipher
                        // WebViews were suspended). Try again — when the app comes
                        // back to the foreground this is what resumes the music by
                        // itself.
                        if stall_retry_due() {
                            eprintln!("[exo] stall retry");
                            handle_cmd(Cmd::PlayFrom { position_ms: 0 }).await;
                        }
                        // The playing item is the last one → fetch the radio
                        // continuation now and append it (see `radio_ahead_tick`).
                        radio_ahead_tick();
                        let deadline = SLEEP_DEADLINE.load(Ordering::Acquire);
                        if deadline != 0 && sleep_now_secs() >= deadline {
                            SLEEP_DEADLINE.store(0, Ordering::Release);
                            pause();
                        }
                        // Sleep until a command, a player event or the next
                        // deadline. This used to be a 120 ms poll, i.e. 8 wake-ups
                        // a second for the life of the process, paused or not.
                        let timeout = exo_idle::timeout(stall_retry_in(), sleep_in());
                        exo_idle::wait(&ENGINE_WAKE, systemint::exo_event_ready(), timeout).await;
                    }
                });
            });
        tx
    })
}

/// Reduce a batch of buffered ExoPlayer events to the ones that still describe
/// reality.
///
/// While the app is backgrounded Android throttles this engine thread, so
/// ExoPlayer's callbacks pile up unread — a dozen songs' worth of transitions
/// after a long screen-off stretch. Replaying them one by one made the UI race
/// visibly through every track that had already finished ("the old songs skip
/// past when you come back"), and worse, ran a full look-ahead refill per stale
/// event: a dozen pointless resolve storms before the engine caught up.
///
/// Only the LAST transition describes where playback actually is. Anything
/// before it is history. An `Ended` or `Error` that arrived *before* that
/// transition is history too — playback demonstrably moved on past it — while
/// one that arrived *after* is still live and must be handled. `State` is pure
/// position/duration, so only the newest matters.
fn coalesce_events(events: Vec<ExoEvent>) -> Vec<ExoEvent> {
    let last_transition = events
        .iter()
        .rposition(|e| matches!(e, ExoEvent::Transition { .. }));
    // A dropped natural transition must still count as one for the sleep timer
    // and play counting, even when a later skip is what survives.
    let any_natural = events.iter().any(
        |e| matches!(e, ExoEvent::Transition { reason, .. } if transition_is_natural(*reason)),
    );
    let mut out = Vec::new();
    let mut newest_state = None;
    for (i, ev) in events.into_iter().enumerate() {
        match ev {
            ExoEvent::State { .. } => newest_state = Some(ev),
            ExoEvent::Transition {
                media_id,
                index,
                reason,
            } => {
                if Some(i) == last_transition {
                    let reason = if any_natural && !transition_is_natural(reason) {
                        crate::sleep_timer::TRANSITION_REASON_AUTO
                    } else {
                        reason
                    };
                    out.push(ExoEvent::Transition {
                        media_id,
                        index,
                        reason,
                    });
                }
            }
            // Superseded by a later transition → drop; otherwise still current.
            ExoEvent::Ended | ExoEvent::Error { .. } => {
                if last_transition.is_none_or(|t| i > t) {
                    out.push(ev);
                }
            }
        }
    }
    // State last: it only writes atomics the driver reads, and applying it after
    // a transition keeps the freshest position/duration.
    out.extend(newest_state);
    out
}

fn video_id(track: &Track) -> Option<String> {
    track
        .path
        .to_string_lossy()
        .strip_prefix("ytmusic:")
        .and_then(|rest| rest.split(':').next())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

/// Stable per-track id used as ExoPlayer's `mediaId` and for reconciliation.
fn track_id(track: &Track) -> String {
    track.path.to_string_lossy().to_string()
}

fn cover_url(track: &Track) -> String {
    let path = track.path.to_string_lossy();
    utils::jellyfin_image::track_cover_url_with_album_fallback(
        &path,
        &track.album_id,
        "",
        None,
        800,
        90,
    )
    .unwrap_or_default()
}

/// The key a track's downloaded copy is filed under in `config.offline_tracks`
/// — the first path segment after the scheme, for both `ytmusic:<vid>:…` and
/// `soundcloud:<hex>`.
fn offline_key(track: &Track) -> Option<String> {
    let path = track.path.to_string_lossy();
    let (_scheme, rest) = path.split_once(':')?;
    let id = rest.split(':').next()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Resolve one track into an ExoPlayer MediaItem JSON object, or `None`.
/// `index` is the track's position in the mirror — it becomes the ExoPlayer
/// mediaId so a transition maps back to the EXACT queue slot (a track's PATH is
/// not unique: a playlist can hold the same video twice, and matching by path
/// picked the wrong slot → a huge bogus refill range that stalled the engine).
async fn resolve_item(
    track: &Track,
    index: usize,
    cookies: &Option<String>,
    offline: &HashMap<String, String>,
) -> Option<serde_json::Value> {
    let id = track_id(track);
    // A downloaded copy wins over streaming: no network, no PO token, no
    // decipher — so it keeps resolving while the app is backgrounded, where the
    // remote paths can't. (It is also what the desktop controller prefers.)
    let downloaded = offline_key(track)
        .and_then(|k| offline.get(&k).cloned())
        .filter(|p| std::path::Path::new(p).exists());
    let mut local_file: Option<String> = None;
    // Stable ExoPlayer cache key (URLs expire); only YT Music streams are cached.
    let mut cache_key = String::new();
    let url = if let Some(local) = downloaded {
        local_file = Some(local.clone());
        format!("file://{local}")
    } else if let Some(vid) = video_id(track) {
        let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(
            cookies.clone().unwrap_or_default(),
        );
        match yt.get_stream(&vid).await {
            Ok(info) => {
                // Not for the non-Premium decipher fallback: googlevideo 403s
                // deep ranges on it, and a cached head makes ExoPlayer reopen
                // upstream at the head's end (256 KiB in) — a deep range.
                if let (Some(itag), true) = (info.itag, info.deep_range_safe) {
                    cache_key = format!("yt:{vid}:{itag}");
                }
                info.url
            }
            Err(e) => {
                eprintln!("[exo] resolve failed for {vid}: {e}");
                return None;
            }
        }
    } else if id.starts_with("soundcloud:") {
        // Native SoundCloud resolve (no yt-dlp on Android) → a progressive mp3
        // or HLS URL ExoPlayer can play directly.
        match ::server::soundcloud::resolve_path(&id).await {
            Ok(info) => info.url,
            Err(e) => {
                eprintln!("[exo] soundcloud resolve failed: {e}");
                return None;
            }
        }
    } else if std::path::Path::new(&id).exists() {
        local_file = Some(id.clone());
        format!("file://{id}")
    } else {
        return None;
    };
    let gain = replay_gain_factor(track, index, local_file.as_deref());
    let mut item = serde_json::json!({
        "url": url,
        "mediaId": index.to_string(),
        "cacheKey": cache_key,
        "title": track.title,
        "artist": track.artist,
        "album": track.album,
        "artworkUrl": cover_url(track),
        "durationMs": (track.duration as i64).saturating_mul(1000),
    });
    if let Some(gain) = gain {
        item["gain"] = serde_json::json!(gain);
    }
    Some(item)
}

/// How a refill's first batch reaches ExoPlayer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flush {
    /// Append to the existing playlist (normal look-ahead top-up).
    Append,
    /// Drop everything after the current item first (shuffle re-order), then
    /// append. Sent even when nothing resolves, so stale upcoming items go away.
    Replace,
}

/// Fill the look-ahead window with tracks `[from..=to]`, handing them to
/// ExoPlayer in small batches as they resolve and advancing `resolved_upto`
/// as it goes.
///
/// The loop **stops at the first track that fails but still has retries left**,
/// leaving its slot unclaimed so the next pass picks it up again. The previous
/// behaviour advanced `resolved_upto` across the whole range *before* resolving,
/// so any track that failed — a throttled PO mint, a blip — was dropped from the
/// queue for good and the window shrank by one song per hiccup until playback
/// ran dry. A slot that has burned [`MAX_RESOLVE_ATTEMPTS`] is genuinely dead
/// (region-locked, removed) and is skipped permanently instead.
///
/// Slots are resolved [`RESOLVE_CONCURRENCY`] at a time (a "wave") and absorbed in
/// slot order — see [`absorb_wave`]. The engine loop is blocked for the whole
/// pass, so a wave is what bounds how long a car's Next key waits behind it.
/// ExoPlayer events cannot be drained between waves without re-entering the
/// event handlers from inside a refill, which this does not attempt;
/// [`apply_live_ui`] keeps the UI on the playing song meanwhile.
///
/// Bails out early if the queue was replaced underneath it (see [`QUEUE_GEN`]).
async fn refill_window(from: usize, to: usize, cookies: &Option<String>, flush: Flush) {
    let gen_at_start = QUEUE_GEN.load(Ordering::Acquire);
    let (len, offline) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        (m.tracks.len(), m.offline.clone())
    };
    let to = to.min(len.saturating_sub(1));

    let mut pending: Vec<serde_json::Value> = Vec::new();
    let mut replace_pending = flush == Flush::Replace;
    let mut i = from;
    let mut resolved_in_pass = 0usize;
    while i <= to && i < len {
        // This pass can take tens of seconds; keep the UI on the song that is
        // actually playing (a skip meanwhile used to leave it frozen on the old
        // title with the new song's position — the bar ran off the end).
        apply_live_ui();
        // Pace everything past the first wave — see [`RESOLVE_SPACING`]. The
        // pause is charged PER SLOT of the coming wave, not per wave: a wave
        // resolves its slots in parallel, so one spacing per wave would send
        // RESOLVE_CONCURRENCY times the requests per second of the one-at-a-time
        // pacing this replaced — the bot-check trigger the spacing exists to
        // avoid. Waves only cut latency; the request rate stays the same. The
        // generation check below then doubles as the post-sleep re-check, since
        // the queue can be replaced while this pass is waiting.
        let wave_len = to.min(i + RESOLVE_CONCURRENCY - 1) + 1 - i;
        let pause = exo_radio::wave_pause(resolved_in_pass, BURST_FREE, wave_len, RESOLVE_SPACING);
        if !pause.is_zero() {
            // A new tap must not wait out the pacing (up to 2 s per wave,
            // measured 2.0 s tap-to-command on device): wake on a queue change.
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                _ = queue_replaced(gen_at_start) => {}
                _ = error_queued() => {}
            }
        }
        if QUEUE_GEN.load(Ordering::Acquire) != gen_at_start {
            eprintln!("[exo] refill {from}..={to} abandoned — queue changed");
            return;
        }
        // The playing track failed: stop here so the engine loop handles the
        // error now (re-resolve / skip) instead of after the rest of the pass —
        // measured 15 s of a dead track at 0:00 behind a 20-slot window.
        if error_pending() {
            eprintln!("[exo] refill {from}..={to} cut short — playback error queued");
            break;
        }
        let wave_end = to.min(i + RESOLVE_CONCURRENCY - 1);
        let wave = wave_tracks(i, wave_end);
        if wave.is_empty() {
            break;
        }
        // Same for a wave in flight: drop it (its requests are cancelled) the
        // moment the queue is replaced, instead of finishing a dead window.
        let results = tokio::select! {
            r = resolve_wave(&wave, i, cookies, &offline) => r,
            _ = queue_replaced(gen_at_start) => {
                eprintln!("[exo] refill {from}..={to} abandoned mid-resolve — queue changed");
                return;
            }
            _ = error_queued() => {
                eprintln!("[exo] refill {from}..={to} cut short mid-resolve — playback error queued");
                break;
            }
        };
        // The resolves took seconds; the queue may have changed underneath them.
        // A generation bump means a newer pass owns the mirror now — touching
        // `resolved_upto`/`attempts` or flushing would undo its reset.
        if QUEUE_GEN.load(Ordering::Acquire) != gen_at_start {
            eprintln!("[exo] refill {from}..={to} abandoned after resolve — queue changed");
            return;
        }
        let (consumed, stop) = absorb_wave(i, &wave, results, &mut pending, &mut replace_pending);
        resolved_in_pass += consumed;
        i += consumed;
        if stop {
            break;
        }
    }
    if !pending.is_empty() || replace_pending {
        send_items(pending, &mut replace_pending);
    }
}

/// Resolves once [`QUEUE_GEN`] has moved past `generation` (checked every
/// 25 ms). Used to cut a refill's pacing pause or in-flight wave short so a new
/// play command is not stuck behind a window that no longer matters.
async fn queue_replaced(generation: u64) {
    while QUEUE_GEN.load(Ordering::Acquire) == generation {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// The engine loop drained an error with this batch of events and has not
/// handled it yet (it handles the batch's transition first).
static ERROR_IN_BATCH: AtomicBool = AtomicBool::new(false);

/// An ExoPlayer playback error is waiting for the engine: still queued, or
/// drained with the batch being handled.
fn error_pending() -> bool {
    ERROR_IN_BATCH.load(Ordering::Acquire) || systemint::exo_error_queued()
}

/// Resolves once ExoPlayer has reported a playback error that the engine has not
/// handled yet (checked every 25 ms), like [`queue_replaced`].
async fn error_queued() {
    while !error_pending() {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// The mirror's tracks `[first..=last]` (fewer if the queue shrank meanwhile).
fn wave_tracks(first: usize, last: usize) -> Vec<Track> {
    let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
    (first..=last)
        .map_while(|i| m.tracks.get(i).cloned())
        .collect()
}

/// Resolve one wave's tracks concurrently. The results come back in slot order,
/// whichever resolve finished first. `first` is the mirror index of `wave[0]`.
async fn resolve_wave(
    wave: &[Track],
    first: usize,
    cookies: &Option<String>,
    offline: &HashMap<String, String>,
) -> Vec<Option<serde_json::Value>> {
    futures_util::future::join_all(
        wave.iter()
            .enumerate()
            .map(|(k, track)| resolve_item(track, first + k, cookies, offline)),
    )
    .await
}

/// Fold a resolved wave into the mirror, slot by slot in queue order, handing
/// ExoPlayer a batch whenever [`FLUSH_EVERY`] items are ready. `first` is the
/// mirror index of `wave[0]`.
///
/// Returns how many slots were consumed and whether the pass must stop there:
/// * a slot whose song changed while the wave resolved ends the wave early and
///   is NOT consumed, so the next wave redoes it (an append-only queue edit
///   does not bump [`QUEUE_GEN`], yet may have put another song into the slot —
///   handing the old one to ExoPlayer under the slot's new index would play the
///   wrong song);
/// * a failed slot that still has retries left stops the pass and is NOT
///   consumed, leaving it unclaimed for the next pass. Later results of the
///   wave are discarded with it: `resolved_upto` is a contiguous high-water
///   mark, and the stream cache makes re-resolving them next pass cheap.
fn absorb_wave(
    first: usize,
    wave: &[Track],
    results: Vec<Option<serde_json::Value>>,
    pending: &mut Vec<serde_json::Value>,
    replace_pending: &mut bool,
) -> (usize, bool) {
    for (k, (track, resolved)) in wave.iter().zip(results).enumerate() {
        let i = first + k;
        let slot_changed = {
            let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
            m.tracks.get(i).map(|t| &t.path) != Some(&track.path)
        };
        if slot_changed {
            eprintln!("[exo] refill: slot {i} changed while resolving — redo");
            return (k, false);
        }
        match resolved {
            Some(item) => {
                pending.push(item);
                let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                m.attempts.remove(&i);
                m.resolved_upto = m.resolved_upto.max(i);
            }
            None if !systemint::ui_visible() => {
                // Backgrounded: the PO-token WebView / decipher solver are
                // suspended, so every resolve fails for reasons unrelated to
                // the track. Don't burn its attempts (3 strikes = the slot is
                // silently dropped from the queue); retry on a later pass.
                eprintln!("[exo] refill: slot {i} unresolved while backgrounded — retry later");
                return (k, true);
            }
            None => {
                let tries = {
                    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    let n = m.attempts.entry(i).or_insert(0);
                    *n += 1;
                    *n
                };
                if tries < MAX_RESOLVE_ATTEMPTS {
                    eprintln!("[exo] refill: slot {i} unresolved (try {tries}) — retry next pass");
                    return (k, true);
                }
                eprintln!("[exo] refill: slot {i} unresolvable after {tries} tries — skipping");
                let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                m.resolved_upto = m.resolved_upto.max(i);
            }
        }
        if pending.len() >= FLUSH_EVERY {
            send_items(std::mem::take(pending), replace_pending);
        }
    }
    (wave.len(), false)
}

/// Mirror what the still-queued ExoPlayer events say into the atomics the UI
/// driver reads, while this thread is busy and cannot handle them yet (see
/// `systemint::peek_exo_ui`). Only UI-facing state is touched — the events stay
/// queued and are handled in full afterwards, which re-applies the same values.
fn apply_live_ui() {
    let (media, state) = systemint::peek_exo_ui();
    if let Some(mid) = media {
        let len = mirror()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tracks
            .len();
        if let Some(q) = mid.parse::<usize>().ok().filter(|&q| q < len)
            && q != CUR_INDEX.load(Ordering::Acquire)
        {
            set_current_index(q);
            // The previous song's duration/position must not leak onto this one.
            DURATION_MS.store(0, Ordering::Release);
            set_position_ms(0);
        }
    }
    if let Some((playing, position_ms, duration_ms)) = state {
        set_playing(playing);
        if position_ms >= 0 {
            set_position_ms(position_ms);
        }
        if duration_ms > 0 {
            DURATION_MS.store(duration_ms, Ordering::Release);
        }
    }
}

/// Hand one batch to ExoPlayer. The first batch of a [`Flush::Replace`] refill
/// trims the stale tail; every batch after it appends.
fn send_items(items: Vec<serde_json::Value>, replace_pending: &mut bool) {
    let json = serde_json::Value::Array(items).to_string();
    if *replace_pending {
        *replace_pending = false;
        REPLACE_PENDING.store(false, Ordering::Release);
        systemint::exo_replace_upcoming(&json);
    } else {
        systemint::exo_set_upcoming(&json);
    }
}

async fn handle_cmd(cmd: Cmd) {
    let position_ms = match cmd {
        Cmd::Prewarm { cookies } => {
            // Spawned, not awaited: a tap during a slow warm-up must not queue
            // behind it. The task runs whenever the loop yields (its select!).
            tokio::spawn(server::ytmusic::player::prewarm_resolver(cookies));
            return;
        }
        Cmd::PlayFrom { position_ms } => {
            // A new queue / restart: nothing heard so far belongs to it.
            reset_listen();
            position_ms
        }
        Cmd::Reresolve { position_ms } => position_ms,
        Cmd::ReorderUpcoming { generation } => {
            if !stale(generation) {
                handle_reorder_upcoming().await;
            }
            return;
        }
        Cmd::Refill { generation } => {
            if !stale(generation) {
                handle_top_up().await;
            }
            return;
        }
        Cmd::TrimRefill {
            from,
            generation,
            old,
        } => {
            if !stale(generation) {
                handle_trim_refill(from, &old).await;
            }
            return;
        }
    };
    let (start, cookies, offline) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        (m.index, m.cookies.clone(), m.offline.clone())
    };
    // Resolve just the FIRST playable track and start it IMMEDIATELY. Resolving
    // the whole look-ahead window up front meant 6 sequential multi-second YT
    // resolves (~6-40s) before ANY audio — the old song kept playing and the
    // timer didn't reset. Play track 1 after a single resolve, then fill the
    // window in the background.
    let len = mirror()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tracks
        .len();
    let mut first_item = None;
    let mut i = start;
    // Bounded scan: a run this long of unresolvable tracks is a *systemic*
    // failure (backgrounded minter, dead network), not a patch of bad videos.
    // Walking the rest of a 300-track playlist at seconds per failed resolve
    // would wedge the engine for many minutes; the stall retry below recovers
    // instead.
    let scan_end = len.min(start + MAX_FAST_START_SCAN);
    while i < scan_end {
        let track = {
            let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
            m.tracks.get(i).cloned()
        };
        let Some(track) = track else { break };
        if let Some(j) = resolve_item(&track, i, &cookies, &offline).await {
            first_item = Some((j, i));
            break;
        }
        i += 1;
    }
    let Some((item, first)) = first_item else {
        // Nothing resolved. On Android this is usually *temporary*: while the
        // Activity is stopped both the PO-token minter WebView and the decipher
        // solver are suspended, so every remote resolve fails until the app is
        // foregrounded again. Schedule a retry rather than declaring the queue
        // over — that is what makes playback pick itself back up (previously it
        // stayed dead until the user opened the app and pressed play).
        let attempt = arm_stall_retry();
        set_playing(false);
        if attempt > MAX_STALL_RETRIES {
            eprintln!("[exo] nothing resolvable from {start} after {attempt} retries; ending");
            clear_stall_retry();
            ENDED_DIRTY.store(true, Ordering::Release);
        } else {
            eprintln!(
                "[exo] nothing resolvable from {start}; retry {attempt} in {STALL_RETRY_SECS}s"
            );
        }
        return;
    };
    clear_stall_retry();
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        m.index = first;
        m.resolved_upto = first;
    }
    eprintln!("[exo] fast-start from {first}");
    systemint::exo_play(
        &serde_json::Value::Array(vec![item]).to_string(),
        0,
        position_ms.max(0),
    );
    set_current_index(first);
    set_playing(true);
    // Now fill the look-ahead window behind the playing track. This is the deep
    // pre-resolve that carries a backgrounded session, so it runs to the full
    // WINDOW_AHEAD; it flushes in batches, so ExoPlayer gets its next tracks
    // within seconds rather than at the end of the whole fill.
    eprintln!(
        "[exo] filling window {}..={}",
        first + 1,
        first + WINDOW_AHEAD
    );
    refill_window(first + 1, first + WINDOW_AHEAD, &cookies, Flush::Append).await;
}

/// Shuffle toggled while playing: leave the current ExoPlayer item alone and
/// replace ONLY the upcoming items with the new play order — no re-buffer.
async fn handle_reorder_upcoming() {
    let (from, cookies) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        (m.index + 1, m.cookies.clone())
    };
    eprintln!("[exo] reorder upcoming from {from}");
    refill_window(from, from + WINDOW_AHEAD, &cookies, Flush::Replace).await;
}

/// Queue grew past what ExoPlayer holds: resolve the missing window tail.
async fn handle_top_up() {
    let (from, to, cookies) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        let to = (m.index + WINDOW_AHEAD).min(m.tracks.len().saturating_sub(1));
        (
            (m.resolved_upto + 1).max(m.index + 1),
            to,
            m.cookies.clone(),
        )
    };
    if to >= from {
        eprintln!("[exo] queue edit: top up [{from}..={to}]");
        refill_window(from, to, &cookies, Flush::Append).await;
    }
}

/// Upcoming items from `from` on changed: cut them out of ExoPlayer (the
/// items before `from` stay buffered) and resolve the new ones. If a resolve
/// fails, the window just ends earlier and the next transition refills it —
/// nothing that was already correct is thrown away.
async fn handle_trim_refill(from: usize, old: &[std::path::PathBuf]) {
    // The command was planned earlier; ExoPlayer may have advanced since. If it
    // now plays an item at or past `from`, that item's mediaId is in the OLD
    // numbering and trimming after it would keep a song the edit moved and
    // then refill backwards. Restart at that song's place in the new queue.
    let (live, live_state) = systemint::peek_exo_ui();
    if let Some(q) = live
        .and_then(|id| id.parse::<usize>().ok())
        .filter(|&q| q >= from)
    {
        let (tracks, index, same_song, cookies, offline) = {
            let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
            let new: Vec<&std::path::Path> = m.tracks.iter().map(|t| t.path.as_path()).collect();
            let found = old
                .get(q)
                .and_then(|p| crate::exo_sync::find_near(&new, &p.as_path(), q));
            let index = found.unwrap_or(from).min(m.tracks.len().saturating_sub(1));
            (
                m.tracks.clone(),
                index,
                found.is_some(),
                m.cookies.clone(),
                m.offline.clone(),
            )
        };
        let position_ms = if same_song {
            live_state.map(|s| s.1).filter(|&p| p > 0).unwrap_or(1)
        } else {
            0
        };
        eprintln!("[exo] queue edit: player already at {q} >= {from} — restart at {index}");
        play(tracks, index, cookies, offline, position_ms);
        return;
    }
    systemint::exo_trim_upcoming_from(from as i32);
    let (to, cookies) = {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        // An abandoned pass may have pushed this up again after the plan reset it.
        m.resolved_upto = from - 1;
        let to = (m.index + WINDOW_AHEAD).min(m.tracks.len().saturating_sub(1));
        (to, m.cookies.clone())
    };
    eprintln!("[exo] queue edit: trim from {from}, refill [{from}..={to}]");
    if to >= from {
        refill_window(from, to, &cookies, Flush::Append).await;
    }
}

/// Everything a continuation fetch is seeded from, snapshotted from the mirror
/// so the fetch can run without holding it.
struct RadioSeed {
    /// The finished queue itself, not just its ids: the artist-graph half of the
    /// blend works from artist names. Seed selection lives in
    /// `server::recommend`, so both engines spread their seeds the same way
    /// instead of each having its own index arithmetic.
    finished: Vec<Track>,
    /// Everything that played, keyed for every source (videoId for YouTube, the
    /// whole path for SoundCloud / local) rather than only YouTube ids —
    /// otherwise a SoundCloud queue seeds nothing and stops dead at the end,
    /// which is the "no autoradio after SoundCloud" bug.
    exclude: std::collections::HashSet<String>,
    cookies: String,
    /// [`radio_seed_key`] of `finished`.
    key: String,
}

/// Snapshot `m` as a seed, or `None` for an empty queue.
fn seed_from(m: &Mirror) -> Option<RadioSeed> {
    if m.tracks.is_empty() {
        return None;
    }
    let exclude = m
        .tracks
        .iter()
        .map(|t| ::server::recommend::track_key(&t.path))
        .collect();
    Some(RadioSeed {
        finished: m.tracks.clone(),
        exclude,
        cookies: m.cookies.clone().unwrap_or_default(),
        key: radio_seed_key(&m.tracks),
    })
}

/// The fetch half of the continuation: the radio for `seed`, taken from a
/// prefetch made for this exact tail if there is one, else fetched now. Empty
/// when nothing could be produced.
///
/// Same blend as the desktop engine either way: YouTube's radio woven with the
/// ListenBrainz artist graph, both fetched concurrently, the graph on a deadline
/// so a slow lookup never delays the music.
async fn fetch_continuation(seed: &RadioSeed) -> Vec<Track> {
    match take_prefetched_radio(&seed.key) {
        Some(radio) => radio,
        None => {
            ::server::recommend::blended_continuation(&seed.finished, &seed.cookies, &seed.exclude)
                .await
        }
    }
}

/// The apply half for the end of the queue: `radio` becomes the whole queue and
/// starts from its first track. The driver adopts it via
/// `take_ui_update().new_queue` (`Replace`).
fn apply_radio_replace(radio: Vec<Track>) {
    // The prefetch (if any) belonged to the queue that just ended.
    *prefetched_radio().lock().unwrap_or_else(|e| e.into_inner()) = None;
    push_ui_queue_update(QueueUpdate::Replace(radio.clone()));
    QUEUE_GEN.fetch_add(1, Ordering::AcqRel);
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        m.tracks = radio;
        m.index = 0;
        m.resolved_upto = 0;
        m.attempts.clear();
    }
    DURATION_MS.store(0, Ordering::Release);
    send_cmd(Cmd::PlayFrom { position_ms: 0 });
}

/// The apply half for the ahead-of-time continuation: append `radio` behind the
/// last track, which keeps playing, and have the window topped up so ExoPlayer
/// gets the new items like any other refill. `fetched_for` is the tail key the
/// radio was fetched for.
///
/// Returns false (and applies nothing) if the queue moved on since: a queue edit
/// changes the tail, and the edit wins. The check and the append happen under
/// the mirror lock, which is also what [`sync_queue`] edits under, so no edit
/// can land between them. An append hands ExoPlayer nothing it already holds, so
/// it needs no [`QUEUE_GEN`] bump — an in-flight refill carries on and the
/// `Refill` below picks the new slots up.
fn apply_radio_append(radio: Vec<Track>, fetched_for: &str) -> bool {
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        let now_key = radio_seed_key(&m.tracks);
        let enabled = AUTORADIO_ON.load(Ordering::Acquire);
        if !exo_radio::append_applicable(enabled, fetched_for, &now_key, m.index, m.tracks.len()) {
            eprintln!("[exo] radio ahead: queue changed during the fetch — dropped");
            return false;
        }
        m.tracks.extend(radio.iter().cloned());
    }
    eprintln!("[exo] radio ahead: appended {} tracks", radio.len());
    push_ui_queue_update(QueueUpdate::Append(radio));
    let generation = QUEUE_GEN.load(Ordering::Acquire);
    send_cmd(Cmd::Refill { generation });
    true
}

/// End-of-queue continuation: seed a radio from the WHOLE finished playlist, on
/// the engine thread (so it works while backgrounded — the Dioxus driver's
/// autoradio doesn't). This is the FALLBACK for a continuation that was not
/// appended ahead of time (see [`radio_ahead_tick`]): it uses a finished
/// prefetch if one is waiting, else fetches cold. Returns true if a radio
/// actually started.
async fn seed_autoradio() -> bool {
    let seed = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        seed_from(&m)
    };
    let Some(seed) = seed else {
        return false;
    };
    // The ahead-of-time fetch may still be running (the song ended before it
    // finished): wait for its result instead of starting a second cold fetch,
    // which would double the requests and leave the helper's entry behind.
    let mut waited_ms = 0;
    while exo_radio::keep_waiting_for_prefetch(
        RADIO_PREFETCH_INFLIGHT.load(Ordering::Acquire),
        waited_ms,
    ) {
        tokio::time::sleep(std::time::Duration::from_millis(
            exo_radio::PREFETCH_WAIT_POLL_MS,
        ))
        .await;
        waited_ms += exo_radio::PREFETCH_WAIT_POLL_MS;
    }
    let radio = fetch_continuation(&seed).await;
    if radio.is_empty() {
        return false;
    }
    apply_radio_replace(radio);
    true
}

// --- Ahead-of-time autoradio ----------------------------------------------------
// The end-of-queue continuation used to be fetched only once the last track had
// ALREADY ended — ~3s of silence, and while that last track played ExoPlayer had
// no next item, so a car's / notification's Next did nothing. The desktop engine
// fetches it ahead of time, but from the Dioxus driver, which Android suspends in
// the background. So the engine does it itself: as soon as the playing item is
// the last one (a transition into it, or a queue edit that leaves it last) the
// continuation is fetched on a helper thread and APPENDED behind it.

/// A fetch is in flight (its own thread + runtime); don't start a second.
static RADIO_PREFETCH_INFLIGHT: AtomicBool = AtomicBool::new(false);

/// A continuation prepared for a specific queue tail, waiting to be appended
/// (or, failing that, adopted by `seed_autoradio`).
fn prefetched_radio() -> &'static Mutex<Option<(String, Vec<Track>)>> {
    static P: OnceLock<Mutex<Option<(String, Vec<Track>)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(None))
}

/// The queue tail a fetch was last started for, so it fires exactly once per
/// last-track however often the engine loop ticks.
fn radio_prefetch_attempted() -> &'static Mutex<Option<String>> {
    static K: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    K.get_or_init(|| Mutex::new(None))
}

/// Signature of a queue's tail (length + last path). Changes whenever the queue
/// is replaced or grows, which invalidates a stale fetch.
fn radio_seed_key(tracks: &[Track]) -> String {
    let last = tracks
        .last()
        .map(|t| t.path.to_string_lossy().into_owned())
        .unwrap_or_default();
    exo_radio::seed_key(tracks.len(), &last)
}

/// Take a prefetched continuation only if it was prepared for this exact tail.
fn take_prefetched_radio(key: &str) -> Option<Vec<Track>> {
    let mut slot = prefetched_radio().lock().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some((k, _)) if k == key => slot.take().map(|(_, r)| r),
        _ => None,
    }
}

/// Run once per engine-loop pass: start the continuation fetch if the playing
/// item has just become the last one, and append a finished one. Both checks are
/// a lock and a comparison, so this costs nothing on the passes where there is
/// nothing to do.
fn radio_ahead_tick() {
    if let Some(seed) = claim_radio_fetch() {
        spawn_radio_fetch(seed);
    }
    append_ready_radio();
}

/// If a fetch is due, mark the tail as attempted and return its seed.
fn claim_radio_fetch() -> Option<RadioSeed> {
    let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
    let key = radio_seed_key(&m.tracks);
    let mut attempted = radio_prefetch_attempted()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let due = exo_radio::fetch_due(&exo_radio::FetchState {
        enabled: AUTORADIO_ON.load(Ordering::Acquire),
        session_active: session_active(),
        index: m.index,
        len: m.tracks.len(),
        key: &key,
        attempted: attempted.as_deref(),
        inflight: RADIO_PREFETCH_INFLIGHT.load(Ordering::Acquire),
        stall_pending: stall_pending(),
    });
    if !due {
        return None;
    }
    let seed = seed_from(&m)?;
    *attempted = Some(key);
    Some(seed)
}

/// Fetch `seed`'s continuation on a helper thread with its own runtime, so the
/// single-threaded engine loop keeps handling ExoPlayer's events meanwhile, and
/// leave it in [`prefetched_radio`].
fn spawn_radio_fetch(seed: RadioSeed) {
    RADIO_PREFETCH_INFLIGHT.store(true, Ordering::Release);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let Ok(rt) = rt else {
            RADIO_PREFETCH_INFLIGHT.store(false, Ordering::Release);
            return;
        };
        rt.block_on(async move {
            let radio = ::server::recommend::blended_continuation(
                &seed.finished,
                &seed.cookies,
                &seed.exclude,
            )
            .await;
            // Publish the result before anything slow: the append (and a waiting
            // end-of-queue seed) must not sit behind the stream warm-up, which
            // can take tens of seconds on a bad connection.
            let warm_vid = if radio.is_empty() {
                eprintln!("[exo] radio ahead: nothing fetched — the end-of-queue seed retries");
                None
            } else {
                let vid = radio.first().and_then(video_id);
                *prefetched_radio().lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((seed.key.clone(), radio));
                vid
            };
            RADIO_PREFETCH_INFLIGHT.store(false, Ordering::Release);
            // The engine appends it (or, if the tail changed meanwhile, fetches anew).
            ENGINE_WAKE.notify_one();
            // Warm the first track's stream so it doesn't then pay a cold
            // resolve (YouTube only).
            if let Some(vid) = warm_vid {
                let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(seed.cookies.clone());
                let _ = yt.get_stream(&vid).await;
            }
        });
    });
}

/// Append a finished fetch to the queue if it is still for the current tail and
/// the playing item is still the last. Left in place otherwise: the playing item
/// may come back to the last slot, and `seed_autoradio` can still use it.
fn append_ready_radio() {
    if !AUTORADIO_ON.load(Ordering::Acquire) || !session_active() {
        return;
    }
    // During a stall ExoPlayer is empty and the retry will `PlayFrom` the top:
    // the continuation would be fed to the player only to be thrown away. It
    // stays prefetched and is appended once playback is back on the last item.
    if stall_pending() {
        return;
    }
    let (key, on_last) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        (
            radio_seed_key(&m.tracks),
            exo_radio::is_last(m.index, m.tracks.len()),
        )
    };
    if !on_last {
        return;
    }
    if let Some(radio) = take_prefetched_radio(&key) {
        apply_radio_append(radio, &key);
    }
}

fn reset_listen() {
    LISTEN.lock().unwrap_or_else(|e| e.into_inner()).reset();
}

/// Log the track that just finished as a play, but only if it ended naturally
/// (`natural`: auto-advance / queue end — never a manual skip or seek) and was
/// actually heard for at least half its length (or 30s when the length is
/// unknown). Heard time is accumulated from position ticks, so seeking to the
/// end does not count. Runs on the engine thread, so it also counts plays that
/// finish while the app is backgrounded. Always resets the listen counter, which
/// also stops a Transition followed by Ended from counting twice.
fn record_finished_play(natural: bool, count_skip: bool) {
    let dur_ms = DURATION_MS.load(Ordering::Acquire);
    let (heard, listened_ms) = {
        let mut l = LISTEN.lock().unwrap_or_else(|e| e.into_inner());
        let out = (l.heard_enough(dur_ms), l.listened_ms());
        l.reset();
        out
    };
    if !natural {
        if count_skip {
            record_left_track(listened_ms, dur_ms);
        }
        return;
    }
    if !heard {
        return;
    }
    let track = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        m.tracks.get(m.index).cloned()
    };
    if let Some(t) = track {
        let dur = if dur_ms > 0 {
            (dur_ms / 1000) as u64
        } else {
            t.duration
        };
        config::plays::record(&config::plays::event_now(
            &t.path.to_string_lossy(),
            &t.title,
            &t.artist,
            &t.album,
            dur,
        ));
    }
}

/// The user left the current track (skip, seek to another item, queue change)
/// after `listened_ms`. Logged as a skip when it was an early exit; a track
/// that never produced audio (`listened_ms == 0`) is a load failure, not a skip.
/// Called before the mirror index moves on, so the mirror still names the track
/// that was left.
fn record_left_track(listened_ms: i64, dur_ms: i64) {
    if listened_ms <= 0 {
        return;
    }
    let track = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        m.tracks.get(m.index).cloned()
    };
    let Some(t) = track else { return };
    let dur = if dur_ms > 0 {
        (dur_ms / 1000) as u64
    } else {
        t.duration
    };
    // u64::MAX is the endless-radio sentinel: nothing to skip.
    if dur == u64::MAX {
        return;
    }
    let heard = (listened_ms / 1000) as u64;
    if config::plays::is_skip(heard, dur) {
        config::plays::record_skip(&config::plays::skip_now(
            &t.path.to_string_lossy(),
            heard,
            dur,
        ));
    }
}

/// The end-of-track sleep timer fired: stop ExoPlayer pausing at item ends and
/// make sure we are paused. Returns whether it was armed.
fn fire_sleep_eot() -> bool {
    if SLEEP_EOT.swap(false, Ordering::AcqRel) {
        systemint::exo_set_pause_at_end(false);
        pause();
        true
    } else {
        false
    }
}

async fn handle_event(ev: ExoEvent) {
    match ev {
        ExoEvent::Transition {
            media_id, reason, ..
        } => {
            let natural = transition_is_natural(reason);
            // Only a seek to ANOTHER item (user next/prev/queue click) is a skip.
            // PLAYLIST_CHANGED (queue replaced/refreshed) and a re-resolve that
            // lands on the same mirror index are not.
            let count_skip = reason == TRANSITION_REASON_SEEK && {
                let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                media_id.parse::<usize>().ok() != Some(m.index)
            };
            record_finished_play(natural, count_skip);
            // ExoPlayer already paused itself at the item end (pause-at-end);
            // a manual skip / queue change leaves the timer armed.
            if natural {
                fire_sleep_eot();
            }
            // New track → the previous track's duration must not leak onto it
            // (ExoPlayer reports the fresh one within ~a tick once loaded).
            DURATION_MS.store(0, Ordering::Release);
            let (qidx, refill_from, refill_to, cookies) = {
                let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                // mediaId IS the mirror index (unique, unlike a duplicate path).
                let qidx = media_id
                    .parse::<usize>()
                    .ok()
                    .filter(|&q| q < m.tracks.len());
                if let Some(q) = qidx {
                    m.index = q;
                }
                let target = (m.index + WINDOW_AHEAD).min(m.tracks.len().saturating_sub(1));
                // Refill only the window AHEAD of the current track. Never
                // resolve a big gap behind (a stale index once made this resolve
                // 47 tracks in a row and froze the engine for ~40s → the "random
                // pauses"). `resolved_upto` is advanced by the refill itself,
                // per track that actually resolved.
                let from = (m.resolved_upto + 1).max(m.index + 1);
                (qidx, from, target, m.cookies.clone())
            };
            if let Some(q) = qidx {
                set_current_index(q);
            }
            // Clear the failure run only when we actually landed somewhere ELSE.
            //
            // The intent — a track that hiccuped once and then played fine
            // shouldn't be skipped later — is right, but "a transition happened"
            // does not mean "it played fine". A re-resolve produces a transition
            // of its own, back into the very item that just failed, and clearing
            // here reset the counter between every failure: the retry-once guard
            // never reached two, so a track whose URL 403s immediately looped
            // forever at roughly one attempt every five seconds, showing the user
            // nothing but a player that refuses to start.
            //
            // Landing on a different item is the honest signal that the previous
            // run is over.
            {
                let mut t = err_tracker().lock().unwrap_or_else(|e| e.into_inner());
                let landed_on = qidx.map(|q| q.to_string()).unwrap_or_default();
                if t.0 != landed_on {
                    *t = (String::new(), 0);
                }
            }
            eprintln!("[exo] transition -> qidx {qidx:?}, refill [{refill_from}..={refill_to}]");
            if refill_to >= refill_from {
                refill_window(refill_from, refill_to, &cookies, Flush::Append).await;
            }
        }
        ExoEvent::State {
            playing,
            position_ms,
            duration_ms,
        } => {
            set_playing(playing);
            if position_ms >= 0 {
                set_position_ms(position_ms);
                LISTEN.lock().unwrap_or_else(|e| e.into_inner()).on_tick(
                    playing,
                    position_ms,
                    Instant::now(),
                );
            }
            if duration_ms > 0 {
                DURATION_MS.store(duration_ms, Ordering::Release);
            }
        }
        ExoEvent::Ended => {
            record_finished_play(true, false);
            // End-of-track sleep timer: stop here, don't recover/advance or seed
            // autoradio.
            if fire_sleep_eot() {
                eprintln!("[exo] ended — sleep timer paused playback");
                return;
            }
            // ExoPlayer ran out of items. If the mirror still has tracks ahead,
            // the look-ahead window under-filled (a resolve failed / a refill
            // lagged) — recover by resolving+playing from the next track instead
            // of dead-stopping mid-playlist. Only a TRUE end (index at the last
            // track) flags autoradio for the driver.
            let (idx, len) = {
                let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                (m.index, m.tracks.len())
            };
            // Say what the decision was made on. Without these two numbers an
            // `Ended` is unattributable: the queue collapsing into autoradio and
            // restarting at 0 looked from the outside like the display being
            // stuck on one song.
            eprintln!("[exo] ended at idx {idx} of {len}");

            // Is ExoPlayer out of items because the QUEUE ended, or because the
            // look-ahead window hasn't been handed over yet?
            //
            // A fast-start gives ExoPlayer the current track alone and appends
            // the rest as each one resolves. Reaching the end of that one-item
            // queue is not the end of the playlist — but it produces a real
            // `Ended`, and reading it as "last track" seeds autoradio and
            // restarts at 0, which fast-starts again, forever.
            //
            // `resolved_upto` answers this exactly, with no clock involved: it
            // is the highest index already given to ExoPlayer. If the mirror
            // holds tracks past it, the window is simply still filling.
            //
            // (The first attempt at this used a five-second grace window after
            // the last fast-start. The store that recorded that timestamp never
            // made it into the file, so the sentinel stayed at i64::MIN and
            // `now_ms() - i64::MIN` overflowed to a negative number — the guard
            // then swallowed EVERY end-of-song and playback simply stopped.
            // A condition that reads real state cannot fail that way.)
            let window_incomplete = {
                let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                m.resolved_upto + 1 < m.tracks.len()
            };
            if window_incomplete {
                eprintln!("[exo] ended while the window was still filling — recovering");
                // The song that just ended is done: continue with the next
                // one, not a replay of it (the `has_more` branch below does
                // the same).
                if idx + 1 < len {
                    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    m.index += 1;
                }
                send_cmd(Cmd::PlayFrom { position_ms: 0 });
                return;
            }

            let has_more = idx + 1 < len;
            if has_more {
                {
                    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    m.index += 1;
                }
                eprintln!("[exo] ended early with tracks remaining — recovering");
                send_cmd(Cmd::PlayFrom { position_ms: 0 });
            } else if AUTORADIO_ON.load(Ordering::Acquire) && seed_autoradio().await {
                // Seeded a radio continuation ON THIS THREAD — works even while
                // the app is backgrounded (the Dioxus driver, which runs the
                // desktop autoradio, is suspended then). The driver adopts the
                // new queue into the UI via take_ui_update().new_queue.
                eprintln!("[exo] queue ended — autoradio continuation started");
            } else {
                ENDED_DIRTY.store(true, Ordering::Release);
                set_playing(false);
                eprintln!("[exo] queue truly ended");
            }
        }
        ExoEvent::Error { media_id, code } => {
            // Retry the SAME track once (a transient 403 / stale URL re-resolves
            // fine); if it errors again the track is genuinely broken (region-
            // locked / removed) → SKIP it. Without this a single dead video
            // looped forever (re-resolve → error → re-resolve …), which is the
            // real "playback stops after a few songs" — it got stuck on a bad
            // track. The counter keys on media_id, so a different failing track
            // starts fresh.
            let tries = {
                let mut t = err_tracker().lock().unwrap_or_else(|e| e.into_inner());
                if t.0 == media_id {
                    t.1 += 1;
                } else {
                    t.0 = media_id.clone();
                    t.1 = 1;
                }
                t.1
            };
            if tries <= 1 {
                eprintln!("[exo] error {code} on {media_id} — reresolve (try {tries})");
                // Drop the cached URL first. A playback error means THAT url is
                // dead (403 on a deep range, expired signature); without this the
                // 2h stream cache handed the retry the identical broken URL, so
                // the "retry once" never actually retried anything and the track
                // was skipped on the second error.
                {
                    let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(vid) = media_id
                        .parse::<usize>()
                        .ok()
                        .and_then(|q| m.tracks.get(q))
                        .and_then(video_id)
                    {
                        ::server::ytmusic::invalidate_stream(&vid);
                    }
                }
                let pos = POSITION_MS.load(Ordering::Acquire);
                send_cmd(Cmd::Reresolve { position_ms: pos });
            } else {
                let (skip_from, has_more) = {
                    let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    // mediaId is the mirror index.
                    let idx = media_id
                        .parse::<usize>()
                        .ok()
                        .filter(|&q| q < m.tracks.len())
                        .unwrap_or(m.index);
                    (idx + 1, idx + 1 < m.tracks.len())
                };
                if has_more {
                    eprintln!("[exo] error {code} on {media_id} — skipping to {skip_from}");
                    {
                        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                        m.index = skip_from;
                    }
                    send_cmd(Cmd::PlayFrom { position_ms: 0 });
                } else {
                    eprintln!("[exo] error {code} on {media_id} — last track, ending");
                    ENDED_DIRTY.store(true, Ordering::Release);
                    set_playing(false);
                }
            }
        }
    }
}

// --- Public API (called on the Dioxus thread from the controller / driver) ---

/// Start (or restart) playback of `tracks` from `start_index`. `offline` is the
/// config's `offline_tracks` snapshot so the engine can prefer downloaded files.
pub fn play(
    tracks: Vec<Track>,
    start_index: usize,
    cookies: Option<String>,
    offline: HashMap<String, String>,
    position_ms: i64,
) {
    QUEUE_GEN.fetch_add(1, Ordering::AcqRel);
    CROSSFADE_SENT_MS.store(-1, Ordering::Release);
    clear_stall_retry();
    forget_radio_for_old_queue();
    NEEDS_RELOAD.store(false, Ordering::Release);
    let had_session = SESSION_ACTIVE.swap(true, Ordering::AcqRel);
    REPLACE_PENDING.store(false, Ordering::Release);
    // Events still queued describe the OLD playlist: their mediaIds would be
    // read against the new mirror (by the engine and by `apply_live_ui`) and
    // flash or select the wrong song. The new playlist reports itself afresh.
    let _ = systemint::take_exo_events();
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        let cap = tracks.len().saturating_sub(1);
        m.tracks = tracks;
        m.index = start_index.min(cap);
        m.resolved_upto = m.index;
        m.cookies = cookies;
        m.offline = offline;
        m.attempts.clear();
    }
    DURATION_MS.store(0, Ordering::Release);
    // Stop the OLD track instantly so it doesn't keep playing (and the timer
    // resets) while the new one resolves (~seconds). cmdPlay repopulates it.
    if position_ms <= 0 || had_session {
        set_position_ms(0);
        systemint::exo_clear();
    }
    if position_ms > 0 {
        // Starting at a saved position (restored queue, jam join): show it, not
        // 0:00, while the stream resolves.
        set_position_ms(position_ms);
    }
    send_cmd(Cmd::PlayFrom { position_ms });
}

/// Start the engine thread now and warm the YouTube resolver on it, so the
/// first tap after launch finds visitor_data, a live youtubei connection and
/// the account's tier already in place. Idempotent enough to call on every
/// launch; never runs the decipher solver.
pub fn prewarm(cookies: Option<String>) {
    // The caller is a config effect that re-runs on every config write.
    // Only a call that carries cookies uses up the once-flag: the first run
    // can happen before the account is known.
    static DONE: AtomicBool = AtomicBool::new(false);
    if cookies.is_some() && !DONE.swap(true, Ordering::AcqRel) {
        send_cmd(Cmd::Prewarm { cookies });
    }
}

/// Shuffle toggled during playback: swap the mirror to the new play order but
/// keep the CURRENT track playing and only rebuild the upcoming ExoPlayer items
/// (no re-buffer / no gap). `current_idx` is the current track's play-order
/// index in `tracks` (so `tracks[current_idx]` is the now-playing song).
pub fn reorder_upcoming(
    tracks: Vec<Track>,
    current_idx: usize,
    cookies: Option<String>,
    offline: HashMap<String, String>,
) {
    let generation = QUEUE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    forget_radio_for_old_queue();
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        let cap = tracks.len().saturating_sub(1);
        m.tracks = tracks;
        m.index = current_idx.min(cap);
        m.resolved_upto = m.index;
        m.cookies = cookies;
        m.offline = offline;
        m.attempts.clear();
    }
    REPLACE_PENDING.store(true, Ordering::Release);
    send_cmd(Cmd::ReorderUpcoming { generation });
}

/// The UI edited the queue (add, play next, song-radio blend, queue-view
/// drag/insert/remove): bring the engine's copy and ExoPlayer in line with the
/// smallest change [`crate::exo_sync::plan_sync`] allows. The engine's own
/// index is authoritative — the UI's `ui_index` trails ExoPlayer by up to a
/// poll and only seeds the search for the playing song in `tracks`.
pub fn sync_queue(
    tracks: Vec<Track>,
    ui_index: usize,
    cookies: Option<String>,
    offline: HashMap<String, String>,
) {
    use crate::exo_sync::{SyncPlan, plan_sync};
    if tracks.is_empty() || !session_active() {
        return;
    }
    discard_pending_ui_append();
    let restart = {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        // Where ExoPlayer really is: a transition still queued behind a busy
        // engine is newer than `m.index`. Trusting the stale index would trim
        // after the playing item and queue it again behind itself.
        // Only for planning: `m.index` itself moves when that transition is
        // handled (which also credits the finished song's play to the right
        // track).
        let (live, live_state) = systemint::peek_exo_ui();
        let live = live
            .and_then(|id| id.parse::<usize>().ok())
            .filter(|&q| q < m.tracks.len());
        let playing = live.unwrap_or(m.index);
        // Nothing playable right now (a stall: ExoPlayer was emptied and a
        // retry is armed). Feeding upcoming items to an empty player would
        // start the wrong song; the retry's PlayFrom uses the adopted queue.
        if stall_retry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            m.tracks = tracks;
            m.cookies = cookies;
            m.offline = offline;
            m.attempts.clear();
            eprintln!("[exo] queue edit during a stall — adopted, no player change");
            return;
        }
        let old_paths: Vec<std::path::PathBuf> = m.tracks.iter().map(|t| t.path.clone()).collect();
        let mut plan = {
            let new: Vec<&std::path::Path> = tracks.iter().map(|t| t.path.as_path()).collect();
            let old: Vec<&std::path::Path> = old_paths.iter().map(|p| p.as_path()).collect();
            plan_sync(&old, playing, m.resolved_upto.max(playing), &new, ui_index)
        };
        // ExoPlayer may still hold a shuffle reorder's OLD-order upcoming items
        // under indices the plan considers unchanged: cut everything after the
        // current item instead.
        if REPLACE_PENDING.load(Ordering::Acquire)
            && let SyncPlan::Adopt { index } | SyncPlan::TrimFrom { index, .. } = plan
        {
            plan = SyncPlan::TrimFrom {
                index,
                from: index + 1,
            };
        }
        eprintln!("[exo] queue edit -> {plan:?}");
        match plan {
            SyncPlan::Adopt { .. } => {
                // Same playlist as far as ExoPlayer is concerned (indices up to
                // the playing song are unchanged, so `m.index` stays valid): no
                // gen bump, so an in-flight window fill keeps going (it re-checks
                // its slot after each resolve). Failure counts belong to the
                // songs, so drop those of slots the edit filled differently.
                let changed: Vec<usize> = m
                    .attempts
                    .keys()
                    .copied()
                    .filter(|&k| old_paths.get(k) != tracks.get(k).map(|t| &t.path))
                    .collect();
                for k in changed {
                    m.attempts.remove(&k);
                }
                m.tracks = tracks;
                m.cookies = cookies;
                m.offline = offline;
                let generation = QUEUE_GEN.load(Ordering::Acquire);
                send_cmd(Cmd::Refill { generation });
                None
            }
            SyncPlan::TrimFrom { from, .. } => {
                let generation = QUEUE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
                // `m.index` stays: indices up to the playing song are unchanged.
                m.tracks = tracks;
                m.resolved_upto = from - 1;
                m.cookies = cookies;
                m.offline = offline;
                m.attempts.clear();
                if from <= playing + 1 {
                    REPLACE_PENDING.store(false, Ordering::Release);
                }
                let old = std::sync::Arc::new(old_paths);
                send_cmd(Cmd::TrimRefill {
                    from,
                    generation,
                    old,
                });
                None
            }
            SyncPlan::Restart { index } => {
                let same_song = old_paths.get(playing) == tracks.get(index).map(|t| &t.path);
                // The position of the song ExoPlayer is on: when its transition
                // is still queued, POSITION_MS still holds the previous song's.
                let position_ms = match (live, live_state) {
                    (Some(_), Some(s)) => s.1,
                    (Some(_), None) => 1,
                    (None, _) => POSITION_MS.load(Ordering::Acquire),
                };
                Some((tracks, index, cookies, offline, same_song, position_ms))
            }
        }
    };
    if let Some((tracks, index, cookies, offline, same_song, position_ms)) = restart {
        // The same song carries on from where it was (briefly re-buffered);
        // a different one starts from the top (0 also clears the old item).
        let position_ms = if same_song { position_ms.max(1) } else { 0 };
        play(tracks, index, cookies, offline, position_ms);
    }
}

/// Sleep timer mirror, enforced on the engine thread because the Dioxus loop
/// is suspended while the screen is off (the main sleep-timer scenario).
/// `SLEEP_DEADLINE` is unix seconds, 0 = none.
static SLEEP_DEADLINE: AtomicU64 = AtomicU64::new(0);
static SLEEP_EOT: AtomicBool = AtomicBool::new(false);

pub fn set_sleep(deadline_secs: u64, end_of_track: bool) {
    SLEEP_DEADLINE.store(deadline_secs, Ordering::Release);
    // The engine sleeps until the deadline it knew about.
    ENGINE_WAKE.notify_one();
    let was = SLEEP_EOT.swap(end_of_track, Ordering::AcqRel);
    if was != end_of_track {
        // ExoPlayer itself pauses at the end of the item, so the next track is
        // never audible and a manual skip does not consume the timer.
        systemint::exo_set_pause_at_end(end_of_track);
    }
}

/// Time until the sleep timer's deadline, if one is set.
fn sleep_in() -> Option<std::time::Duration> {
    let deadline = SLEEP_DEADLINE.load(Ordering::Acquire);
    (deadline != 0)
        .then(|| std::time::Duration::from_secs(deadline.saturating_sub(sleep_now_secs())))
}

/// True while the engine still holds an unfired timer.
pub fn sleep_armed() -> bool {
    SLEEP_DEADLINE.load(Ordering::Acquire) != 0 || SLEEP_EOT.load(Ordering::Acquire)
}

fn sleep_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn pause() {
    set_playing(false);
    // A paused user is not a stalled queue — stop retrying behind their back.
    clear_stall_retry();
    systemint::exo_pause();
}
pub fn resume() {
    set_playing(true);
    // If the queue ended / the engine gave up, ExoPlayer is IDLE or ENDED and a
    // bare `playWhenReady = true` does nothing (the UI would show "playing"
    // while silent; only tapping a queue song recovered). Restart the current
    // slot through the engine instead.
    if ENDED_DIRTY.swap(false, Ordering::AcqRel) || stall_pending() {
        send_cmd(Cmd::PlayFrom { position_ms: 0 });
        return;
    }
    systemint::exo_resume();
}
pub fn next() {
    systemint::exo_next();
}
pub fn prev() {
    systemint::exo_prev();
}
pub fn seek_ms(ms: i64) {
    set_position_ms(ms.max(0));
    systemint::exo_seek(ms);
}
pub fn set_volume(v: f32) {
    systemint::exo_set_volume(v);
}

/// Last crossfade length handed to the service; -1 = send again on the next tick.
static CROSSFADE_SENT_MS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Hands the crossfade setting to the service (only when it changed: this is
/// called every UI tick and each call is a JNI hop). [`play`] forgets what was
/// sent, so a call that got lost (service class not up yet) is repeated.
pub fn set_crossfade(seconds: u8) {
    let ms = i32::from(seconds) * 1000;
    if CROSSFADE_SENT_MS.swap(ms, Ordering::AcqRel) != ms {
        systemint::exo_set_crossfade(ms);
    }
}
pub fn stop() {
    set_playing(false);
    SESSION_ACTIVE.store(false, Ordering::Release);
    clear_stall_retry();
    systemint::exo_stop();
}

/// ExoPlayer holds a playlist built by [`play`] (set there, cleared by
/// [`stop`]). Queue edits are only mirrored into a live session; after a stop
/// the next `play` pushes the whole queue anyway, and appending upcoming items
/// to an emptied player would leave it without its current track.
static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn session_active() -> bool {
    SESSION_ACTIVE.load(Ordering::Acquire)
}

/// Set when ExoPlayer was cleared because its current item left the queue while
/// nothing new was started. The next resume must load the mirror's new current
/// track instead of resuming (which would bring the removed track back).
static NEEDS_RELOAD: AtomicBool = AtomicBool::new(false);

/// Stop and remember that the next resume has to load a track first.
pub fn stop_for_reload() {
    NEEDS_RELOAD.store(true, Ordering::Release);
    stop();
}

/// True (once) when the next resume must start playback via [`play`].
pub fn take_needs_reload() -> bool {
    NEEDS_RELOAD.swap(false, Ordering::AcqRel)
}
