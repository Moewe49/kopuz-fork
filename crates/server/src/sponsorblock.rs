//! SponsorBlock "Non-Music Section" (`music_offtopic`) lookups for YouTube
//! music videos: film intros/outros, skits and silence that the official
//! audio release doesn't have.
//!
//! Data: <https://sponsor.ajay.app> (CC BY-NC-SA 4.0, attribution in the
//! settings toggle). Privacy: only the first 4 hex chars of the video id's
//! SHA-256 are sent (k-anonymity endpoint), never the id itself. Read-only:
//! nothing is ever submitted.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const API: &str = "https://sponsor.ajay.app/api/skipSegments/";
const TIMEOUT: Duration = Duration::from_secs(6);
/// Shorter cuts are noise (mis-clicks), not a section worth skipping.
const MIN_SEGMENT_SECS: f64 = 1.0;
/// A segment submitted for a different upload length is for another cut of
/// the video and would skip the wrong part.
const DURATION_TOLERANCE_SECS: f64 = 2.0;
/// Seek target lands this close to the end of a segment → treat as done, so a
/// seek that lands a few ms short doesn't loop.
const END_SLACK_SECS: f64 = 0.5;

/// A part of the video to skip, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
}

enum Entry {
    Pending,
    Ready(Vec<Segment>),
}

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Segments for `video_id` if they were already fetched (possibly empty).
/// `None` while unknown or still loading.
pub fn cached(video_id: &str) -> Option<Vec<Segment>> {
    match cache().lock().ok()?.get(video_id)? {
        Entry::Ready(segs) => Some(segs.clone()),
        Entry::Pending => None,
    }
}

/// Marks `video_id` as loading. True when the caller should now run
/// [`fetch`]; false when it is already loaded or in flight.
pub fn begin(video_id: &str) -> bool {
    let Ok(mut map) = cache().lock() else {
        return false;
    };
    if map.contains_key(video_id) {
        return false;
    }
    map.insert(video_id.to_string(), Entry::Pending);
    true
}

/// Fetches and caches the non-music segments of `video_id`. Any network or
/// parse failure caches "no segments" — playback must never depend on it.
pub async fn fetch(video_id: &str, duration_secs: Option<f64>) -> Vec<Segment> {
    let segs = request(video_id)
        .await
        .map(|json| clean(&json, video_id, duration_secs))
        .unwrap_or_default();
    if let Ok(mut map) = cache().lock() {
        map.insert(video_id.to_string(), Entry::Ready(segs.clone()));
    }
    segs
}

async fn request(video_id: &str) -> Option<serde_json::Value> {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(video_id.as_bytes()));
    let url = format!(
        "{API}{}?service=YouTube&categories=%5B%22music_offtopic%22%5D&actionTypes=%5B%22skip%22%5D",
        &hash[..4]
    );
    let resp = crate::ytmusic::innertube::http_client()
        .get(&url)
        .timeout(TIMEOUT)
        .send()
        .await
        .ok()?;
    // 404 = no video with this hash prefix has segments.
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

/// Picks the trustworthy `music_offtopic` skip segments for `video_id` out of
/// a hashed-endpoint response, sorted and merged.
pub fn clean(json: &serde_json::Value, video_id: &str, duration_secs: Option<f64>) -> Vec<Segment> {
    let Some(videos) = json.as_array() else {
        return Vec::new();
    };
    let mut segs: Vec<Segment> = videos
        .iter()
        .filter(|v| v["videoID"].as_str() == Some(video_id))
        .filter_map(|v| v["segments"].as_array())
        .flatten()
        .filter(|s| s["category"].as_str() == Some("music_offtopic"))
        .filter(|s| s["actionType"].as_str().is_none_or(|a| a == "skip"))
        .filter(|s| s["votes"].as_i64().unwrap_or(0) >= 0)
        .filter(|s| {
            // videoDuration 0 = unknown at submission time; accept it.
            let submitted = s["videoDuration"].as_f64().unwrap_or(0.0);
            match duration_secs {
                Some(d) if d > 0.0 && submitted > 0.0 => {
                    (submitted - d).abs() <= DURATION_TOLERANCE_SECS
                }
                _ => true,
            }
        })
        .filter_map(|s| {
            let range = s["segment"].as_array()?;
            let start = range.first()?.as_f64()?.max(0.0);
            let end = range.get(1)?.as_f64()?;
            (end - start >= MIN_SEGMENT_SECS).then_some(Segment { start, end })
        })
        .collect();
    segs.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut merged: Vec<Segment> = Vec::with_capacity(segs.len());
    for s in segs {
        match merged.last_mut() {
            Some(last) if s.start <= last.end => last.end = last.end.max(s.end),
            _ => merged.push(s),
        }
    }
    merged
}

