//! Being a relay.
//!
//! Separated from the binary so an integration test can start one in-process
//! and drive it with the real client. The two halves agreeing with themselves
//! proves nothing; the thing worth testing is that they agree with each other.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::jam::{self, JamWrite, MAX_JAM_BYTES, SESSION_IDLE_SECS, credentials_from_bytes};
use crate::{Fetched, MAX_VALUE_BYTES, Stored};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

#[derive(Clone)]
struct Relay {
    token: Arc<String>,
    data_path: Arc<std::path::PathBuf>,
    values: Arc<Mutex<HashMap<String, Stored>>>,
    /// Live jam sessions, in memory only. They are ephemeral by nature — a
    /// shared listening session that outlives a relay restart is not a thing
    /// anyone wants back — so they are never written to disk.
    jams: Arc<Mutex<HashMap<String, JamEntry>>>,
}

/// One live jam on the relay: its join code, its current bytes, the version
/// that compare-and-swap turns on, and when it was last touched so it can be
/// reaped once abandoned.
struct JamEntry {
    code: String,
    bytes: Vec<u8>,
    version: u64,
    touched_at: u64,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Failed attempts allowed per window before a client is turned away.
const MAX_FAILED_ATTEMPTS: usize = 10;
/// Length of that window, in seconds.
const ATTEMPT_WINDOW_SECS: u64 = 60;
/// Most distinct clients tracked at once; beyond it new ones share the global
/// bucket, so the map cannot be grown without bound by spoofed sources.
const MAX_TRACKED_CLIENTS: usize = 4096;

type ClientKey = Option<std::net::IpAddr>;

/// Sliding-window counter of failed jam/bearer attempts, per client address.
/// `None` is the global bucket, used when the address is unknown.
#[derive(Default)]
struct AttemptLimiter {
    failures: HashMap<ClientKey, Vec<u64>>,
}

impl AttemptLimiter {
    fn prune(times: &mut Vec<u64>, now: u64) {
        times.retain(|t| now.saturating_sub(*t) < ATTEMPT_WINDOW_SECS);
    }

    /// Whether this client has used up its failed attempts for the window.
    fn blocked(&mut self, key: ClientKey, now: u64) -> bool {
        let Some(times) = self.failures.get_mut(&key) else {
            return false;
        };
        Self::prune(times, now);
        if times.is_empty() {
            self.failures.remove(&key);
            return false;
        }
        times.len() >= MAX_FAILED_ATTEMPTS
    }

