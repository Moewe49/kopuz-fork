//! Shared lyrics loader: turns a track plus the app config into a lyrics lookup, so the
//! right bar, the fullscreen view and the next-track prefetch do not each repeat the plumbing.

use config::AppConfig;
use utils::lyrics::{LyricsFailure, LyricsRequest};

pub use utils::lyrics::Lyrics;

/// The track fields a lyrics lookup depends on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LyricsTrack {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration: u64,
    pub path: String,
}

impl LyricsTrack {
    pub fn from_track(track: &reader::Track) -> Self {
        Self {
            artist: track.artist.clone(),
            title: track.title.clone(),
            album: track.album.clone(),
            duration: track.duration,
            path: track.path.to_string_lossy().into_owned(),
        }
    }
}

/// The config values a lyrics lookup depends on, copied out so no config lock is held while
/// the lookup runs.
#[derive(Debug, Clone, Default)]
pub struct LyricsSettings {
    pub server_url: Option<String>,
    pub server_token: Option<String>,
    pub server_user_id: Option<String>,
    pub prefer_local: bool,
    pub word_sync: bool,
    /// Signed-in YouTube Music session cookies, if any. Never logged.
    pub yt_cookies: Option<String>,
}

impl LyricsSettings {
    pub fn from_config(conf: &AppConfig) -> Self {
        let (server_url, server_token, server_user_id) = match &conf.server {
            Some(server) => (
                Some(server.url.clone()),
                server.access_token.clone(),
                server.user_id.clone(),
            ),
            None => (None, None, None),
        };
        Self {
            server_url,
            server_token,
            server_user_id,
            prefer_local: conf.prefer_local_lyrics,
            word_sync: conf.prefer_word_synced_lyrics,
            yt_cookies: youtube_cookies(conf),
        }
    }
}

/// Answer already in the in-memory cache, if any.
pub fn cached(track: &LyricsTrack, settings: &LyricsSettings) -> Option<Option<Lyrics>> {
    if let Some(found) = user_override(track) {
        return Some(Some(found));
    }
    utils::lyrics::cached_lyrics(
        &track.artist,
        &track.title,
        &track.album,
        track.duration,
        &track.path,
        settings.word_sync,
    )
}

/// Lyrics the user picked or pasted for this track; wins over every provider.
fn user_override(track: &LyricsTrack) -> Option<Lyrics> {
    utils::lyrics::manual::load_override(&config::lyrics_track_key(&track.path))
}

/// The provider chain without YouTube Music.
/// Inconclusive failures are not cached.
async fn load_standard(
    track: &LyricsTrack,
    settings: &LyricsSettings,
) -> Result<Option<Lyrics>, LyricsFailure> {
    utils::lyrics::fetch_lyrics(&LyricsRequest {
        artist: &track.artist,
        title: &track.title,
        album: &track.album,
        duration: track.duration,
        track_path: &track.path,
        server_url: settings.server_url.as_deref(),
        server_token: settings.server_token.as_deref(),
        server_user_id: settings.server_user_id.as_deref(),
        prefer_local: settings.prefer_local,
        word_sync: settings.word_sync,
    })
    .await
}

#[cfg(not(target_arch = "wasm32"))]
const YOUTUBE_LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Look lyrics up. `Ok(None)` is a conclusive "no lyrics"; `Err` means a source could not be
/// reached and the outcome was not cached.
///
/// YouTube Music tracks also ask YouTube Music for the song's own lyrics, concurrently with the
/// normal chain so neither holds up the other. Its timing matches the playing recording, so it
/// wins ties (see [`merge_youtube`]).
pub async fn load(
    track: &LyricsTrack,
    settings: &LyricsSettings,
) -> Result<Option<Lyrics>, LyricsFailure> {
    if let Some(found) = user_override(track) {
        return Ok(Some(found));
    }
    let result = load_providers(track, settings).await;
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(result, Ok(None))
        && let Some(found) = cross_search(track, settings).await
    {
        let key = utils::lyrics::lyrics_cache_key(
            &track.artist,
            &track.title,
            &track.album,
            track.duration,
            &track.path,
            settings.word_sync,
        );
        utils::lyrics::prime(key, Some(found.clone()));
        return Ok(Some(found));
    }
    result
}

/// Drop the cached answer and look up again (used after an override was cleared).
pub async fn reload(
    track: &LyricsTrack,
    settings: &LyricsSettings,
) -> Result<Option<Lyrics>, LyricsFailure> {
    let key = utils::lyrics::lyrics_cache_key(
        &track.artist,
        &track.title,
        &track.album,
        track.duration,
        &track.path,
        settings.word_sync,
    );
    utils::lyrics::invalidate(&key);
    load(track, settings).await
}

