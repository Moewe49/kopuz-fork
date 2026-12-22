//! GVS PO token for the non-Premium WEB_REMIX stream.
//!
//! A signed-in account without Premium gets a deciphered WEB_REMIX URL that
//! googlevideo serves only up to ~1 MB without a GVS PO token: measured
//! 2026-12-18, `bytes=0-1048575` 206, `bytes=0-` 403, every range past 1 MB
//! 403 (the "every song stays at 0:00" bug behind a VPN, where YouTube
//! bot-checks the token-free clients and this stream is all that is left).
//!
//! The token goes on the stream URL as `pot=`. Since YouTube's
//! `html5_generate_content_po_token` experiment (on since 2026-08) a GVS token
//! is bound to the video ID — exactly what the in-app BotGuard minter
//! ([`super::botguard::mint_content_pot`]) produces. About half of the minted
//! integrity tokens are rejected by googlevideo anyway, and a rejected token
//! still serves the first ~1 MB, so a token only counts once a request for the
//! LAST byte of the file succeeds.

use super::botguard;
use super::innertube;
use super::player::YtStreamInfo;

/// Mints per stream before giving up (a rejected token may be followed by a good one).
const MINT_ATTEMPTS: usize = 2;
/// Bound on the 1-byte tail probe.
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// `url` with the GVS PO token appended as the `pot` query parameter
/// (percent-encoded). A URL that already carries a `pot` is returned unchanged.
pub(crate) fn with_pot_param(url: &str, pot: &str) -> String {
    let has_pot = url
        .split_once('?')
        .is_some_and(|(_, q)| q.split('&').any(|kv| kv.split('=').next() == Some("pot")));
    if has_pot {
        return url.to_string();
    }
    let encoded = percent_encoding::utf8_percent_encode(pot, percent_encoding::NON_ALPHANUMERIC);
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}pot={encoded}")
}

/// What googlevideo said to a request for the last byte of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TailProbe {
    Served,
    Refused,
    /// Network error, timeout or an unexpected status: proves nothing.
    Unknown,
}

/// Asks googlevideo for the last byte of a stream of `content_length` bytes.
pub(crate) async fn probe_tail(url: &str, user_agent: &str, content_length: u64) -> TailProbe {
    let last = content_length - 1;
    let resp = innertube::http_client()
        .get(url)
        .header("User-Agent", user_agent)
        .header("Range", format!("bytes={last}-{last}"))
        .timeout(PROBE_TIMEOUT)
        .send()
        .await;
    match resp {
        Ok(r) if r.status() == reqwest::StatusCode::PARTIAL_CONTENT => TailProbe::Served,
        Ok(r) if r.status() == reqwest::StatusCode::FORBIDDEN => TailProbe::Refused,
        _ => TailProbe::Unknown,
    }
}

/// The non-Premium stream `info` upgraded with a GVS PO token that googlevideo
/// accepts for the whole file, or `None` (no minter, mint failed, every token
/// refused, or the length is unknown so the token cannot be checked).
pub(crate) async fn upgrade(video_id: &str, info: &YtStreamInfo) -> Option<YtStreamInfo> {
    let len = info.content_length.filter(|&l| l > 0)?;
    if !botguard::is_available() {
        return None;
    }
    for attempt in 1..=MINT_ATTEMPTS {
        let minted = match botguard::mint_content_pot(video_id).await {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!("[yt-player] {video_id} GVS pot mint failed: {e}");
                return None;
            }
        };
        let url = with_pot_param(&info.url, &minted.pot);
        // Only a served tail proves the token. Accepting an unclear probe would
        // skip every other client for a stream that may die at 1 MB.
        match probe_tail(&url, &info.user_agent, len).await {
            TailProbe::Served => {
                tracing::info!("[yt-player] {video_id} GVS pot accepted (tail served)");
                let mut up = info.clone();
                up.url = url;
                up.deep_range_safe = true;
                return Some(up);
            }
            probe => {
                tracing::warn!(
                    "[yt-player] {video_id} GVS pot not confirmed: {probe:?} (attempt {attempt}/{MINT_ATTEMPTS})"
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_pot_as_last_query_parameter() {
        let url = with_pot_param("https://rr1.googlevideo.com/videoplayback?id=x&itag=251", "abc");
        assert_eq!(url, "https://rr1.googlevideo.com/videoplayback?id=x&itag=251&pot=abc");
    }

    #[test]
    fn percent_encodes_base64_characters() {
        let url = with_pot_param("https://h/v?id=x", "a+b/c=-_");
        assert_eq!(url, "https://h/v?id=x&pot=a%2Bb%2Fc%3D%2D%5F");
    }

    #[test]
    fn keeps_an_existing_pot() {
        let url = "https://h/v?id=x&pot=old&itag=251";
        assert_eq!(with_pot_param(url, "new"), url);
    }

    #[test]
    fn does_not_mistake_a_similar_parameter_for_pot() {
        let url = with_pot_param("https://h/v?id=x&spot=1", "t");
        assert_eq!(url, "https://h/v?id=x&spot=1&pot=t");
    }

    #[test]
    fn starts_a_query_when_the_url_has_none() {
        assert_eq!(with_pot_param("https://h/v", "t"), "https://h/v?pot=t");
    }
}
