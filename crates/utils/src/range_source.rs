//! HTTP Range-backed seekable byte source.
//!
//! Used for YouTube Music (and any other URL where the server returns
//! `Accept-Ranges: bytes`). Unlike [`crate::stream_buffer::StreamBuffer`],
//! this never downloads the file linearly — every miss in the chunk
//! cache becomes a `Range: bytes=N-M` request. Symphonia can seek
//! freely: to the end (Matroska Cues), to scrub targets, anywhere.
//!
//! Architecture:
//! - A small LRU cache of 512 KiB windows (the window at offset 0 is pinned),
//!   so the head, the tail Cues and the current position coexist without
//!   refetching. symphonia's WebM probe reads head -> Cues -> head again.
//! - One process-wide HTTP client, so connections to googlevideo are pooled
//!   and reused across tracks (no fresh TCP+TLS per track).
//! - `seek()` is a constant-time pointer move.
//! - `read()` fetches a fresh window only when `pos` falls outside all
//!   cached windows. Sequential playback stays inside the window 90%+ of
//!   the time.
//! - HTTP calls happen via `reqwest::blocking` inside whatever thread is
//!   calling `Read::read` — callers MUST already be on a blocking-friendly
//!   thread (`spawn_blocking` or similar).
//!
//! `byte_len()` is determined once upfront from the `Content-Range` of the
//! first chunk fetch (no separate size probe). If the server doesn't include
//! it, we fall back to a `Range: bytes=0-0` probe. If both fail, this source
//! can't be constructed.

use std::collections::HashMap;
use std::io::{Error as IoError, ErrorKind, Read, Result as IoResult, Seek, SeekFrom};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const CHUNK: usize = 512 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Max cached windows: head (pinned) + tail Cues + current position + spare.
const CACHE_SLOTS: usize = 4;

/// Re-resolves a fresh stream URL when the current one stops working (a
/// googlevideo URL 403s once it expires mid-track). Returns the new URL, or
/// `None` if it can't be refreshed. Called from the playback thread, so it may
/// block briefly.
pub type ReResolver = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// Process-wide clients (one per user agent) so TCP/TLS connections are
/// pooled and reused across tracks.
fn shared_client(ua: String) -> IoResult<reqwest::blocking::Client> {
    static CLIENTS: OnceLock<Mutex<HashMap<String, reqwest::blocking::Client>>> = OnceLock::new();
    let mut map = CLIENTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(c) = map.get(&ua) {
        return Ok(c.clone());
    }
    let client = reqwest::blocking::Client::builder()
        .tcp_nodelay(true)
        .user_agent(ua.clone())
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(IoError::other)?;
    map.insert(ua, client.clone());
    Ok(client)
}

/// Parsed `Content-Range: bytes START-END/TOTAL` header value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ContentRange {
    start: u64,
    end: u64,
    /// `None` when the server sent `*` (unknown length).
    total: Option<u64>,
}

fn parse_content_range(s: &str) -> Option<ContentRange> {
    let rest = s.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.trim().split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        t => {
            let n: u64 = t.parse().ok()?;
            if n <= end {
                return None;
            }
            Some(n)
        }
    };
    Some(ContentRange { start, end, total })
}

struct CachedChunk {
    start: u64,
    data: Vec<u8>,
    last_used: u64,
}

/// Small LRU of byte windows. The chunk starting at 0 is never evicted.
struct ChunkCache {
    slots: Vec<CachedChunk>,
    tick: u64,
}

impl ChunkCache {
    fn new() -> Self {
        Self {
            slots: Vec::with_capacity(CACHE_SLOTS),
            tick: 0,
        }
    }

    /// Index of a cached chunk containing `pos`, marking it most-recently used.
    fn find(&mut self, pos: u64) -> Option<usize> {
        let i = self.slots.iter().position(|c| {
            !c.data.is_empty() && pos >= c.start && pos < c.start + c.data.len() as u64
        })?;
        self.tick += 1;
        self.slots[i].last_used = self.tick;
        Some(i)
    }

    fn insert(&mut self, start: u64, data: Vec<u8>) {
        self.tick += 1;
        let chunk = CachedChunk {
            start,
            data,
            last_used: self.tick,
        };
        if let Some(i) = self.slots.iter().position(|c| c.start == start) {
            self.slots[i] = chunk;
            return;
        }
        if self.slots.len() >= CACHE_SLOTS {
            let victim = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, c)| c.start != 0)
                .min_by_key(|(_, c)| c.last_used)
                .map(|(i, _)| i);
            match victim {
                Some(i) => {
                    self.slots.swap_remove(i);
                }
                None => return,
            }
        }
        self.slots.push(chunk);
    }
}

