//! "Now playing" + scrobble submissions that follow a successful playback start.
//!
//! Every function here is fire-and-forget: failures are logged, never surfaced. The
//! server/stream path reports to Subsonic, Last.fm and MusicBrainz; the local-file path
//! only to the latter two (plus MusicBrainz release/recording ids).

use config::{AppConfig, MusicService};
use dioxus::{logger::tracing, prelude::*};
use reader::Track;
use std::collections::HashMap;
use std::time::Duration;

/// Tracks shorter than this are never scrobbled.
const MIN_SCROBBLE_TRACK_SECS: u64 = 30;
/// A scrobble is sent after half the track, but never later than this.
const MAX_SCROBBLE_DELAY_SECS: u64 = 240;

/// Last.fm credentials as read when playback started (reused for the later scrobble).
struct LastfmCreds {
    api_key: String,
    api_secret: String,
    session_key: String,
}

impl LastfmCreds {
    fn read(cfg: Signal<AppConfig>) -> Self {
        Self {
            api_key: cfg.read().lastfm_api_key.clone(),
            api_secret: cfg.read().lastfm_api_secret.clone(),
            session_key: cfg.read().lastfm_session_key.clone(),
        }
    }

    fn is_configured(&self) -> bool {
        !self.api_key.is_empty() && !self.api_secret.is_empty()
    }
}

/// (url, username, password) of the active Subsonic-compatible server, if any.
fn subsonic_creds(cfg: Signal<AppConfig>) -> Option<(String, String, String)> {
    let conf = cfg.read();
    conf.server.as_ref().and_then(|s| {
        if matches!(s.service, MusicService::Subsonic | MusicService::Custom) {
            if let (Some(pw), Some(un)) = (&s.access_token, &s.user_id) {
                Some((s.url.clone(), un.clone(), pw.clone()))
            } else {
                None
            }
        } else {
            None
        }
    })
}

/// MusicBrainz `Authorization` value, or `None` when no token is configured.
fn musicbrainz_auth(cfg: Signal<AppConfig>) -> Option<String> {
    let token_raw = cfg.read().musicbrainz_token.clone();
    if token_raw.is_empty() {
        return None;
    }
    Some(if token_raw.contains(' ') {
        token_raw
    } else {
        format!("Token {}", token_raw)
    })
}

async fn subsonic_now_playing(cfg: Signal<AppConfig>, id: &str) {
    if let Some((url, username, password)) = subsonic_creds(cfg) {
        let client = ::server::subsonic::SubsonicClient::new(&url, &username, &password);
        if let Err(e) = client.scrobble_now_playing(id).await {
            tracing::warn!("Subsonic now-playing failed: {}", e);
        }
    }
}

async fn subsonic_scrobble(cfg: Signal<AppConfig>, id: &str, track: &Track) {
    if let Some((url, username, password)) = subsonic_creds(cfg) {
        let client = ::server::subsonic::SubsonicClient::new(&url, &username, &password);
        match client.scrobble(id).await {
            Ok(_) => tracing::info!("Subsonic scrobbled: {} - {}", track.artist, track.title),
            Err(e) => tracing::warn!("Subsonic scrobble failed: {}", e),
        }
    }
}

async fn lastfm_now_playing(creds: &LastfmCreds, track: &Track) {
    if !creds.is_configured() {
        return;
    }
    let playing_now =
        scrobble::lastfm::make_playing_now(&track.artist, &track.title, Some(&track.album));
    if let Err(e) = scrobble::lastfm::submit_now_playing(
        &creds.api_key,
        &creds.api_secret,
        &creds.session_key,
        &playing_now,
    )
    .await
    {
        tracing::warn!("Last.fm now playing failed: {}", e);
    }
}

async fn lastfm_scrobble(creds: &LastfmCreds, track: &Track) {
    if !creds.is_configured() {
        return;
    }
    let scrobble = scrobble::lastfm::make_scrobble(&track.artist, &track.title, Some(&track.album));
    match scrobble::lastfm::submit_scrobble(
        &creds.api_key,
        &creds.api_secret,
        &creds.session_key,
        &scrobble,
    )
    .await
    {
        Ok(_) => tracing::info!("Last.fm scrobbled: {} - {}", track.artist, track.title),
        Err(e) => tracing::warn!("Last.fm scrobble failed: {}", e),
    }
}

