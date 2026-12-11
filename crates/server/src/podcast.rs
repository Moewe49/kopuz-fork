//! Network side of podcasts: fetching feeds and chapters with hard limits,
//! downloading episodes, and the two orchestration entry points the UI calls
//! (`subscribe`, `refresh_feed`). Parsing and merging are pure and live in
//! `reader::podcast`; this module only adds I/O.
//!
//! Hard rules (the feed is hostile input):
//! * only `http`/`https`, URLs checked with `reader::podcast::url_policy` BEFORE
//!   any request, and again for every redirect target;
//! * no cookies, no `Authorization`, no credentials of any kind are ever sent
//!   (the client is separate from the YouTube/Jellyfin ones); a fixed
//!   `User-Agent: Kopuz/<version>`;
//! * every response body is read in chunks and abandoned the moment it exceeds the
//!   limit — a missing or lying `Content-Length` must not matter;
//! * every request has a total timeout;
//! * downloads go to `<name>.part` and are renamed only when complete; failures
//!   remove the `.part` file.
//!
//! Work packages: `SP-S1` (client + fetch), `SP-S2` (download), `SP-S3` (subscribe/refresh/chapters).

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use config::podcast::{Chapter, Episode, Subscription};
use config::spoken::SpokenSettings;
use reader::podcast::chapters::parse_chapters_json;
use reader::podcast::feed::{FeedError, FeedLimits, parse_feed};
use reader::podcast::merge::{
    Validators, apply_failure, apply_not_modified, apply_refresh, merge_episodes,
    subscription_from_feed,
};
use reader::podcast::url_policy::{UrlError, check_media_url, normalize_feed_url};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchLimits {
    /// Body larger than this -> `FetchError::TooLarge`.
    pub max_bytes: usize,
    /// Whole request (connect + headers + body).
    pub timeout: Duration,
    /// Redirects followed.
    pub max_redirects: usize,
}

impl FetchLimits {
    /// RSS/Atom feeds: 5 MiB, 20 s, 5 redirects.
    pub fn feed() -> Self {
        Self {
            max_bytes: 5 * 1024 * 1024,
            timeout: Duration::from_secs(20),
            max_redirects: 5,
        }
    }

    /// Chapters JSON: 512 KiB, 15 s, 3 redirects.
    pub fn chapters() -> Self {
        Self {
            max_bytes: 512 * 1024,
            timeout: Duration::from_secs(15),
            max_redirects: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    InvalidUrl(UrlError),
    /// Non-success status other than 304.
    Status(u16),
    TooLarge,
    Timeout,
    /// Connection problems, bad redirect target, I/O errors while writing a download.
    Network(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    /// Server answered 304 to our validators.
    NotModified,
    Fetched {
        body: Vec<u8>,
        /// `ETag` / `Last-Modified` of THIS response (for the next conditional request).
        validators: Validators,
        /// URL after redirects.
        final_url: String,
    },
}

/// Redirects the client itself follows (hard cap; `FetchLimits::max_redirects` is
/// informational because reqwest fixes the policy per client).
const CLIENT_MAX_REDIRECTS: usize = 5;
/// Connect timeout of the client; downloads also use it between chunks.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest `ETag` / `Last-Modified` value we keep.
const MAX_VALIDATOR_LEN: usize = 512;

/// The shared podcast HTTP client: `User-Agent: Kopuz/<CARGO_PKG_VERSION>`, no cookie
/// store, no default auth headers, redirect policy that follows at most 5 redirects and
/// only to `http`/`https` URLs that pass `check_media_url` (anything else ends the
/// request with `FetchError::Network`). Per-request limits are applied in the fetch
/// functions, not here.
pub fn build_client() -> Result<reqwest::Client, FetchError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= CLIENT_MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        match check_media_url(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(_) => attempt.error("redirect target rejected"),
        }
    });
    reqwest::Client::builder()
        .user_agent(concat!("Kopuz/", env!("CARGO_PKG_VERSION")))
        .redirect(policy)
        // Do not tell the next host where we came from.
        .referer(false)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|e| FetchError::Network(e.without_url().to_string()))
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUrl(e) => write!(f, "invalid URL ({e:?})"),
            Self::Status(code) => write!(f, "server answered HTTP {code}"),
            Self::TooLarge => f.write_str("response too large"),
            Self::Timeout => f.write_str("request timed out"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
        }
    }
}