pub struct RangeStreamSource {
    url: String,
    client: reqwest::blocking::Client,
    total_size: u64,
    pos: u64,
    cache: ChunkCache,
    reresolve: Option<ReResolver>,
}

impl RangeStreamSource {
    /// Fetch the first chunk (`bytes=0-CHUNK-1`) and take the total size from
    /// its `Content-Range`, saving a separate size-probe round trip. Only if
    /// the header is missing do we fall back to a `Range: bytes=0-0` probe.
    /// Returns the source positioned at byte 0 with the head chunk cached.
    /// `reresolve`, when provided, is called to fetch a fresh URL if a Range
    /// request later fails (URL expiry).
    pub fn new(
        url: String,
        user_agent: Option<String>,
        reresolve: Option<ReResolver>,
    ) -> IoResult<Self> {
        let ua =
            user_agent.unwrap_or_else(|| concat!("Kopuz/", env!("CARGO_PKG_VERSION")).to_string());
        let client = shared_client(ua)?;

        let resp = client
            .get(&url)
            .header("Range", format!("bytes=0-{}", CHUNK - 1))
            .send()
            .map_err(IoError::other)?;
        let status = resp.status();
        if !status.is_success() {
            // The very first request for a track. If this fails, nothing about
            // the track plays — worth saying out loud rather than only handing
            // an io::Error upward into silence.
            tracing::warn!("[range] opening fetch refused with HTTP {status} — track cannot start");
            return Err(IoError::other(format!("range probe HTTP {status}")));
        }
        let range_total = (status.as_u16() == 206)
            .then(|| header_content_range(&resp))
            .flatten()
            .filter(|r| r.start == 0)
            .and_then(|r| r.total);

        let mut cache = ChunkCache::new();
        let total_size = match range_total {
            Some(total) => {
                let bytes = resp.bytes().map_err(IoError::other)?;
                cache.insert(0, bytes.to_vec());
                total
            }
            None => {
                // No usable Content-Range: drop this response and use the
                // classic one-byte probe.
                drop(resp);
                let probe = client
                    .get(&url)
                    .header("Range", "bytes=0-0")
                    .send()
                    .map_err(IoError::other)?;
                if !probe.status().is_success() {
                    let st = probe.status();
                    tracing::warn!("[range] opening probe refused with HTTP {st}");
                    return Err(IoError::other(format!("range probe HTTP {st}")));
                }
                parse_total_size(&probe).ok_or_else(|| {
                    IoError::other("server didn't expose total size on range probe")
                })?
            }
        };

        Ok(Self {
            url,
            client,
            total_size,
            pos: 0,
            cache,
            reresolve,
        })
    }

    pub fn total_size(&self) -> u64 {
        self.total_size
    }

    fn fetch_chunk(&mut self, start: u64) -> IoResult<()> {
        let end = (start + CHUNK as u64 - 1).min(self.total_size - 1);
        let mut reresolved = false;
        loop {
            let result = self
                .client
                .get(&self.url)
                .header("Range", format!("bytes={start}-{end}"))
                .send();
            match result {
                Ok(resp) if resp.status().is_success() && body_starts_at(&resp, start) => {
                    let bytes = resp.bytes().map_err(IoError::other)?;
                    self.cache.insert(start, bytes.to_vec());
                    return Ok(());
                }
                other => {
                    // This whole path used to be silent. The errors are
                    // descriptive and they propagate correctly, but nothing ever
                    // wrote them anywhere: on Windows the app has no console, so
                    // a track that refused to play left no trace at all and the
                    // log showed only the resolver happily handing out URLs. Two
                    // separate investigations stalled here.
                    let desc = match &other {
                        Ok(resp) => format!("HTTP {}", resp.status()),
                        Err(e) => e.to_string(),
                    };
                    // First failure (commonly a 403 from an expired googlevideo
                    // URL): try to re-resolve a fresh URL once and retry, so a
                    // mid-track URL expiry recovers instead of killing playback.
                    let fresh = if !reresolved {
                        self.reresolve.as_ref().and_then(|rr| rr())
                    } else {
                        None
                    };
                    if let Some(new_url) = fresh {
                        tracing::warn!(
                            "[range] {start}-{end} {desc} — re-resolving once and retrying"
                        );
                        self.url = new_url;
                        reresolved = true;
                        continue;
                    }
                    // Distinguish "never had a second chance" from "the second
                    // chance failed too" — they point at different causes.
                    if reresolved {
                        tracing::warn!(
                            "[range] {start}-{end} {desc} — failed again after re-resolve, giving up"
                        );
                    } else {
                        tracing::warn!(
                            "[range] {start}-{end} {desc} — no re-resolver available, giving up"
                        );
                    }
                    return Err(IoError::other(format!("range fetch {start}-{end} {desc}")));
                }
            }
        }
    }
}

