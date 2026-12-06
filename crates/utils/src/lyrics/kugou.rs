//! Kugou: large catalog of line-synced LRC lyrics, read anonymously.
//!
//! Search returns candidates with an id and access key; the download answers JSON whose
//! `content` is the base64 of an LRC file (with a few header tags and credit lines).

use super::manual::{LyricsCandidate, LyricsSource, bounded, join_all};
use super::{LyricLine, Lyrics, LyricsFailure, ProviderResult, http_client, send_checked};
use std::time::Duration;

const SEARCH_URL: &str = "https://lyrics.kugou.com/search";
const DOWNLOAD_URL: &str = "https://lyrics.kugou.com/download";
const KUGOU_TIMEOUT: Duration = Duration::from_secs(5);
/// How far a hit's length may stray from the track's before it is another recording.
const DURATION_SLACK_MS: u64 = 6_000;
/// Minimum title similarity (0-100) for an automatic pick.
const MIN_TITLE_SCORE: f64 = 50.0;
/// Credit labels (lowercase) that open Kugou lyrics; only checked near the top.
const CREDIT_LABELS: &[&str] = &[
    "作词",
    "作曲",
    "编曲",
    "词",
    "曲",
    "制作人",
    "演唱",
    "歌手",
    "混音",
    "lyrics",
    "lyricist",
    "lyrics by",
    "composer",
    "composed by",
    "written by",
    "words by",
    "music by",
    "arranger",
    "arranged by",
    "producer",
    "produced by",
];
const CREDIT_WINDOW: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct KugouHit {
    pub id: String,
    pub access_key: String,
    pub song: String,
    pub singer: String,
    pub duration_ms: u64,
}

/// Search hits out of the search response body.
pub(super) fn parse_search(value: &serde_json::Value) -> Vec<KugouHit> {
    let Some(list) = value.get("candidates").and_then(|c| c.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            let id = match c.get("id")? {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => return None,
            };
            let access_key = c.get("accesskey")?.as_str()?.to_string();
            if id.is_empty() || access_key.is_empty() {
                return None;
            }
            let text = |k: &str| {
                c.get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            Some(KugouHit {
                id,
                access_key,
                song: text("song"),
                singer: text("singer"),
                duration_ms: c.get("duration").and_then(|d| d.as_u64()).unwrap_or(0),
            })
        })
        .collect()
}

/// Standard-alphabet base64; whitespace and padding are ignored, anything else is an error.
pub(super) fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The LRC text inside a download response.
pub(super) fn decode_download(value: &serde_json::Value) -> Option<String> {
    let content = value.get("content")?.as_str()?;
    let bytes = base64_decode(content)?;
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_string())
}

fn is_credit(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    if lower.contains("kugou") {
        return true;
    }
    lower
        .split_once([':', '：'])
        .is_some_and(|(label, _)| CREDIT_LABELS.contains(&label.trim()))
}

/// Parses Kugou's LRC, dropping the "Title - Artist" header line and the credit lines at the top.
pub(super) fn parse_kugou_lrc(lrc: &str, title: &str) -> Option<Lyrics> {
    let parsed = super::parse_lrc(lrc);
    let title_lower = title.trim().to_lowercase();
    let mut lines: Vec<LyricLine> = Vec::with_capacity(parsed.len());
    for (i, line) in parsed.into_iter().enumerate() {
        let lower = line.text.to_lowercase();
        let header = line.start_time <= 1.0
            && !title_lower.is_empty()
            && lower.contains(&title_lower)
            && lower.contains(" - ");
        if header || lower.contains("kugou") || (i < CREDIT_WINDOW && is_credit(&line.text)) {
            continue;
        }
        lines.push(line);
    }
    (!lines.is_empty()).then_some(Lyrics::Synced(lines))
}

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

