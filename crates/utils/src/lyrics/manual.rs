//! Manual lyrics: candidate search across providers and per-track overrides the
//! user picked, pasted or imported.
//!
//! Interface fixed first (HANDOFF L1) so the hooks and UI packages can build
//! against it while the provider work fills the bodies in.

use super::Lyrics;
use percent_encoding::NON_ALPHANUMERIC;
use serde::Deserialize;
use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::Poll;
use std::time::Duration;

/// Where a candidate came from; shown as a badge in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsSource {
    Lrclib,
    Netease,
    Kugou,
    LyricsOvh,
    YouTubeMusic,
    Manual,
}

impl LyricsSource {
    /// Short display name (not translated: these are service names).
    pub fn label(self) -> &'static str {
        match self {
            LyricsSource::Lrclib => "LRCLIB",
            LyricsSource::Netease => "NetEase",
            LyricsSource::Kugou => "Kugou",
            LyricsSource::LyricsOvh => "lyrics.ovh",
            LyricsSource::YouTubeMusic => "YouTube Music",
            LyricsSource::Manual => "Manual",
        }
    }
}

/// One search hit with its lyrics already fetched, ready to preview and pick.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricsCandidate {
    pub source: LyricsSource,
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Recording length in seconds when the provider reports it.
    pub duration: Option<u64>,
    pub lyrics: Lyrics,
}

/// Hits kept per provider.
const PER_PROVIDER: usize = 5;
/// Upper bound for one provider; the others do not wait longer.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(11);

/// Runs `fut` with a time limit (`None` on expiry). The web build has no timer here, so it
/// relies on the per-request timeouts alone.
pub(super) async fn bounded<T>(limit: Duration, fut: impl Future<Output = T>) -> Option<T> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::time::timeout(limit, fut).await.ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = limit;
        Some(fut.await)
    }
}

