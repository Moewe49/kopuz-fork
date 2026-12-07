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

/// How many slots a refill may resolve back-to-back before it starts pacing.
///
/// Enough to get audio out and a couple of tracks queued behind it; everything
/// past that can afford to wait. See [`RESOLVE_SPACING`].
const BURST_FREE: usize = 3;

/// Gap between resolves once a refill is past [`BURST_FREE`].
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

/// (media_id, consecutive-error count) for the currently-failing track, so a
/// dead video is retried once then skipped instead of looping forever.
fn err_tracker() -> &'static Mutex<(String, u32)> {
    static T: OnceLock<Mutex<(String, u32)>> = OnceLock::new();
    T.get_or_init(|| Mutex::new((String::new(), 0)))
}

/// A queue the engine seeded itself (end-of-queue autoradio) — handed to the
/// Dioxus driver so it replaces the UI queue. Behind a lock because it carries
/// owned `Track`s, not a scalar.
fn new_queue_slot() -> &'static Mutex<Option<Vec<Track>>> {
    static Q: OnceLock<Mutex<Option<Vec<Track>>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(None))
}

/// Whether end-of-queue autoradio is enabled (mirrors config.autoradio). Set by
/// the controller so the engine can start the continuation itself — on its own
/// thread, which keeps running in the background (the Dioxus driver doesn't).
static AUTORADIO_ON: AtomicBool = AtomicBool::new(true);

pub fn set_autoradio(on: bool) {
    AUTORADIO_ON.store(on, Ordering::Release);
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
    /// The engine replaced the queue itself (autoradio continuation) — the
    /// driver adopts it as the new UI queue.
    pub new_queue: Option<Vec<Track>>,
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
        position_ms: POSITION_MS.load(Ordering::Acquire),
        duration_ms: DURATION_MS.load(Ordering::Acquire),
        ended: ENDED_DIRTY.swap(false, Ordering::AcqRel),
        new_queue,
    }
}

