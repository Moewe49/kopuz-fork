pub mod cover_art;

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
use discord_rich_presence::{
    DiscordIpc, DiscordIpcClient,
    activity::{self, Assets, Timestamps},
};
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Self-healing Discord Rich Presence. The connection is established
/// lazily and re-established automatically:
///
/// - If Discord isn't running when the app starts, the first activity
///   update after Discord launches connects.
/// - If Discord closes or restarts mid-session, the broken pipe drops the
///   client and the next update reconnects.
///
/// (The old design connected exactly once in `new()` — start Kopuz before
/// Discord and presence stayed dead for the whole session.)
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
#[derive(Debug)]
pub struct Presence {
    client_id: String,
    client: Mutex<Option<DiscordIpcClient>>,
    last_attempt: Mutex<Option<Instant>>,
    /// When the pipe last carried a successful write. Drives [`Presence::drop_if_stale`].
    last_used: Mutex<Option<Instant>>,
    /// True while a connect thread is still running — normally a few
    /// milliseconds, but a handshake Discord never answers can block it until
    /// Discord closes the pipe. Stops further attempts from piling up threads.
    connecting: Arc<AtomicBool>,
    /// The last connect failure that was logged. A failure that repeats on
    /// every retry is logged once, not every five seconds for hours.
    last_failure: Mutex<Option<String>>,
    /// Cached "a client is held", kept in step with `client`. Lets
    /// [`Presence::is_connected`] answer without waiting on the client lock,
    /// which a connect attempt holds for up to [`HANDSHAKE_TIMEOUT`].
    connected: AtomicBool,
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
const RECONNECT_THROTTLE: Duration = Duration::from_secs(5);

/// How long a connect attempt may block the caller (the player loop, on the UI
/// thread). A healthy Discord answers the handshake in milliseconds — but it
/// silently ignores handshakes that arrive too quickly after another one from
/// the same app (observed: the pipe opens, READY never comes), and without a
/// limit that blocking read froze the whole UI.
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a connection may sit unused before it is thrown away rather than
/// trusted. See [`Presence::drop_if_stale`] for why an unused connection is the
/// dangerous kind.
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
const IDLE_RECONNECT: Duration = Duration::from_secs(60);

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
impl Presence {
    /// Never fails on desktop — the actual connect happens lazily on the
    /// first activity update (and is retried while Discord is closed).
    pub fn new(client_id: &str) -> Result<Self, Box<dyn std::error::Error>> {
        // Deliberately does NOT connect here.
        //
        // It used to, "so presence shows immediately when Discord is already
        // running" — which bought nothing (there is no activity to show until
        // something plays) and cost the whole feature. That connection then sat
        // unused from app start until the first song, and a connection nobody
        // writes to is exactly the one that dies quietly. See
        // [`Presence::drop_if_stale`].
        //
        // It also produced the tell-tale asymmetry: starting Discord AFTER
        // Kopuz worked, because then the connect happened right before the
        // first send. Starting Kopuz second showed nothing at all.
        Ok(Self {
            client_id: client_id.to_string(),
            client: Mutex::new(None),
            last_attempt: Mutex::new(None),
            last_used: Mutex::new(None),
            connecting: Arc::new(AtomicBool::new(false)),
            last_failure: Mutex::new(None),
            connected: AtomicBool::new(false),
        })
    }

    /// Throw away a connection that has been idle too long, so the next call
    /// builds a fresh one.
    ///
    /// Necessary because nothing here can tell a live pipe from a dead one:
    /// this IPC client never reads Discord's replies and never answers its
    /// PING frames, and on Windows the first write to a pipe whose far end has
    /// gone away is buffered and reports success. A dead connection therefore
    /// swallows updates while reporting `Ok`, which suppresses the retry that
    /// would have healed it — silence, permanently.
    ///
    /// Age is the only signal available, so age is what's used.
    fn drop_if_stale(&self) {
        let stale = {
            let last = self.last_used.lock().unwrap();
            last.is_none_or(|t| t.elapsed() > IDLE_RECONNECT)
        };
        if !stale {
            return;
        }
        let mut guard = self.client.lock().unwrap();
        if guard.is_none() {
            return;
        }
        if let Some(client) = guard.as_mut() {
            let _ = client.close();
        }
        *guard = None;
        self.connected.store(false, Ordering::Release);
        // Reconnect now rather than sitting out the throttle: this is a
        // deliberate refresh, not a failed attempt.
        *self.last_attempt.lock().unwrap() = None;
    }

