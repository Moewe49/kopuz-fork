//! NetEase Cloud Music: line-timed LRC for most of its catalog and word-timed `yrc` where it
//! has one, read anonymously through the web API (ported from upstream's daemon provider).
//!
//! Used as a fallback after LRCLIB and for "Look for word-synced lyrics": the title and artist are
//! sent to music.163.com, and the web API only answers a browser-looking client.

use super::manual::{LyricsCandidate, LyricsSource, join_all};
use super::{LyricChunk, LyricLine, Lyrics, http_client, parse_lrc};
use std::time::Duration;

const SEARCH_URL: &str = "https://music.163.com/api/search/get";
const LYRIC_URL: &str = "https://music.163.com/api/song/lyric/v1";
const NETEASE_TIMEOUT: Duration = Duration::from_secs(5);
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";
const REFERER: &str = "https://music.163.com/";
/// How far a candidate's length may stray from the track's before it is another recording.
const DURATION_SLACK_MS: u64 = 5_000;
/// Minimum title/artist similarity (0-100) for a search hit to count as the same song.
const MIN_MATCH_SCORE: f64 = 65.0;
/// Credit lines NetEase puts at the top of a song's lyrics, which are not sung.
const CREDIT_LABELS: &[&str] = &[
    "作词",
    "作曲",
    "编曲",
    "制作人",
    "制作",
    "混音",
    "母带",
    "和声",
    "吉他",
    "贝斯",
    "鼓",
    "弦乐",
    "录音",
    "监制",
    "出品",
    "发行",
    "词",
    "曲",
];

/// Lyrics for a track from NetEase, word-timed when available. Any failure is a plain `None`:
/// this provider is a bonus on top of the normal chain and never produces an error.
pub(super) async fn fetch_from_netease(
    artist: &str,
    title: &str,
    duration_secs: u64,
) -> Option<Lyrics> {
    let query = format!("{title} {artist}");
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let search = get(SEARCH_URL, &[("s", query), ("type", "1"), ("limit", "5")]).await?;
    let songs = search.pointer("/result/songs")?.as_array()?;
    let id = best_song_id(songs, query, duration_secs.saturating_mul(1000))?.to_string();
    lyrics_by_id(&id).await
}

/// The lyrics of one NetEase song id, word-timed when available.
async fn lyrics_by_id(id: &str) -> Option<Lyrics> {
    let lyric = get(LYRIC_URL, &[("id", id), ("lv", "1"), ("yv", "1")]).await?;

    if let Some(yrc) = lyric.pointer("/yrc/lyric").and_then(|v| v.as_str()) {
        let lines = parse_yrc(yrc);
        if !lines.is_empty() {
            return Some(Lyrics::Synced(lines));
        }
    }
    let lrc = lyric.pointer("/lrc/lyric").and_then(|v| v.as_str())?;
    let lines = parse_lrc(&without_credits(lrc));
    (!lines.is_empty()).then_some(Lyrics::Synced(lines))
}

/// Up to `limit` search hits with their lyrics, for the manual picker.
pub(super) async fn candidates(artist: &str, title: &str, limit: usize) -> Vec<LyricsCandidate> {
    let query = format!("{title} {artist}");
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let limit_text = limit.to_string();
    let Some(search) = get(
        SEARCH_URL,
        &[("s", query), ("type", "1"), ("limit", limit_text.as_str())],
    )
    .await
    else {
        return Vec::new();
    };
    let Some(songs) = search.pointer("/result/songs").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let jobs = songs.iter().take(limit).filter_map(|song| {
        let id = song.get("id")?.as_i64()?.to_string();
        let name = song.get("name")?.as_str()?.to_string();
        let artists = song
            .get("artists")
            .and_then(|a| a.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|a| a.get("name")?.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let album = song
            .pointer("/album/name")
            .and_then(|a| a.as_str())
            .unwrap_or_default()
            .to_string();
        let length = song.get("duration").and_then(|d| d.as_u64()).unwrap_or(0);
        Some(async move {
            let lyrics = lyrics_by_id(&id).await?;
            Some(LyricsCandidate {
                source: LyricsSource::Netease,
                artist: artists,
                title: name,
                album,
                duration: (length > 0).then_some(length / 1000),
                lyrics,
            })
        })
    });
    join_all(jobs.collect())
        .await
        .into_iter()
        .flatten()
        .collect()
}

async fn get(url: &str, query: &[(&str, &str)]) -> Option<serde_json::Value> {
    let response = http_client()
        .get(url)
        .query(query)
        .header("User-Agent", USER_AGENT)
        .header("Referer", REFERER)
        .timeout(NETEASE_TIMEOUT)
        .send()
        .await
        .map_err(|e| tracing::debug!(error = %e.without_url(), "netease request failed"))
        .ok()?;
    let value = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| tracing::debug!(error = %e.without_url(), "netease json failed"))
        .ok()?;
    // NetEase answers HTTP 200 with an error code in the body
    (value.get("code").and_then(|c| c.as_i64()) == Some(200)).then_some(value)
}

/// The candidate whose name and artists match the query best, when it matches well enough
/// and, if the track's length is known, is the same recording.
fn best_song_id(songs: &[serde_json::Value], query: &str, duration_ms: u64) -> Option<i64> {
    let mut best: Option<(f64, i64)> = None;
    for song in songs {
        let Some(name) = song.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        let Some(id) = song.get("id").and_then(|i| i.as_i64()) else {
            continue;
        };
        let artists = song
            .get("artists")
            .and_then(|a| a.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|a| a.get("name")?.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let length = song.get("duration").and_then(|d| d.as_u64()).unwrap_or(0);
        if duration_ms > 0 && length > 0 && length.abs_diff(duration_ms) > DURATION_SLACK_MS {
            continue;
        }
        let score = match_score(&format!("{name} {artists}"), query);
        // strictly greater: a tie goes to the earlier candidate, NetEase lists its best guess first
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, id));
        }
    }
    best.and_then(|(score, id)| (score >= MIN_MATCH_SCORE).then_some(id))
}

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