async fn load_providers(
    track: &LyricsTrack,
    settings: &LyricsSettings,
) -> Result<Option<Lyrics>, LyricsFailure> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(video_id) = youtube_video_id(&track.path) {
        if let Some(cached) = cached(track, settings) {
            return Ok(cached);
        }
        // fetch_youtube can chain several slow calls: bound it so it never holds back the
        // standard providers' answer.
        let youtube_lookup = async {
            tokio::time::timeout(
                YOUTUBE_LOOKUP_TIMEOUT,
                fetch_youtube(&video_id, settings.yt_cookies.as_deref()),
            )
            .await
            .unwrap_or(Err(LyricsFailure::Timeout))
        };
        let (youtube, standard) = tokio::join!(youtube_lookup, load_standard(track, settings));
        let merged = match (youtube, standard) {
            (Ok(yt), Ok(other)) => Ok(merge_youtube(yt, other)),
            (Ok(Some(yt)), Err(_)) => Ok(Some(yt)),
            (Ok(None), Err(failure)) | (Err(failure), Err(_)) => Err(failure),
            // YouTube Music was unreachable: keep what the other providers found, and a miss
            // is inconclusive so it is retried next time.
            (Err(failure), Ok(Some(other))) => {
                tracing::debug!(?failure, "youtube music lyrics unavailable");
                Ok(Some(other))
            }
            (Err(failure), Ok(None)) => Err(failure),
        };
        let key = utils::lyrics::lyrics_cache_key(
            &track.artist,
            &track.title,
            &track.album,
            track.duration,
            &track.path,
            settings.word_sync,
        );
        match &merged {
            Ok(value) => utils::lyrics::prime(key, value.clone()),
            // the standard chain may have cached a miss that is not conclusive without YouTube
            Err(_) => utils::lyrics::invalidate(&key),
        }
        return merged;
    }
    load_standard(track, settings).await
}

/// Strip "(Official Video)", "[Lyrics]" style brackets, "- Topic" and "VEVO" noise.
fn strip_noise(text: &str) -> String {
    const NOISE: [&str; 12] = [
        "official",
        "video",
        "lyric",
        "audio",
        "visualizer",
        "hd",
        "hq",
        "4k",
        "music video",
        "remaster",
        "live",
        "clip",
    ];
    let mut out = String::new();
    let mut depth = 0usize;
    let mut bracket = String::new();
    for c in text.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                if depth == 1 {
                    bracket.clear();
                }
                bracket.push(c);
            }
            ')' | ']' if depth > 0 => {
                bracket.push(c);
                depth -= 1;
                if depth == 0 {
                    let lower = bracket.to_lowercase();
                    // keep brackets that are part of the title, e.g. "(feat. X)"
                    if !NOISE.iter().any(|n| lower.contains(n)) {
                        out.push_str(&bracket);
                    }
                }
            }
            _ if depth > 0 => bracket.push(c),
            _ => out.push(c),
        }
    }
    if depth > 0 {
        out.push_str(&bracket);
    }
    let mut cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // ASCII-only lowercasing keeps byte offsets identical to `cleaned`; full Unicode
    // lowercasing can change the length (e.g. 'İ') and make `truncate` split a char.
    let lower = cleaned.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix(" - topic") {
        cleaned.truncate(stripped.len());
    }
    let lower = cleaned.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix("vevo") {
        cleaned.truncate(stripped.trim_end().len());
    }
    cleaned.trim().to_string()
}

/// Longest duration difference (seconds) at which a search hit is still the same recording.
const HIT_DURATION_WINDOW_SECS: u64 = 6;

/// Best search hit `(video_id, title, duration_secs)` for a track: titles contain one another
/// (case-insensitive), durations within the window when both are known, never the playing id.
fn pick_hit(
    title: &str,
    duration: u64,
    own_id: Option<&str>,
    hits: &[(String, String, u64)],
) -> Option<String> {
    let wanted = strip_noise(title).to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    hits.iter()
        .find(|(id, hit_title, hit_duration)| {
            if id.is_empty() || Some(id.as_str()) == own_id {
                return false;
            }
            let hit = strip_noise(hit_title).to_lowercase();
            if hit.is_empty() || !(hit.contains(&wanted) || wanted.contains(&hit)) {
                return false;
            }
            duration == 0
                || *hit_duration == 0
                || duration.abs_diff(*hit_duration) <= HIT_DURATION_WINDOW_SECS
        })
        .map(|(id, _, _)| id.clone())
}