    /// (Re)connect if needed. Attempts are throttled so a closed Discord
    /// doesn't get hammered every player tick. The error says why the last
    /// real attempt failed (or that this call was throttled).
    fn ensure_connected(&self) -> Result<(), String> {
        let mut guard = self.client.lock().unwrap();
        if guard.is_some() {
            return Ok(());
        }
        {
            let mut last = self.last_attempt.lock().unwrap();
            if let Some(t) = *last
                && t.elapsed() < RECONNECT_THROTTLE
            {
                return Err("not connected (waiting to retry)".to_string());
            }
            *last = Some(Instant::now());
        }
        match self.connect_with_timeout() {
            Ok(client) => {
                tracing::info!("[discord] connected (app id {})", self.client_id);
                *self.last_failure.lock().unwrap() = None;
                // A fresh connection counts as used. Without this,
                // `drop_if_stale` saw `last_used == None` on the very next
                // call, closed the brand-new pipe and connected again — two
                // handshakes within milliseconds, and Discord silently ignores
                // handshakes that come too fast for the same app.
                *self.last_used.lock().unwrap() = Some(Instant::now());
                *guard = Some(client);
                self.connected.store(true, Ordering::Release);
                Ok(())
            }
            Err(reason) => {
                self.note_failure(&reason);
                Err(reason)
            }
        }
    }

    /// Log a connect failure once per distinct reason. Retries run every five
    /// seconds; the same line thousands of times an hour buried the one line
    /// that said *why*.
    fn note_failure(&self, reason: &str) {
        let mut last = self.last_failure.lock().unwrap();
        if last.as_deref() == Some(reason) {
            tracing::debug!("[discord] connect failed again: {reason}");
            return;
        }
        tracing::warn!("[discord] cannot connect: {reason}");
        *last = Some(reason.to_string());
    }

    /// Connect + handshake on a worker thread, waiting at most
    /// [`HANDSHAKE_TIMEOUT`]. The handshake read is a blocking pipe read with
    /// no timeout of its own; if Discord accepts the pipe but never answers,
    /// doing it inline would freeze the UI thread that drives presence.
    fn connect_with_timeout(&self) -> Result<DiscordIpcClient, String> {
        if self.connecting.swap(true, Ordering::AcqRel) {
            return Err("a previous connection attempt is still waiting for Discord".to_string());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let client_id = self.client_id.clone();
        let connecting = Arc::clone(&self.connecting);
        let spawned = std::thread::Builder::new()
            .name("discord-connect".to_string())
            .spawn(move || {
                let result = connect_blocking(&client_id);
                connecting.store(false, Ordering::Release);
                // After a timeout nobody is listening: the client is dropped
                // here, which closes the pipe.
                let _ = tx.send(result);
            });
        let worker = match spawned {
            Ok(worker) => worker,
            Err(e) => {
                self.connecting.store(false, Ordering::Release);
                return Err(format!("could not start the connect thread: {e}"));
            }
        };
        if let Ok(result) = rx.recv_timeout(HANDSHAKE_TIMEOUT) {
            return result;
        }
        let timed_out = format!(
            "Discord accepted the connection but did not answer the handshake within {}s",
            HANDSHAKE_TIMEOUT.as_secs()
        );
        // Discord never closes such a pipe, so the worker would stay blocked
        // forever — and with it `connecting`, which stops every later attempt.
        // Abort the read instead: the worker then fails, clears the flag and
        // drops (closes) the pipe, and the next attempt starts clean.
        match abort_blocked_handshake(&worker, &rx) {
            // The answer arrived just as the read was being aborted.
            Some(Ok(client)) => Ok(client),
            _ => Err(timed_out),
        }
    }

    /// Run `f` against a live client; on error assume the pipe died
    /// (Discord closed/restarted), drop the client so the next call
    /// reconnects, and surface the error.
    fn with_client(
        &self,
        f: impl FnOnce(&mut DiscordIpcClient) -> Result<(), Box<dyn std::error::Error>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.drop_if_stale();
        self.ensure_connected()?;
        let mut guard = self.client.lock().unwrap();
        let Some(client) = guard.as_mut() else {
            return Err("not connected to Discord".into());
        };
        match f(client) {
            Ok(()) => {
                *self.last_used.lock().unwrap() = Some(Instant::now());
                Ok(())
            }
            Err(e) => {
                tracing::warn!("[discord] set_activity failed (pipe likely closed): {e}");
                let _ = client.close();
                *guard = None;
                self.connected.store(false, Ordering::Release);
                Err(e)
            }
        }
    }

    pub fn disconnect(&self) -> Result<(), Box<dyn std::error::Error>> {
        let taken = self.client.lock().unwrap().take();
        self.connected.store(false, Ordering::Release);
        if let Some(mut client) = taken {
            client.close()?;
        }
        Ok(())
    }

    /// `m:ss`, or `h:mm:ss` past the hour — the shape a player shows, so a
    /// paused position reads as a position and not as a raw number.
    fn format_clock(total_secs: u64) -> String {
        let (h, m, s) = (total_secs / 3600, (total_secs % 3600) / 60, total_secs % 60);
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m}:{s:02}")
        }
    }