fn map_reqwest_error(e: reqwest::Error) -> FetchError {
    if e.is_timeout() {
        FetchError::Timeout
    } else {
        // `without_url`: the URL may carry a private token in its query string.
        FetchError::Network(e.without_url().to_string())
    }
}

/// An ASCII header value we are willing to store and send back.
fn header_validator(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    let v = headers.get(name)?.to_str().ok()?.trim();
    (!v.is_empty() && v.len() <= MAX_VALIDATOR_LEN).then(|| v.to_string())
}

/// GETs `url` (checked with `check_media_url` first -> `InvalidUrl`). Sends
/// `If-None-Match` / `If-Modified-Since` when `validators` has them; 304 ->
/// `NotModified`. Other non-2xx -> `Status(code)`. Reads the body in chunks and returns
/// `TooLarge` as soon as `limits.max_bytes` is exceeded (also when `Content-Length`
/// already announces more, in which case the body is not read at all). `limits.timeout`
/// covers the whole request -> `Timeout`.
pub async fn fetch_limited(
    client: &reqwest::Client,
    url: &str,
    validators: &Validators,
    limits: &FetchLimits,
) -> Result<FetchOutcome, FetchError> {
    let url = check_media_url(url).map_err(FetchError::InvalidUrl)?;
    tokio::time::timeout(
        limits.timeout,
        fetch_inner(client, &url, validators, limits.max_bytes),
    )
    .await
    .map_err(|_| FetchError::Timeout)?
}

