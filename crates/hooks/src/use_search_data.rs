use config::{AppConfig, MusicService, MusicSource};
use dioxus::prelude::*;
use reader::Library;
use reader::models::{Album, Track};

type TrackRes = Vec<(Track, Option<utils::CoverUrl>)>;
type AlbumRes = Vec<(Album, Option<utils::CoverUrl>)>;
/// Playlist/album/artist card sections — only populated by the YT
/// Music backend; local and Jellyfin/Subsonic searches leave it empty.
pub type YtSections = server::ytmusic::search::SearchSections;

#[derive(Clone, Copy)]
pub struct SearchData {
    pub genres: Memo<Vec<(String, Option<utils::CoverUrl>)>>,
    /// Tracks + albums — the fast path, rendered as soon as it's ready.
    pub tracks: Resource<Option<(TrackRes, AlbumRes)>>,
    /// YT Music playlist/album/artist shelves — loaded separately so they don't
    /// hold up the track list. Empty for local / Jellyfin / Subsonic.
    pub sections: Resource<YtSections>,
    pub search_query: Signal<String>,
}

/// Case-insensitive substring test; `needle_lc` must already be lowercase.
/// ASCII text is compared without allocating; anything else falls back to
/// `to_lowercase()` so Unicode case folding stays exactly as before.
fn contains_ci(haystack: &str, needle_lc: &str) -> bool {
    if haystack.is_ascii() && needle_lc.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle_lc.as_bytes());
        n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        haystack.to_lowercase().contains(needle_lc)
    }
}

fn search_local(
    query: &str,
    tracks: Vec<Track>,
    albums: Vec<Album>,
) -> Option<(TrackRes, AlbumRes)> {
    // The query now arrives in its original case (see the debounce); lowercase it
    // here for case-insensitive substring matching.
    let lc = query.to_lowercase();
    let query = lc.as_str();
    let qw = reader::search_rank::words(query);
    let album_map: std::collections::HashMap<&String, &Album> =
        albums.iter().map(|a| (&a.id, a)).collect();

    // Rank before truncating so a strong match is never cut off by `take`.
    let mut matched: Vec<(f32, &Track)> = tracks
        .iter()
        .filter_map(|t| {
            let ranked = reader::search_rank::score(&qw, &t.title, &t.artist, &t.album);
            let substr = contains_ci(&t.title, query)
                || contains_ci(&t.artist, query)
                || contains_ci(&t.album, query)
                || album_map
                    .get(&t.album_id)
                    .map(|a| contains_ci(&a.genre, query))
                    .unwrap_or(false);
            if ranked.is_none() && !substr {
                return None;
            }
            Some((ranked.unwrap_or(0.0), t))
        })
        .collect();
    matched.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let result_tracks: TrackRes = matched
        .into_iter()
        .take(100)
        .map(|(_, t)| {
            let cover_url = album_map
                .get(&t.album_id)
                .and_then(|a| a.cover_path.as_ref())
                .and_then(|c| utils::format_artwork_url(Some(c)));
            (t.clone(), cover_url)
        })
        .collect();

    let mut seen = std::collections::HashSet::new();
    let result_albums: AlbumRes = albums
        .iter()
        .filter(|a| {
            (contains_ci(&a.title, query)
                || contains_ci(&a.artist, query)
                || contains_ci(&a.genre, query))
                && seen.insert(a.title.trim().to_lowercase())
        })
        .take(30)
        .map(|a| {
            let cover_url = a
                .cover_path
                .as_ref()
                .and_then(|c| utils::format_artwork_url(Some(c)));
            (a.clone(), cover_url)
        })
        .collect();

    Some((result_tracks, result_albums))
}

