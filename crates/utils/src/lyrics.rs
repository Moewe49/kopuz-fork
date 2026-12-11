use percent_encoding::NON_ALPHANUMERIC;
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

mod clean;
mod kugou;
mod lyrics_ovh;
pub mod manual;
mod netease;

#[derive(Debug, Deserialize)]
struct LrcLibResponse {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    /// Length of the recording in seconds, used to pick the right search hit.
    #[serde(default)]
    duration: Option<f64>,
}

/// One word or syllable of a word-timed line.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricChunk {
    pub start_time: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub start_time: f64,
    pub text: String,
    /// Empty for line-timed lyrics.
    pub chunks: Vec<LyricChunk>,
    /// Translation lines that follow the sung text in the LRC, shown under it. Kept apart so
    /// word-timed lines (rendered from chunks) can show it and romanization sees only the sung text.
    pub translation: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Lyrics {
    Synced(Vec<LyricLine>),
    Plain(String),
}

impl Lyrics {
    /// True when at least one line carries per-word timing.
    pub fn has_word_timing(&self) -> bool {
        match self {
            Lyrics::Synced(lines) => lines.iter().any(|l| !l.chunks.is_empty()),
            Lyrics::Plain(_) => false,
        }
    }
}

/// Why a lyrics lookup did not reach a conclusion. A failure is never cached, so the next
/// open of the track retries. Carries no URL or message: Subsonic request URLs hold the
/// credential token, and reqwest's Display would print them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsFailure {
    Network,
    Timeout,
    Auth,
    Http(u16),
    Parse,
}

/// Outcome of asking one provider.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderResult {
    Found(Lyrics),
    /// The provider answered conclusively that it has nothing.
    NotFound,
    Failed(LyricsFailure),
}

/// What an HTTP status code means for a lyrics lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusClass {
    Ok,
    NotFound,
    Failed(LyricsFailure),
}

fn classify_status(status: u16) -> StatusClass {
    match status {
        200..=299 => StatusClass::Ok,
        404 => StatusClass::NotFound,
        401 | 403 => StatusClass::Failed(LyricsFailure::Auth),
        other => StatusClass::Failed(LyricsFailure::Http(other)),
    }
}

fn classify_send_error(err: &reqwest::Error) -> LyricsFailure {
    if err.is_timeout() {
        LyricsFailure::Timeout
    } else {
        LyricsFailure::Network
    }
}

/// Sends a request and returns the response only for a 2xx answer.
async fn send_checked(req: reqwest::RequestBuilder) -> Result<reqwest::Response, ProviderResult> {
    let resp = req.send().await.map_err(|e| {
        let failure = classify_send_error(&e);
        // without_url: the request URL can contain credentials
        tracing::debug!(error = %e.without_url(), "lyrics request failed");
        ProviderResult::Failed(failure)
    })?;
    match classify_status(resp.status().as_u16()) {
        StatusClass::Ok => Ok(resp),
        StatusClass::NotFound => Err(ProviderResult::NotFound),
        StatusClass::Failed(f) => Err(ProviderResult::Failed(f)),
    }
}

fn option_to_result(found: Option<Lyrics>) -> ProviderResult {
    found.map_or(ProviderResult::NotFound, ProviderResult::Found)
}

/// Everything a lyrics lookup needs. Server fields: Jellyfin token / Subsonic password in
/// `server_token`, Subsonic username in `server_user_id`.
#[derive(Debug, Clone, Copy)]
pub struct LyricsRequest<'a> {
    pub artist: &'a str,
    pub title: &'a str,
    pub album: &'a str,
    pub duration: u64,
    pub track_path: &'a str,
    pub server_url: Option<&'a str>,
    pub server_token: Option<&'a str>,
    pub server_user_id: Option<&'a str>,
    pub prefer_local: bool,
    /// Keep looking for word-timed lyrics even when line-timed ones were found.
    pub word_sync: bool,
}

const LYRICS_CACHE_CAPACITY: usize = 256;

static LYRICS_CACHE: OnceLock<Mutex<LyricsCache>> = OnceLock::new();
static LYRICS_INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

struct LyricsCache {
    entries: HashMap<String, Option<Lyrics>>,
    order: VecDeque<String>,
    capacity: usize,
}

struct LyricsInflightGuard {
    key: String,
}

impl Drop for LyricsInflightGuard {
    fn drop(&mut self) {
        if let Ok(mut inflight) = lyrics_inflight().lock() {
            inflight.remove(&self.key);
        }
    }
}

impl LyricsCache {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    fn get_cloned(&mut self, key: &str) -> Option<Option<Lyrics>> {
        let value = self.entries.get(key).cloned()?;
        self.touch(key);
        Some(value)
    }

    fn put(&mut self, key: String, value: Option<Lyrics>) {
        if self.entries.contains_key(&key) {
            self.entries.insert(key.clone(), value);
            self.touch(&key);
            return;
        }

        if self.entries.len() >= self.capacity {
            while let Some(oldest) = self.order.pop_front() {
                if self.entries.remove(&oldest).is_some() {
                    break;
                }
            }
        }

        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        if let Some(pos) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(pos);
        }
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_string());
    }
}

// --- Jellyfin lyrics types ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct JellyfinLyricsResponse {
    #[serde(default)]
    lyrics: Vec<JellyfinLyricLine>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct JellyfinLyricLine {
    text: String,
    start: Option<i64>,
}

// --- Subsonic lyrics types (getLyricsBySongId - OpenSubsonic extension) ---