/// Dice similarity of the word sets on a 0-100 scale.
fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (tokens(a), tokens(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = b.iter().filter(|t| a.contains(t)).count();
    200.0 * shared as f64 / (a.len() + b.len()) as f64
}

/// The hit that is the same recording as the query: matching title, similar length,
/// closest length first (Kugou lists its best guess first, which breaks ties).
pub(super) fn pick_hit<'a>(
    hits: &'a [KugouHit],
    title: &str,
    duration_ms: u64,
) -> Option<&'a KugouHit> {
    let mut best: Option<(u64, &KugouHit)> = None;
    for hit in hits {
        if similarity(&hit.song, title) < MIN_TITLE_SCORE {
            continue;
        }
        let diff = if duration_ms > 0 && hit.duration_ms > 0 {
            hit.duration_ms.abs_diff(duration_ms)
        } else {
            0
        };
        if diff > DURATION_SLACK_MS {
            continue;
        }
        if best.is_none_or(|(d, _)| diff < d) {
            best = Some((diff, hit));
        }
    }
    best.map(|(_, h)| h)
}

async fn get_json(url: &str, query: &[(&str, &str)]) -> Result<serde_json::Value, ProviderResult> {
    let resp = send_checked(http_client().get(url).query(query).timeout(KUGOU_TIMEOUT)).await?;
    resp.json::<serde_json::Value>()
        .await
        .map_err(|_| ProviderResult::Failed(LyricsFailure::Parse))
}

async fn search_hits(
    artist: &str,
    title: &str,
    duration_ms: u64,
) -> Result<Vec<KugouHit>, ProviderResult> {
    let keyword = format!("{artist} - {title}");
    let keyword = keyword.trim_matches([' ', '-']).to_string();
    if keyword.is_empty() {
        return Ok(Vec::new());
    }
    let duration = duration_ms.to_string();
    let value = get_json(
        SEARCH_URL,
        &[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", keyword.as_str()),
            ("duration", duration.as_str()),
            ("hash", ""),
        ],
    )
    .await?;
    Ok(parse_search(&value))
}

async fn download(hit: &KugouHit, title: &str) -> Result<Option<Lyrics>, ProviderResult> {
    let value = get_json(
        DOWNLOAD_URL,
        &[
            ("ver", "1"),
            ("client", "pc"),
            ("id", hit.id.as_str()),
            ("accesskey", hit.access_key.as_str()),
            ("fmt", "lrc"),
            ("charset", "utf8"),
        ],
    )
    .await?;
    let lrc = decode_download(&value).ok_or(ProviderResult::Failed(LyricsFailure::Parse))?;
    Ok(parse_kugou_lrc(&lrc, title))
}

/// Lyrics for a track from Kugou (the best-matching hit only).
pub(super) async fn fetch_from_kugou(artist: &str, title: &str, duration: u64) -> ProviderResult {
    let duration_ms = duration.saturating_mul(1000);
    let hits = match search_hits(artist, title, duration_ms).await {
        Ok(hits) => hits,
        Err(e) => return e,
    };
    let Some(hit) = pick_hit(&hits, title, duration_ms) else {
        return ProviderResult::NotFound;
    };
    match download(hit, title).await {
        Ok(found) => super::option_to_result(found),
        Err(e) => e,
    }
}