fn search_server(
    query: &str,
    tracks: Vec<Track>,
    albums: Vec<Album>,
    active_service: Option<MusicService>,
    server: Option<config::MusicServer>,
) -> Option<(TrackRes, AlbumRes)> {
    // Query arrives in original case now; lowercase for matching.
    let lc = query.to_lowercase();
    let query = lc.as_str();
    let qw = reader::search_rank::words(query);
    let mut matched: Vec<(f32, &Track)> = tracks
        .iter()
        .filter_map(|t| {
            let ranked = reader::search_rank::score(&qw, &t.title, &t.artist, &t.album);
            let substr = contains_ci(&t.title, query)
                || contains_ci(&t.artist, query)
                || contains_ci(&t.album, query);
            if ranked.is_none() && !substr {
                return None;
            }
            Some((ranked.unwrap_or(0.0), t))
        })
        .collect();
    matched.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let result_tracks: TrackRes = matched
        .into_iter()
        .take(100)
        .map(|(_, t)| {
            let cover_url = server.as_ref().and_then(|srv| {
                let path_str = t.path.to_string_lossy();
                let url = match active_service {
                    Some(MusicService::Jellyfin) => {
                        utils::jellyfin_image::track_cover_url_with_album_fallback(
                            &path_str,
                            &t.album_id,
                            &srv.url,
                            srv.access_token.as_deref(),
                            80,
                            80,
                        )
                    }
                    Some(MusicService::Subsonic) | Some(MusicService::Custom) => {
                        utils::subsonic_image::subsonic_image_url_from_path(
                            &path_str,
                            &srv.url,
                            srv.access_token.as_deref(),
                            80,
                            80,
                        )
                    }
                    Some(MusicService::YtMusic) => {
                        // YT thumbnails are urlhex-encoded into album_id;
                        // pass empty server_url so the fallback function
                        // skips its Jellyfin URL constructor and only
                        // returns the embedded URL via decode.
                        utils::jellyfin_image::track_cover_url_with_album_fallback(
                            &path_str,
                            &t.album_id,
                            "",
                            None,
                            80,
                            80,
                        )
                    }
                    None => None,
                };
                utils::map_cover_url(url)
            });
            (t.clone(), cover_url)
        })
        .collect();

    let mut seen = std::collections::HashSet::new();
    let result_albums: AlbumRes = albums
        .iter()
        .filter(|a| {
            (contains_ci(&a.title, query)
                || contains_ci(&a.artist, query)
                || contains_ci(&a.genre, query))
                && seen.insert(a.title.trim().to_lowercase())
        })
        .take(30)
        .map(|a| {
            let cover_url = server.as_ref().and_then(|srv| {
                a.cover_path.as_ref().and_then(|cover_path| {
                    let path_str = cover_path.to_string_lossy();
                    let url = match active_service {
                        Some(MusicService::Jellyfin) => {
                            utils::jellyfin_image::jellyfin_image_url_from_path(
                                &path_str,
                                &srv.url,
                                srv.access_token.as_deref(),
                                360,
                                80,
                            )
                        }
                        Some(MusicService::Subsonic) | Some(MusicService::Custom) => {
                            utils::subsonic_image::subsonic_image_url_from_path(
                                &path_str,
                                &srv.url,
                                srv.access_token.as_deref(),
                                360,
                                80,
                            )
                        }
                        Some(MusicService::YtMusic) | None => None,
                    };
                    utils::map_cover_url(url)
                })
            });
            (a.clone(), cover_url)
        })
        .collect();

    Some((result_tracks, result_albums))
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_track_search(
    query: String,
    tracks: Vec<Track>,
    albums: Vec<Album>,
    active_source: MusicSource,
    active_service: Option<MusicService>,
    server: Option<config::MusicServer>,
) -> Option<(TrackRes, AlbumRes)> {
    if matches!(active_source, MusicSource::Server)
        && matches!(active_service, Some(MusicService::YtMusic))
    {
        let cookies = server.as_ref().and_then(|s| s.access_token.clone());
        return search_ytmusic_tracks(&query, cookies).await;
    }
    tokio::task::spawn_blocking(move || match active_source {
        MusicSource::Local => search_local(&query, tracks, albums),
        MusicSource::Server => search_server(&query, tracks, albums, active_service, server),
    })
    .await
    .ok()
    .flatten()
}

/// Max songs shown for a YT Music search (albums, then playlists, come after).
const YT_SEARCH_MAX_TRACKS: usize = 10;

#[cfg(not(target_arch = "wasm32"))]
async fn search_ytmusic_tracks(
    query: &str,
    cookies: Option<String>,
) -> Option<(TrackRes, AlbumRes)> {
    if query.trim().is_empty() {
        return Some((Vec::new(), Vec::new()));
    }
    // A pasted YouTube / YT-Music link plays directly, bypassing the catalog
    // search — which only indexes YT Music songs, so a plain YouTube video (or a
    // brand-new upload) never shows up otherwise.
    if let Some(track) = server::ytmusic::search::resolve_link(query).await {
        let path_str = track.path.to_string_lossy().to_string();
        let cover_url =
            utils::map_cover_url(utils::jellyfin_image::track_cover_url_with_album_fallback(
                &path_str,
                &track.album_id,
                "",
                None,
                80,
                80,
            ));
        return Some((vec![(track, cover_url)], Vec::new()));
    }
    let client = match cookies {
        Some(c) if !c.is_empty() => server::ytmusic::YouTubeMusicClient::with_cookies(c),
        _ => server::ytmusic::YouTubeMusicClient::new(),
    };
    let tracks = client
        .search_tracks(query)
        .await
        .map_err(|e| eprintln!("YT Music search error: {e}"))
        .ok()?;
    // Each track's `album_id` carries its YT thumbnail as
    // `ytmusic:_:urlhex_HEX`; the standard fallback resolver decodes
    // that embedded URL when we pass an empty server_url.
    let result_tracks: TrackRes = tracks
        .into_iter()
        // Song search shows only the 10 best songs; albums and playlists follow
        // right below, so the page isn't one endless song list.
        .take(YT_SEARCH_MAX_TRACKS)
        .map(|t| {
            let path_str = t.path.to_string_lossy();
            let cover_url =
                utils::map_cover_url(utils::jellyfin_image::track_cover_url_with_album_fallback(
                    &path_str,
                    &t.album_id,
                    "",
                    None,
                    80,
                    80,
                ));
            (t, cover_url)
        })
        .collect();
    Some((result_tracks, Vec::new()))
}

/// Fetch only the YT Music entity shelves (playlists / albums / artists).
#[cfg(not(target_arch = "wasm32"))]
async fn fetch_yt_sections(query: &str, cookies: Option<String>) -> YtSections {
    if query.trim().is_empty() {
        return YtSections::default();
    }
    let client = match cookies {
        Some(c) if !c.is_empty() => server::ytmusic::YouTubeMusicClient::with_cookies(c),
        _ => server::ytmusic::YouTubeMusicClient::new(),
    };
    client
        .search_sections(query)
        .await
        .map_err(|e| eprintln!("YT Music section search error: {e}"))
        .unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
async fn run_track_search(
    query: String,
    tracks: Vec<Track>,
    albums: Vec<Album>,
    active_source: MusicSource,
    active_service: Option<MusicService>,
    server: Option<config::MusicServer>,
) -> Option<(TrackRes, AlbumRes)> {
    let _ = (active_service, server);
    match active_source {
        MusicSource::Local => search_local(&query, tracks, albums),
        MusicSource::Server => search_server(&query, tracks, albums, active_service, server),
    }
}

pub fn use_search_data(
    library: Signal<Library>,
    search_query: Signal<String>,
    config: Signal<AppConfig>,
) -> SearchData {
    let genres = use_memo(move || {
        let conf = config.read();
        let active_source = conf.active_source.clone();
        let active_service = conf.active_service();
        let server = conf.server.clone();
        let lib = library.read();

        if active_source == MusicSource::Server {
            let mut genre_items = std::collections::HashMap::new();
            for album in &lib.jellyfin_albums {
                for g in album.genre.split(['/', ';', ',']) {
                    let g = g.trim();
                    if !g.is_empty() && !genre_items.contains_key(g) {
                        let cover_url = if let Some(server) = &server {
                            album.cover_path.as_ref().and_then(|cover_path| {
                                let path_str = cover_path.to_string_lossy();
                                match active_service {
                                    Some(MusicService::Jellyfin) => {
                                        utils::jellyfin_image::jellyfin_image_url_from_path(
                                            &path_str,
                                            &server.url,
                                            server.access_token.as_deref(),
                                            320,
                                            80,
                                        )
                                    }
                                    Some(MusicService::Subsonic) | Some(MusicService::Custom) => {
                                        utils::subsonic_image::subsonic_image_url_from_path(
                                            &path_str,
                                            &server.url,
                                            server.access_token.as_deref(),
                                            320,
                                            80,
                                        )
                                    }
                                    Some(MusicService::YtMusic) | None => None,
                                }
                            })
                        } else {
                            None
                        };
                        genre_items.insert(g.to_string(), utils::map_cover_url(cover_url));
                    }
                }
            }
            let mut result: Vec<(String, Option<utils::CoverUrl>)> =
                genre_items.into_iter().collect();
            result.sort_by(|a, b| a.0.cmp(&b.0));
            return result;
        }

        let mut genre_covers: std::collections::HashMap<String, Vec<std::path::PathBuf>> =
            std::collections::HashMap::new();

        for album in &lib.albums {
            let genre = album.genre.trim();
            if !genre.is_empty() {
                if let Some(cover) = &album.cover_path {
                    genre_covers
                        .entry(genre.to_string())
                        .or_default()
                        .push(cover.clone());
                } else {
                    genre_covers.entry(genre.to_string()).or_default();
                }
            }
        }

        let mut result: Vec<(String, Option<utils::CoverUrl>)> = genre_covers
            .into_iter()
            .map(|(g, covers)| {
                let cover_url = if !covers.is_empty() {
                    let idx = (g.len() + covers.len()) % covers.len();
                    let c = &covers[idx];
                    utils::format_artwork_url(Some(c))
                } else {
                    None
                };
                (g, cover_url)
            })
            .collect();

        result.sort_by(|a, b| a.0.cmp(&b.0));
        result
    });

    // Debounce: typing fires a search per keystroke, and each YT search is
    // several InnerTube calls — without debouncing, "creepy nuts" launches a
    // storm that saturates the network and makes results crawl in. Only the
    // settled query (unchanged for ~280 ms) actually runs.
    let mut debounced = use_signal(String::new);
    use_effect(move || {
        // Keep the ORIGINAL case: a pasted YouTube link carries a case-sensitive
        // video id (5X2-w4ORTy4 ≠ 5x2-w4orty4), so lowercasing here broke
        // paste-to-play. Local/server search lowercase internally for matching;
        // YouTube's own search is case-insensitive anyway.
        let q = search_query.read().clone();
        spawn(async move {
            utils::sleep(std::time::Duration::from_millis(280)).await;
            if *search_query.peek() == q {
                debounced.set(q);
            }
        });
    });

    // Tracks + albums — the fast path. Rendered as soon as it lands.
    let tracks = use_resource(move || {
        let query = debounced.read().clone();
        let (active_source, active_service, server) = {
            let conf = config.read();
            (
                conf.active_source.clone(),
                conf.active_service(),
                conf.server.clone(),
            )
        };
        let (tr, al) = {
            if query.trim().is_empty() {
                // Empty query: the async block below returns early anyway,
                // so skip cloning the whole library.
                (Vec::new(), Vec::new())
            } else {
                let lib = library.read();
                match &active_source {
                    MusicSource::Local => (lib.tracks.clone(), lib.albums.clone()),
                    MusicSource::Server => {
                        (lib.jellyfin_tracks.clone(), lib.jellyfin_albums.clone())
                    }
                }
            }
        };
        async move {
            if query.trim().is_empty() {
                return None;
            }
            run_track_search(query, tr, al, active_source, active_service, server).await
        }
    });

    // YT entity shelves — loaded independently so they never delay the tracks.
    let sections = use_resource(move || {
        let query = debounced.read().clone();
        let conf = config.read();
        let is_yt = conf.active_source == MusicSource::Server
            && conf.active_service() == Some(MusicService::YtMusic);
        let cookies = conf.server.as_ref().and_then(|s| s.access_token.clone());
        async move {
            let _ = (&cookies, is_yt);
            #[cfg(not(target_arch = "wasm32"))]
            if is_yt && !query.trim().is_empty() {
                return fetch_yt_sections(&query, cookies).await;
            }
            YtSections::default()
        }
    });

    SearchData {
        genres,
        tracks,
        sections,
        search_query,
    }
}

#[cfg(test)]
mod tests {
    use super::contains_ci;

    #[test]
    fn contains_ci_matches() {
        assert!(contains_ci("Hello World", "world"));
        assert!(contains_ci("abc", ""));
        assert!(contains_ci("Ärger", "ärg"));
    }

    #[test]
    fn contains_ci_no_match() {
        assert!(!contains_ci("abc", "abd"));
        assert!(!contains_ci("ab", "abc"));
    }
}