/// Polls all futures to completion concurrently and returns their outputs in order.
pub(super) async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut slots: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut done: Vec<Option<F::Output>> = slots.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (slot, out) in slots.iter_mut().zip(done.iter_mut()) {
            if out.is_none() {
                match slot.as_mut().poll(cx) {
                    Poll::Ready(v) => *out = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    done.into_iter().flatten().collect()
}

/// Search every web provider for `artist` / `title` (the user may have edited
/// them) and return all hits that carry lyrics, best first: closest duration to
/// `duration` (0 = unknown), synced before plain. Never errors: an unreachable
/// provider just contributes nothing. Bounded in time and in hits per provider.
pub async fn search_candidates(artist: &str, title: &str, duration: u64) -> Vec<LyricsCandidate> {
    let (artist, title) = (artist.trim(), title.trim());
    if title.is_empty() {
        return Vec::new();
    }
    let (lrclib, netease, kugou, ovh) = tokio::join!(
        bounded(PROVIDER_TIMEOUT, lrclib_candidates(artist, title)),
        bounded(
            PROVIDER_TIMEOUT,
            super::netease::candidates(artist, title, PER_PROVIDER)
        ),
        bounded(
            PROVIDER_TIMEOUT,
            super::kugou::candidates(artist, title, duration, PER_PROVIDER)
        ),
        bounded(
            PROVIDER_TIMEOUT,
            super::lyrics_ovh::candidates(artist, title)
        ),
    );
    let all: Vec<LyricsCandidate> = [lrclib, netease, kugou, ovh]
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    rank_candidates(all, duration)
}

/// Sorts best first (closest duration, then synced before plain, word-timed first) and drops
/// candidates whose lyrics text repeats a better one.
pub(super) fn rank_candidates(
    mut all: Vec<LyricsCandidate>,
    duration: u64,
) -> Vec<LyricsCandidate> {
    all.sort_by_key(|c| {
        let diff = match (duration, c.duration) {
            (d, Some(len)) if d > 0 => len.abs_diff(d),
            _ => u64::MAX,
        };
        let kind = match &c.lyrics {
            l if l.has_word_timing() => 0u8,
            Lyrics::Synced(_) => 1,
            Lyrics::Plain(_) => 2,
        };
        (diff, kind)
    });
    let mut seen = HashSet::new();
    all.retain(|c| seen.insert(lyrics_fingerprint(&c.lyrics)));
    all
}

/// The words of the lyrics, lowercased and whitespace-normalised, so a synced and a plain copy
/// of the same text compare equal.
fn lyrics_fingerprint(lyrics: &Lyrics) -> String {
    let texts: Vec<&str> = match lyrics {
        Lyrics::Synced(lines) => lines.iter().map(|l| l.text.as_str()).collect(),
        Lyrics::Plain(text) => text.lines().collect(),
    };
    texts
        .iter()
        .flat_map(|t| t.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Debug, Deserialize)]
struct LrclibHit {
    #[serde(rename = "trackName", default)]
    track_name: String,
    #[serde(rename = "artistName", default)]
    artist_name: String,
    #[serde(rename = "albumName", default)]
    album_name: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(rename = "syncedLyrics", default)]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics", default)]
    plain_lyrics: Option<String>,
}

fn lrclib_hit_to_candidate(hit: LrclibHit) -> Option<LyricsCandidate> {
    let synced = hit
        .synced_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    let lyrics = match (synced, hit.plain_lyrics.as_deref()) {
        (Some(s), _) => {
            let lines = super::parse_lrc(s);
            if lines.is_empty() {
                return None;
            }
            Lyrics::Synced(lines)
        }
        (None, Some(p)) if !p.trim().is_empty() => Lyrics::Plain(p.trim().to_string()),
        _ => return None,
    };
    Some(LyricsCandidate {
        source: LyricsSource::Lrclib,
        artist: hit.artist_name,
        title: hit.track_name,
        album: hit.album_name.unwrap_or_default(),
        duration: hit.duration.filter(|d| *d > 0.0).map(|d| d.round() as u64),
        lyrics,
    })
}

async fn lrclib_candidates(artist: &str, title: &str) -> Vec<LyricsCandidate> {
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let urls = [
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
    let user_agent = concat!("Kopuz/", env!("CARGO_PKG_VERSION"));
    let jobs = urls.iter().map(|url| async move {
        let req = super::http_client()
            .get(url)
            .header("User-Agent", user_agent);
        let Ok(resp) = super::send_checked(req).await else {
            return Vec::new();
        };
        resp.json::<Vec<LrclibHit>>().await.unwrap_or_default()
    });
    join_all(jobs.collect())
        .await
        .into_iter()
        .flat_map(|hits| {
            hits.into_iter()
                .take(PER_PROVIDER)
                .filter_map(lrclib_hit_to_candidate)
        })
        .collect()
}

// --- Per-track overrides -------------------------------------------------

static OVERRIDE_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn override_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    OVERRIDE_DIR.get_or_init(|| Mutex::new(None))
}

/// Directory that holds override files. Set once at startup next to the other
/// app data (see `config::plays::set_log_path`); until then overrides are off.
pub fn set_override_dir(dir: PathBuf) {
    *override_dir_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

/// Stable 64-bit FNV-1a; `DefaultHasher` may change between Rust versions.
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn override_path(track_key: &str) -> Option<PathBuf> {
    let dir = override_dir_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()?;
    Some(dir.join(format!("{:016x}.lrc", fnv1a(track_key))))
}

/// The user's chosen lyrics for `track_key` (`config::lyrics_track_key`), if any.
pub fn load_override(track_key: &str) -> Option<Lyrics> {
    let text = std::fs::read_to_string(override_path(track_key)?).ok()?;
    parse_user_lyrics(&text)
}

/// Store `lyrics` as the override for `track_key` (as LRC for synced lyrics,
/// plain text otherwise).
pub fn save_override(track_key: &str, lyrics: &Lyrics) -> std::io::Result<()> {
    let path = override_path(track_key).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "lyrics override dir not set")
    })?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, lyrics_to_lrc(lyrics))
}

/// Remove the override for `track_key`; a missing file is not an error.
pub fn clear_override(track_key: &str) -> std::io::Result<()> {
    let Some(path) = override_path(track_key) else {
        return Ok(());
    };
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The text form stored on disk and shown for editing: `[mm:ss.xx]text` lines for synced
/// lyrics (word timing dropped, a translation on the line below), the text itself for plain.
/// A synced result of fewer than two lines is stored as plain text, which is how
/// [`parse_user_lyrics`] would read it back anyway.
pub fn lyrics_to_lrc(lyrics: &Lyrics) -> String {
    match lyrics {
        Lyrics::Plain(text) => text.clone(),
        Lyrics::Synced(lines) if lines.len() < 2 => lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Lyrics::Synced(lines) => {
            let mut out = String::new();
            for line in lines {
                let centis = (line.start_time.max(0.0) * 100.0).round() as u64;
                out.push_str(&format!(
                    "[{:02}:{:02}.{:02}]{}\n",
                    centis / 6000,
                    centis % 6000 / 100,
                    centis % 100,
                    line.text
                ));
                if let Some(translation) = &line.translation {
                    for extra in translation.lines().filter(|l| !l.trim().is_empty()) {
                        out.push_str(extra);
                        out.push('\n');
                    }
                }
            }
            out
        }
    }
}

/// Parse text the user pasted or imported: LRC (with `[mm:ss.xx]` stamps)
/// becomes synced lyrics, anything else plain. `None` for blank input.
pub fn parse_user_lyrics(text: &str) -> Option<Lyrics> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let stamped = text.lines().filter(|l| has_time_stamp(l)).count();
    if stamped >= 2 {
        let lines = super::parse_lrc(&text);
        if !lines.is_empty() {
            return Some(Lyrics::Synced(lines));
        }
    }
    let plain = text.trim();
    (!plain.is_empty()).then(|| Lyrics::Plain(plain.to_string()))
}

