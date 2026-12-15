use std::cmp::min;
use std::io::{Error as IoError, ErrorKind, Read, Result as IoResult, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify};

// Architecture:
// - A background download task (tokio::spawn) fetches audio chunks via HTTP
// - Synchronous Read/Seek impls consume the buffer (required by symphonia decoder)
// - Shared state uses tokio::sync::Mutex so the async task never blocks
//   a Tokio worker thread with std::sync::Mutex::lock()
// - The sync side uses blocking_lock() + 5ms polling (acceptable latency for audio)
// - Prebuffering ensures at least 256KB before first read to avoid starvation

const MIN_PREBUFFER_BYTES: usize = 256 * 1024; // 256KB

const MIN_BUFFER_AHEAD: usize = 128 * 1024; // 128KB

const MAX_BUFFER_SIZE: usize = 1024 * 1024 * 1024; // 1GB

/// For live streams (radio with no Content-Length) only this much already
/// consumed data is kept behind the read position; older bytes can never be
/// read again by a forward-only decoder and are dropped so the buffer does not
/// grow towards `MAX_BUFFER_SIZE`.
const LIVE_BACK_WINDOW: usize = 1024 * 1024; // 1MB

/// Shared state between the async downloader and sync readers.
///
/// Fields:
/// - `buffer`: accumulated audio bytes, starting at absolute offset `base`
/// - `base`: absolute stream offset of `buffer[0]` (non-zero only after live
///   streams have dropped consumed data)
/// - `read_pos`: absolute position of the reader, used to decide what may be
///   discarded
/// - `done`: HTTP stream finished (success or error)
/// - `error`: reason for failure, if any
/// - `total_size`: Content-Length header value (may be unknown for radio/streams)
/// - `prebuffer_ready`: enough data buffered to start playback safely
struct SharedState {
    buffer: Vec<u8>,
    base: u64,
    read_pos: u64,
    done: bool,
    error: Option<String>,
    total_size: Option<u64>,
    prebuffer_ready: bool,
}

pub struct StreamBuffer {
    state: Arc<(Mutex<SharedState>, Notify)>,
    pos: u64,
}

impl StreamBuffer {
    pub fn new(url: String, is_radio: bool) -> Self {
        Self::with_user_agent(url, is_radio, None)
    }