/// Last resort: find the song version on YouTube Music and use its lyrics tab.
#[cfg(not(target_arch = "wasm32"))]
async fn cross_search(track: &LyricsTrack, settings: &LyricsSettings) -> Option<Lyrics> {
    let work = async {
        let artist = strip_noise(&track.artist);
        let title = strip_noise(&track.title);
        if title.is_empty() {
            return None;
        }
        let query = format!("{artist} {title}");
        let cookies = settings.yt_cookies.as_deref();
        let tracks =
            match ::server::ytmusic::search::music_search_tracks(query.trim(), cookies).await {
                Ok(tracks) => tracks,
                Err(error) => {
                    tracing::debug!(%error, "youtube music cross-search failed");
                    return None;
                }
            };
        let hits: Vec<(String, String, u64)> = tracks
            .iter()
            .filter_map(|t| {
                let id = youtube_video_id(&t.path.to_string_lossy())?;
                Some((id, t.title.clone(), t.duration))
            })
            .collect();
        let own_id = youtube_video_id(&track.path);
        let id = pick_hit(&track.title, track.duration, own_id.as_deref(), &hits)?;
        fetch_youtube(&id, cookies).await.ok().flatten()
    };
    tokio::time::timeout(YOUTUBE_LOOKUP_TIMEOUT, work)
        .await
        .ok()
        .flatten()
}

/// Cookies of the signed-in YouTube Music session, if the active server is one.
fn youtube_cookies(conf: &AppConfig) -> Option<String> {
    conf.server
        .as_ref()
        .filter(|s| s.service == config::MusicService::YtMusic && !s.yt_anonymous)
        .and_then(|s| s.access_token.clone())
        .filter(|t| !t.is_empty())
}