    pub fn set_now_playing(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        elapsed_secs: u64,
        duration_secs: u64,
        cover_url: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;

        // `as i64` on a huge u64 wraps negative and the arithmetic below could
        // overflow (a panic in debug builds); clamp instead.
        let elapsed = i64::try_from(elapsed_secs).unwrap_or(0);
        let start_time = now.saturating_sub(elapsed);

        // Unknown length (0, e.g. a radio stream) or "no end" (u64::MAX): an end
        // timestamp equal to the start would show a bar that is already over.
        let timestamps = if duration_secs == 0 || duration_secs == u64::MAX {
            Timestamps::new().start(start_time)
        } else {
            let end_time =
                start_time.saturating_add(i64::try_from(duration_secs).unwrap_or(i64::MAX));
            Timestamps::new().start(start_time).end(end_time)
        };

        let details = clamp_text(title);
        let state = clamp_text(artist);

        let mut activity = activity::Activity::new()
            .details(&details)
            .state(&state)
            .status_display_type(activity::StatusDisplayType::State)
            .timestamps(timestamps)
            .activity_type(activity::ActivityType::Listening);

        if let Some(url) = cover_url {
            // Cover only — no album text. Discord shows just the song (details)
            // and the artist (state); `album` stays in the signature because the
            // cover lookup still keys on it, but it is never displayed.
            let _ = album;
            let assets = Assets::new().large_image(url);
            activity = activity.assets(assets);
        }

        self.with_client(|c| Ok(c.set_activity(activity)?))
    }

    pub fn set_paused(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        elapsed_secs: u64,
        duration_secs: u64,
        cover_url: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Discord has NO paused state and NO way to freeze a progress bar: a bar
        // is always derived from a `start` timestamp and animated live against
        // the wall clock, so ANY timestamp keeps moving. The old approach
        // backdated `start` and re-sent every few seconds to snap it back — but
        // between snaps the bar visibly creeps, so a paused track just looked
        // like it was still playing ("der Balken läuft weiter").
        //
        // So when paused we send **no timestamps at all** — then Discord draws no
        // bar and nothing animates. The frozen position lives in the TEXT (the
        // one part of an activity that genuinely holds still), shown as
        // `⏸ m:ss / m:ss`, which reads unambiguously as paused-at-a-position.
        //
        // (The caller still re-sends this every few seconds. That's not to move a
        // bar — there's none now — but to keep the IPC pipe warm so an idle
        // connection isn't dropped mid-pause, which is what made the activity
        // vanish entirely before.)
        let position = if duration_secs == 0 || duration_secs == u64::MAX {
            Self::format_clock(elapsed_secs)
        } else {
            format!(
                "{} / {}",
                Self::format_clock(elapsed_secs),
                Self::format_clock(duration_secs)
            )
        };
        let state = clamp_text(&format!("{artist} • ⏸ {position}"));
        let details = clamp_text(title);
        // CRUCIAL: send an EXPLICIT empty timestamps object, not an omitted one.
        // Omitting the key means "unchanged" to Discord, so it keeps the `start`
        // from the last *playing* update and shows a green timer that keeps
        // climbing (2:08, 2:09, …) even though we're paused. An explicit empty
        // `{}` clears it — no bar, no counter — leaving just the frozen position
        // in the text.
        let mut activity = activity::Activity::new()
            .details(&details)
            .state(&state)
            .status_display_type(activity::StatusDisplayType::State)
            .timestamps(Timestamps::new())
            .activity_type(activity::ActivityType::Listening);

        if let Some(url) = cover_url {
            // Cover only — no album text. Discord shows just the song (details)
            // and the artist (state); `album` stays in the signature because the
            // cover lookup still keys on it, but it is never displayed.
            let _ = album;
            let assets = Assets::new().large_image(url);
            activity = activity.assets(assets);
        }

        self.with_client(|c| Ok(c.set_activity(activity)?))
    }