fn set_current_index(i: usize) {
    CUR_INDEX.store(i, Ordering::Release);
    INDEX_DIRTY.store(true, Ordering::Release);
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
                        for ev in coalesce_events(systemint::take_exo_events()) {
                            handle_event(ev).await;
                        }
                        // Playback stalled because nothing would resolve (almost
                        // always: the app was backgrounded, so the minter/decipher
                        // WebViews were suspended). Try again — when the app comes
                        // back to the foreground this is what resumes the music by
                        // itself.
                        if stall_retry_due() {
                            eprintln!("[exo] stall retry");
                            handle_cmd(Cmd::PlayFrom { position_ms: 0 }).await;
                        }
                        let deadline = SLEEP_DEADLINE.load(Ordering::Acquire);
                        if deadline != 0 && sleep_now_secs() >= deadline {
                            SLEEP_DEADLINE.store(0, Ordering::Release);
                            pause();
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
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
    let url = if let Some(local) = downloaded {
        local_file = Some(local.clone());
        format!("file://{local}")
    } else if let Some(vid) = video_id(track) {
        let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(
            cookies.clone().unwrap_or_default(),
        );
        match yt.get_stream(&vid).await {
            Ok(info) => info.url,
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
        // Pace everything past the first few — see [`RESOLVE_SPACING`]. The
        // generation check below then doubles as the post-sleep re-check, since
        // the queue can be replaced while this pass is waiting.
        if resolved_in_pass >= BURST_FREE {
            tokio::time::sleep(RESOLVE_SPACING).await;
        }
        if QUEUE_GEN.load(Ordering::Acquire) != gen_at_start {
            eprintln!("[exo] refill {from}..={to} abandoned — queue changed");
            return;
        }
        let track = {
            let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
            m.tracks.get(i).cloned()
        };
        let Some(track) = track else { break };
        let resolved = resolve_item(&track, i, cookies, &offline).await;
        // The resolve took seconds; the queue may have changed underneath it.
        // A generation bump means a newer pass owns the mirror now — touching
        // `resolved_upto`/`attempts` or flushing would undo its reset. A queue
        // edit that did not bump it (an append-only adopt) may still have put
        // a different song into this very slot: redo the slot then, or the old
        // song would be handed to ExoPlayer under the slot's new index.
        if QUEUE_GEN.load(Ordering::Acquire) != gen_at_start {
            eprintln!("[exo] refill {from}..={to} abandoned after resolve — queue changed");
            return;
        }
        let slot_changed = {
            let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
            m.tracks.get(i).map(|t| &t.path) != Some(&track.path)
        };
        if slot_changed {
            eprintln!("[exo] refill: slot {i} changed while resolving — redo");
            continue;
        }
        match resolved {
            Some(item) => {
                pending.push(item);
                let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                m.attempts.remove(&i);
                m.resolved_upto = m.resolved_upto.max(i);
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
                    break;
                }
                eprintln!("[exo] refill: slot {i} unresolvable after {tries} tries — skipping");
                let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                m.resolved_upto = m.resolved_upto.max(i);
            }
        }
        if pending.len() >= FLUSH_EVERY {
            send_items(std::mem::take(&mut pending), &mut replace_pending);
        }
        resolved_in_pass += 1;
        i += 1;
    }
    if !pending.is_empty() || replace_pending {
        send_items(pending, &mut replace_pending);
    }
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
            POSITION_MS.store(0, Ordering::Release);
        }
    }
    if let Some((playing, position_ms, duration_ms)) = state {
        PLAYING.store(playing, Ordering::Release);
        if position_ms >= 0 {
            POSITION_MS.store(position_ms, Ordering::Release);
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
        PLAYING.store(false, Ordering::Release);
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
    PLAYING.store(true, Ordering::Release);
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

/// End-of-queue continuation: seed a YT radio from the WHOLE finished playlist,
/// on the engine thread (so it works while backgrounded — the Dioxus driver's
/// autoradio doesn't). Publishes the radio as the new UI queue and starts it.
/// Returns true if a radio actually started.
async fn seed_autoradio() -> bool {
    // The finished queue itself, not just its ids: the artist-graph half of the
    // blend works from artist names. Seed selection now lives in
    // `server::recommend`, so both engines spread their seeds the same way
    // instead of each having its own index arithmetic.
    let (finished, exclude, cookies) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        if m.tracks.is_empty() {
            return false;
        }
        // Exclude everything that played, keyed for every source (videoId for
        // YouTube, the whole path for SoundCloud / local) rather than only
        // YouTube ids — otherwise a SoundCloud queue seeds nothing and stops
        // dead at the end, which is the "no autoradio after SoundCloud" bug.
        let exclude: std::collections::HashSet<String> = m
            .tracks
            .iter()
            .map(|t| ::server::recommend::track_key(&t.path))
            .collect();
        (m.tracks.clone(), exclude, m.cookies.clone())
    };
    let cookies = cookies.unwrap_or_default();
    let key = radio_seed_key(&finished);
    // Prefer a continuation prefetched while the last track was still playing —
    // that keeps the ~3s network fetch (and the first-track stream resolve) OUT
    // of the transition, so the radio starts with no gap. Falls back to a fresh
    // fetch if none was prepared, or the queue changed since it was.
    //
    // Same blend as the desktop engine either way: YouTube's radio woven with the
    // ListenBrainz artist graph, both fetched concurrently, the graph on a
    // deadline so a slow lookup never delays the music.
    let radio = match take_prefetched_radio(&key) {
        Some(r) => r,
        None => ::server::recommend::blended_continuation(&finished, &cookies, &exclude).await,
    };
    if radio.is_empty() {
        return false;
    }
    *new_queue_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(radio.clone());
    QUEUE_GEN.fetch_add(1, Ordering::AcqRel);
    {
        let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        m.tracks = radio;
        m.index = 0;
        m.resolved_upto = 0;
        m.attempts.clear();
    }
    DURATION_MS.store(0, Ordering::Release);
    let _ = engine_tx().send(Cmd::PlayFrom { position_ms: 0 });
    true
}

// --- Ahead-of-time autoradio prefetch ------------------------------------------
// The end-of-queue continuation used to fetch (`blended_continuation`, ~3s of
// network) only once the last track had ALREADY ended — an audible gap when a
// single song rolls into its radio. These prefetch it on a background thread
// while the last track is still playing, and warm its first stream, so
// `seed_autoradio` can start it near-instantly.

/// Start the prefetch this many ms before the last track's end.
const AUTORADIO_PREFETCH_LEAD_MS: i64 = 30_000;
/// A prefetch is in flight (its own thread + runtime); don't start a second.
static RADIO_PREFETCH_INFLIGHT: AtomicBool = AtomicBool::new(false);

/// A continuation prepared for a specific queue tail, waiting for the queue to
/// end so `seed_autoradio` can adopt it with no fetch.
fn prefetched_radio() -> &'static Mutex<Option<(String, Vec<Track>)>> {
    static P: OnceLock<Mutex<Option<(String, Vec<Track>)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(None))
}