/// Video id of a `ytmusic:<id>[:urlhex_...]` track path.
fn youtube_video_id(path: &str) -> Option<String> {
    path.strip_prefix("ytmusic:")?
        .split(':')
        .next()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

#[cfg(not(target_arch = "wasm32"))]
async fn fetch_youtube(
    video_id: &str,
    cookies: Option<&str>,
) -> Result<Option<Lyrics>, LyricsFailure> {
    match ::server::ytmusic::lyrics::fetch(video_id, cookies).await {
        Ok(found) => Ok(found.and_then(youtube_to_lyrics)),
        Err(error) => {
            // errors name the endpoint only, never the cookies
            tracing::warn!(%error, "youtube music lyrics lookup failed");
            Err(LyricsFailure::Network)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn youtube_to_lyrics(found: ::server::ytmusic::lyrics::YtLyrics) -> Option<Lyrics> {
    use ::server::ytmusic::lyrics::YtLyrics;
    match found {
        YtLyrics::Timed(lines) => {
            let mut lines: Vec<utils::lyrics::LyricLine> = lines
                .into_iter()
                .filter(|l| !l.text.trim().is_empty())
                .map(|l| utils::lyrics::LyricLine {
                    start_time: l.start_ms as f64 / 1000.0,
                    text: l.text.trim().to_string(),
                    chunks: Vec::new(),
                    translation: None,
                })
                .collect();
            lines.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
            (!lines.is_empty()).then_some(Lyrics::Synced(lines))
        }
        YtLyrics::Plain(text) => (!text.trim().is_empty()).then_some(Lyrics::Plain(text)),
    }
}

/// Word-timed beats line-timed beats plain.
fn quality(lyrics: &Lyrics) -> u8 {
    if lyrics.has_word_timing() {
        2
    } else if matches!(lyrics, Lyrics::Synced(_)) {
        1
    } else {
        0
    }
}

/// YouTube Music's lyrics win ties: their timing was made for the stream being played.
fn merge_youtube(youtube: Option<Lyrics>, other: Option<Lyrics>) -> Option<Lyrics> {
    match (youtube, other) {
        (Some(yt), Some(other)) => Some(if quality(&yt) >= quality(&other) {
            yt
        } else {
            other
        }),
        (yt, other) => yt.or(other),
    }
}

/// Short, translated reason for a failed lookup.
pub fn reason_text(failure: LyricsFailure) -> String {
    match failure {
        LyricsFailure::Network => i18n::t("lyrics_failed_offline"),
        LyricsFailure::Timeout => i18n::t("lyrics_failed_timeout"),
        LyricsFailure::Auth => i18n::t("lyrics_failed_auth"),
        LyricsFailure::Http(status) => {
            i18n::t_with("lyrics_failed_http", &[("status", status.to_string())])
        }
        LyricsFailure::Parse => i18n::t("lyrics_failed_parse"),
    }
}

/// What the lyrics panel shows for a lookup outcome: a miss and a failure get distinct text.
pub fn display(result: Result<Option<Lyrics>, LyricsFailure>) -> Option<Lyrics> {
    match result {
        Ok(found) => display_cached(found),
        Err(failure) => {
            tracing::warn!(?failure, "lyrics could not be read");
            Some(Lyrics::Plain(i18n::t_with(
                "lyrics_failed",
                &[("reason", reason_text(failure))],
            )))
        }
    }
}

/// Same as [`display`] for an answer that came from the cache (never a failure).
pub fn display_cached(found: Option<Lyrics>) -> Option<Lyrics> {
    // a miss stays `None`: the lyrics view shows its "Find lyrics" screen for it
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use utils::lyrics::LyricLine;

    fn synced(words: bool) -> Lyrics {
        Lyrics::Synced(vec![LyricLine {
            start_time: 1.0,
            text: "x".into(),
            translation: None,
            chunks: if words {
                vec![utils::lyrics::LyricChunk {
                    start_time: 1.0,
                    text: "x".into(),
                }]
            } else {
                Vec::new()
            },
        }])
    }

    #[test]
    fn strip_noise_removes_marketing_brackets_and_channel_suffixes() {
        assert_eq!(strip_noise("Song (Official Video)"), "Song");
        assert_eq!(strip_noise("Song [Lyrics] (feat. Bob)"), "Song (feat. Bob)");
        assert_eq!(strip_noise("Artist - Topic"), "Artist");
        assert_eq!(strip_noise("ArtistVEVO"), "Artist");
        assert_eq!(strip_noise("Plain Title"), "Plain Title");
    }

    fn hit(id: &str, title: &str, secs: u64) -> (String, String, u64) {
        (id.into(), title.into(), secs)
    }

    #[test]
    fn pick_hit_matches_title_and_duration_and_skips_own_id() {
        let hits = vec![
            hit("own", "Song", 200),
            hit("far", "Song", 300),
            hit("other", "Different", 200),
            hit("good", "Song (Official Audio)", 203),
        ];
        assert_eq!(
            pick_hit("Song [Lyrics]", 200, Some("own"), &hits).as_deref(),
            Some("good")
        );
        assert_eq!(pick_hit("Song", 200, Some("own"), &hits[..3]), None);
        // unknown duration accepts the first title match that is not the playing id
        assert_eq!(
            pick_hit("song", 0, Some("own"), &hits).as_deref(),
            Some("far")
        );
        assert_eq!(pick_hit("", 200, None, &hits), None);
    }

    #[test]
    fn video_id_ignores_the_urlhex_suffix() {
        assert_eq!(
            youtube_video_id("ytmusic:abc123:urlhex_00ff").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            youtube_video_id("ytmusic:abc123").as_deref(),
            Some("abc123")
        );
        assert_eq!(youtube_video_id("ytmusic:"), None);
        assert_eq!(youtube_video_id("/music/a.flac"), None);
    }

    #[test]
    fn youtube_wins_ties_but_not_against_better_lyrics() {
        let yt = synced(false);
        assert_eq!(
            merge_youtube(Some(yt.clone()), Some(synced(false))),
            Some(yt.clone())
        );
        assert_eq!(
            merge_youtube(Some(yt), Some(synced(true))),
            Some(synced(true))
        );
        let plain = Lyrics::Plain("p".into());
        assert_eq!(
            merge_youtube(Some(plain.clone()), Some(synced(false))),
            Some(synced(false))
        );
        assert_eq!(
            merge_youtube(Some(synced(false)), Some(plain.clone())),
            Some(synced(false))
        );
        assert_eq!(merge_youtube(None, Some(plain.clone())), Some(plain));
        assert_eq!(merge_youtube(None, None), None);
    }

    #[test]
    fn timed_youtube_lines_drop_blank_interludes() {
        use ::server::ytmusic::lyrics::{TimedLine, YtLyrics};
        let found = YtLyrics::Timed(vec![
            TimedLine {
                start_ms: 2000,
                end_ms: None,
                text: "b".into(),
            },
            TimedLine {
                start_ms: 1000,
                end_ms: None,
                text: "a ".into(),
            },
            TimedLine {
                start_ms: 1500,
                end_ms: None,
                text: " ".into(),
            },
        ]);
        let Some(Lyrics::Synced(lines)) = youtube_to_lyrics(found) else {
            panic!("expected synced lyrics");
        };
        let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a", "b"]);
        assert!((lines[0].start_time - 1.0).abs() < 1e-9);
    }
}
