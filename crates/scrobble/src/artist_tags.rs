//! Which tags people gave an artist, for artists known only by name and songs.
//!
//! # Why the song has to be part of the question
//!
//! A name is not an artist. Asked for "bôa", the British band, both MusicBrainz
//! and iTunes answer with BoA, the Korean singer, first, and "Dean", "Rain",
//! "Joy" and "Winner" collide the same way. Going by name would file an indie
//! band under K-pop, which is precisely the mistake this exists to end. So the
//! lookup goes by artist *and* title: ListenBrainz maps the pair to the
//! recording, and the recording knows who made it.
//!
//! # What was compared
//!
//! Over 116 artists of all genres: ListenBrainz with an iTunes fallback put 112
//! in an acceptable genre and none wrongly in K-pop. MusicBrainz by name was
//! about as accurate when it answered, but refused most requests as overloaded,
//! takes one artist per second, and did have the bôa problem. Deezer now wants
//! an approved account. Wikidata knows only the famous.
//!
//! # Cost
//!
//! Two batched requests cover a hundred songs, a few KB each and anonymous. The
//! iTunes fallback is one request per artist, so the caller limits it.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;

use crate::similar::{USER_AGENT, clean_artist};

/// An artist and some songs of theirs. More songs mean more chances that one is
/// spelled the way the database spells it; a handful is enough.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistSongs {
    pub artist: String,
    pub titles: Vec<String>,
}

/// Tags with their vote counts.
pub type Tags = Vec<(String, f32)>;

/// Pairs per mapping request.
const PAIRS_PER_REQUEST: usize = 100;
/// Artists per tag request.
const ARTISTS_PER_REQUEST: usize = 25;
/// Pause between ListenBrainz requests; they allow about three a second.
const GAP: Duration = Duration::from_millis(1000);
/// iTunes allows about twenty a minute.
const ITUNES_GAP: Duration = Duration::from_millis(3100);
const TIMEOUT: Duration = Duration::from_secs(20);

/// A song title without what an upload adds to it.
///
/// The mapping ignores case and punctuation but nothing else, so "Bags
/// (Official Video)" finds nothing. Only brackets that hold such decoration are
/// dropped: "Heroes (We Could Be)" is a name.
pub fn clean_title(title: &str) -> String {
    const DECORATION: [&str; 12] = [
        "official", "video", "audio", "lyric", "feat", "ft.", "with ", "visuali", "remaster",
        "prod", "explicit", " hd",
    ];
    let mut out = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest.as_bytes()[open] == b'(' { ')' } else { ']' };
        let Some(len) = rest[open..].find(close) else {
            break;
        };
        let inside = rest[open + 1..open + len].to_lowercase();
        out.push_str(&rest[..open]);
        if !DECORATION.iter().any(|d| inside.contains(d)) {
            out.push_str(&rest[open..=open + len]);
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn body_of(request: reqwest::RequestBuilder) -> Option<Value> {
    let response = request
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await
        .ok()?
        // An overloaded service answers with an error page. That is not "this
        // artist has no tags" and must not be remembered as such.
        .error_for_status()
        .ok()?;
    serde_json::from_str(&response.text().await.ok()?).ok()
}

/// Tags for each of `artists`, in order. `None` when nothing was found or the
/// service did not answer; the two are not told apart because both mean "ask
/// again another time".
pub async fn from_listenbrainz(
    client: &reqwest::Client,
    artists: &[ArtistSongs],
) -> Vec<Option<Tags>> {
    let pairs: Vec<(usize, Value)> = artists
        .iter()
        .enumerate()
        .flat_map(|(i, a)| {
            let name = clean_artist(&a.artist);
            a.titles.iter().filter_map(move |t| {
                let title = clean_title(t);
                (!name.is_empty() && !title.is_empty()).then(|| {
                    let pair = serde_json::json!({
                        "artist_credit_name": name,
                        "recording_name": title,
                    });
                    (i, pair)
                })
            })
        })
        .collect();

    let mut ids: Vec<Option<String>> = vec![None; artists.len()];
    for chunk in pairs.chunks(PAIRS_PER_REQUEST) {
        let body = Value::Array(chunk.iter().map(|(_, p)| p.clone()).collect());
        let answer = body_of(
            client
                .post("https://labs.api.listenbrainz.org/acr-lookup/json")
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_string()),
        )
        .await;
        for (row, id) in answer.as_ref().map(read_mapping).unwrap_or_default() {
            if let Some((artist, _)) = chunk.get(row) {
                ids[*artist].get_or_insert(id);
            }
        }
        tokio::time::sleep(GAP).await;
    }

    let mut wanted: Vec<&String> = ids.iter().flatten().collect();
    wanted.sort();
    wanted.dedup();
    let mut tags: HashMap<String, Tags> = HashMap::new();
    for chunk in wanted.chunks(ARTISTS_PER_REQUEST) {
        let list: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
        let answer = body_of(
            client
                .get("https://api.listenbrainz.org/1/metadata/artist/")
                .query(&[("artist_mbids", list.join(",").as_str()), ("inc", "tag")]),
        )
        .await;
        tags.extend(answer.as_ref().map(read_tags).unwrap_or_default());
        tokio::time::sleep(GAP).await;
    }
    ids.into_iter()
        .map(|id| tags.get(&id?).filter(|t| !t.is_empty()).cloned())
        .collect()
}

/// `(position in the request, artist id)`. Pairs without a match are left out
/// of the answer, so the position has to come from the row.
fn read_mapping(body: &Value) -> Vec<(usize, String)> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let index = row.get("index")?.as_u64()? as usize;
            let id = row.pointer("/artist_mbids/0")?.as_str()?;
            Some((index, id.to_string()))
        })
        .collect()
}