/// Word-overlap similarity of two strings on a 0-100 scale (Dice coefficient on word sets).
fn match_score(candidate: &str, query: &str) -> f64 {
    let a = tokens(candidate);
    let b = tokens(query);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = b.iter().filter(|t| a.contains(t)).count();
    200.0 * shared as f64 / (a.len() + b.len()) as f64
}

/// `yrc` lines read `[start,length](start,length,0)word(start,length,0)word...` in
/// milliseconds; the JSON lines between them are credits and are skipped.
fn parse_yrc(yrc: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in yrc.lines() {
        let Some((head, mut rest)) = raw.strip_prefix('[').and_then(|r| r.split_once(']')) else {
            continue;
        };
        let Some(line_start) = first_ms(head) else {
            continue;
        };
        let mut chunks = Vec::new();
        while let Some((at, after)) = split_timing(rest) {
            let end = next_timing(after);
            let word = &after[..end];
            if !word.is_empty() {
                chunks.push(LyricChunk {
                    start_time: at as f64 / 1000.0,
                    text: word.to_string(),
                });
            }
            rest = &after[end..];
        }
        if chunks.is_empty() {
            continue;
        }
        let text = chunks
            .iter()
            .map(|c| c.text.as_str())
            .collect::<String>()
            .trim()
            .to_string();
        lines.push(LyricLine {
            start_time: line_start as f64 / 1000.0,
            text,
            chunks,
            translation: None,
        });
    }
    lines.sort_by(|a, b| {
        a.start_time
            .partial_cmp(&b.start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    lines
}

/// Splits a leading `(start,length,flag)` tuple (all digits) off `text`; words that merely
/// start with a bracket, like `(ooh)`, are not timings.
fn split_timing(text: &str) -> Option<(u64, &str)> {
    let (timing, after) = text.strip_prefix('(')?.split_once(')')?;
    let mut fields = timing.split(',');
    let mut next = || {
        let f = fields.next()?;
        (!f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())).then_some(f)
    };
    let (start, _len, _flag) = (next()?, next()?, next()?);
    if fields.next().is_some() {
        return None;
    }
    Some((start.parse().ok()?, after))
}

/// Byte offset of the next timing tuple in `text`, or its length.
fn next_timing(text: &str) -> usize {
    text.char_indices()
        .filter(|(_, c)| *c == '(')
        .map(|(i, _)| i)
        .find(|&i| split_timing(&text[i..]).is_some())
        .unwrap_or(text.len())
}

fn first_ms(field: &str) -> Option<u64> {
    field.split(',').next()?.trim().parse().ok()
}

/// The LRC with the credit lines at its top taken out, so they are not shown as sung words.
fn without_credits(lrc: &str) -> String {
    lrc.lines()
        .filter(|line| {
            let text = line.rsplit(']').next().unwrap_or(line).trim();
            !CREDIT_LABELS.iter().any(|label| {
                text.strip_prefix(label)
                    .is_some_and(|rest| rest.trim_start().starts_with([':', '：']))
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const YRC: &str = r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"Sevänen"}]}
[53880,2910](53880,960,0)Old (54840,390,0)is (55230,450,0)my (55680,1110,0)moon
[56940,2850](56940,1050,0)Circle (57990,540,0)is (58530,1260,0)complete"#;

    #[test]
    fn yrc_becomes_word_timed_lines() {
        let lines = parse_yrc(YRC);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].chunks.len(), 4);
        assert_eq!(lines[0].chunks[0].text, "Old ");
        assert_eq!(lines[0].text, "Old is my moon");
        assert_eq!(lines[1].chunks[2].text, "complete");
        assert!((lines[0].start_time - 53.88).abs() < 0.01);
        assert!((lines[0].chunks[1].start_time - 54.84).abs() < 0.01);
    }

    #[test]
    fn parenthesised_words_are_not_timings() {
        let lines = parse_yrc("[1000,2000](1000,500,0)(ooh) (1500,500,0)we (2000,500,0)go (x)");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].chunks.len(), 3);
        assert_eq!(lines[0].chunks[0].text, "(ooh) ");
        assert_eq!(lines[0].chunks[2].text, "go (x)");
        assert_eq!(lines[0].text, "(ooh) we go (x)");
    }

    #[test]
    fn garbage_yrc_yields_no_lines() {
        assert!(parse_yrc("[abc](x)word\n(1,2,3)orphan\n[1,2]").is_empty());
    }

    #[test]
    fn the_credit_lines_are_left_out() {
        let lrc = "[00:00.00] 作词 : Someone\n[00:01.00] 作曲：Other\n[00:53.88]Old is my moon";
        assert_eq!(without_credits(lrc), "[00:53.88]Old is my moon");
    }

    #[test]
    fn a_different_recording_is_not_taken() {
        let songs = serde_json::json!([
            {"id": 1, "name": "The River", "artists": [{"name": "Insomnium"}], "duration": 215_000},
            {"id": 2, "name": "The River", "artists": [{"name": "Insomnium"}], "duration": 477_000},
        ]);
        let songs = songs.as_array().expect("array");
        assert_eq!(best_song_id(songs, "The River Insomnium", 477_000), Some(2));
        assert_eq!(best_song_id(songs, "The River Insomnium", 0), Some(1));
        assert_eq!(
            best_song_id(songs, "Something Else Entirely", 477_000),
            None
        );
    }
}
