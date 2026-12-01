//! Append-only listening log (`plays.jsonl`, one JSON object per line) and the
//! aggregation behind the listening-stats view.
//!
//! Appending a single line means a crash can corrupt at most the last line,
//! which `load` simply skips. The file is user data but is still treated as
//! untrusted input: absurd values are dropped.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const DAY_SECS: u64 = 86_400;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_TRACK_SECS: u32 = 24 * 3600;
const MAX_FIELD_LEN: usize = 512;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayEvent {
    /// Unix seconds when the play was counted.
    pub t: u64,
    /// Same key as `listen_counts` (track path string).
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Track length in seconds, 0 if unknown.
    pub secs: u32,
}

/// A track the user left early. Written as its own line with a shape that old
/// readers reject (no `title`/`artist`/`album`/`secs`, so `PlayEvent` parsing
/// fails and the line is dropped): skips never leak into the play stats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkipEvent {
    /// Unix seconds when the track was left.
    pub t: u64,
    /// Same key as [`PlayEvent::id`].
    pub id: String,
    /// Always `true`; a required marker so a line must say what it is.
    pub skip: bool,
    /// Seconds of the track that were heard.
    pub heard: u32,
    /// Track length in seconds, 0 if unknown.
    pub dur: u32,
}

/// Both kinds of lines of the log.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayLog {
    pub plays: Vec<PlayEvent>,
    pub skips: Vec<SkipEvent>,
}

/// Leaving a track after fewer seconds than this counts as a skip ...
pub const SKIP_BELOW_SECS: u64 = 30;
/// ... as does leaving it before this percentage of a known duration.
pub const SKIP_BELOW_PERCENT: u64 = 30;

/// Whether leaving a track after `heard_secs` of `dur_secs` (0 = unknown) was a
/// skip. Callers must not call this for a track that never started.
pub fn is_skip(heard_secs: u64, dur_secs: u64) -> bool {
    heard_secs < SKIP_BELOW_SECS
        || (dur_secs > 0
            && heard_secs.saturating_mul(100) < dur_secs.saturating_mul(SKIP_BELOW_PERCENT))
}

static LOG_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn log_path_slot() -> &'static Mutex<Option<PathBuf>> {
    LOG_PATH.get_or_init(|| Mutex::new(None))
}