    pub fn with_user_agent(url: String, is_radio: bool, user_agent: Option<String>) -> Self {
        let prebuffer_size = if is_radio {
            16 * 1024
        } else {
            MIN_PREBUFFER_BYTES
        };

        let state = Arc::new((
            Mutex::new(SharedState {
                buffer: Vec::with_capacity(prebuffer_size * 4),
                base: 0,
                read_pos: 0,
                done: false,
                error: None,
                total_size: None,
                prebuffer_ready: false,
            }),
            Notify::new(),
        ));

        let state_clone = state.clone();

        // Background download task.
        // Runs inside tokio::spawn so it integrates with the async runtime.
        // Shared state access uses tokio::sync::Mutex::lock().await (never blocks
        // a worker thread). The sync reader side uses blocking_lock() + polling.
        let handle = tokio::runtime::Handle::current();
        handle.spawn(async move {
            let ua = user_agent
                .unwrap_or_else(|| concat!("Kopuz/", env!("CARGO_PKG_VERSION")).to_string());
            let client = reqwest::Client::builder()
                .tcp_nodelay(true)
                .user_agent(ua)
                // A socket killed by sleep / network change never errors on
                // its own; without these the download task and the decoder
                // thread wait forever and the player never advances.
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(20))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());

            match client.get(&url).send().await {
                Ok(mut response) => {
                    // Via `tracing`, not `eprintln!`. On Windows the app is a
                    // windows-subsystem binary with no console attached, so
                    // everything written to stderr is discarded — which meant
                    // the one line that names the HTTP status was invisible in
                    // exactly the situation it exists for. The URL is
                    // deliberately not logged: it carries a signature.
                    tracing::info!(
                        "[streambuf] HTTP {} content-length={:?} content-type={:?}",
                        response.status(),
                        response.content_length(),
                        response
                            .headers()
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                    );
                    if !response.status().is_success() {
                        tracing::warn!(
                            "[streambuf] refused with HTTP {} — nothing will play from this URL",
                            response.status()
                        );
                        let (lock, notify) = &*state_clone;
                        let mut state = lock.lock().await;
                        state.error = Some(format!("HTTP {}", response.status()));
                        state.done = true;
                        state.prebuffer_ready = true;
                        notify.notify_waiters();
                        return;
                    }

                    let total_size = response.content_length();
                    {
                        let (lock, notify) = &*state_clone;
                        let mut state = lock.lock().await;
                        state.total_size = total_size;
                        notify.notify_waiters();
                    }

                    // Live stream: no Content-Length, so it never ends on its
                    // own and consumed data behind the reader is trimmed.
                    let live = is_radio && total_size.is_none();
                    let mut total_buffered = 0usize;

                    // A mid-stream failure must not look like a finished track.
                    //
                    // This was `while let Ok(Some(chunk))`, which treats an
                    // `Err` from the body exactly like the end of the stream:
                    // the loop fell out, the block below set `done = true`, and
                    // `error` stayed `None`. A download that died after ten
                    // seconds — googlevideo dropping a deep range, the
                    // connection breaking — was therefore indistinguishable
                    // from a complete one, so the player believed the song had
                    // ended and skipped to the next. Every track in a row.
                    loop {
                        let chunk = match response.chunk().await {
                            Ok(Some(chunk)) => chunk,
                            // Genuine end of body.
                            Ok(None) => break,
                            Err(e) => {
                                tracing::warn!(
                                    "[streambuf] stream broke after {total_buffered} bytes: {e}"
                                );
                                let (lock, notify) = &*state_clone;
                                let mut state = lock.lock().await;
                                state.error = Some(format!("stream interrupted: {e}"));
                                notify.notify_waiters();
                                break;
                            }
                        };
                        if Arc::strong_count(&state_clone) == 1 {
                            break;
                        }
                        let chunk_len = chunk.len();

                        {
                            let (lock, notify) = &*state_clone;
                            let mut state = lock.lock().await;

                            if live {
                                // Only discard bytes strictly behind the
                                // reader, keeping a back window. Trimming in
                                // large steps amortises the memmove.
                                let behind = state.read_pos.saturating_sub(state.base) as usize;
                                if behind > LIVE_BACK_WINDOW * 2 {
                                    let drop_n = min(behind - LIVE_BACK_WINDOW, state.buffer.len());
                                    state.buffer.drain(..drop_n);
                                    state.base += drop_n as u64;
                                }
                            }

                            if state.buffer.len() + chunk_len > MAX_BUFFER_SIZE {
                                state.error = Some("Buffer limit exceeded (1GB)".to_string());
                                state.done = true;
                                state.prebuffer_ready = true;
                                notify.notify_waiters();
                                break;
                            }

                            state.buffer.extend_from_slice(&chunk);
                            total_buffered += chunk_len;

                            if !state.prebuffer_ready {
                                let is_small_file = state
                                    .total_size
                                    .map(|s| s <= prebuffer_size as u64)
                                    .unwrap_or(false);

                                if total_buffered >= prebuffer_size || is_small_file {
                                    state.prebuffer_ready = true;
                                }
                            }

                            notify.notify_waiters();
                        }
                    }

                    let (lock, notify) = &*state_clone;
                    let mut state = lock.lock().await;
                    state.done = true;
                    state.prebuffer_ready = true;
                    notify.notify_waiters();
                }
                Err(e) => {
                    let (lock, notify) = &*state_clone;
                    let mut state = lock.lock().await;
                    state.error = Some(e.to_string());
                    state.done = true;
                    state.prebuffer_ready = true;
                    notify.notify_waiters();
                }
            }
        });

        Self { state, pos: 0 }
    }

    // Blocking wait helpers.
    // These are called from the sync Read impl, so they use blocking_lock()
    // on the tokio::sync::Mutex. A 5ms polling interval is negligible compared
    // to network latency (~100ms+) and audio decode times.
    // The async download side uses Notify::notify_waiters() to wake any
    // eventual future blocking_lock waiter faster, though polling alone suffices.

    fn wait_for_prebuffer(&self) {
        let (lock, _notify) = &*self.state;
        let deadline = std::time::Instant::now() + WAIT_DEADLINE;
        loop {
            let mut state = lock.blocking_lock();
            if state.prebuffer_ready || state.done {
                return;
            }
            if std::time::Instant::now() >= deadline {
                state
                    .error
                    .get_or_insert_with(|| "stream timed out".to_string());
                state.done = true;
                return;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn wait_for_total_size(&self) {
        let (lock, _notify) = &*self.state;
        let deadline = std::time::Instant::now() + WAIT_DEADLINE;
        loop {
            let mut state = lock.blocking_lock();
            if state.total_size.is_some() || state.done {
                return;
            }
            if std::time::Instant::now() >= deadline {
                state
                    .error
                    .get_or_insert_with(|| "stream timed out".to_string());
                state.done = true;
                return;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn known_total_size(&self) -> Option<u64> {
        let (lock, _) = &*self.state;
        let state = lock.blocking_lock();
        state
            .total_size
            .or(Some(state.base + state.buffer.len() as u64))
    }

    fn wait_for_buffer_ahead(&self, min_ahead: usize) {
        let (lock, _notify) = &*self.state;
        let deadline = std::time::Instant::now() + WAIT_DEADLINE;
        loop {
            let mut state = lock.blocking_lock();
            let buffer_len = state.base + state.buffer.len() as u64;
            let buffered_ahead = buffer_len.saturating_sub(self.pos) as usize;

            if buffered_ahead >= min_ahead || state.done || state.error.is_some() {
                return;
            }
            if std::time::Instant::now() >= deadline {
                state
                    .error
                    .get_or_insert_with(|| "stream timed out".to_string());
                state.done = true;
                return;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Upper bound for any single blocking wait on the download task.
const WAIT_DEADLINE: Duration = Duration::from_secs(45);

impl Read for StreamBuffer {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.pos == 0 {
            self.wait_for_prebuffer();
        }

        {
            let (lock, _) = &*self.state;
            let state = lock.blocking_lock();
            let buffer_len = state.base + state.buffer.len() as u64;
            let buffered_ahead = buffer_len.saturating_sub(self.pos) as usize;

            if buffered_ahead < MIN_BUFFER_AHEAD && !state.done && state.error.is_none() {
                drop(state);
                self.wait_for_buffer_ahead(MIN_BUFFER_AHEAD);
            }
        }

        // Main read loop:
        // 1. If data is available at current pos → copy into buf, advance pos, return
        // 2. If download is finished (done) → return 0 (EOF) or error
        // 3. Otherwise → wait for more data from the download task and retry
        let (lock, _notify) = &*self.state;
        let deadline = std::time::Instant::now() + WAIT_DEADLINE;
        loop {
            let mut state = lock.blocking_lock();

            if self.pos < state.base {
                return Err(IoError::other(
                    "stream position is behind the buffered window",
                ));
            }

            let current_len = state.base + state.buffer.len() as u64;

            // Serve data that was already buffered before surfacing a
            // mid-stream error, so a broken connection does not discard it.
            if self.pos < current_len {
                let available = (current_len - self.pos) as usize;
                let to_read = min(buf.len(), available);
                let start = (self.pos - state.base) as usize;
                buf[0..to_read].copy_from_slice(&state.buffer[start..start + to_read]);
                self.pos += to_read as u64;
                state.read_pos = self.pos;
                return Ok(to_read);
            }

            if let Some(err) = &state.error {
                return Err(IoError::other(err.clone()));
            }

            if state.done {
                return Ok(0);
            }

            if std::time::Instant::now() >= deadline {
                return Err(IoError::new(
                    std::io::ErrorKind::TimedOut,
                    "stream stalled: no data received",
                ));
            }

            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Seek for StreamBuffer {
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        let (lock, _notify) = &*self.state;
        let mut state = lock.blocking_lock();

        let len = state.base + state.buffer.len() as u64;
        let total = state.total_size.unwrap_or(len);

        let new_pos = match pos {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(p) => self.pos as i64 + p,
            SeekFrom::End(p) => total as i64 + p,
        };

        if new_pos < 0 {
            return Err(IoError::new(
                ErrorKind::InvalidInput,
                "Seek to negative position",
            ));
        }

        if (new_pos as u64) < state.base {
            return Err(IoError::new(
                ErrorKind::InvalidInput,
                "Seek behind the buffered window",
            ));
        }

        self.pos = new_pos as u64;
        state.read_pos = self.pos;
        Ok(self.pos)
    }
}