#[derive(Debug, Deserialize)]
struct SubsonicSongLyricsEnvelope {
    #[serde(rename = "subsonic-response")]
    response: SubsonicSongLyricsResponse,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicSongLyricsResponse {
    status: String,
    #[serde(default)]
    lyrics_list: Option<SubsonicLyricsList>,
    #[serde(default)]
    error: Option<SubsonicError>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicLyricsList {
    #[serde(default)]
    structured_lyrics: Vec<SubsonicStructuredLyric>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicStructuredLyric {
    synced: bool,
    #[serde(default)]
    line: Vec<SubsonicLyricLine>,
}

#[derive(Debug, Deserialize)]
struct SubsonicLyricLine {
    #[serde(default)]
    start: Option<i64>,
    value: String,
}

// --- Subsonic lyrics types (getLyrics - basic endpoint) ---

#[derive(Debug, Deserialize)]
struct SubsonicPlainLyricsEnvelope {
    #[serde(rename = "subsonic-response")]
    response: SubsonicPlainLyricsResponse,
}

#[derive(Debug, Deserialize)]
struct SubsonicPlainLyricsResponse {
    status: String,
    #[serde(default)]
    lyrics: Option<SubsonicPlainLyricsData>,
    #[serde(default)]
    error: Option<SubsonicError>,
}

#[derive(Debug, Deserialize)]
struct SubsonicPlainLyricsData {
    #[serde(default)]
    value: String,
}

// --- Public API ---

/// 1200 polls of 50 ms: 60 s, above the provider chain's worst case.
const INFLIGHT_POLL: Duration = Duration::from_millis(50);
const INFLIGHT_WAIT_POLLS: u32 = 1200;

/// Fetch lyrics for a track, trying sources in priority order:
/// 1. Local .lrc file alongside the audio file (local tracks only)
/// 2. Jellyfin or Subsonic server lyrics API (server tracks)
/// 3. lrclib.net (fallback for all tracks)
///
/// `Ok(None)` means every source answered and none has lyrics (cached). `Err` means no lyrics
/// were found and at least one source could not be reached (not cached, so it is retried).
pub async fn fetch_lyrics(req: &LyricsRequest<'_>) -> Result<Option<Lyrics>, LyricsFailure> {
    let cache_key = lyrics_cache_key(
        req.artist,
        req.title,
        req.album,
        req.duration,
        req.track_path,
        req.word_sync,
    );
    if let Some(cached) = cache_get(&cache_key) {
        return Ok(cached);
    }

    let _inflight_guard = if try_begin_lyrics_fetch(&cache_key) {
        LyricsInflightGuard {
            key: cache_key.clone(),
        }
    } else {
        // Another task is fetching the same track: wait for its answer. If it ends without
        // caching (a failure), fall through and try ourselves.
        // Never report a timeout while the other fetch is still running: wait for it, up to a
        // bound above the provider chain's worst case.
        for _ in 0..INFLIGHT_WAIT_POLLS {
            crate::sleep(INFLIGHT_POLL).await;
            if let Some(cached) = cache_get(&cache_key) {
                return Ok(cached);
            }
            if !is_lyrics_fetch_inflight(&cache_key) {
                break;
            }
        }
        if let Some(cached) = cache_get(&cache_key) {
            return Ok(cached);
        }
        if !try_begin_lyrics_fetch(&cache_key) {
            return Err(LyricsFailure::Timeout);
        }
        LyricsInflightGuard {
            key: cache_key.clone(),
        }
    };

    let (result, upgradable) = lookup_chain(req).await;
    let result = if req.word_sync && upgradable {
        upgrade_to_word_timing(req, result).await
    } else {
        result
    };
    settle_lookup(cache_key, result)
}

/// Runs the provider chain. The flag says whether a word-timed upgrade may replace the answer:
/// not when the user's own local file or the "prefer local" setting decided it.
async fn lookup_chain(req: &LyricsRequest<'_>) -> (Result<Option<Lyrics>, LyricsFailure>, bool) {
    let LyricsRequest {
        artist,
        title,
        album,
        duration,
        track_path,
        server_url,
        server_token,
        server_user_id,
        prefer_local,
        ..
    } = *req;
    let is_server = track_path.starts_with("jellyfin:")
        || track_path.starts_with("subsonic:")
        || track_path.starts_with("custom:");

    // 1. Local .lrc file (only for local tracks)
    if !is_server && let Some(lyrics) = fetch_local_lrc(track_path).await {
        return (Ok(Some(lyrics)), false);
    }

    if prefer_local && !is_server {
        return (Ok(None), false);
    }

    // 2. Server lyrics
    let mut first_failure: Option<LyricsFailure> = None;
    if let Some(server_url) = server_url {
        let server_result = if track_path.starts_with("jellyfin:") {
            match (extract_server_id(track_path, "jellyfin:"), server_token) {
                (Some(item_id), Some(token)) => {
                    Some(fetch_jellyfin_lyrics(&item_id, server_url, token).await)
                }
                _ => None,
            }
        } else if track_path.starts_with("subsonic:") || track_path.starts_with("custom:") {
            let prefix = if track_path.starts_with("subsonic:") {
                "subsonic:"
            } else {
                "custom:"
            };
            match (
                extract_server_id(track_path, prefix),
                server_user_id,
                server_token,
            ) {
                (Some(song_id), Some(username), Some(password)) => Some(
                    fetch_subsonic_lyrics(&song_id, server_url, username, password, artist, title)
                        .await,
                ),
                _ => None,
            }
        } else {
            None
        };
        match server_result {
            Some(ProviderResult::Found(lyrics)) => return (Ok(Some(lyrics)), true),
            Some(ProviderResult::Failed(f)) => first_failure = Some(f),
            Some(ProviderResult::NotFound) | None => {}
        }
    }

    // 3. lrclib
    let lrclib = fetch_from_lrclib(artist, title, album, duration).await;
    if let ProviderResult::Found(lyrics) = lrclib {
        return (Ok(Some(lyrics)), true);
    }
    let first_failure = first_failure.or(match lrclib {
        ProviderResult::Failed(f) => Some(f),
        _ => None,
    });

    // 4. fallback providers. Netease already ran here, so no word-timing upgrade follows.
    (
        fallback_providers(first_failure, artist, title, duration).await,
        false,
    )
}

/// Per-provider limit for the fallback providers, which run concurrently, so the whole step
/// stays well below the in-flight wait.
const FALLBACK_TIMEOUT: Duration = Duration::from_secs(12);

async fn limited(fut: impl std::future::Future<Output = ProviderResult>) -> ProviderResult {
    manual::bounded(FALLBACK_TIMEOUT, fut)
        .await
        .unwrap_or(ProviderResult::Failed(LyricsFailure::Timeout))
}

/// Asks NetEase, Kugou and lyrics.ovh at once with the cleaned metadata; the first one in that
/// order that has lyrics wins. A miss is only conclusive if no provider failed.
async fn fallback_providers(
    first_failure: Option<LyricsFailure>,
    artist: &str,
    title: &str,
    duration: u64,
) -> Result<Option<Lyrics>, LyricsFailure> {
    let cleaned = clean::clean_metadata(artist, title);
    let (artist, title) = (cleaned.artist.as_str(), cleaned.title.as_str());
    if title.is_empty() {
        return first_failure.map_or(Ok(None), Err);
    }
    let (netease, kugou, ovh) = tokio::join!(
        limited(async {
            option_to_result(netease::fetch_from_netease(artist, title, duration).await)
        }),
        limited(kugou::fetch_from_kugou(artist, title, duration)),
        limited(lyrics_ovh::fetch_from_ovh(artist, title)),
    );
    let mut failure = first_failure;
    for result in [netease, kugou, ovh] {
        match result {
            ProviderResult::Found(lyrics) => return Ok(Some(lyrics)),
            ProviderResult::Failed(f) => failure = failure.or(Some(f)),
            ProviderResult::NotFound => {}
        }
    }
    failure.map_or(Ok(None), Err)
}

/// "Look for word-synced lyrics": ask the word-timed provider even when line-timed lyrics were
/// found. Word-timed lyrics replace the answer; a line-timed result only fills a gap.
async fn upgrade_to_word_timing(
    req: &LyricsRequest<'_>,
    base: Result<Option<Lyrics>, LyricsFailure>,
) -> Result<Option<Lyrics>, LyricsFailure> {
    if matches!(&base, Ok(Some(l)) if l.has_word_timing()) {
        return base;
    }
    let cleaned = clean::clean_metadata(req.artist, req.title);
    let Some(candidate) =
        netease::fetch_from_netease(&cleaned.artist, &cleaned.title, req.duration).await
    else {
        return base;
    };
    prefer_word_timed(base, candidate)
}

/// A word-timed candidate always wins; a line-timed one only fills a gap, and nothing ever
/// replaces word-timed lyrics with line-timed ones.
fn prefer_word_timed(
    base: Result<Option<Lyrics>, LyricsFailure>,
    candidate: Lyrics,
) -> Result<Option<Lyrics>, LyricsFailure> {
    let has_line_timing = matches!(&base, Ok(Some(Lyrics::Synced(_))));
    if candidate.has_word_timing() || !has_line_timing {
        Ok(Some(candidate))
    } else {
        base
    }
}

/// A miss is only conclusive when no earlier provider failed.
#[cfg(test)]
fn combine_with_lrclib(
    first_failure: Option<LyricsFailure>,
    lrclib: ProviderResult,
) -> Result<Option<Lyrics>, LyricsFailure> {
    match lrclib {
        ProviderResult::Found(lyrics) => Ok(Some(lyrics)),
        ProviderResult::NotFound => first_failure.map_or(Ok(None), Err),
        ProviderResult::Failed(f) => Err(first_failure.unwrap_or(f)),
    }
}

/// Caches conclusive outcomes only; a failure must be retried on the next open.
fn settle_lookup(
    key: String,
    result: Result<Option<Lyrics>, LyricsFailure>,
) -> Result<Option<Lyrics>, LyricsFailure> {
    if let Ok(found) = &result {
        cache_put(key, found.clone());
    }
    result
}

fn cache_get(key: &str) -> Option<Option<Lyrics>> {
    lyrics_cache()
        .lock()
        .ok()
        .and_then(|mut cache| cache.get_cloned(key))
}

/// Stores an answer computed outside this module (a merge of several providers).
pub fn prime(key: String, value: Option<Lyrics>) {
    cache_put(key, value);
}

/// Drops a cached answer that turned out to be inconclusive after all.
pub fn invalidate(key: &str) {
    if let Ok(mut cache) = lyrics_cache().lock() {
        cache.remove(key);
    }
}

fn cache_put(key: String, value: Option<Lyrics>) {
    if let Ok(mut cache) = lyrics_cache().lock() {
        cache.put(key, value);
    }
}

fn is_lyrics_fetch_inflight(key: &str) -> bool {
    lyrics_inflight()
        .lock()
        .map(|inflight| inflight.contains(key))
        .unwrap_or(false)
}

pub fn cached_lyrics(
    artist: &str,
    title: &str,
    album: &str,
    duration: u64,
    track_path: &str,
    word_sync: bool,
) -> Option<Option<Lyrics>> {
    let cache_key = lyrics_cache_key(artist, title, album, duration, track_path, word_sync);
    lyrics_cache()
        .lock()
        .ok()
        .and_then(|mut cache| cache.get_cloned(&cache_key))
}

fn lyrics_cache() -> &'static Mutex<LyricsCache> {
    LYRICS_CACHE.get_or_init(|| Mutex::new(LyricsCache::new(LYRICS_CACHE_CAPACITY)))
}

fn lyrics_inflight() -> &'static Mutex<HashSet<String>> {
    LYRICS_INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

fn try_begin_lyrics_fetch(key: &str) -> bool {
    let Ok(mut inflight) = lyrics_inflight().lock() else {
        return true;
    };

    if inflight.contains(key) {
        false
    } else {
        inflight.insert(key.to_string());
        true
    }
}

/// Cache key for a lookup. Word-sync lookups get their own namespace so turning the setting on
/// asks the providers again, and turning it off finds the old answers intact.
pub fn lyrics_cache_key(
    artist: &str,
    title: &str,
    album: &str,
    duration: u64,
    track_path: &str,
    word_sync: bool,
) -> String {
    let base = if !track_path.trim().is_empty() {
        track_path.trim().to_string()
    } else {
        format!(
            "{}|{}|{}|{}",
            artist.trim().to_lowercase(),
            title.trim().to_lowercase(),
            album.trim().to_lowercase(),
            duration
        )
    };
    if word_sync {
        format!("ws:on|{base}")
    } else {
        base
    }
}

fn extract_server_id(path: &str, prefix: &str) -> Option<String> {
    path.strip_prefix(prefix)
        .and_then(|rest| rest.split(':').next())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
async fn fetch_local_lrc(audio_path: &str) -> Option<Lyrics> {
    let content = read_local_lrc(audio_path).or_else(|| read_embedded_lyrics(audio_path))?;
    if content.trim().is_empty() {
        return None;
    }
    let lines = parse_lrc(&content);
    if !lines.is_empty() {
        Some(Lyrics::Synced(lines))
    } else {
        Some(Lyrics::Plain(content))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_embedded_lyrics(audio_path: &str) -> Option<String> {
    use lofty::file::TaggedFileExt;
    use lofty::probe::Probe;
    use lofty::tag::ItemKey;

    let tagged = Probe::open(audio_path).ok()?.read().ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    tag.get_string(ItemKey::Lyrics)
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_local_lrc(audio_path: &str) -> Option<String> {
    use std::path::Path;

    let audio = Path::new(audio_path);

    let stem_lrc = audio.with_extension("lrc");
    if let Ok(content) = std::fs::read_to_string(&stem_lrc) {
        return Some(content);
    }

    let appended = format!("{audio_path}.lrc");
    if let Ok(content) = std::fs::read_to_string(&appended) {
        return Some(content);
    }

    let parent = audio.parent()?;
    let file_name = audio.file_name()?.to_string_lossy().to_lowercase();
    let stem = audio
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase());

    for entry in std::fs::read_dir(parent).ok()?.flatten() {
        let path = entry.path();
        if path
            .extension()
            .map(|e| !e.eq_ignore_ascii_case("lrc"))
            .unwrap_or(true)
        {
            continue;
        }
        let Some(cand_name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
            continue;
        };
        let matches_appended = cand_name == format!("{file_name}.lrc");
        let matches_stem = stem
            .as_ref()
            .map(|s| cand_name == format!("{s}.lrc"))
            .unwrap_or(false);
        if (matches_appended || matches_stem)
            && let Ok(content) = std::fs::read_to_string(&path)
        {
            return Some(content);
        }
    }

    None
}

#[cfg(target_arch = "wasm32")]
async fn fetch_local_lrc(_audio_path: &str) -> Option<Lyrics> {
    None
}

/// Shared client with a total timeout so a stalled lyrics server cannot hang playback UI.
fn http_client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default()
        })
        .clone()
}

async fn fetch_jellyfin_lyrics(item_id: &str, server_url: &str, token: &str) -> ProviderResult {
    let url = format!(
        "{}/Items/{}/Lyrics",
        server_url.trim_end_matches('/'),
        item_id
    );
    let client = http_client();
    let resp = match send_checked(client.get(&url).header("X-Emby-Token", token)).await {
        Ok(resp) => resp,
        Err(result) => return result,
    };

    let Ok(data) = resp.json::<JellyfinLyricsResponse>().await else {
        return ProviderResult::Failed(LyricsFailure::Parse);
    };
    option_to_result(jellyfin_to_lyrics(data))
}

fn jellyfin_to_lyrics(data: JellyfinLyricsResponse) -> Option<Lyrics> {
    if data.lyrics.is_empty() {
        return None;
    }

    let has_timestamps = data.lyrics.iter().any(|l| l.start.is_some());
    if has_timestamps {
        let mut lines: Vec<LyricLine> = data
            .lyrics
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .filter_map(|l| {
                l.start.map(|ticks| LyricLine {
                    chunks: Vec::new(),
                    translation: None,
                    // Jellyfin uses 100-nanosecond ticks; divide by 10,000,000 to get seconds
                    start_time: ticks as f64 / 10_000_000.0,
                    text: l.text.clone(),
                })
            })
            .collect();
        lines.sort_by(|a, b| {
            a.start_time
                .partial_cmp(&b.start_time)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if !lines.is_empty() {
            return Some(Lyrics::Synced(lines));
        }
    }

    let text: String = data
        .lyrics
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !text.trim().is_empty() {
        Some(Lyrics::Plain(text))
    } else {
        None
    }
}

async fn fetch_subsonic_lyrics(
    song_id: &str,
    server_url: &str,
    username: &str,
    password: &str,
    artist: &str,
    title: &str,
) -> ProviderResult {
    let base_url = server_url.trim_end_matches('/');
    let client = http_client();

    // Subsonic uses MD5(password+salt) for auth
    let salt = "kopuzlyrics";
    let token = format!("{:x}", md5::compute(format!("{}{}", password, salt)));

    // Try getLyricsBySongId first (OpenSubsonic extension, synced lyrics)
    let by_id = subsonic_get_by_id(&client, base_url, username, &token, salt, song_id).await;
    if let ProviderResult::Found(_) = by_id {
        return by_id;
    }

    // Fall back to getLyrics (title+artist, plain text or LRC)
    let by_title =
        subsonic_get_by_title(&client, base_url, username, &token, salt, artist, title).await;
    match (&by_title, &by_id) {
        // Servers without the OpenSubsonic extension answer by_id with an odd error, so only a
        // connectivity or credential problem there makes the overall answer inconclusive.
        (
            ProviderResult::NotFound,
            ProviderResult::Failed(
                f @ (LyricsFailure::Network | LyricsFailure::Timeout | LyricsFailure::Auth),
            ),
        ) => ProviderResult::Failed(*f),
        _ => by_title,
    }
}

/// Subsonic reports errors inside an HTTP 200 body. Codes 40-44 are credential problems;
/// any other error (including "not found" and "unknown method") means no lyrics.
fn subsonic_status_result(status: &str, error: Option<&SubsonicError>) -> Option<ProviderResult> {
    if status.eq_ignore_ascii_case("ok") {
        return None;
    }
    Some(match error.map(|e| e.code) {
        Some(40..=44) => ProviderResult::Failed(LyricsFailure::Auth),
        _ => ProviderResult::NotFound,
    })
}

async fn subsonic_get_by_id(
    client: &reqwest::Client,
    base_url: &str,
    username: &str,
    token: &str,
    salt: &str,
    song_id: &str,
) -> ProviderResult {
    let url = format!("{}/rest/getLyricsBySongId.view", base_url);
    let params = [
        ("u", username),
        ("t", token),
        ("s", salt),
        ("v", "1.16.1"),
        ("c", "kopuz"),
        ("f", "json"),
        ("id", song_id),
    ];

    let resp = match send_checked(client.get(&url).query(&params)).await {
        Ok(resp) => resp,
        Err(result) => return result,
    };

    let Ok(data) = resp.json::<SubsonicSongLyricsEnvelope>().await else {
        return ProviderResult::Failed(LyricsFailure::Parse);
    };
    if let Some(result) =
        subsonic_status_result(&data.response.status, data.response.error.as_ref())
    {
        return result;
    }

    let Some(structured) = data
        .response
        .lyrics_list
        .and_then(|list| list.structured_lyrics.into_iter().next())
    else {
        return ProviderResult::NotFound;
    };

    if structured.synced {
        let mut lines: Vec<LyricLine> = structured
            .line
            .iter()
            .filter(|l| !l.value.trim().is_empty())
            .filter_map(|l| {
                l.start.map(|ms| LyricLine {
                    chunks: Vec::new(),
                    translation: None,
                    start_time: ms as f64 / 1000.0,
                    text: l.value.clone(),
                })
            })
            .collect();
        lines.sort_by(|a, b| {
            a.start_time
                .partial_cmp(&b.start_time)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if !lines.is_empty() {
            return ProviderResult::Found(Lyrics::Synced(lines));
        }
    }

    let text: String = structured
        .line
        .iter()
        .map(|l| l.value.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !text.trim().is_empty() {
        ProviderResult::Found(Lyrics::Plain(text))
    } else {
        ProviderResult::NotFound
    }
}

async fn subsonic_get_by_title(
    client: &reqwest::Client,
    base_url: &str,
    username: &str,
    token: &str,
    salt: &str,
    artist: &str,
    title: &str,
) -> ProviderResult {
    let url = format!("{}/rest/getLyrics.view", base_url);
    let params = [
        ("u", username),
        ("t", token),
        ("s", salt),
        ("v", "1.16.1"),
        ("c", "kopuz"),
        ("f", "json"),
        ("artist", artist),
        ("title", title),
    ];

    let resp = match send_checked(client.get(&url).query(&params)).await {
        Ok(resp) => resp,
        Err(result) => return result,
    };

    let Ok(data) = resp.json::<SubsonicPlainLyricsEnvelope>().await else {
        return ProviderResult::Failed(LyricsFailure::Parse);
    };
    if let Some(result) =
        subsonic_status_result(&data.response.status, data.response.error.as_ref())
    {
        return result;
    }

    let value = data.response.lyrics.map(|l| l.value).unwrap_or_default();
    if value.trim().is_empty() {
        return ProviderResult::NotFound;
    }

    // getLyrics may return LRC-formatted text
    let parsed = parse_lrc(&value);
    if !parsed.is_empty() {
        ProviderResult::Found(Lyrics::Synced(parsed))
    } else {
        ProviderResult::Found(Lyrics::Plain(value))
    }
}

/// Looks the track up on LRCLIB. Streaming sources carry decorated titles and channel names, so
/// the cleaned metadata is tried first and the original only if that finds nothing.
async fn fetch_from_lrclib(
    artist: &str,
    title: &str,
    album: &str,
    duration: u64,
) -> ProviderResult {
    let cleaned = clean::clean_metadata(artist, title);
    let mut queries = vec![(cleaned.artist, cleaned.title)];
    if queries[0] != (artist.to_string(), title.to_string()) {
        queries.push((artist.to_string(), title.to_string()));
    }
    let mut failure: Option<LyricsFailure> = None;
    for (query_artist, query_title) in &queries {
        if query_title.is_empty() {
            continue;
        }
        match lrclib_lookup(query_artist, query_title, album, duration).await {
            ProviderResult::Found(lyrics) => return ProviderResult::Found(lyrics),
            ProviderResult::Failed(f) => failure = failure.or(Some(f)),
            ProviderResult::NotFound => {}
        }
    }
    lrclib_miss(failure)
}

/// How far a search hit's length may differ from the playing track before it is ignored.
const LRCLIB_MAX_DURATION_DIFF: f64 = 10.0;

/// Best lyrics among search hits: closest in length when the length is known, synced first.
fn pick_best_lrclib(results: &[LrcLibResponse], duration: u64) -> Option<Lyrics> {
    let mut best: Option<(f64, bool, Lyrics)> = None;
    for data in results {
        let Some(lyrics) = extract_from_lrclib_response(data) else {
            continue;
        };
        let diff = match (duration, data.duration) {
            (d, Some(len)) if d > 0 => (len - d as f64).abs(),
            _ => 0.0,
        };
        if diff > LRCLIB_MAX_DURATION_DIFF {
            continue;
        }
        let synced = matches!(lyrics, Lyrics::Synced(_));
        let better = match &best {
            None => true,
            Some((best_diff, best_synced, _)) => {
                diff + 2.0 < *best_diff
                    || ((diff - *best_diff).abs() <= 2.0 && synced && !best_synced)
            }
        };
        if better {
            best = Some((diff, synced, lyrics));
        }
    }
    best.map(|(_, _, lyrics)| lyrics)
}

async fn lrclib_lookup(artist: &str, title: &str, album: &str, duration: u64) -> ProviderResult {
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let mut url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}",
        enc(artist),
        enc(title)
    );
    if !album.is_empty() {
        url.push_str(&format!("&album_name={}", enc(album)));
    }
    if duration > 0 {
        url.push_str(&format!("&duration={}", duration));
    }

    let client = http_client();
    let user_agent = concat!("Kopuz/", env!("CARGO_PKG_VERSION"));

    // The exact lookup answers 404 on a miss; any other failure is remembered but the
    // fuzzy searches below may still succeed.
    let mut failure = match send_checked(client.get(&url).header("User-Agent", user_agent)).await {
        Ok(res) => match res.json::<LrcLibResponse>().await {
            Ok(data) => {
                if let Some(lyrics) = extract_from_lrclib_response(&data) {
                    return ProviderResult::Found(lyrics);
                }
                None
            }
            Err(_) => Some(LyricsFailure::Parse),
        },
        Err(ProviderResult::Failed(f)) => Some(f),
        Err(_) => None,
    };

    let search_urls = [
        format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            enc(title),
            enc(artist)
        ),
        format!(
            "https://lrclib.net/api/search?q={}",
            enc(format!("{artist} {title}").trim())
        ),
    ];
    for search_url in &search_urls {
        match send_checked(client.get(search_url).header("User-Agent", user_agent)).await {
            Ok(res) => match res.json::<Vec<LrcLibResponse>>().await {
                Ok(results) => {
                    if let Some(lyrics) = pick_best_lrclib(&results, duration) {
                        return ProviderResult::Found(lyrics);
                    }
                }
                Err(_) => failure = failure.or(Some(LyricsFailure::Parse)),
            },
            Err(ProviderResult::Failed(f)) => failure = failure.or(Some(f)),
            Err(_) => {}
        }
    }
    lrclib_miss(failure)
}

/// A search that found nothing is only conclusive if the exact lookup was not itself a failure.
fn lrclib_miss(get_failure: Option<LyricsFailure>) -> ProviderResult {
    get_failure.map_or(ProviderResult::NotFound, ProviderResult::Failed)
}

fn extract_from_lrclib_response(data: &LrcLibResponse) -> Option<Lyrics> {
    if let Some(synced) = &data.synced_lyrics
        && !synced.trim().is_empty()
    {
        let lines = parse_lrc(synced);
        if !lines.is_empty() {
            return Some(Lyrics::Synced(lines));
        }
    }
    if let Some(plain) = &data.plain_lyrics
        && !plain.trim().is_empty()
    {
        return Some(Lyrics::Plain(plain.clone()));
    }
    None
}

/// Adds a translation line under `line`, kept apart from the sung text.
fn add_translation(line: &mut LyricLine, text: &str) {
    let mut joined = line.translation.take().unwrap_or_default();
    append_translation(&mut joined, text);
    line.translation = (!joined.is_empty()).then_some(joined);
}

fn append_translation(target: &mut String, text: &str) {
    let text = text.trim();

    if text.is_empty() {
        return;
    }

    if !target.is_empty() {
        target.push('\n');
    }

    if text.starts_with('(') && text.ends_with(')') {
        target.push_str(text);
    } else {
        target.push('(');
        target.push_str(text);
        target.push(')');
    }
}

fn parse_lrc(lrc_text: &str) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::new();

    for line in lrc_text.lines() {
        let mut current_pos = 0;
        let mut current_timestamps = Vec::new();
        let chars: Vec<char> = line.chars().collect();
        let mut text_start = 0;

        while current_pos < chars.len() {
            if chars[current_pos] == '[' {
                let mut j = current_pos + 1;
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ']' {
                    let time_str: String = chars[current_pos + 1..j].iter().collect();
                    if let Some(time) = parse_lrc_time(&time_str) {
                        let text: String = chars[text_start..current_pos].iter().collect();
                        let text = text.trim().to_string();
                        if !text.is_empty() {
                            for t in &current_timestamps {
                                lines.push(lrc_line(*t, &text));
                            }
                            current_timestamps.clear();
                        }

                        current_timestamps.push(time);
                        current_pos = j + 1;
                        text_start = current_pos;
                        continue;
                    } else if time_str.chars().any(|c| c.is_ascii_alphabetic())
                        && time_str.contains(':')
                    {
                        current_pos = j + 1;
                        text_start = current_pos;
                        continue;
                    }
                }
            }
            current_pos += 1;
        }

        let text: String = chars[text_start..].iter().collect();
        let text = text.trim().to_string();

        if current_timestamps.is_empty() {
            let is_metadata_tag =
                text.starts_with('[') && text.ends_with(']') && text.contains(':');
            if !is_metadata_tag && let Some(last) = lines.last_mut() {
                add_translation(last, &text);
            }
            continue;
        }

        for t in current_timestamps {
            lines.push(lrc_line(t, &text));
        }
    }

    lines.sort_by(|a, b| {
        a.start_time
            .partial_cmp(&b.start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut merged: Vec<LyricLine> = Vec::new();

    for line in lines {
        if let Some(last) = merged.last_mut()
            && last.start_time == line.start_time
        {
            add_translation(last, &line.text);
            if let Some(extra) = &line.translation {
                add_translation(last, extra);
            }
            continue;
        }

        merged.push(line);
    }

    merged
}

/// One parsed LRC line; enhanced `<mm:ss.xx>` word tags become chunks.
fn lrc_line(start_time: f64, text: &str) -> LyricLine {
    let (text, chunks) = split_enhanced_words(start_time, text);
    LyricLine {
        start_time,
        text,
        chunks,
        translation: None,
    }
}

/// Splits enhanced-LRC text (`Hel<00:01.30>lo <00:01.60>world`) into plain text and word
/// chunks. Text without valid tags is returned unchanged with no chunks, and so is a line
/// with a single chunk, since one timing carries nothing a line time does not.
fn split_enhanced_words(line_start: f64, text: &str) -> (String, Vec<LyricChunk>) {
    let mut chunks: Vec<LyricChunk> = Vec::new();
    let mut plain = String::new();
    let mut at = line_start;
    let mut saw_tag = false;
    let mut rest = text;
    while !rest.is_empty() {
        // Try every '<': a stray one ("a < b <00:01.00>") must not hide a later valid tag.
        let tag = rest.match_indices('<').find_map(|(open, _)| {
            let close = open + rest[open..].find('>')?;
            let time = parse_lrc_time(&rest[open + 1..close])?;
            Some((open, close, time))
        });
        let (segment, next_at, advance) = match tag {
            Some((open, close, time)) => {
                saw_tag = true;
                (&rest[..open], Some(time), close + 1)
            }
            None => (rest, None, rest.len()),
        };
        plain.push_str(segment);
        if !segment.is_empty() {
            match chunks.last_mut() {
                // a bare space between tags belongs to the word before it
                Some(last) if segment.trim().is_empty() => last.text.push_str(segment),
                _ => chunks.push(LyricChunk {
                    start_time: at,
                    text: segment.to_string(),
                }),
            }
        }
        if let Some(time) = next_at {
            at = time;
        }
        rest = &rest[advance..];
    }
    if !saw_tag {
        return (text.to_string(), Vec::new());
    }
    let plain = plain.trim().to_string();
    if let Some(first) = chunks.first_mut() {
        first.text = first.text.trim_start().to_string();
    }
    if let Some(last) = chunks.last_mut() {
        last.text = last.text.trim_end().to_string();
    }
    chunks.retain(|c| !c.text.is_empty());
    if chunks.len() < 2 {
        return (plain, Vec::new());
    }
    (plain, chunks)
}

/// When each chunk of `lines[index]` stops being sung: the next chunk's start, and for the
/// last chunk the next line's start, or a short beat when there is none after it.
pub fn chunk_end_times(lines: &[LyricLine], index: usize) -> Vec<f64> {
    const LAST_CHUNK_FALLBACK_SECS: f64 = 0.35;
    let Some(line) = lines.get(index) else {
        return Vec::new();
    };
    let line_end = lines.get(index + 1).map(|next| next.start_time);
    line.chunks
        .iter()
        .enumerate()
        .map(|(k, chunk)| {
            line.chunks
                .get(k + 1)
                .map(|next| next.start_time)
                .or(line_end)
                .filter(|end| *end > chunk.start_time)
                .unwrap_or(chunk.start_time + LAST_CHUNK_FALLBACK_SECS)
        })
        .collect()
}

fn parse_lrc_time(time_str: &str) -> Option<f64> {
    let parts: Vec<&str> = time_str.split([':', '.']).collect();
    if parts.len() >= 2 {
        let min = parts[0].parse::<f64>().ok()?;
        let sec = parts[1].parse::<f64>().ok()?;
        let mut total = min * 60.0 + sec;
        if parts.len() == 3 {
            let ms_str = parts[2];
            let ms = ms_str.parse::<f64>().ok()?;
            let divisor = 10_f64.powi(ms_str.len() as i32);
            total += ms / divisor;
        }
        // f64 parsing accepts "nan", "inf" and negatives; a NaN start time would make the
        // sorts over line times non-total (and they may panic on that).
        if !total.is_finite() || total < 0.0 {
            return None;
        }
        Some(total)
    } else {
        None
    }
}

#[derive(Debug, Deserialize)]
struct SubsonicError {
    #[serde(default)]
    code: i64,
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    #[test]
    fn status_codes_map_to_outcomes() {
        let table = [
            (200, StatusClass::Ok),
            (204, StatusClass::Ok),
            (404, StatusClass::NotFound),
            (401, StatusClass::Failed(LyricsFailure::Auth)),
            (403, StatusClass::Failed(LyricsFailure::Auth)),
            (500, StatusClass::Failed(LyricsFailure::Http(500))),
            (503, StatusClass::Failed(LyricsFailure::Http(503))),
            (429, StatusClass::Failed(LyricsFailure::Http(429))),
        ];
        for (status, expected) in table {
            assert_eq!(classify_status(status), expected, "status {status}");
        }
    }

    #[test]
    fn subsonic_errors_split_auth_from_not_found() {
        assert_eq!(subsonic_status_result("ok", None), None);
        assert_eq!(
            subsonic_status_result("failed", Some(&SubsonicError { code: 40 })),
            Some(ProviderResult::Failed(LyricsFailure::Auth))
        );
        assert_eq!(
            subsonic_status_result("failed", Some(&SubsonicError { code: 70 })),
            Some(ProviderResult::NotFound)
        );
        assert_eq!(
            subsonic_status_result("failed", None),
            Some(ProviderResult::NotFound)
        );
    }

    #[test]
    fn lrclib_miss_is_inconclusive_after_a_failed_lookup() {
        assert_eq!(lrclib_miss(None), ProviderResult::NotFound);
        assert_eq!(
            lrclib_miss(Some(LyricsFailure::Timeout)),
            ProviderResult::Failed(LyricsFailure::Timeout)
        );
    }

    #[test]
    fn failed_lookup_is_not_cached() {
        let key = "test-failed-not-cached".to_string();
        let result = settle_lookup(key.clone(), Err(LyricsFailure::Network));
        assert_eq!(result, Err(LyricsFailure::Network));
        assert_eq!(cache_get(&key), None);
    }

    #[test]
    fn conclusive_answers_are_cached() {
        let key = "test-conclusive-cached".to_string();
        assert_eq!(settle_lookup(key.clone(), Ok(None)), Ok(None));
        assert_eq!(cache_get(&key), Some(None));
    }

    #[test]
    fn miss_with_earlier_failure_is_an_error() {
        assert_eq!(
            combine_with_lrclib(Some(LyricsFailure::Auth), ProviderResult::NotFound),
            Err(LyricsFailure::Auth)
        );
        assert_eq!(
            combine_with_lrclib(None, ProviderResult::NotFound),
            Ok(None)
        );
    }
}

#[cfg(test)]
mod word_sync_tests {
    use super::*;

    fn line(chunks: bool) -> Lyrics {
        Lyrics::Synced(vec![LyricLine {
            start_time: 1.0,
            text: "a".into(),
            chunks: if chunks {
                vec![LyricChunk {
                    start_time: 1.0,
                    text: "a".into(),
                }]
            } else {
                Vec::new()
            },
            translation: None,
        }])
    }

    #[test]
    fn translation_lines_stay_apart_from_the_sung_text() {
        let lines = parse_lrc(
            "[00:01.00]Hel<00:01.00>lo <00:01.50>world
[00:01.00]Hallo Welt
[00:05.00]Next",
        );
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].chunks.len(), 3);
        assert_eq!(lines[0].translation.as_deref(), Some("(Hallo Welt)"));
        assert_eq!(lines[1].translation, None);
    }

    #[test]
    fn cache_key_differs_with_word_sync() {
        let off = lyrics_cache_key("a", "t", "", 0, "/x.flac", false);
        let on = lyrics_cache_key("a", "t", "", 0, "/x.flac", true);
        assert_ne!(off, on);
        assert_eq!(off, "/x.flac");
    }

    #[test]
    fn word_timed_replaces_line_timed_but_not_the_reverse() {
        assert_eq!(
            prefer_word_timed(Ok(Some(line(false))), line(true)),
            Ok(Some(line(true)))
        );
        assert_eq!(
            prefer_word_timed(Ok(Some(line(true))), line(false)),
            Ok(Some(line(true)))
        );
        assert_eq!(
            prefer_word_timed(Ok(Some(line(false))), line(false)),
            Ok(Some(line(false)))
        );
    }

    #[test]
    fn line_timed_candidate_fills_a_gap() {
        assert_eq!(
            prefer_word_timed(Ok(None), line(false)),
            Ok(Some(line(false)))
        );
        assert_eq!(
            prefer_word_timed(Ok(Some(Lyrics::Plain("x".into()))), line(false)),
            Ok(Some(line(false)))
        );
        assert_eq!(
            prefer_word_timed(Err(LyricsFailure::Network), line(false)),
            Ok(Some(line(false)))
        );
    }
}

#[cfg(test)]
mod enhanced_lrc_tests {
    use super::*;

    #[test]
    fn enhanced_tags_become_chunks_and_leave_clean_text() {
        let lines = parse_lrc("[00:01.00]<00:01.10>Hel<00:01.30>lo <00:01.60>world<00:02.00>");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world");
        let texts: Vec<_> = lines[0].chunks.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["Hel", "lo ", "world"]);
        assert!((lines[0].chunks[1].start_time - 1.3).abs() < 1e-9);
    }

    #[test]
    fn plain_lrc_is_unchanged() {
        let lines = parse_lrc(
            "[00:01.00]Hello <b> world
[00:03.00]Next",
        );
        assert_eq!(lines[0].text, "Hello <b> world");
        assert!(lines[0].chunks.is_empty());
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn a_single_tag_is_stripped_without_chunks() {
        let lines = parse_lrc("[00:01.00]<00:01.10>Hello");
        assert_eq!(lines[0].text, "Hello");
        assert!(lines[0].chunks.is_empty());
    }

    #[test]
    fn a_stray_angle_bracket_does_not_hide_a_later_tag() {
        let (text, chunks) = split_enhanced_words(1.0, "a < b <00:01.50>c <00:02.00>d");
        assert_eq!(text, "a < b c d");
        let texts: Vec<_> = chunks.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["a < b ", "c ", "d"]);
        assert!((chunks[1].start_time - 1.5).abs() < 1e-9);
    }

    #[test]
    fn chunk_ends_use_next_chunk_then_next_line_then_a_beat() {
        let chunk = |t: f64| LyricChunk {
            start_time: t,
            text: "x".into(),
        };
        let line = |t: f64, chunks: Vec<LyricChunk>| LyricLine {
            start_time: t,
            text: "x".into(),
            chunks,
            translation: None,
        };
        let lines = vec![
            line(1.0, vec![chunk(1.0), chunk(1.5)]),
            line(4.0, vec![chunk(4.0), chunk(4.2)]),
        ];
        assert_eq!(chunk_end_times(&lines, 0), vec![1.5, 4.0]);
        let ends = chunk_end_times(&lines, 1);
        assert_eq!(ends[0], 4.2);
        assert!((ends[1] - 4.55).abs() < 1e-9);
        assert!(chunk_end_times(&lines, 9).is_empty());
    }
}