    fn record_failure(&mut self, key: ClientKey, now: u64) {
        if self.failures.len() >= MAX_TRACKED_CLIENTS {
            self.failures.retain(|_, times| {
                Self::prune(times, now);
                !times.is_empty()
            });
        }
        let key = if self.failures.len() >= MAX_TRACKED_CLIENTS
            && !self.failures.contains_key(&key)
        {
            None
        } else {
            key
        };
        self.failures.entry(key).or_default().push(now);
    }
}

/// Turns away a client that keeps guessing at jam codes or the token. Only
/// failures count (401/404), so a guest polling a live jam is never limited.
/// Behind a reverse proxy every client shares the proxy's address, so the
/// limit is then effectively global.
async fn limit_attempts(
    State(limiter): State<Arc<Mutex<AttemptLimiter>>>,
    req: Request,
    next: Next,
) -> Response {
    let ip = req
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let now = now_secs();
    let blocked = limiter
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .blocked(ip, now);
    if blocked {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let response = next.run(req).await;
    if matches!(
        response.status(),
        StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND
    ) {
        limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_failure(ip, now);
    }
    response
}

/// Compare without giving away where the difference is.
///
/// A naive `==` returns as soon as two bytes differ, and the time that takes
/// leaks the length of the matching prefix. That is a real attack on a secret
/// reachable from the internet, and avoiding it costs four lines.
fn token_matches(expected: &str, given: &str) -> bool {
    let (a, b) = (expected.as_bytes(), given.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Longest key the store accepts, and how many distinct keys it will hold. The
/// token holder is trusted, but a buggy or hostile client looping over fresh
/// keys must not be able to grow memory and the state file without bound.
const MAX_KEY_LEN: usize = 128;
const MAX_KEYS: usize = 256;
/// Most live jam sessions held at once.
const MAX_JAMS: usize = 64;

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn authorised(relay: &Relay, headers: &HeaderMap) -> bool {
    // An empty configured token would otherwise accept `Authorization: Bearer `.
    if relay.token.is_empty() {
        return false;
    }
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|given| token_matches(&relay.token, given.trim()))
}

#[derive(serde::Deserialize)]
struct Have {
    /// Version the caller already holds. Absent means none.
    #[serde(default)]
    have: u64,
}

async fn read(
    State(relay): State<Relay>,
    Path(key): Path<String>,
    Query(q): Query<Have>,
    headers: HeaderMap,
) -> Response {
    if !authorised(&relay, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !valid_key(&key) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let values = relay.values.lock().unwrap_or_else(|e| e.into_inner());
    match values.get(&key) {
        None => (StatusCode::NOT_FOUND, Json(Fetched::Missing)).into_response(),
        // The caller is current: say so in a few hundred bytes rather than
        // sending back what it already has. A phone on mobile data notices.
        Some(stored) if stored.version == q.have => Json(Fetched::Unchanged).into_response(),
        Some(stored) => Json(Fetched::Value(stored.clone())).into_response(),
    }
}

async fn write(
    State(relay): State<Relay>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorised(&relay, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body.len() > MAX_VALUE_BYTES {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    if !valid_key(&key) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let stored = {
        let mut values = relay.values.lock().unwrap_or_else(|e| e.into_inner());
        if !values.contains_key(&key) && values.len() >= MAX_KEYS {
            return StatusCode::INSUFFICIENT_STORAGE.into_response();
        }
        let version = values.get(&key).map(|s| s.version).unwrap_or(0) + 1;
        let stored = Stored {
            version,
            written_at: now_secs(),
            bytes: body.to_vec(),
        };
        values.insert(key.clone(), stored.clone());
        let saved = persist(&relay.data_path, &values);
        (stored, saved)
    };
    let (stored, saved) = stored;
    eprintln!(
        "[relay] {key} <- {} bytes, now version {}{}",
        stored.bytes.len(),
        stored.version,
        if saved {
            ""
        } else {
            " (NOT PERSISTED — see warning above)"
        }
    );
    Json(stored).into_response()
}

/// The bearer code a jam request carries, if any.
fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_string())
}

/// Start a jam. Only the relay's owner does this — it is authorised by the
/// personal token, the same as any write — and it hands back an id and a short
/// join code to pass to the other listener.
async fn jam_create(State(relay): State<Relay>, headers: HeaderMap) -> Response {
    if !authorised(&relay, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Real randomness on the server; the id must not collide and the code is a
    // secret. `rand::random` rather than an Rng handle so the version's trait
    // churn does not reach in here.
    let id_bytes: [u8; 16] = std::array::from_fn(|_| rand::random::<u8>());
    let code_bytes: [u8; jam::CODE_LEN] = std::array::from_fn(|_| rand::random::<u8>());
    let session = credentials_from_bytes(&id_bytes, &code_bytes);

    let mut jams = relay.jams.lock().unwrap_or_else(|e| e.into_inner());
    // Creating one is the natural moment to sweep the abandoned ones, so the
    // map cannot grow without bound and no per-request scan is needed.
    let now = now_secs();
    jams.retain(|_, e| now.saturating_sub(e.touched_at) < SESSION_IDLE_SECS);
    // Bounded even for the token holder: each live jam can hold MAX_JAM_BYTES.
    if jams.len() >= MAX_JAMS {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    jams.insert(
        session.id.clone(),
        JamEntry {
            code: session.code.clone(),
            bytes: Vec::new(),
            version: 0,
            touched_at: now,
        },
    );
    eprintln!("[relay] jam {} opened", session.id);
    Json(session).into_response()
}

/// Read a jam's current state, saying which version is already held so an
/// unchanged poll costs almost nothing — the guest polls this a lot.
async fn jam_read(
    State(relay): State<Relay>,
    Path(id): Path<String>,
    Query(q): Query<Have>,
    headers: HeaderMap,
) -> Response {
    let Some(code) = bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let mut jams = relay.jams.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_secs();
    match jams.get_mut(&id) {
        // A gone session and a wrong code answer the same 404: a guesser must
        // not be able to tell "no such jam" from "wrong code for a real one".
        Some(e)
            if jam::code_matches(&e.code, &code)
                && now.saturating_sub(e.touched_at) < SESSION_IDLE_SECS =>
        {
            e.touched_at = now;
            if e.version == q.have {
                Json(Fetched::Unchanged).into_response()
            } else {
                Json(Fetched::Value(Stored {
                    version: e.version,
                    written_at: now,
                    bytes: e.bytes.clone(),
                }))
                .into_response()
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The version a write says it is based on, from `If-Match`. Absent means "I am
/// not guarding against a concurrent write" — allowed, but the app always sends
/// it, because not sending it is how two edits silently clobber each other.
fn if_match(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(axum::http::header::IF_MATCH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Write a jam's state, guarded by compare-and-swap. If `If-Match` names a
/// version other than the current one, someone wrote first: the write is
/// refused with the current version so the caller can re-read, re-apply, and
/// retry. This is what lets both people edit the queue without a lock.
async fn jam_write(
    State(relay): State<Relay>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(code) = bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if body.len() > MAX_JAM_BYTES {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let based_on = if_match(&headers);
    let now = now_secs();
    let mut jams = relay.jams.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = jams.get_mut(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !jam::code_matches(&entry.code, &code)
        || now.saturating_sub(entry.touched_at) >= SESSION_IDLE_SECS
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(based_on) = based_on
        && based_on != entry.version
    {
        // Not an error — the expected, healthy outcome of two people typing at
        // once. The caller re-reads and tries again.
        return Json(JamWrite::Conflict {
            current: entry.version,
        })
        .into_response();
    }
    entry.version += 1;
    entry.bytes = body.to_vec();
    entry.touched_at = now;
    Json(JamWrite::Stored {
        version: entry.version,
    })
    .into_response()
}

/// Written through a temporary file and renamed, so a crash mid-write leaves
/// the previous state rather than a truncated file that fails to parse on the
/// next start.
///
/// Returns whether it stuck. A silent failure here is the nastiest kind: the
/// value is already in memory and served happily, the write answers 200, and
/// only a restart reveals that nothing was ever saved -- by which point the
/// data is gone and there is no line anywhere saying why. So the caller logs
/// what this returns.
#[must_use]
fn persist(path: &std::path::Path, values: &HashMap<String, Stored>) -> bool {
    let Ok(json) = serde_json::to_vec(values) else {
        return false;
    };
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, &json) {
        eprintln!(
            "[relay] WARNING: could not write state to {}: {e}",
            tmp.display()
        );
        return false;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        eprintln!("[relay] WARNING: could not replace {}: {e}", path.display());
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

fn load(path: &std::path::Path) -> HashMap<String, Stored> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The relay, ready to be served.
///
/// `token` is the shared secret and `data_path` is where values are kept
/// across restarts. Both are validated by the caller -- a library should not
/// exit the process over a short string.
pub fn router(token: impl Into<String>, data_path: impl Into<std::path::PathBuf>) -> Router {
    let data_path = data_path.into();
    let values = load(&data_path);
    let relay = Relay {
        token: Arc::new(token.into()),
        data_path: Arc::new(data_path),
        values: Arc::new(Mutex::new(values)),
        jams: Arc::new(Mutex::new(HashMap::new())),
    };
    let limiter = Arc::new(Mutex::new(AttemptLimiter::default()));
    // Jam sessions: owner opens one, then both listeners read and write it
    // by its short code. A separate namespace with separate auth, so a
    // colleague's code reaches the jam and nothing else. Failed attempts are
    // rate limited so a join code cannot be brute-forced.
    let jam_routes = Router::new()
        .route("/v1/jam", post(jam_create))
        .route("/v1/jam/{id}", get(jam_read).put(jam_write))
        .layer(middleware::from_fn_with_state(limiter, limit_attempts));
    Router::new()
        .route("/v1/state/{key}", get(read).put(write))
        .merge(jam_routes)
        // Liveness, unauthenticated on purpose: it says nothing about the data
        // and lets a proxy or a container runtime check the process without
        // holding the secret.
        .route("/healthz", get(|| async { "ok" }))
        .with_state(relay)
}

/// How many values are already stored, for a line on startup.
pub fn stored_count(data_path: &std::path::Path) -> usize {
    load(data_path).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_blocks_after_max_failures_and_recovers() {
        let mut l = AttemptLimiter::default();
        let ip: ClientKey = Some("10.0.0.1".parse().unwrap());
        for _ in 0..MAX_FAILED_ATTEMPTS {
            assert!(!l.blocked(ip, 100));
            l.record_failure(ip, 100);
        }
        assert!(l.blocked(ip, 100));
        // Another client is unaffected.
        assert!(!l.blocked(Some("10.0.0.2".parse().unwrap()), 100));
        // Once the window has passed, the client is let back in.
        assert!(!l.blocked(ip, 100 + ATTEMPT_WINDOW_SECS));
    }

    #[test]
    fn limiter_uses_a_global_bucket_without_an_address() {
        let mut l = AttemptLimiter::default();
        for _ in 0..MAX_FAILED_ATTEMPTS {
            l.record_failure(None, 5);
        }
        assert!(l.blocked(None, 5));
    }

    /// The comparison must not finish early on the first differing byte —
    /// that timing is what tells an attacker how much of the secret they have
    /// right.
    #[test]
    fn token_comparison_does_not_short_circuit() {
        assert!(token_matches(
            "correct horse battery",
            "correct horse battery"
        ));
        assert!(!token_matches(
            "correct horse battery",
            "correct horse batterX"
        ));
        assert!(!token_matches("correct horse battery", "correct"));
        assert!(!token_matches("", "x"));
        assert!(token_matches("", ""));
    }

    #[test]
    fn a_bearer_header_is_required_and_must_match() {
        let relay = Relay {
            token: Arc::new("a-long-enough-secret".to_string()),
            data_path: Arc::new(std::path::PathBuf::from("/tmp/unused")),
            values: Arc::new(Mutex::new(HashMap::new())),
            jams: Arc::new(Mutex::new(HashMap::new())),
        };
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(axum::http::header::AUTHORIZATION, v.parse().unwrap());
            h
        };
        assert!(authorised(&relay, &with("Bearer a-long-enough-secret")));
        // Tolerates the whitespace a copy-paste leaves behind.
        assert!(authorised(&relay, &with("Bearer a-long-enough-secret ")));
        assert!(!authorised(&relay, &with("Bearer wrong")));
        assert!(!authorised(&relay, &with("a-long-enough-secret")));
        assert!(!authorised(&relay, &HeaderMap::new()));
    }

    /// A restart must not lose what a device published, and a half-written
    /// file must never be read back as the truth.
    #[test]
    fn values_survive_a_restart() {
        let dir = std::env::temp_dir().join("kopuz-relay-persist-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("state.json");
        let _ = std::fs::remove_file(&path);

        let mut values = HashMap::new();
        values.insert(
            "mixes".to_string(),
            Stored {
                version: 3,
                written_at: 1_700_000_000,
                bytes: b"payload".to_vec(),
            },
        );
        assert!(persist(&path, &values), "a good path must persist");
        assert_eq!(load(&path), values);
        // No temporary left behind to be mistaken for the real thing.
        assert!(!path.with_extension("tmp").exists());

        // An unreadable file starts empty rather than refusing to start.
        std::fs::write(&path, b"not json").unwrap();
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