async fn fetch_inner(
    client: &reqwest::Client,
    url: &str,
    validators: &Validators,
    max_bytes: usize,
) -> Result<FetchOutcome, FetchError> {
    use reqwest::header::{HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH};

    let mut request = client.get(url);
    // A stored validator that is not a valid header value is simply not sent.
    if let Some(v) = validators
        .etag
        .as_deref()
        .and_then(|v| HeaderValue::from_str(v).ok())
    {
        request = request.header(IF_NONE_MATCH, v);
    }
    if let Some(v) = validators
        .last_modified
        .as_deref()
        .and_then(|v| HeaderValue::from_str(v).ok())
    {
        request = request.header(IF_MODIFIED_SINCE, v);
    }
    let mut response = request.send().await.map_err(map_reqwest_error)?;

    let status = response.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(FetchOutcome::NotModified);
    }
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    let announced = response.content_length();
    if announced.is_some_and(|n| n > max_bytes as u64) {
        return Err(FetchError::TooLarge);
    }

    let validators = Validators {
        etag: header_validator(response.headers(), reqwest::header::ETAG),
        last_modified: header_validator(response.headers(), reqwest::header::LAST_MODIFIED),
    };
    let final_url = response.url().to_string();

    // Capacity follows the (already limit-checked) announcement, never more than the limit.
    let capacity = announced.map_or(0, |n| n as usize).min(max_bytes);
    let mut body: Vec<u8> = Vec::with_capacity(capacity);
    while let Some(chunk) = response.chunk().await.map_err(map_reqwest_error)? {
        if body.len() + chunk.len() > max_bytes {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(FetchOutcome::Fetched {
        body,
        validators,
        final_url,
    })
}

/// Downloads `url` to `dest` (parent directories are created). Streams into
/// `<dest>.part`, calls `on_progress(bytes_so_far, total_if_known)` at most every
/// 256 KiB and at the end, renames to `dest` on success and returns the byte count.
/// More than `max_bytes` (by `Content-Length` or by counting) -> `TooLarge`; any error
/// removes the `.part` file and leaves an existing `dest` untouched. No overall
/// timeout (episodes are big) but a 30 s timeout for connecting and between chunks.
pub async fn download_enclosure(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max_bytes: u64,
    on_progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<u64, FetchError> {
    use tokio::io::AsyncWriteExt;

    let url = check_media_url(url).map_err(FetchError::InvalidUrl)?;
    let part = part_path(dest)?;

    let mut response = tokio::time::timeout(IDLE_TIMEOUT, client.get(&url).send())
        .await
        .map_err(|_| FetchError::Timeout)?
        .map_err(map_reqwest_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    let total = response.content_length();
    if total.is_some_and(|n| n > max_bytes) {
        return Err(FetchError::TooLarge);
    }

    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await.map_err(io_error)?;
    }
    // Declared before the file so the file is closed before the guard removes it.
    let mut guard = PartGuard {
        path: part.clone(),
        armed: true,
    };
    let mut file = tokio::fs::File::create(&part).await.map_err(io_error)?;

    let mut done: u64 = 0;
    let mut last_reported: u64 = 0;
    loop {
        let chunk = tokio::time::timeout(IDLE_TIMEOUT, response.chunk())
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(map_reqwest_error)?;
        let Some(chunk) = chunk else { break };
        done += chunk.len() as u64;
        if done > max_bytes {
            return Err(FetchError::TooLarge);
        }
        file.write_all(&chunk).await.map_err(io_error)?;
        if done - last_reported >= PROGRESS_STEP {
            last_reported = done;
            on_progress(done, total);
        }
    }
    file.flush().await.map_err(io_error)?;
    drop(file);
    tokio::fs::rename(&part, dest).await.map_err(io_error)?;
    guard.armed = false;
    on_progress(done, total);
    Ok(done)
}

/// Silence tolerated while connecting and between two chunks of a download.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Progress is reported at most this often (bytes).
const PROGRESS_STEP: u64 = 256 * 1024;

fn io_error(e: std::io::Error) -> FetchError {
    FetchError::Network(format!("file error: {e}"))
}

/// `<dest>.part`, derived only from the caller's destination name (which must be a
/// plain file name from `reader::podcast::paths`) — never from the server or the URL.
fn part_path(dest: &Path) -> Result<std::path::PathBuf, FetchError> {
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| reader::podcast::paths::is_plain_file_name(n))
        .ok_or_else(|| FetchError::Network("destination is not a plain file name".into()))?;
    Ok(dest.with_file_name(format!("{name}.part")))
}

/// Removes the `.part` file when the download ends early (error or cancelled future).
struct PartGuard {
    path: std::path::PathBuf,
    armed: bool,
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SubscribeError {
    /// Feed URL rejected by `normalize_feed_url`.
    InvalidUrl(UrlError),
    Fetch(FetchError),
    /// Fetched, but not a usable feed (`NotAFeed`, `Empty`, `Malformed`, `TooLarge`).
    Feed(FeedError),
    /// 304 on a first fetch (server ignored the absent validators).
    UnexpectedNotModified,
}

fn feed_limits(max_episodes: usize) -> FeedLimits {
    FeedLimits {
        max_episodes,
        ..FeedLimits::default()
    }
}

fn describe_feed_error(e: &FeedError) -> String {
    match e {
        FeedError::TooLarge => "feed too large".into(),
        FeedError::Empty => "feed is empty".into(),
        FeedError::NotAFeed => "not an RSS/Atom feed".into(),
        FeedError::Malformed(msg) => format!("malformed feed: {msg}"),
    }
}

/// First subscription to `url`: `normalize_feed_url`, `fetch_limited` (no validators,
/// `FetchLimits::feed()`), `parse_feed` (default limits, `max_episodes` from
/// `settings.max_episodes_per_feed`), `subscription_from_feed` (+ the response's
/// validators stored via `apply_refresh`) and the episodes
/// (`merge_episodes(&[], &feed.episodes, &HashSet::new(), max)`).
pub async fn subscribe(
    client: &reqwest::Client,
    url: &str,
    settings: &SpokenSettings,
    now: u64,
) -> Result<(Subscription, Vec<Episode>), SubscribeError> {
    let feed_url = normalize_feed_url(url).map_err(SubscribeError::InvalidUrl)?;
    let outcome = fetch_limited(
        client,
        &feed_url,
        &Validators::default(),
        &FetchLimits::feed(),
    )
    .await
    .map_err(SubscribeError::Fetch)?;
    let FetchOutcome::Fetched {
        body, validators, ..
    } = outcome
    else {
        return Err(SubscribeError::UnexpectedNotModified);
    };
    let max = settings.max_episodes_per_feed;
    let feed = parse_feed(&body, &feed_limits(max)).map_err(SubscribeError::Feed)?;
    let sub = apply_refresh(
        &subscription_from_feed(&feed_url, &feed, now),
        &feed,
        validators,
        now,
    );
    let merged = merge_episodes(&[], &feed.episodes, &HashSet::new(), max);
    Ok((sub, merged.episodes))
}

#[derive(Debug, Clone, PartialEq)]
pub enum RefreshOutcome {
    Updated {
        subscription: Subscription,
        /// The merged list, newest first.
        episodes: Vec<Episode>,
        /// Ids of episodes that were not there before (for notifications / auto download).
        new_ids: Vec<String>,
    },
    /// 304: only `subscription` changes (`apply_not_modified`).
    NotModified { subscription: Subscription },
    /// Fetch or parse failed: `subscription` is `apply_failure(sub, now)`; the stored
    /// episodes stay as they are.
    Failed {
        subscription: Subscription,
        error: String,
    },
}

/// Refreshes one subscription with its stored validators (`sub.etag`, `sub.last_modified`).
/// `protected` = ids that must survive the episode limit (downloaded/started).
/// Never panics and never returns an error type: failures become `Failed`.
pub async fn refresh_feed(
    client: &reqwest::Client,
    sub: &Subscription,
    existing: &[Episode],
    protected: &HashSet<String>,
    settings: &SpokenSettings,
    now: u64,
) -> RefreshOutcome {
    let validators = Validators {
        etag: sub.etag.clone(),
        last_modified: sub.last_modified.clone(),
    };
    let failed = |error: String| RefreshOutcome::Failed {
        subscription: apply_failure(sub, now),
        error,
    };
    let outcome =
        match fetch_limited(client, &sub.feed_url, &validators, &FetchLimits::feed()).await {
            Ok(outcome) => outcome,
            Err(e) => return failed(e.to_string()),
        };
    let FetchOutcome::Fetched {
        body,
        validators: fresh_validators,
        ..
    } = outcome
    else {
        return RefreshOutcome::NotModified {
            subscription: apply_not_modified(sub, now),
        };
    };
    let max = settings.max_episodes_per_feed;
    let feed = match parse_feed(&body, &feed_limits(max)) {
        Ok(feed) => feed,
        Err(e) => return failed(describe_feed_error(&e)),
    };
    let merged = merge_episodes(existing, &feed.episodes, protected, max);
    RefreshOutcome::Updated {
        subscription: apply_refresh(sub, &feed, fresh_validators, now),
        episodes: merged.episodes,
        new_ids: merged.new_ids,
    }
}

/// Fetches and parses a chapters file (`FetchLimits::chapters()`); empty on any error.
pub async fn fetch_chapters(client: &reqwest::Client, url: &str) -> Vec<Chapter> {
    match fetch_limited(
        client,
        url,
        &Validators::default(),
        &FetchLimits::chapters(),
    )
    .await
    {
        Ok(FetchOutcome::Fetched { body, .. }) => parse_chapters_json(&body),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    // ---- tiny scripted HTTP server -------------------------------------------

    /// Serves `responses` one connection each, in order, then stops. Each element is
    /// the COMPLETE raw response (status line, headers, blank line, body).
    struct TestServer {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl TestServer {
        fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn read_request(stream: &mut TcpStream) -> String {
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn serve(responses: Vec<Vec<u8>>) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        std::thread::spawn(move || {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                log.lock().unwrap().push(read_request(&mut stream));
                let _ = stream.write_all(&response);
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        TestServer { base, requests }
    }

    /// A server that accepts a connection and then says nothing for `secs`.
    fn serve_hanging(secs: u64) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(secs));
            }
        });
        TestServer {
            base,
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn http(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\n").into_bytes();
        for (k, v) in headers {
            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        );
        out.extend_from_slice(body);
        out
    }

    /// No Content-Length: the body ends when the connection closes.
    fn http_unsized(status: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n").into_bytes();
        out.extend_from_slice(body);
        out
    }

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Show</title>
        <item><title>One</title><guid>g1</guid><pubDate>Mon, 02 Jan 2006 15:04:05 +0000</pubDate><enclosure url="https://cdn.example.com/1.mp3" type="audio/mpeg"/></item>
        <item><title>Two</title><guid>g2</guid><pubDate>Tue, 03 Jan 2006 15:04:05 +0000</pubDate><enclosure url="https://cdn.example.com/2.mp3" type="audio/mpeg"/></item>
        </channel></rss>"#;

    fn client() -> reqwest::Client {
        build_client().expect("client")
    }

    fn quick() -> FetchLimits {
        FetchLimits {
            max_bytes: 1000,
            timeout: Duration::from_secs(5),
            max_redirects: 5,
        }
    }

    // ---- helper self-test (passes now) ---------------------------------------

    #[test]
    fn test_server_helper_serves_scripted_responses() {
        let server = serve(vec![http("200 OK", &[("X-A", "b")], b"hello")]);
        let mut s = TcpStream::connect(server.base.trim_start_matches("http://")).unwrap();
        s.write_all(b"GET /x HTTP/1.1\r\nHost: t\r\n\r\n").unwrap();
        let mut got = String::new();
        s.read_to_string(&mut got).unwrap();
        assert!(got.starts_with("HTTP/1.1 200 OK"));
        assert!(got.ends_with("hello"));
        assert!(server.requests()[0].starts_with("GET /x"));
    }

    #[test]
    fn fetch_limits_presets() {
        assert_eq!(FetchLimits::feed().max_bytes, 5 * 1024 * 1024);
        assert_eq!(FetchLimits::chapters().max_bytes, 512 * 1024);
    }

    // ---- SP-S1 fetch -----------------------------------------------------------

    #[tokio::test]
    async fn fetch_returns_body_and_validators() {
        let server = serve(vec![http(
            "200 OK",
            &[
                ("ETag", "\"abc\""),
                ("Last-Modified", "Mon, 02 Jan 2006 15:04:05 GMT"),
            ],
            b"<rss/>",
        )]);
        let out = fetch_limited(
            &client(),
            &server.url("/feed"),
            &Validators::default(),
            &quick(),
        )
        .await
        .unwrap();
        match out {
            FetchOutcome::Fetched {
                body,
                validators,
                final_url,
            } => {
                assert_eq!(body, b"<rss/>");
                assert_eq!(validators.etag.as_deref(), Some("\"abc\""));
                assert_eq!(
                    validators.last_modified.as_deref(),
                    Some("Mon, 02 Jan 2006 15:04:05 GMT")
                );
                assert!(final_url.ends_with("/feed"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn conditional_request_and_304() {
        let server = serve(vec![http("304 Not Modified", &[], b"")]);
        let v = Validators {
            etag: Some("\"abc\"".into()),
            last_modified: Some("Mon, 02 Jan 2006 15:04:05 GMT".into()),
        };
        let out = fetch_limited(&client(), &server.url("/feed"), &v, &quick())
            .await
            .unwrap();
        assert_eq!(out, FetchOutcome::NotModified);
        let req = server.requests()[0].to_ascii_lowercase();
        assert!(req.contains("if-none-match: \"abc\""), "{req}");
        assert!(
            req.contains("if-modified-since: mon, 02 jan 2006 15:04:05 gmt"),
            "{req}"
        );
    }

    #[tokio::test]
    async fn sends_no_credentials_and_a_kopuz_user_agent() {
        let server = serve(vec![http("200 OK", &[], b"x")]);
        let _ = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await
        .unwrap();
        let req = server.requests()[0].to_ascii_lowercase();
        assert!(!req.contains("cookie:"), "{req}");
        assert!(!req.contains("authorization:"), "{req}");
        assert!(req.contains("user-agent: kopuz/"), "{req}");
    }

    #[tokio::test]
    async fn error_statuses() {
        let server = serve(vec![
            http("404 Not Found", &[], b"nope"),
            http("500 Internal Server Error", &[], b"boom"),
        ]);
        let c = client();
        assert_eq!(
            fetch_limited(&c, &server.url("/a"), &Validators::default(), &quick()).await,
            Err(FetchError::Status(404))
        );
        assert_eq!(
            fetch_limited(&c, &server.url("/b"), &Validators::default(), &quick()).await,
            Err(FetchError::Status(500))
        );
    }

    #[tokio::test]
    async fn oversized_by_content_length() {
        let server = serve(vec![http("200 OK", &[], &vec![b'a'; 5000])]);
        let r = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await;
        assert_eq!(r, Err(FetchError::TooLarge));
    }

    #[tokio::test]
    async fn oversized_without_content_length() {
        let server = serve(vec![http_unsized("200 OK", &vec![b'a'; 5000])]);
        let r = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await;
        assert_eq!(r, Err(FetchError::TooLarge));
    }

    #[tokio::test]
    async fn body_exactly_at_the_limit_is_fine() {
        let server = serve(vec![http("200 OK", &[], &vec![b'a'; 1000])]);
        let r = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await
        .unwrap();
        assert!(matches!(r, FetchOutcome::Fetched { ref body, .. } if body.len() == 1000));
    }

    #[tokio::test]
    async fn bad_urls_are_rejected_before_connecting() {
        for url in [
            "file:///etc/passwd",
            "ftp://example.com/x",
            "javascript:alert(1)",
            "http://user:pw@example.com/",
            "not a url",
        ] {
            let r = fetch_limited(&client(), url, &Validators::default(), &quick()).await;
            assert!(matches!(r, Err(FetchError::InvalidUrl(_))), "{url}: {r:?}");
        }
    }

    #[tokio::test]
    async fn follows_http_redirects_and_reports_the_final_url() {
        let server = serve(vec![
            http("302 Found", &[("Location", "/moved")], b""),
            http("200 OK", &[], b"ok"),
        ]);
        let r = fetch_limited(
            &client(),
            &server.url("/start"),
            &Validators::default(),
            &quick(),
        )
        .await
        .unwrap();
        match r {
            FetchOutcome::Fetched {
                body, final_url, ..
            } => {
                assert_eq!(body, b"ok");
                assert!(final_url.ends_with("/moved"), "{final_url}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn redirect_to_a_non_http_scheme_is_refused() {
        let server = serve(vec![http(
            "302 Found",
            &[("Location", "ftp://example.com/x")],
            b"",
        )]);
        let r = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await;
        assert!(matches!(r, Err(FetchError::Network(_))), "{r:?}");
    }

    #[tokio::test]
    async fn redirect_loops_end_in_an_error() {
        let hop = |_: usize| http("302 Found", &[("Location", "/again")], b"");
        let server = serve((0..10).map(hop).collect());
        let r = fetch_limited(
            &client(),
            &server.url("/"),
            &Validators::default(),
            &quick(),
        )
        .await;
        assert!(matches!(r, Err(FetchError::Network(_))), "{r:?}");
    }

    #[tokio::test]
    async fn a_silent_server_times_out() {
        let server = serve_hanging(5);
        let limits = FetchLimits {
            timeout: Duration::from_millis(400),
            ..quick()
        };
        let started = std::time::Instant::now();
        let r = fetch_limited(&client(), &server.url("/"), &Validators::default(), &limits).await;
        assert_eq!(r, Err(FetchError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    // ---- SP-S2 download --------------------------------------------------------

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("kopuz-pod-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn download_writes_file_and_reports_progress() {
        let body = vec![7u8; 600_000];
        let server = serve(vec![http("200 OK", &[], &body)]);
        let dest = temp_dir("dl").join("sub").join("ep.mp3");
        let calls = Arc::new(Mutex::new(Vec::<(u64, Option<u64>)>::new()));
        let log = calls.clone();
        let n = download_enclosure(
            &client(),
            &server.url("/ep.mp3"),
            &dest,
            10_000_000,
            &move |done, total| log.lock().unwrap().push((done, total)),
        )
        .await
        .unwrap();
        assert_eq!(n, 600_000);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert!(!dest.with_extension("mp3.part").exists());
        let calls = calls.lock().unwrap();
        assert!(calls.len() >= 2, "{calls:?}");
        assert_eq!(*calls.last().unwrap(), (600_000, Some(600_000)));
        assert!(calls.windows(2).all(|w| w[0].0 <= w[1].0));
    }

    #[tokio::test]
    async fn download_over_the_limit_leaves_nothing_behind() {
        let server = serve(vec![http_unsized("200 OK", &vec![1u8; 50_000])]);
        let dir = temp_dir("dl-big");
        let dest = dir.join("ep.mp3");
        let r = download_enclosure(&client(), &server.url("/"), &dest, 10_000, &|_, _| {}).await;
        assert_eq!(r, Err(FetchError::TooLarge));
        assert!(!dest.exists());
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "left files behind"
        );
    }

    #[tokio::test]
    async fn failed_download_keeps_an_existing_file() {
        let server = serve(vec![http("404 Not Found", &[], b"")]);
        let dir = temp_dir("dl-keep");
        let dest = dir.join("ep.mp3");
        std::fs::write(&dest, b"old").unwrap();
        let r = download_enclosure(&client(), &server.url("/"), &dest, 10_000, &|_, _| {}).await;
        assert_eq!(r, Err(FetchError::Status(404)));
        assert_eq!(std::fs::read(&dest).unwrap(), b"old");
    }

    #[tokio::test]
    async fn download_rejects_bad_urls() {
        let dest = temp_dir("dl-bad").join("x.mp3");
        let r = download_enclosure(&client(), "file:///etc/passwd", &dest, 100, &|_, _| {}).await;
        assert!(matches!(r, Err(FetchError::InvalidUrl(_))));
        assert!(!dest.exists());
    }

    // ---- SP-S3 subscribe / refresh / chapters -----------------------------------

    #[tokio::test]
    async fn subscribe_builds_subscription_and_episodes() {
        let server = serve(vec![http("200 OK", &[("ETag", "\"v1\"")], RSS.as_bytes())]);
        let url = server.url("/feed.xml");
        let (sub, episodes) = subscribe(&client(), &url, &SpokenSettings::default(), 5000)
            .await
            .unwrap();
        assert_eq!(sub.title, "Show");
        assert_eq!(sub.feed_url, url);
        assert_eq!(sub.id, reader::podcast::feed_id(&url));
        assert_eq!((sub.added_at, sub.last_success), (5000, 5000));
        assert_eq!(sub.etag.as_deref(), Some("\"v1\""));
        let titles: Vec<&str> = episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Two", "One"]);
    }

    #[tokio::test]
    async fn subscribe_error_cases() {
        let c = client();
        let s = SpokenSettings::default();
        assert!(matches!(
            subscribe(&c, "ftp://x/y", &s, 1).await,
            Err(SubscribeError::InvalidUrl(_))
        ));
        let html = serve(vec![http("200 OK", &[], b"<html><body>hi</body></html>")]);
        assert_eq!(
            subscribe(&c, &html.url("/"), &s, 1).await,
            Err(SubscribeError::Feed(FeedError::NotAFeed))
        );
        let missing = serve(vec![http("404 Not Found", &[], b"")]);
        assert_eq!(
            subscribe(&c, &missing.url("/"), &s, 1).await,
            Err(SubscribeError::Fetch(FetchError::Status(404)))
        );
    }

    async fn first_subscription(server: &TestServer) -> (Subscription, Vec<Episode>) {
        subscribe(
            &client(),
            &server.url("/feed.xml"),
            &SpokenSettings::default(),
            1000,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn refresh_merges_new_episodes_and_reports_them() {
        let newer = RSS.replace("</channel>", r#"<item><title>Three</title><guid>g3</guid><pubDate>Wed, 04 Jan 2006 15:04:05 +0000</pubDate><enclosure url="https://cdn.example.com/3.mp3" type="audio/mpeg"/></item></channel>"#);
        let server = serve(vec![
            http("200 OK", &[], RSS.as_bytes()),
            http("200 OK", &[("ETag", "\"v2\"")], newer.as_bytes()),
        ]);
        let (sub, episodes) = first_subscription(&server).await;
        let out = refresh_feed(
            &client(),
            &sub,
            &episodes,
            &HashSet::new(),
            &SpokenSettings::default(),
            2000,
        )
        .await;
        match out {
            RefreshOutcome::Updated {
                subscription,
                episodes,
                new_ids,
            } => {
                assert_eq!(subscription.last_success, 2000);
                assert_eq!(subscription.etag.as_deref(), Some("\"v2\""));
                assert_eq!(episodes.len(), 3);
                assert_eq!(episodes[0].title, "Three");
                assert_eq!(new_ids, [reader::podcast::episode_id("g3")]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn refresh_sends_stored_validators_and_handles_304() {
        let server = serve(vec![
            http("200 OK", &[("ETag", "\"v1\"")], RSS.as_bytes()),
            http("304 Not Modified", &[], b""),
        ]);
        let (sub, episodes) = first_subscription(&server).await;
        let out = refresh_feed(
            &client(),
            &sub,
            &episodes,
            &HashSet::new(),
            &SpokenSettings::default(),
            3000,
        )
        .await;
        match out {
            RefreshOutcome::NotModified { subscription } => assert_eq!(
                (subscription.last_checked, subscription.fail_count),
                (3000, 0)
            ),
            other => panic!("{other:?}"),
        }
        assert!(
            server.requests()[1]
                .to_ascii_lowercase()
                .contains("if-none-match: \"v1\"")
        );
    }

    #[tokio::test]
    async fn refresh_failure_counts_and_keeps_episodes_out_of_it() {
        let server = serve(vec![
            http("200 OK", &[], RSS.as_bytes()),
            http("503 Service Unavailable", &[], b""),
        ]);
        let (sub, episodes) = first_subscription(&server).await;
        let out = refresh_feed(
            &client(),
            &sub,
            &episodes,
            &HashSet::new(),
            &SpokenSettings::default(),
            4000,
        )
        .await;
        match out {
            RefreshOutcome::Failed {
                subscription,
                error,
            } => {
                assert_eq!(
                    (
                        subscription.last_checked,
                        subscription.last_success,
                        subscription.fail_count
                    ),
                    (4000, 1000, 1)
                );
                assert!(!error.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn refresh_of_a_feed_that_turned_into_html_fails_softly() {
        let server = serve(vec![
            http("200 OK", &[], RSS.as_bytes()),
            http("200 OK", &[], b"<html>maintenance</html>"),
        ]);
        let (sub, episodes) = first_subscription(&server).await;
        let out = refresh_feed(
            &client(),
            &sub,
            &episodes,
            &HashSet::new(),
            &SpokenSettings::default(),
            4000,
        )
        .await;
        assert!(matches!(out, RefreshOutcome::Failed { .. }), "{out:?}");
    }

    #[tokio::test]
    async fn chapters_fetch_parses_json_and_swallows_errors() {
        let json =
            br#"{"chapters":[{"startTime":0,"title":"Intro"},{"startTime":60,"title":"Main"}]}"#;
        let server = serve(vec![
            http("200 OK", &[], json),
            http("404 Not Found", &[], b""),
        ]);
        let c = client();
        let chapters = fetch_chapters(&c, &server.url("/c.json")).await;
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[1].start_ms, 60_000);
        assert!(
            fetch_chapters(&c, &server.url("/missing.json"))
                .await
                .is_empty()
        );
        assert!(fetch_chapters(&c, "file:///etc/passwd").await.is_empty());
    }
}