/// Whether a line opens with a `[mm:ss]` / `[mm:ss.xx]` stamp.
fn has_time_stamp(line: &str) -> bool {
    line.trim_start()
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .is_some_and(|(stamp, _)| super::parse_lrc_time(stamp).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::LyricLine;

    fn line(start_time: f64, text: &str) -> LyricLine {
        LyricLine {
            start_time,
            text: text.to_string(),
            chunks: Vec::new(),
            translation: None,
        }
    }

    fn candidate(duration: Option<u64>, lyrics: Lyrics) -> LyricsCandidate {
        LyricsCandidate {
            source: LyricsSource::Lrclib,
            artist: "A".into(),
            title: "T".into(),
            album: String::new(),
            duration,
            lyrics,
        }
    }

    #[test]
    fn user_text_is_classified() {
        let lrc = "[00:01.00]one\r\n[00:05.50]two\r\n";
        assert!(matches!(parse_user_lyrics(lrc), Some(Lyrics::Synced(l)) if l.len() == 2));
        assert_eq!(
            parse_user_lyrics("  just words\nmore words \n"),
            Some(Lyrics::Plain("just words\nmore words".into()))
        );
        // one stamp is not enough to call it LRC
        assert!(matches!(
            parse_user_lyrics("[00:01.00]solo"),
            Some(Lyrics::Plain(_))
        ));
        assert_eq!(parse_user_lyrics(" \n\t"), None);
        assert_eq!(parse_user_lyrics(""), None);
    }

    #[test]
    fn lrc_text_round_trips() {
        let mut l = line(61.25, "second");
        l.translation = Some("(zweite)".into());
        let synced = Lyrics::Synced(vec![line(1.0, "first"), l]);
        let text = lyrics_to_lrc(&synced);
        assert_eq!(text, "[00:01.00]first\n[01:01.25]second\n(zweite)\n");
        assert_eq!(parse_user_lyrics(&text), Some(synced));
    }

    #[test]
    fn fnv1a_is_stable() {
        assert_eq!(fnv1a(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a("a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn override_save_load_clear() {
        let dir = std::env::temp_dir().join(format!(
            "kopuz-lyrics-override-test-{}-{}",
            std::process::id(),
            fnv1a("x")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        // clearing before the dir is set or the file exists is fine
        assert!(clear_override("a|b").is_ok());
        set_override_dir(dir.clone());
        assert_eq!(load_override("a|b"), None);

        let synced = Lyrics::Synced(vec![line(1.0, "one"), line(2.5, "two")]);
        save_override("a|b", &synced).expect("save synced");
        assert_eq!(load_override("a|b"), Some(synced));
        assert_eq!(load_override("other"), None);

        let plain = Lyrics::Plain("plain text".into());
        save_override("a|b", &plain).expect("save plain");
        assert_eq!(load_override("a|b"), Some(plain));

        clear_override("a|b").expect("clear");
        assert_eq!(load_override("a|b"), None);
        clear_override("a|b").expect("clear twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidates_sort_by_duration_then_synced_and_dedupe() {
        let synced = |t: &str| Lyrics::Synced(vec![line(1.0, t), line(2.0, "x")]);
        let ranked = rank_candidates(
            vec![
                candidate(Some(300), Lyrics::Plain("far plain".into())),
                candidate(Some(200), Lyrics::Plain("near plain".into())),
                candidate(Some(200), synced("near synced")),
                candidate(None, synced("unknown")),
                // same words as the synced near one: a duplicate
                candidate(Some(201), Lyrics::Plain("Near   synced\nx".into())),
            ],
            200,
        );
        let order: Vec<_> = ranked
            .iter()
            .map(|c| lyrics_fingerprint(&c.lyrics))
            .collect();
        assert_eq!(
            order,
            ["near synced x", "near plain", "far plain", "unknown x"]
        );
    }
}