/// Where plays are recorded. Set once the config dir is known; until then
/// (and on wasm) `record` is a no-op.
pub fn set_log_path(path: PathBuf) {
    *log_path_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

pub fn log_path() -> Option<PathBuf> {
    log_path_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Build an event from track fields stamped with the current time.
pub fn event_now(id: &str, title: &str, artist: &str, album: &str, duration: u64) -> PlayEvent {
    PlayEvent {
        t: now_secs(),
        id: id.to_string(),
        title: title.to_string(),
        artist: artist.to_string(),
        album: album.to_string(),
        secs: u32::try_from(duration).unwrap_or(0),
    }
}

/// Append to the configured log. Errors are logged, never propagated: losing a
/// stats line must not disturb playback.
#[cfg(not(target_arch = "wasm32"))]
pub fn record(ev: &PlayEvent) {
    let Some(path) = log_path() else { return };
    if let Err(e) = append(&path, ev) {
        eprintln!("[plays] append failed: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
pub fn record(_ev: &PlayEvent) {}

pub fn append(path: &Path, ev: &PlayEvent) -> std::io::Result<()> {
    let mut line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // Single write call so concurrent appenders don't interleave a line.
    f.write_all(line.as_bytes())
}

/// Build a skip stamped with the current time.
pub fn skip_now(id: &str, heard_secs: u64, dur_secs: u64) -> SkipEvent {
    SkipEvent {
        t: now_secs(),
        id: id.to_string(),
        skip: true,
        heard: u32::try_from(heard_secs).unwrap_or(u32::MAX),
        dur: u32::try_from(dur_secs).unwrap_or(0),
    }
}

/// Append a skip to the configured log; errors are logged, never propagated.
#[cfg(not(target_arch = "wasm32"))]
pub fn record_skip(ev: &SkipEvent) {
    let Some(path) = log_path() else { return };
    if let Err(e) = append_skip(&path, ev) {
        eprintln!("[plays] skip append failed: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
pub fn record_skip(_ev: &SkipEvent) {}

pub fn append_skip(path: &Path, ev: &SkipEvent) -> std::io::Result<()> {
    let mut line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line.as_bytes())
}

fn is_sane_skip(ev: &SkipEvent, now: u64) -> bool {
    ev.skip
        && ev.t != 0
        && ev.t <= now + DAY_SECS
        && ev.heard <= MAX_TRACK_SECS
        && ev.dur <= MAX_TRACK_SECS
        && ev.id.len() <= MAX_FIELD_LEN
}

/// Parse only the skip lines of JSON-lines text.
pub fn parse_skips(text: &str, now: u64) -> Vec<SkipEvent> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<SkipEvent>(l.trim()).ok())
        .filter(|e| is_sane_skip(e, now))
        .collect()
}

fn is_sane(ev: &PlayEvent, now: u64) -> bool {
    ev.t != 0
        && ev.t <= now + DAY_SECS
        && ev.secs <= MAX_TRACK_SECS
        && ev.id.len() <= MAX_FIELD_LEN
        && ev.title.len() <= MAX_FIELD_LEN
        && ev.artist.len() <= MAX_FIELD_LEN
        && ev.album.len() <= MAX_FIELD_LEN
}

/// Parse JSON-lines text, skipping unparsable or implausible lines.
pub fn parse(text: &str, now: u64) -> Vec<PlayEvent> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<PlayEvent>(l.trim()).ok())
        .filter(|e| is_sane(e, now))
        .collect()
}

/// Read the newest `MAX_FILE_BYTES` of the log as text; missing or unreadable
/// is `None`.
fn read_log_text(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut skipped_head = false;
    if len > MAX_FILE_BYTES {
        use std::io::Seek;
        f.seek(std::io::SeekFrom::Start(len - MAX_FILE_BYTES)).ok()?;
        skipped_head = true;
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if skipped_head {
        // We landed mid-line; drop the partial first line.
        return Some(text.split_once('\n').map(|(_, r)| r).unwrap_or("").to_string());
    }
    Some(text)
}

/// Read the plays of the log; a missing or unreadable file is an empty
/// history. Skip lines are not plays and are not returned.
pub fn load(path: &Path) -> Vec<PlayEvent> {
    load_log(path).plays
}

/// Read plays and skips in one pass.
pub fn load_log(path: &Path) -> PlayLog {
    let Some(text) = read_log_text(path) else {
        return PlayLog::default();
    };
    let now = now_secs();
    PlayLog {
        plays: parse(&text, now),
        skips: parse_skips(&text, now),
    }
}

/// Empty the log (the "clear listening history" action).
pub fn clear(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    #[default]
    Week,
    Month,
    Year,
    All,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Week, Range::Month, Range::Year, Range::All];

    pub fn days(self) -> Option<u64> {
        match self {
            Range::Week => Some(7),
            Range::Month => Some(30),
            Range::Year => Some(365),
            Range::All => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackStat {
    pub title: String,
    pub artist: String,
    pub plays: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stats {
    pub plays: u32,
    pub seconds: u64,
    pub top_tracks: Vec<TrackStat>,
    /// (name, plays)
    pub top_artists: Vec<(String, u32)>,
    /// (album, artist, plays)
    pub top_albums: Vec<(String, String, u32)>,
}

const TOP_TRACKS: usize = 25;
const TOP_ARTISTS: usize = 15;
const TOP_ALBUMS: usize = 15;

fn rank<K: Ord, V>(map: HashMap<K, (u32, V)>, limit: usize) -> Vec<(K, u32, V)> {
    let mut v: Vec<_> = map.into_iter().map(|(k, (n, x))| (k, n, x)).collect();
    // Most plays first; ties alphabetical so the order is stable.
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(limit);
    v
}

/// Aggregate `events` falling inside `range` (relative to `now`).
pub fn compute(events: &[PlayEvent], range: Range, now: u64) -> Stats {
    let since = range.days().map(|d| now.saturating_sub(d * DAY_SECS));
    let mut stats = Stats::default();
    let mut tracks: HashMap<String, (u32, (String, String))> = HashMap::new();
    let mut artists: HashMap<String, (u32, String)> = HashMap::new();
    let mut albums: HashMap<(String, String), (u32, (String, String))> = HashMap::new();

    for ev in events.iter().filter(|e| since.is_none_or(|s| e.t >= s)) {
        stats.plays += 1;
        stats.seconds += u64::from(ev.secs);
        let t = tracks
            .entry(ev.id.clone())
            .or_insert_with(|| (0, (ev.title.clone(), ev.artist.clone())));
        t.0 += 1;
        // Newest reading of the tags wins; events are appended chronologically.
        t.1 = (ev.title.clone(), ev.artist.clone());

        let artist = ev.artist.trim();
        if !artist.is_empty() {
            // Group case-insensitively, display the first spelling seen.
            artists
                .entry(artist.to_lowercase())
                .or_insert_with(|| (0, artist.to_string()))
                .0 += 1;
        }
        let album = ev.album.trim();
        if !album.is_empty() {
            albums
                .entry((album.to_lowercase(), artist.to_lowercase()))
                .or_insert_with(|| (0, (album.to_string(), artist.to_string())))
                .0 += 1;
        }
    }

    stats.top_tracks = rank(tracks, TOP_TRACKS)
        .into_iter()
        .map(|(_, plays, (title, artist))| TrackStat {
            title,
            artist,
            plays,
        })
        .collect();
    stats.top_artists = rank(artists, TOP_ARTISTS)
        .into_iter()
        .map(|(_, plays, name)| (name, plays))
        .collect();
    stats.top_albums = rank(albums, TOP_ALBUMS)
        .into_iter()
        .map(|(_, plays, (album, artist))| (album, artist, plays))
        .collect();
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 100 * DAY_SECS;

    fn ev(t: u64, id: &str, artist: &str, album: &str, secs: u32) -> PlayEvent {
        PlayEvent {
            t,
            id: id.into(),
            title: id.into(),
            artist: artist.into(),
            album: album.into(),
            secs,
        }
    }

    #[test]
    fn empty_input_gives_empty_stats() {
        assert_eq!(compute(&[], Range::All, NOW), Stats::default());
    }

    #[test]
    fn window_boundary_is_inclusive_and_all_ignores_age() {
        let events = [
            ev(NOW - 7 * DAY_SECS, "a", "X", "", 60),
            ev(NOW - 7 * DAY_SECS - 1, "b", "X", "", 60),
        ];
        assert_eq!(compute(&events, Range::Week, NOW).plays, 1);
        assert_eq!(compute(&events, Range::All, NOW).plays, 2);
    }

    #[test]
    fn ranks_by_plays_groups_artists_and_sums_time() {
        let events = [
            ev(NOW, "a", "Foo", "Al1", 100),
            ev(NOW, "a", " foo ", "Al1", 100),
            ev(NOW, "b", "Bar", "", 50),
            ev(NOW, "c", "", "Al2", 10),
        ];
        let s = compute(&events, Range::Week, NOW);
        assert_eq!(s.plays, 4);
        assert_eq!(s.seconds, 260);
        assert_eq!(s.top_tracks[0].title, "a");
        assert_eq!(s.top_tracks[0].plays, 2);
        assert_eq!(s.top_artists, vec![("Foo".into(), 2), ("Bar".into(), 1)]);
        assert_eq!(s.top_albums[0], ("Al1".into(), "Foo".into(), 2));
        assert_eq!(s.top_albums.len(), 2);
    }

    #[test]
    fn parse_skips_garbage_and_absurd_values() {
        let good = serde_json::to_string(&ev(NOW, "a", "X", "Y", 10)).unwrap();
        let future = serde_json::to_string(&ev(NOW + 5 * DAY_SECS, "f", "X", "Y", 10)).unwrap();
        let long = serde_json::to_string(&ev(NOW, "l", "X", "Y", 90_000)).unwrap();
        let text = format!("{good}\nnot json\n{future}\n{long}\n{{\"t\":1,\"id\"");
        let out = parse(&text, NOW);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn append_and_load_round_trip_with_partial_last_line() {
        let dir = std::env::temp_dir().join(format!("kopuz-plays-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pläys test.jsonl");
        let _ = std::fs::remove_file(&path);
        let e = event_now("a", "T", "A", "B", 30);
        append(&path, &e).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"t\":5,\"id\":")
            .unwrap();
        assert_eq!(load(&path), vec![e]);
        clear(&path).unwrap();
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_skip_thresholds() {
        assert!(is_skip(10, 240));
        assert!(is_skip(29, 0));
        assert!(!is_skip(30, 0), "unknown duration: only the 30 s rule");
        assert!(is_skip(40, 300), "40 s of 300 s is under 30 %");
        assert!(!is_skip(100, 300));
        assert!(!is_skip(90, 300), "exactly 30 % is not a skip");
    }

    fn skip(t: u64, id: &str) -> SkipEvent {
        SkipEvent {
            t,
            id: id.into(),
            skip: true,
            heard: 12,
            dur: 240,
        }
    }

    #[test]
    fn skip_lines_are_ignored_by_play_parser_and_parsed_by_skip_parser() {
        let play = serde_json::to_string(&ev(NOW, "a", "X", "Y", 10)).unwrap();
        let sk = serde_json::to_string(&skip(NOW, "b")).unwrap();
        assert!(sk.contains("\"skip\":true") && !sk.contains("title"));
        let text = format!("{play}\n{sk}\nnot json\n{play}\n");
        let plays = parse(&text, NOW);
        assert_eq!(plays.len(), 2);
        assert!(plays.iter().all(|p| p.id == "a"));
        assert_eq!(parse_skips(&text, NOW), vec![skip(NOW, "b")]);
        // Stats never see skips.
        assert_eq!(compute(&plays, Range::All, NOW).plays, 2);
    }

    #[test]
    fn old_lines_without_skips_still_parse() {
        let old = r#"{"t":86400,"id":"/a.flac","title":"T","artist":"A","album":"B","secs":200}"#;
        assert_eq!(parse(old, NOW).len(), 1);
        assert!(parse_skips(old, NOW).is_empty());
    }

    #[test]
    fn skip_parser_rejects_absurd_or_unmarked_lines() {
        let future = serde_json::to_string(&skip(NOW + 5 * DAY_SECS, "f")).unwrap();
        let unmarked = r#"{"t":5,"id":"x","skip":false,"heard":1,"dur":1}"#;
        let long = r#"{"t":5,"id":"x","skip":true,"heard":1,"dur":999999}"#;
        let text = format!("{future}\n{unmarked}\n{long}\n");
        assert!(parse_skips(&text, NOW).is_empty());
    }

    #[test]
    fn mixed_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("kopuz-skips-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixed.jsonl");
        let _ = std::fs::remove_file(&path);
        let p = event_now("a", "T", "A", "B", 30);
        let s = skip_now("b", 7, 200);
        append(&path, &p).unwrap();
        append_skip(&path, &s).unwrap();
        append(&path, &p).unwrap();
        let log = load_log(&path);
        assert_eq!(log.plays, vec![p.clone(), p.clone()]);
        assert_eq!(log.skips, vec![s]);
        assert_eq!(load(&path), vec![p.clone(), p]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