    /// Diagnostic: connect (if needed) and push a clearly-labelled test
    /// activity. Returns a human-readable status the Settings UI shows, so the
    /// user can tell apart "Discord isn't running", "connected but the activity
    /// was rejected", and "connected — check your Discord profile". The most
    /// common silent cause is Discord's *User Settings → Activity Privacy →
    /// Display current activity* being off, which this can't detect from here.
    pub fn test(&self) -> Result<String, String> {
        // Force a real (non-throttled) reconnect attempt for the test.
        *self.last_attempt.lock().unwrap() = None;
        if let Err(reason) = self.ensure_connected() {
            return Err(format!(
                "Couldn't reach Discord ({reason}). Make sure the Discord desktop app is running \
                 (the browser version can't show Rich Presence). If it is running, restart \
                 Discord: when it starts together with Windows it sometimes comes up without \
                 its Rich Presence service, and no app can connect until it is restarted."
            ));
        }
        match self.set_now_playing(
            "Kopuz — presence test",
            "If you can see this on your Discord profile, it works",
            "",
            0,
            180,
            None,
        ) {
            Ok(()) => Ok(
                "Connected. Check your Discord profile — you should see \"Kopuz — presence test\". \
                 If not, enable Discord → Settings → Activity Privacy → \"Display current activity\"."
                    .to_string(),
            ),
            Err(e) => Err(format!("Connected, but Discord rejected the activity: {e}")),
        }
    }

    /// True if we currently hold a live connection (does not attempt to connect).
    /// Never waits: while a connect attempt or send holds the client lock this
    /// reports the cached state instead of blocking the caller (the UI thread).
    pub fn is_connected(&self) -> bool {
        match self.client.try_lock() {
            Ok(guard) => guard.is_some(),
            Err(std::sync::TryLockError::WouldBlock) => self.connected.load(Ordering::Acquire),
            Err(std::sync::TryLockError::Poisoned(_)) => false,
        }
    }

    pub fn clear_activity(&self) -> Result<(), Box<dyn std::error::Error>> {
        // Nothing to clear if we're not even connected — and we must NOT
        // trigger a reconnect attempt just to clear.
        let mut guard = self.client.lock().unwrap();
        let Some(client) = guard.as_mut() else {
            return Ok(());
        };
        if let Err(e) = client.clear_activity() {
            let _ = client.close();
            *guard = None;
            self.connected.store(false, Ordering::Release);
            return Err(Box::new(e));
        }
        Ok(())
    }
}