impl Read for RangeStreamSource {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.pos >= self.total_size {
            return Ok(0);
        }
        let idx = match self.cache.find(self.pos) {
            Some(i) => i,
            None => {
                self.fetch_chunk(self.pos)?;
                match self.cache.find(self.pos) {
                    Some(i) => i,
                    None => return Ok(0),
                }
            }
        };
        let chunk = &self.cache.slots[idx];
        let offset = (self.pos - chunk.start) as usize;
        let available = chunk.data.len() - offset;
        let to_copy = available.min(buf.len());
        buf[..to_copy].copy_from_slice(&chunk.data[offset..offset + to_copy]);
        self.pos += to_copy as u64;
        Ok(to_copy)
    }
}

impl Seek for RangeStreamSource {
    fn seek(&mut self, p: SeekFrom) -> IoResult<u64> {
        let new_pos: i64 = match p {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(n) => self.pos as i64 + n,
            SeekFrom::End(n) => self.total_size as i64 + n,
        };
        if new_pos < 0 {
            return Err(IoError::new(
                ErrorKind::InvalidInput,
                "seek to negative position",
            ));
        }
        self.pos = new_pos as u64;
        Ok(self.pos)
    }
}

/// Whether a successful response body really begins at byte `start`. A server that ignores
/// `Range` answers 200 with the whole file, which is only valid as the window at offset 0;
/// caching it under any other offset would feed the decoder the wrong bytes.
fn body_starts_at(resp: &reqwest::blocking::Response, start: u64) -> bool {
    if resp.status().as_u16() == 206 {
        header_content_range(resp).is_none_or(|r| r.start == start)
    } else {
        start == 0
    }
}

fn header_content_range(resp: &reqwest::blocking::Response) -> Option<ContentRange> {
    parse_content_range(resp.headers().get("content-range")?.to_str().ok()?)
}

fn parse_total_size(resp: &reqwest::blocking::Response) -> Option<u64> {
    // Prefer Content-Range: "bytes 0-0/12345" — the part after '/' is the
    // total. Fall back to Content-Length only if Range wasn't honoured (in
    // which case the server gave us the whole body, and Content-Length is
    // the full file size).
    if let Some(r) = header_content_range(resp)
        && let Some(total) = r.total
    {
        return Some(total);
    }
    resp.content_length()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range() {
        let r = parse_content_range("bytes 0-524287/12345678").unwrap();
        assert_eq!((r.start, r.end, r.total), (0, 524287, Some(12345678)));
        assert_eq!(parse_content_range("bytes 5-9/*").unwrap().total, None);
    }

    #[test]
    fn rejects_bad_content_range() {
        for s in [
            "",
            "bytes",
            "bytes 0-9",
            "bytes a-b/10",
            "bytes 9-0/10",
            "bytes 0-9/5",
            "items 0-9/10",
        ] {
            assert!(parse_content_range(s).is_none(), "{s}");
        }
    }

    fn data(n: usize) -> Vec<u8> {
        vec![1; n]
    }

    #[test]
    fn cache_finds_by_position() {
        let mut c = ChunkCache::new();
        c.insert(0, data(10));
        c.insert(100, data(10));
        assert!(c.find(5).is_some());
        assert!(c.find(10).is_none());
        assert!(c.find(109).is_some());
        assert!(c.find(110).is_none());
    }

    #[test]
    fn cache_evicts_lru_but_keeps_chunk_zero() {
        let mut c = ChunkCache::new();
        c.insert(0, data(10));
        c.insert(100, data(10));
        c.insert(200, data(10));
        c.insert(300, data(10));
        c.find(100); // 200 is now the least recently used non-pinned chunk
        c.insert(400, data(10));
        assert_eq!(c.slots.len(), CACHE_SLOTS);
        assert!(c.find(0).is_some());
        assert!(c.find(100).is_some());
        assert!(c.find(200).is_none());
        assert!(c.find(300).is_some());
        assert!(c.find(400).is_some());
    }

    #[test]
    fn cache_pinned_chunk_survives_many_inserts() {
        let mut c = ChunkCache::new();
        for i in 0..10u64 {
            c.insert(i * 100, data(10));
        }
        assert!(c.find(0).is_some());
        assert!(c.slots.len() <= CACHE_SLOTS);
    }

    #[test]
    fn cache_same_start_replaces() {
        let mut c = ChunkCache::new();
        c.insert(50, data(5));
        c.insert(50, data(8));
        assert_eq!(c.slots.len(), 1);
        assert!(c.find(57).is_some());
    }
}