/// The queue tail a prefetch was last fired for, so it fires exactly once per
/// tail even as `State` ticks keep arriving.
fn radio_prefetch_attempted() -> &'static Mutex<Option<String>> {
    static K: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    K.get_or_init(|| Mutex::new(None))
}

/// Signature of a queue's tail (length + last path). Changes whenever the queue
/// is replaced or grows, which invalidates a stale prefetch.
fn radio_seed_key(tracks: &[Track]) -> String {
    let last = tracks
        .last()
        .map(|t| t.path.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{}:{last}", tracks.len())
}

/// Take a prefetched continuation only if it was prepared for this exact tail.
fn take_prefetched_radio(key: &str) -> Option<Vec<Track>> {
    let mut slot = prefetched_radio().lock().unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some((k, _)) if k == key => slot.take().map(|(_, r)| r),
        _ => None,
    }
}

/// Called on every ExoPlayer position tick. When the LAST queued track is within
/// the lead window of its end and autoradio is on, fetch the continuation now on
/// a background thread (so the single-threaded engine loop keeps running) and
/// warm its first stream, ready for `seed_autoradio` to start gaplessly.
fn maybe_prefetch_autoradio(position_ms: i64, duration_ms: i64) {
    if !AUTORADIO_ON.load(Ordering::Acquire) {
        return;
    }
    if duration_ms <= 0 || duration_ms - position_ms > AUTORADIO_PREFETCH_LEAD_MS {
        return;
    }
    if RADIO_PREFETCH_INFLIGHT.load(Ordering::Acquire) {
        return;
    }
    let (finished, exclude, cookies, key) = {
        let m = mirror().lock().unwrap_or_else(|e| e.into_inner());
        if m.tracks.is_empty() || m.index + 1 < m.tracks.len() {
            return; // not on the last track — nothing to continue from yet
        }
        let key = radio_seed_key(&m.tracks);
        let exclude: std::collections::HashSet<String> = m
            .tracks
            .iter()
            .map(|t| ::server::recommend::track_key(&t.path))
            .collect();
        (
            m.tracks.clone(),
            exclude,
            m.cookies.clone().unwrap_or_default(),
            key,
        )
    };
    // Fire once per tail: skip if we already fetched (or are fetching) for it.
    {
        let mut att = radio_prefetch_attempted()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if att.as_deref() == Some(key.as_str()) {
            return;
        }
        *att = Some(key.clone());
    }
    RADIO_PREFETCH_INFLIGHT.store(true, Ordering::Release);
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(_) => {
                RADIO_PREFETCH_INFLIGHT.store(false, Ordering::Release);
                return;
            }
        };
        rt.block_on(async move {
            let radio =
                ::server::recommend::blended_continuation(&finished, &cookies, &exclude).await;
            if !radio.is_empty() {
                // Warm the first track's stream so the flip to the radio doesn't
                // then pay a cold resolve (YouTube only — the resolve cache is
                // what makes `seed_autoradio`'s PlayFrom instant).
                if let Some(vid) = radio.first().and_then(video_id) {
                    let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(cookies.clone());
                    let _ = yt.get_stream(&vid).await;
                }
                *prefetched_radio().lock().unwrap_or_else(|e| e.into_inner()) = Some((key, radio));
            }
            RADIO_PREFETCH_INFLIGHT.store(false, Ordering::Release);
        });
    });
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
            PLAYING.store(playing, Ordering::Release);
            if position_ms >= 0 {
                POSITION_MS.store(position_ms, Ordering::Release);
                LISTEN.lock().unwrap_or_else(|e| e.into_inner()).on_tick(
                    playing,
                    position_ms,
                    Instant::now(),
                );
            }
            if duration_ms > 0 {
                DURATION_MS.store(duration_ms, Ordering::Release);
            }
            // Start the autoradio fetch before the last track ends → no gap.
            maybe_prefetch_autoradio(position_ms, duration_ms);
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
                let _ = engine_tx().send(Cmd::PlayFrom { position_ms: 0 });
                return;
            }

            let has_more = idx + 1 < len;
            if has_more {
                {
                    let mut m = mirror().lock().unwrap_or_else(|e| e.into_inner());
                    m.index += 1;
                }
                eprintln!("[exo] ended early with tracks remaining — recovering");
                let _ = engine_tx().send(Cmd::PlayFrom { position_ms: 0 });
            } else if AUTORADIO_ON.load(Ordering::Acquire) && seed_autoradio().await {
                // Seeded a radio continuation ON THIS THREAD — works even while
                // the app is backgrounded (the Dioxus driver, which runs the
                // desktop autoradio, is suspended then). The driver adopts the
                // new queue into the UI via take_ui_update().new_queue.
                eprintln!("[exo] queue ended — autoradio continuation started");
            } else {
                PLAYING.store(false, Ordering::Release);
                ENDED_DIRTY.store(true, Ordering::Release);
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
                let _ = engine_tx().send(Cmd::Reresolve { position_ms: pos });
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
                    let _ = engine_tx().send(Cmd::PlayFrom { position_ms: 0 });
                } else {
                    eprintln!("[exo] error {code} on {media_id} — last track, ending");
                    PLAYING.store(false, Ordering::Release);
                    ENDED_DIRTY.store(true, Ordering::Release);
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
    clear_stall_retry();
    NEEDS_RELOAD.store(false, Ordering::Release);
    SESSION_ACTIVE.store(true, Ordering::Release);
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
    if position_ms <= 0 {
        POSITION_MS.store(0, Ordering::Release);
        systemint::exo_clear();
    }
    let _ = engine_tx().send(Cmd::PlayFrom { position_ms });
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
    let _ = engine_tx().send(Cmd::ReorderUpcoming { generation });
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
                let _ = engine_tx().send(Cmd::Refill { generation });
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
                let _ = engine_tx().send(Cmd::TrimRefill {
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
    let was = SLEEP_EOT.swap(end_of_track, Ordering::AcqRel);
    if was != end_of_track {
        // ExoPlayer itself pauses at the end of the item, so the next track is
        // never audible and a manual skip does not consume the timer.
        systemint::exo_set_pause_at_end(end_of_track);
    }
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
    PLAYING.store(false, Ordering::Release);
    // A paused user is not a stalled queue — stop retrying behind their back.
    clear_stall_retry();
    systemint::exo_pause();
}
pub fn resume() {
    PLAYING.store(true, Ordering::Release);
    systemint::exo_resume();
}
pub fn next() {
    systemint::exo_next();
}
pub fn prev() {
    systemint::exo_prev();
}
pub fn seek_ms(ms: i64) {
    POSITION_MS.store(ms.max(0), Ordering::Release);
    systemint::exo_seek(ms);
}
pub fn set_volume(v: f32) {
    systemint::exo_set_volume(v);
}
pub fn stop() {
    PLAYING.store(false, Ordering::Release);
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