/// Up to `limit` search hits with their lyrics, for the manual picker.
pub(super) async fn candidates(
    artist: &str,
    title: &str,
    duration: u64,
    limit: usize,
) -> Vec<LyricsCandidate> {
    let Ok(hits) = search_hits(artist, title, duration.saturating_mul(1000)).await else {
        return Vec::new();
    };
    let jobs = hits.into_iter().take(limit).map(|hit| async move {
        let lyrics = bounded(KUGOU_TIMEOUT * 2, download(&hit, &hit.song))
            .await
            .and_then(|r| r.ok())
            .flatten()?;
        Some(LyricsCandidate {
            source: LyricsSource::Kugou,
            artist: hit.singer.clone(),
            title: hit.song.clone(),
            album: String::new(),
            duration: (hit.duration_ms > 0).then_some(hit.duration_ms / 1000),
            lyrics,
        })
    });
    join_all(jobs.collect())
        .await
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // base64 of "[ti:Get Lucky]\r\n[ar:Daft Punk]\r\n[00:00.00]Get Lucky - Daft Punk\r\n
    // [00:01.00]作词 : Someone\r\n[00:31.76]Like the legend\r\n[00:36.20]All ends with beginnings"
    fn fixture_lrc() -> String {
        "[ti:Get Lucky]\r\n[ar:Daft Punk]\r\n[00:00.00]Get Lucky - Daft Punk\r\n[00:01.00]作词 : Someone\r\n[00:31.76]Like the legend\r\n[00:36.20]All ends with beginnings".to_string()
    }

    fn encode(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, b)| a | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn base64_round_trips() {
        for s in ["", "a", "ab", "abc", "abcd", "作词 : 测试"] {
            assert_eq!(base64_decode(&encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert!(base64_decode("ab$d").is_none());
    }

    #[test]
    fn search_response_is_parsed() {
        let json = serde_json::json!({"status":200,"candidates":[
            {"id":"172586374","accesskey":"ABC","singer":"Daft Punk","song":"Get Lucky","duration":369658},
            {"id":172586025,"accesskey":"DEF","singer":"X","song":"Y","duration":1000},
            {"id":"","accesskey":"nope"}
        ]});
        let hits = parse_search(&json);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "172586374");
        assert_eq!(hits[0].duration_ms, 369_658);
        assert_eq!(hits[1].id, "172586025");
        assert!(parse_search(&serde_json::json!({"status":200})).is_empty());
    }

    #[test]
    fn download_is_decoded_and_credits_removed() {
        let json = serde_json::json!({"status":200,"content": encode(fixture_lrc().as_bytes())});
        let lrc = decode_download(&json).unwrap();
        let Some(Lyrics::Synced(lines)) = parse_kugou_lrc(&lrc, "Get Lucky") else {
            panic!("expected synced lyrics");
        };
        let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Like the legend", "All ends with beginnings"]);
        assert!((lines[0].start_time - 31.76).abs() < 0.01);
    }

    #[test]
    fn credit_words_deep_in_the_song_survive() {
        let mut lrc = String::new();
        for i in 0..14 {
            lrc.push_str(&format!("[00:{:02}.00]line {i}\n", i + 2));
        }
        lrc.push_str("[01:00.00]Music: the sound of you\n");
        let Some(Lyrics::Synced(lines)) = parse_kugou_lrc(&lrc, "Other") else {
            panic!("expected synced lyrics");
        };
        assert_eq!(lines.len(), 15);
    }

    #[test]
    fn the_right_recording_is_picked() {
        let hit = |id: &str, song: &str, ms| KugouHit {
            id: id.into(),
            access_key: "k".into(),
            song: song.into(),
            singer: "A".into(),
            duration_ms: ms,
        };
        let hits = [
            hit("1", "Get Lucky (Radio Edit)", 248_000),
            hit("2", "Get Lucky", 369_000),
            hit("3", "Something Else", 369_000),
        ];
        assert_eq!(pick_hit(&hits, "Get Lucky", 369_658).unwrap().id, "2");
        assert_eq!(pick_hit(&hits, "Get Lucky", 0).unwrap().id, "1");
        assert!(pick_hit(&hits, "Get Lucky", 100_000).is_none());
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Network check: `cargo test -p utils live_kugou -- --ignored --nocapture`.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "needs network"]
    async fn live_kugou_and_ovh_find_a_known_song() {
        let ProviderResult::Found(Lyrics::Synced(lines)) =
            fetch_from_kugou("Daft Punk", "Get Lucky", 369).await
        else {
            panic!("kugou found nothing");
        };
        println!("kugou: {} lines, first {:?}", lines.len(), lines[0]);
        let ovh = super::super::lyrics_ovh::fetch_from_ovh("Daft Punk", "Get Lucky").await;
        println!("ovh: {:?}", matches!(ovh, ProviderResult::Found(_)));
    }
}