/// Where to jump when playback is at `pos_secs`: the end of the segment it is
/// inside, or `None` to keep playing.
pub fn skip_target(segments: &[Segment], pos_secs: f64) -> Option<f64> {
    segments
        .iter()
        .find(|s| pos_secs >= s.start && pos_secs < s.end - END_SLACK_SECS)
        .map(|s| s.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn seg(start: f64, end: f64, votes: i64, dur: f64) -> serde_json::Value {
        json!({"category":"music_offtopic","actionType":"skip","segment":[start,end],
               "votes":votes,"videoDuration":dur,"UUID":"x","locked":0})
    }

    #[test]
    fn keeps_only_this_videos_good_segments() {
        let body = json!([
            {"videoID":"other","segments":[seg(0.0, 30.0, 5, 0.0)]},
            {"videoID":"Bm5iA4Zupek","segments":[
                seg(0.0, 17.6, 7, 0.0),
                seg(100.0, 100.5, 3, 0.0),           // too short
                seg(200.0, 230.0, -2, 0.0),          // downvoted
                seg(240.0, 260.0, 1, 999.0),         // other upload length
                seg(262.0, 278.0, 2, 278.4),
            ]}
        ]);
        let segs = clean(&body, "Bm5iA4Zupek", Some(278.0));
        assert_eq!(
            segs,
            vec![
                Segment {
                    start: 0.0,
                    end: 17.6
                },
                Segment {
                    start: 262.0,
                    end: 278.0
                }
            ]
        );
    }

    #[test]
    fn overlapping_segments_merge() {
        let body = json!([{"videoID":"v","segments":[
            seg(50.0, 70.0, 0, 0.0), seg(10.0, 20.0, 0, 0.0), seg(15.0, 30.0, 0, 0.0)
        ]}]);
        assert_eq!(
            clean(&body, "v", None),
            vec![
                Segment {
                    start: 10.0,
                    end: 30.0
                },
                Segment {
                    start: 50.0,
                    end: 70.0
                }
            ]
        );
    }

    #[test]
    fn garbage_yields_nothing() {
        assert!(clean(&json!({"error":"x"}), "v", None).is_empty());
        assert!(
            clean(
                &json!([{"videoID":"v","segments":[{"segment":"bad"}]}]),
                "v",
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn skip_target_jumps_to_segment_end() {
        let segs = [
            Segment {
                start: 0.0,
                end: 17.6,
            },
            Segment {
                start: 262.0,
                end: 278.0,
            },
        ];
        assert_eq!(skip_target(&segs, 0.0), Some(17.6));
        assert_eq!(skip_target(&segs, 10.0), Some(17.6));
        assert_eq!(skip_target(&segs, 17.3), None); // inside end slack: done
        assert_eq!(skip_target(&segs, 120.0), None);
        assert_eq!(skip_target(&segs, 262.5), Some(278.0));
    }

    #[test]
    fn begin_dedupes_and_cached_reports_state() {
        let id = "test-begin-dedupe";
        assert!(cached(id).is_none());
        assert!(begin(id));
        assert!(!begin(id));
        assert!(cached(id).is_none()); // pending
        cache().lock().unwrap().insert(
            id.into(),
            Entry::Ready(vec![Segment {
                start: 1.0,
                end: 5.0,
            }]),
        );
        assert_eq!(cached(id).unwrap().len(), 1);
    }
}