/// Discord rejects activity `details`/`state` longer than 128 characters (a long
/// YouTube title would make every update fail), so cut them on a char boundary.
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
fn clamp_text(text: &str) -> String {
    const MAX_CHARS: usize = 128;
    if text.chars().count() <= MAX_CHARS {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(MAX_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// Open the IPC pipe and complete the handshake, checking Discord's answer.
///
/// The library's own `connect()` reads the handshake reply and throws it away,
/// so a rejection looked like success and a failure only said "connection
/// failed". Doing the steps here keeps the reason.
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
fn connect_blocking(client_id: &str) -> Result<DiscordIpcClient, String> {
    let mut client = DiscordIpcClient::new(client_id);
    client
        .connect_ipc()
        .map_err(|e| format!("{e}{}", pipe_diagnosis()))?;
    client
        .send(serde_json::json!({ "v": 1, "client_id": client_id }), 0)
        .map_err(|e| format!("the handshake could not be sent: {e}"))?;
    let (op, reply) = client
        .recv()
        .map_err(|e| format!("Discord closed the connection during the handshake: {e}"))?;
    check_handshake(op, &reply)?;
    Ok(client)
}

/// Cancel the worker's blocking pipe read and wait briefly for it to finish.
/// Repeated a few times because a cancel that lands before the read has
/// actually started is a no-op.
#[cfg(windows)]
fn abort_blocked_handshake<T>(
    worker: &std::thread::JoinHandle<()>,
    rx: &std::sync::mpsc::Receiver<T>,
) -> Option<T> {
    use std::os::windows::io::AsRawHandle;
    const ATTEMPTS: usize = 5;
    const SETTLE: Duration = Duration::from_millis(100);
    for _ in 0..ATTEMPTS {
        // SAFETY: the handle belongs to `worker`, which is borrowed for this
        // whole call, so the thread handle stays open. CancelSynchronousIo only
        // aborts that thread's pending synchronous I/O and fails harmlessly if
        // there is none.
        unsafe {
            windows_sys::Win32::System::IO::CancelSynchronousIo(worker.as_raw_handle());
        }
        if let Ok(result) = rx.recv_timeout(SETTLE) {
            return Some(result);
        }
    }
    tracing::warn!(
        "[discord] could not abort a stuck handshake; retries stay paused until it ends"
    );
    None
}

/// Unix sockets: no portable way to cancel the read. The worker stays blocked
/// until Discord closes the socket; until then later attempts are skipped.
#[cfg(all(not(windows), not(target_arch = "wasm32"), not(target_os = "android")))]
fn abort_blocked_handshake<T>(
    _worker: &std::thread::JoinHandle<()>,
    _rx: &std::sync::mpsc::Receiver<T>,
) -> Option<T> {
    None
}

/// Discord answers a good handshake with a `READY` dispatch (opcode 1) and a
/// bad one with a close frame (opcode 2) or an `ERROR` event.
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
fn check_handshake(op: u32, reply: &serde_json::Value) -> Result<(), String> {
    let text = |v: &serde_json::Value| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    };
    match (op, reply["evt"].as_str()) {
        (1, Some("READY")) => Ok(()),
        (1, Some("ERROR")) => Err(format!(
            "Discord rejected the handshake: {}",
            text(&reply["data"]["message"])
        )),
        (2, _) => Err(format!(
            "Discord rejected the handshake: {} (code {})",
            text(&reply["message"]),
            reply["code"]
        )),
        _ => Err(format!("unexpected handshake reply (opcode {op})")),
    }
}

/// When no pipe could be opened, say what Windows reported for each one — the
/// library only says "connection failed". "Not found" for all of them means
/// Discord's Rich Presence service isn't running at all, even if Discord is.
#[cfg(windows)]
fn pipe_diagnosis() -> String {
    let found: Vec<String> = (0..10)
        .filter_map(|i| {
            let path = format!(r"\\?\pipe\discord-ipc-{i}");
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
            {
                // Opened now although it failed a moment ago: a race with
                // Discord starting up. The handle is dropped right away.
                Ok(_) => Some(format!("discord-ipc-{i} opens now")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => Some(format!("discord-ipc-{i}: {e}")),
            }
        })
        .collect();
    if found.is_empty() {
        " — no discord-ipc pipe exists (Discord's Rich Presence service is not running)".to_string()
    } else {
        format!(" — {}", found.join("; "))
    }
}

#[cfg(all(not(windows), not(target_arch = "wasm32"), not(target_os = "android")))]
fn pipe_diagnosis() -> String {
    String::new()
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
impl Drop for Presence {
    fn drop(&mut self) {
        let mut guard = match self.client.lock() {
            Ok(c) => c,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(client) = guard.as_mut() {
            let _ = client.close();
        }
    }
}

// Android has no Discord IPC; this no-op stub keeps the `Presence` API surface so the
// shared player-task code compiles unchanged. The app never constructs it on Android
// (`Presence::new` errors), so the context stays `None` and every call site is skipped.
#[cfg(target_os = "android")]
#[derive(Debug)]
pub struct Presence;

#[cfg(target_os = "android")]
impl Presence {
    pub fn new(_client_id: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Err("Discord presence is not available on Android".into())
    }

    pub fn disconnect(&self) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn set_now_playing(
        &self,
        _title: &str,
        _artist: &str,
        _album: &str,
        _elapsed_secs: u64,
        _duration_secs: u64,
        _cover_url: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn set_paused(
        &self,
        _title: &str,
        _artist: &str,
        _album: &str,
        _elapsed_secs: u64,
        _duration_secs: u64,
        _cover_url: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn clear_activity(&self) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn test(&self) -> Result<String, String> {
        Err("Discord presence is not available on this platform".to_string())
    }

    pub fn is_connected(&self) -> bool {
        false
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), not(target_os = "android")))]
mod tests {
    use super::*;

    /// The paused position is the one number Discord will hold still, so it has
    /// to read as a position rather than as a raw second count.
    #[test]
    fn a_paused_position_is_formatted_the_way_a_player_shows_it() {
        assert_eq!(Presence::format_clock(0), "0:00");
        assert_eq!(Presence::format_clock(9), "0:09");
        assert_eq!(Presence::format_clock(184), "3:04");
        // Seconds must stay zero-padded past the minute boundary — "3:4" would
        // read as three minutes four seconds to nobody.
        assert_eq!(Presence::format_clock(3 * 60 + 4), "3:04");
        // Long mixes and audiobook chapters run past an hour.
        assert_eq!(Presence::format_clock(3600), "1:00:00");
        assert_eq!(Presence::format_clock(3661), "1:01:01");
        assert_eq!(Presence::format_clock(7384), "2:03:04");
    }

    #[test]
    fn a_ready_dispatch_is_an_accepted_handshake() {
        let reply = serde_json::json!({ "cmd": "DISPATCH", "evt": "READY", "data": {} });
        assert_eq!(check_handshake(1, &reply), Ok(()));
    }

    /// The library ignored this reply, so a rejected handshake counted as a
    /// working connection and every update after it vanished silently.
    #[test]
    fn a_close_frame_is_a_rejected_handshake_with_discords_reason() {
        let reply = serde_json::json!({ "code": 4000, "message": "Invalid Client ID" });
        let err = check_handshake(2, &reply).unwrap_err();
        assert!(err.contains("Invalid Client ID"), "{err}");
        assert!(err.contains("4000"), "{err}");
    }

    #[test]
    fn an_error_event_is_a_rejected_handshake() {
        let reply = serde_json::json!({ "evt": "ERROR", "data": { "message": "nope" } });
        assert!(check_handshake(1, &reply).unwrap_err().contains("nope"));
    }

    /// A handshake Discord never answers blocks the worker in a pipe read that
    /// nothing else ends. It has to be aborted, or `connecting` stays set and
    /// no later attempt ever runs.
    #[cfg(windows)]
    #[test]
    fn a_read_that_never_gets_an_answer_is_aborted() {
        use std::io::Read;
        let (mut reader, writer) = std::io::pipe().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            let _ = tx.send(reader.read(&mut buf).map_err(|e| e.kind()));
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "read should block"
        );
        let outcome = abort_blocked_handshake(&worker, &rx);
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
        worker.join().unwrap();
        drop(writer);
    }

    #[test]
    fn any_other_reply_is_not_mistaken_for_success() {
        let reply = serde_json::json!({ "cmd": "SET_ACTIVITY", "evt": null });
        assert!(check_handshake(1, &reply).is_err());
    }
}

/// Live check against a running Discord desktop app. Not run by default:
/// `cargo test -p discord-presence -- --ignored`.
#[cfg(all(test, not(target_arch = "wasm32"), not(target_os = "android")))]
mod live {
    use super::*;

    #[test]
    #[ignore = "needs the Discord desktop app running"]
    fn connects_and_sets_an_activity_on_a_running_discord() {
        let presence = Presence::new("1470087339639443658").unwrap();
        let result = presence.test();
        assert!(result.is_ok(), "{result:?}");
        assert!(presence.is_connected());
    }
}