async fn musicbrainz_now_playing(
    cfg: Signal<AppConfig>,
    track: &Track,
    extra: Option<&HashMap<&str, &str>>,
) {
    let Some(auth) = musicbrainz_auth(cfg) else {
        return;
    };
    let playing_now = scrobble::musicbrainz::make_playing_now(
        &track.artist,
        &track.title,
        Some(&track.album),
        extra.cloned(),
    );
    if let Err(e) =
        scrobble::musicbrainz::submit_listens(&auth, vec![playing_now], "playing_now").await
    {
        tracing::warn!("MusicBrainz playing_now failed: {}", e);
    }
}

async fn musicbrainz_scrobble(
    cfg: Signal<AppConfig>,
    track: &Track,
    extra: Option<&HashMap<&str, &str>>,
) {
    let Some(auth) = musicbrainz_auth(cfg) else {
        return;
    };
    let listen = scrobble::musicbrainz::make_listen(
        &track.artist,
        &track.title,
        Some(&track.album),
        extra.cloned(),
    );
    match scrobble::musicbrainz::submit_listens(&auth, vec![listen], "single").await {
        Ok(_) => tracing::info!("MusicBrainz scrobbled: {} - {}", track.artist, track.title),
        Err(e) => tracing::warn!("MusicBrainz scrobble failed: {}", e),
    }
}

/// Seconds to wait before the actual scrobble: half the track, capped.
fn scrobble_delay_secs(duration_secs: u64) -> u64 {
    std::cmp::min(MAX_SCROBBLE_DELAY_SECS, duration_secs / 2)
}

/// Now-playing + delayed scrobble for a streamed/server track (`id` is the server item id).
pub(super) async fn scrobble_server_track(
    cfg: Signal<AppConfig>,
    play_generation: Signal<usize>,
    track: Track,
    id: String,
    current_gen: usize,
) {
    if track.duration < MIN_SCROBBLE_TRACK_SECS {
        return;
    }
    let delay_secs = scrobble_delay_secs(track.duration);

    subsonic_now_playing(cfg, &id).await;
    let lastfm = LastfmCreds::read(cfg);
    lastfm_now_playing(&lastfm, &track).await;
    musicbrainz_now_playing(cfg, &track, None).await;

    utils::sleep(Duration::from_secs(delay_secs)).await;
    if *play_generation.read() != current_gen {
        return;
    }

    subsonic_scrobble(cfg, &id, &track).await;
    lastfm_scrobble(&lastfm, &track).await;
    musicbrainz_scrobble(cfg, &track, None).await;
}

/// Now-playing + delayed scrobble for a local file (Last.fm + MusicBrainz, with MBIDs).
#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn scrobble_local_track(
    cfg: Signal<AppConfig>,
    play_generation: Signal<usize>,
    track: Track,
    current_gen: usize,
) {
    if track.duration < MIN_SCROBBLE_TRACK_SECS {
        return;
    }
    let delay_secs = scrobble_delay_secs(track.duration);

    let mut map: HashMap<&str, &str> = HashMap::new();
    if let Some(ref mbid) = track.musicbrainz_release_id {
        map.insert("release_mbid", mbid.as_str());
    }
    if let Some(ref mbid) = track.musicbrainz_recording_id {
        map.insert("recording_mbid", mbid.as_str());
    }
    if let Some(ref mbid) = track.musicbrainz_track_id {
        map.insert("track_mbid", mbid.as_str());
    }

    let lastfm = LastfmCreds::read(cfg);
    lastfm_now_playing(&lastfm, &track).await;
    musicbrainz_now_playing(cfg, &track, Some(&map)).await;

    utils::sleep(Duration::from_secs(delay_secs)).await;
    if *play_generation.read() != current_gen {
        return;
    }

    lastfm_scrobble(&lastfm, &track).await;
    musicbrainz_scrobble(cfg, &track, Some(&map)).await;
}