fn read_tags(body: &Value) -> Vec<(String, Tags)> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("mbid")?.as_str()?.to_string();
            let tags = row
                .pointer("/tag/artist")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    let count = t.get("count")?.as_f64()? as f32;
                    // Zero and below are tags the voters turned down.
                    (count > 0.0).then_some((t.get("tag")?.as_str()?.to_string(), count))
                })
                .collect();
            Some((id, tags))
        })
        .collect()
}

/// The genre iTunes files a song of this artist under, for artists nobody has
/// tagged. Coarser than tags ("Alternative" for half of all indie), but it
/// knows nearly every artist that is on a streaming service.
///
/// `Ok(None)` means iTunes does not know them, `Err` that it did not answer.
pub async fn from_itunes(
    client: &reqwest::Client,
    artist: &ArtistSongs,
) -> Result<Option<String>, ()> {
    let name = clean_artist(&artist.artist);
    let title = artist.titles.first().map(|t| clean_title(t));
    let term = format!("{name} {}", title.as_deref().unwrap_or(""));
    let body = body_of(
        client
            .get("https://itunes.apple.com/search")
            .query(&[
                ("term", term.trim()),
                ("media", "music"),
                ("entity", "song"),
                ("limit", "5"),
            ]),
    )
    .await;
    tokio::time::sleep(ITUNES_GAP).await;
    body.map(|b| read_itunes(&b, &name, title.as_deref())).ok_or(())
}

fn read_itunes(body: &Value, name: &str, title: Option<&str>) -> Option<String> {
    let plain = |s: &str| s.to_lowercase();
    // Accents are kept: they are all that separates bôa from BoA.
    let rows: Vec<&Value> = body
        .get("results")?
        .as_array()?
        .iter()
        .filter(|r| {
            r.get("artistName")
                .and_then(Value::as_str)
                .is_some_and(|a| plain(a) == plain(name))
        })
        .collect();
    let same_song = |r: &&&Value| {
        let track = r.get("trackName").and_then(Value::as_str);
        title.is_some_and(|t| track.is_some_and(|n| plain(&clean_title(n)) == plain(t)))
    };
    // Without the song the row may be a namesake.
    let row = rows.iter().find(same_song)?;
    Some(row.get("primaryGenreName")?.as_str()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn upload_decoration_goes_and_real_brackets_stay() {
        assert_eq!(clean_title("Bags (Official Video)"), "Bags");
        assert_eq!(clean_title("luther (with SZA) [Lyrics]"), "luther");
        assert_eq!(clean_title("Heroes (We Could Be)"), "Heroes (We Could Be)");
        assert_eq!(clean_title("Broken (bracket"), "Broken (bracket");
        assert_eq!(clean_title("Émotion （Video） (Live)"), "Émotion （Video） (Live)");
    }

    /// Trimmed from a real answer. Row 0 and 3 had no match and are missing.
    #[test]
    fn mapping_rows_are_joined_by_their_index() {
        let body = json!([
            {"index": 1, "artist_credit_arg": "bôa", "recording_arg": "Duvet",
             "artist_mbids": ["ca1dcba2-792c-4550-abf2-7b45396e81ca"]},
            {"index": 2, "artist_credit_arg": "BTS", "recording_arg": "Dynamite",
             "artist_mbids": ["0d79fe8e-ba27-4859-bb8c-2f255f346853"]}
        ]);
        let rows = read_mapping(&body);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, 1);
        assert!(rows[0].1.starts_with("ca1dcba2"));
        assert!(read_mapping(&json!({"error": "busy"})).is_empty());
    }

    #[test]
    fn tags_come_with_votes_and_rejected_ones_are_dropped() {
        let body = json!([{
            "mbid": "x", "name": "BTS",
            "tag": {"artist": [
                {"tag": "k-pop", "count": 11},
                {"tag": "pop", "count": 5},
                {"tag": "metal", "count": -1},
                {"tag": "noise", "count": 0}
            ]}
        }, {"mbid": "y", "name": "Untagged", "tag": {}}]);
        let tags = read_tags(&body);
        assert_eq!(
            tags[0].1,
            [("k-pop".to_string(), 11.0), ("pop".to_string(), 5.0)]
        );
        assert!(tags[1].1.is_empty());
    }

    /// iTunes really does list BoA first when asked for bôa.
    #[test]
    fn a_namesake_is_not_mistaken_for_the_artist() {
        let body = json!({"results": [
            {"artistName": "BoA", "trackName": "No.1", "primaryGenreName": "K-Pop"},
            {"artistName": "bôa", "trackName": "Duvet", "primaryGenreName": "Indie Pop"}
        ]});
        assert_eq!(
            read_itunes(&body, "bôa", Some("Duvet")).as_deref(),
            Some("Indie Pop")
        );
        assert_eq!(read_itunes(&body, "bôa", Some("Other")), None);
        assert_eq!(read_itunes(&body, "BoA", Some("Duvet")), None);
        assert_eq!(read_itunes(&json!({}), "BoA", Some("No.1")), None);
    }
}
