//! lyrics.ovh: plain-text lyrics by artist and title. Slow, so it gets a short timeout and
//! only runs after the synced providers.

use super::manual::{LyricsCandidate, LyricsSource, bounded};
use super::{Lyrics, LyricsFailure, ProviderResult, http_client, send_checked};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::time::Duration;

const BASE_URL: &str = "https://api.lyrics.ovh/v1";
const OVH_TIMEOUT: Duration = Duration::from_secs(6);

/// The lyrics out of a response body, `None` when blank.
pub(super) fn parse_response(value: &serde_json::Value) -> Option<Lyrics> {
    let raw = value.get("lyrics")?.as_str()?;
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = text.lines();
    // some entries open with a "Paroles de la chanson ..." banner line
    let first = lines.clone().next().unwrap_or_default();
    let body = if first.trim_start().starts_with("Paroles de la chanson") {
        lines.next();
        lines.collect::<Vec<_>>().join("\n")
    } else {
        text.clone()
    };
    let body = body.trim();
    (!body.is_empty()).then(|| Lyrics::Plain(body.to_string()))
}

pub(super) async fn fetch_from_ovh(artist: &str, title: &str) -> ProviderResult {
    let (artist, title) = (artist.trim(), title.trim());
    if artist.is_empty() || title.is_empty() {
        return ProviderResult::NotFound;
    }
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let url = format!("{BASE_URL}/{}/{}", enc(artist), enc(title));
    let resp = match send_checked(http_client().get(&url).timeout(OVH_TIMEOUT)).await {
        Ok(resp) => resp,
        Err(e) => return e,
    };
    match resp.json::<serde_json::Value>().await {
        Ok(value) => super::option_to_result(parse_response(&value)),
        Err(_) => ProviderResult::Failed(LyricsFailure::Parse),
    }
}

/// The single hit for the manual picker.
pub(super) async fn candidates(artist: &str, title: &str) -> Vec<LyricsCandidate> {
    match bounded(OVH_TIMEOUT * 2, fetch_from_ovh(artist, title)).await {
        Some(ProviderResult::Found(lyrics)) => vec![LyricsCandidate {
            source: LyricsSource::LyricsOvh,
            artist: artist.trim().to_string(),
            title: title.trim().to_string(),
            album: String::new(),
            duration: None,
            lyrics,
        }],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_are_read_and_normalised() {
        let v =
            serde_json::json!({"lyrics": "Paroles de la chanson X\r\nLine one\r\nLine two\r\n"});
        assert_eq!(
            parse_response(&v),
            Some(Lyrics::Plain("Line one\nLine two".to_string()))
        );
        let v = serde_json::json!({"lyrics": "Like the legend\nAll ends"});
        assert_eq!(
            parse_response(&v),
            Some(Lyrics::Plain("Like the legend\nAll ends".to_string()))
        );
    }

    #[test]
    fn blank_or_error_bodies_have_no_lyrics() {
        assert_eq!(parse_response(&serde_json::json!({"lyrics": "  \n"})), None);
        assert_eq!(
            parse_response(&serde_json::json!({"error": "No lyrics found"})),
            None
        );
    }
}
