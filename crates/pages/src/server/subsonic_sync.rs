use super::home_rows::{RECENT_LIST_SIZE, album_key, stamp_albums};
use ::server::jellyfin::JellyfinClient;
use ::server::subsonic::SubsonicClient;
use config::{AppConfig, MusicService};
use dioxus::prelude::*;
use futures_util::{StreamExt, TryStreamExt, stream};
use reader::Library;
use reader::models::{Album, Track};
use std::collections::HashSet;
use std::path::PathBuf;
use tracing::info;
use utils;

fn normalize_album_id(id: &str) -> String {
    let parts: Vec<&str> = id.split(':').collect();
    if parts.len() >= 2
        && (parts[0] == "subsonic" || parts[0] == "custom" || parts[0] == "jellyfin")
    {
        format!("{}:{}", parts[0], parts[1])
    } else {
        id.to_string()
    }
}

/// Append the tracks whose path is not in the library yet. Uses a set so a big
/// sync stays linear instead of rescanning the track list for every new track
/// (that quadratic scan froze the UI while holding the library write lock).
fn append_new_tracks(library: &mut Library, tracks: Vec<Track>) {
    let mut seen: HashSet<PathBuf> = library
        .jellyfin_tracks
        .iter()
        .map(|t| t.path.clone())
        .collect();
    for track in tracks {
        if seen.insert(track.path.clone()) {
            library.jellyfin_tracks.push(track);
        }
    }
}

/// Stamp first-seen times for the albums now in the library. `recent` is the
/// source's own newest-first list (see `home_rows::stamp_albums`).
fn record_album_added(library: &mut Library, recent: &[String]) {
    // A failed or empty recent-list request would stamp everything 0 and make
    // the map non-empty, hiding the "never seeded" state. Leave it untouched so
    // a later sync can seed it properly.
    if recent.is_empty() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let all: Vec<String> = library
        .jellyfin_albums
        .iter()
        .map(|a| album_key(&a.id))
        .collect();
    let recent: Vec<String> = recent.iter().map(|k| album_key(k)).collect();
    library.album_added = stamp_albums(&library.album_added, &all, &recent, now);
}

pub struct SubsonicLibraryData {
    /// Newest-first album ids from the server's own "recent" list.
    pub recent_ids: Vec<String>,
    pub albums: Vec<Album>,
    pub tracks: Vec<Track>,
    pub genres: Vec<(String, String)>,
    pub artist_images: std::collections::HashMap<String, String>,
}

struct SyncInProgressGuard(Signal<Library>);

impl Drop for SyncInProgressGuard {
    fn drop(&mut self) {
        let _ = self.0.try_write().map(|mut lib| lib.sync_in_progress = false);
    }
}

pub async fn sync_server_library(
    mut library: Signal<Library>,
    config: Signal<AppConfig>,
    clear_first: bool,
) -> Result<(), String> {
    let snapshot = {
        let conf = config.read();
        let Some(server) = &conf.server else {
            return Ok(());
        };
        let Some(token) = &server.access_token else {
            return Ok(());
        };
        let Some(user_id) = &server.user_id else {
            return Ok(());
        };
        (
            server.service,
            server.url.clone(),
            token.clone(),
            user_id.clone(),
            conf.device_id.clone(),
        )
    };

    let (service, server_url, token, user_id, device_id) = snapshot;

    info!("Starting server library sync for service: {:?}", service);

    library.write().sync_in_progress = true;
    // Callers run this in a scoped task; if the page unmounts mid-sync the
    // future is dropped and the code below never runs. The guard resets the
    // flag on drop in that case (`try_write` so a dropped signal can't panic).
    let _guard = SyncInProgressGuard(library);
    let result = sync_inner(
        service,
        &server_url,
        &token,
        &user_id,
        &device_id,
        library,
        clear_first,
    )
    .await;

    {
        let mut lib = library.write();
        lib.sync_in_progress = false;
        lib.sync_error = result.as_ref().err().cloned();
    }

    result
}

async fn sync_inner(
    service: MusicService,
    server_url: &str,
    token: &str,
    user_id: &str,
    device_id: &str,
    mut library: Signal<Library>,
    clear_first: bool,
) -> Result<(), String> {
    match service {
        MusicService::Jellyfin => {
            let remote = JellyfinClient::new(server_url, Some(token), device_id, Some(user_id));
            let mut out_albums = Vec::new();
            let mut out_tracks = Vec::new();
            let mut out_genres = Vec::new();
            let mut recent_ids = Vec::new();
            let libs = remote.get_music_libraries().await?;
            for lib in libs {
                // Best effort: without it new albums are simply stamped "now".
                if let Ok(ids) = remote.get_recent_album_ids(&lib.id, RECENT_LIST_SIZE).await {
                    recent_ids.extend(ids.into_iter().map(|id| format!("jellyfin:{id}")));
                }
                let mut album_start_index = 0;
                let album_limit = 500;
                loop {
                    let (albums, _total) = remote
                        .get_albums_paginated(&lib.id, album_start_index, album_limit)
                        .await?;

                    if albums.is_empty() {
                        break;
                    }
                    let count = albums.len();

                    for album_item in albums {
                        let image_tag = album_item
                            .image_tags
                            .as_ref()
                            .and_then(|t| t.get("Primary").cloned());

                        let cover_path = if let Some(tag) = image_tag {
                            Some(PathBuf::from(format!("jellyfin:{}:{}", album_item.id, tag)))
                        } else {
                            Some(PathBuf::from(format!("jellyfin:{}", album_item.id)))
                        };

                        out_albums.push(Album {
                            id: format!("jellyfin:{}", album_item.id),
                            title: album_item.name,
                            artist: album_item
                                .album_artist
                                .or_else(|| album_item.artists.as_ref().map(|a| a.join(", ")))
                                .unwrap_or_default(),
                            genre: album_item
                                .genres
                                .as_ref()
                                .map(|g| g.join(", "))
                                .unwrap_or_default(),
                            year: album_item
                                .production_year
                                .map(|y| u16::try_from(y).unwrap_or(u16::MAX))
                                .unwrap_or(0),
                            cover_path,
                            manual_cover: false,
                        });
                    }

                    album_start_index += count;
                    info!("Fetched {} albums from Jellyfin...", out_albums.len());
                    if count < album_limit {
                        break;
                    }
                }

                let mut start_index = 0;
                let limit = 500;
                loop {
                    let items = remote
                        .get_music_library_items_paginated(&lib.id, start_index, limit)
                        .await?;

                    if items.is_empty() {
                        break;
                    }
                    let count = items.len();

                    for item in items {
                        let mut path_str = format!("jellyfin:{}", item.id);
                        if let Some(tags) = &item.image_tags
                            && let Some(tag) = tags.get("Primary") {
                                path_str.push_str(&format!(":{}", tag));
                            }

                        let bitrate_kbps = item.audio_bitrate() / 1000;
                        let bit_depth = item.audio_bit_depth();
                        let sample_rate = item.audio_sample_rate();
                        let format = item.audio_format();
                        let bitrate_u16 = bitrate_kbps.min(u16::MAX as u32) as u16;
                        let replay_gain = item.replay_gain_info();

                        out_tracks.push(Track {
                            path: PathBuf::from(path_str),
                            album_id: item
                                .album_id
                                .map(|id| format!("jellyfin:{}", id))
                                .unwrap_or_default(),
                            title: item.name,
                            artist: item
                                .album_artist
                                .clone()
                                .or_else(|| item.artists.as_ref().map(|a| a.join(", ")))
                                .unwrap_or_default(),
                            album: item.album.unwrap_or_default(),
                            duration: item.run_time_ticks.unwrap_or(0) / 10_000_000,
                            khz: sample_rate,
                            bitrate: bitrate_u16,
                            bit_depth,
                            replay_gain,
                            format,
                            track_number: item.index_number,
                            disc_number: item.parent_index_number,
                            musicbrainz_release_id: None,
                            musicbrainz_recording_id: None,
                            musicbrainz_track_id: None,
                            playlist_item_id: None,
                            artists: item
                                .artists
                                .unwrap_or_else(|| item.album_artist.into_iter().collect()),
                        });
                    }

                    start_index += count;
                    info!("Fetched {} tracks from Jellyfin...", out_tracks.len());
                    if count < limit {
                        break;
                    }
                }

                let genres = remote.get_genres().await?;
                out_genres = genres.into_iter().map(|g| (g.name, g.id)).collect();
            }

            let mut artist_images = std::collections::HashMap::new();
            if let Ok(artists) = remote.get_artists().await {
                for artist in artists {
                    if let Some(tags) = &artist.image_tags
                        && let Some(tag) = tags.get("Primary") {
                            let url = utils::jellyfin_image::jellyfin_image_url(
                                server_url,
                                &artist.id,
                                Some(tag.as_str()),
                                Some(token),
                                512,
                                90,
                            );
                            artist_images.insert(artist.name, url);
                        }
                }
            }

            let mut lib_write = library.write();
            if clear_first {
                let old_albums = std::mem::take(&mut lib_write.jellyfin_albums);
                lib_write.jellyfin_tracks.clear();
                lib_write.jellyfin_genres.clear();
                info!("Cleared old jellyfin library data.");
                for album in out_albums {
                    let mut merged = album;
                    if let Some(old) = old_albums
                        .iter()
                        .find(|a| normalize_album_id(&a.id) == normalize_album_id(&merged.id))
                    {
                        if merged.cover_path.is_none() || old.manual_cover {
                            merged.cover_path = old.cover_path.clone();
                        }
                        if old.manual_cover {
                            merged.manual_cover = true;
                        }
                    }
                    lib_write.jellyfin_albums.push(merged);
                }
            } else {
                for album in out_albums {
                    if let Some(index) = lib_write
                        .jellyfin_albums
                        .iter()
                        .position(|a| normalize_album_id(&a.id) == normalize_album_id(&album.id))
                    {
                        let mut new_album = album;
                        let existing = &lib_write.jellyfin_albums[index];
                        if new_album.cover_path.is_none() || existing.manual_cover {
                            new_album.cover_path = existing.cover_path.clone();
                        }
                        if existing.manual_cover {
                            new_album.manual_cover = true;
                        }
                        let old_id = existing.id.clone();
                        lib_write.jellyfin_albums[index] = new_album.clone();
                        for t in &mut lib_write.jellyfin_tracks {
                            if normalize_album_id(&t.album_id) == normalize_album_id(&old_id) {
                                t.album_id = new_album.id.clone();
                            }
                        }
                    } else {
                        lib_write.jellyfin_albums.push(album);
                    }
                }
            }
            append_new_tracks(&mut lib_write, out_tracks);
            if !out_genres.is_empty() {
                lib_write.jellyfin_genres = out_genres;
            }
            if clear_first {
                lib_write.server_artist_images = artist_images;
            } else {
                lib_write.server_artist_images.extend(artist_images);
            }
            record_album_added(&mut lib_write, &recent_ids);
            info!("Jellyfin sync completed successfully.");
        }
        MusicService::Subsonic | MusicService::Custom => {
            info!("Fetching Subsonic/Custom library...");
            let SubsonicLibraryData {
                recent_ids,
                albums,
                tracks,
                genres,
                artist_images,
            } = fetch_subsonic_library(service, server_url, user_id, token).await?;
            let mut lib_write = library.write();
            if clear_first {
                let old_albums = std::mem::take(&mut lib_write.jellyfin_albums);
                lib_write.jellyfin_tracks.clear();
                lib_write.jellyfin_genres.clear();
                lib_write.server_artist_images = artist_images;
                info!("Cleared old subsonic/custom library data.");
                for album in albums {
                    let mut merged = album;
                    if let Some(old) = old_albums
                        .iter()
                        .find(|a| normalize_album_id(&a.id) == normalize_album_id(&merged.id))
                    {
                        if merged.cover_path.is_none() || old.manual_cover {
                            merged.cover_path = old.cover_path.clone();
                        }
                        if old.manual_cover {
                            merged.manual_cover = true;
                        }
                    }
                    lib_write.jellyfin_albums.push(merged);
                }
            } else {
                for album in albums {
                    if let Some(index) = lib_write
                        .jellyfin_albums
                        .iter()
                        .position(|a| normalize_album_id(&a.id) == normalize_album_id(&album.id))
                    {
                        let mut new_album = album;
                        let existing = &lib_write.jellyfin_albums[index];
                        if new_album.cover_path.is_none() || existing.manual_cover {
                            new_album.cover_path = existing.cover_path.clone();
                        }
                        if existing.manual_cover {
                            new_album.manual_cover = true;
                        }
                        let old_id = existing.id.clone();
                        lib_write.jellyfin_albums[index] = new_album.clone();
                        for t in &mut lib_write.jellyfin_tracks {
                            if normalize_album_id(&t.album_id) == normalize_album_id(&old_id) {
                                t.album_id = new_album.id.clone();
                            }
                        }
                    } else {
                        lib_write.jellyfin_albums.push(album);
                    }
                }
                lib_write.server_artist_images.extend(artist_images);
            }

            append_new_tracks(&mut lib_write, tracks);
            if !genres.is_empty() {
                lib_write.jellyfin_genres = genres;
            }
            record_album_added(&mut lib_write, &recent_ids);
            info!("Subsonic/Custom sync completed successfully.");
        }
        MusicService::YtMusic => {
            // YT Music has no library-albums/artists endpoint, but the
            // signed-in user's Liked Songs carry album + artist, which is
            // enough to populate the Library, Albums and Artists views
            // (the Artists grid derives purely from track/album metadata).
            // Without this the YT branch was a no-op and those views were
            // empty — the "library albums/artist alles leer" report.
            info!("Fetching YouTube Music library (liked songs)...");
            let yt = ::server::ytmusic::YouTubeMusicClient::with_cookies(token.to_string());
            let mut tracks = match yt.get_liked_songs().await {
                Ok(t) => t,
                Err(e) => {
                    info!("YT liked-songs fetch failed: {e}");
                    // A full resync would clear the library below; on a failed
                    // fetch keep the existing data and surface the error instead.
                    if clear_first {
                        return Err(e);
                    }
                    Vec::new()
                }
            };

            // Group tracks into albums. Liked-song rows often don't carry an
            // album browse id, so synthesize a stable key from album+artist
            // and rewrite each track's album_id to match — otherwise the
            // album-detail view couldn't find the album's tracks.
            let mut albums: Vec<Album> = Vec::new();
            let mut album_keys: HashSet<String> = HashSet::new();
            for t in &mut tracks {
                if t.album.trim().is_empty() {
                    continue;
                }
                let key = if !t.album_id.trim().is_empty() {
                    t.album_id.clone()
                } else {
                    format!(
                        "ytalbum:{}|{}",
                        t.album.to_lowercase().trim(),
                        t.artist.to_lowercase().trim()
                    )
                };
                t.album_id = key.clone();
                if album_keys.insert(key.clone()) {
                    // The track path is `ytmusic:VIDEOID:urlhex_<hex>` — its 3rd
                    // segment is the thumbnail tag. Reuse it as the album cover
                    // (format `ytmusic:cover:urlhex_<hex>` so parse_jellyfin_path
                    // reads the tag as parts[2]) instead of throwing the artwork
                    // away. The album grid's jellyfin_image_url_from_path decodes
                    // the urlhex_ tag to the real URL with no server needed.
                    let cover_path = t
                        .path
                        .to_string_lossy()
                        .split(':')
                        .nth(2)
                        .filter(|tag| tag.starts_with("urlhex_"))
                        .map(|tag| PathBuf::from(format!("ytmusic:cover:{tag}")));
                    albums.push(Album {
                        id: key,
                        title: t.album.clone(),
                        artist: t.artist.clone(),
                        genre: String::new(),
                        year: 0,
                        cover_path,
                        manual_cover: false,
                    });
                }
            }

            // Liked songs come back newest-like first, so the album order is
            // the "recently added" order.
            let recent_ids: Vec<String> = albums.iter().map(|a| a.id.clone()).collect();
            let mut lib_write = library.write();
            if clear_first {
                lib_write.jellyfin_albums.clear();
                lib_write.jellyfin_tracks.clear();
            }
            for album in albums {
                if !lib_write.jellyfin_albums.iter().any(|a| a.id == album.id) {
                    lib_write.jellyfin_albums.push(album);
                }
            }
            append_new_tracks(&mut lib_write, tracks);
            record_album_added(&mut lib_write, &recent_ids);
            info!(
                "YouTube Music library sync completed: {} tracks, {} albums.",
                lib_write.jellyfin_tracks.len(),
                lib_write.jellyfin_albums.len()
            );
        }
    }

    Ok(())
}

pub async fn retry_library_sync(
    library: Signal<Library>,
    config: Signal<AppConfig>,
) -> Result<(), String> {
    sync_server_library(library, config, false).await
}

pub async fn fetch_subsonic_library(
    service: MusicService,
    server_url: &str,
    username: &str,
    password: &str,
) -> Result<SubsonicLibraryData, String> {
    let remote = SubsonicClient::new(server_url, username, password);
    let provider_prefix = match service {
        MusicService::Subsonic => "subsonic",
        MusicService::Custom => "custom",
        MusicService::Jellyfin => "jellyfin",
        MusicService::YtMusic => "ytmusic",
    };

    let mut albums_out = Vec::new();
    let mut tracks_out = Vec::new();
    let mut seen_track_ids = HashSet::new();
    let mut genres = HashSet::new();

    let mut artist_images = std::collections::HashMap::new();
    if let Ok(artists) = remote.get_artists().await {
        for artist in artists {
            if let Some(cover_art_id) = &artist.cover_art
                && let Ok(url) = remote.cover_art_url(cover_art_id, Some(512)) {
                    artist_images.insert(artist.name, url);
                }
        }
    }

    let mut offset = 0usize;
    let batch = 250usize;

    loop {
        let albums = remote.get_album_list(offset, batch).await?;
        if albums.is_empty() {
            break;
        }

        let count = albums.len();
        info!(
            "Processing {} Subsonic/Custom albums (total {} so far)...",
            count,
            offset + count
        );

        let mut songs_per_album = fetch_all_ordered(&albums, ALBUM_FETCH_CONCURRENCY, |album| {
            let remote = &remote;
            async move {
                remote.get_album_songs(&album.id).await.map_err(|e| {
                    i18n::t_with(
                        "error_fetch_songs",
                        &[("album_id", album.id.clone()), ("error", e)],
                    )
                })
            }
        })
        .await?
        .into_iter();

        for album in albums {
            let songs = songs_per_album.next().unwrap_or_default();
            let album_cover_tag = album
                .cover_art
                .as_ref()
                .and_then(|cover_art_id| remote.cover_art_url(cover_art_id, Some(512)).ok())
                .map(|url| encode_cover_url_tag(&url));

            let album_id_prefixed = if let Some(tag) = &album_cover_tag {
                format!("{}:{}:{}", provider_prefix, album.id, tag)
            } else {
                format!("{}:{}:none", provider_prefix, album.id)
            };
            let album_name = album.name.clone();
            let album_artist = album.artist.clone().unwrap_or_default();
            let album_genre = album.genre.clone().unwrap_or_default();

            if !album_genre.is_empty() {
                genres.insert(album_genre.clone());
            }

            albums_out.push(Album {
                id: album_id_prefixed.clone(),
                title: album_name.clone(),
                artist: album_artist.clone(),
                genre: album_genre,
                year: album.year.unwrap_or(0),
                cover_path: Some(PathBuf::from(album_id_prefixed.clone())),
                manual_cover: false,
            });

            for song in songs {
                if !seen_track_ids.insert(song.id.clone()) {
                    continue;
                }

                if let Some(genre) = &song.genre
                    && !genre.is_empty() {
                        genres.insert(genre.clone());
                    }

                let bitrate_u16 = song.bit_rate.unwrap_or(0).min(u16::MAX as u32) as u16;

                let song_cover_tag = song
                    .cover_art
                    .as_ref()
                    .and_then(|cover_art_id| remote.cover_art_url(cover_art_id, Some(512)).ok())
                    .map(|url| encode_cover_url_tag(&url));

                let song_path = if let Some(tag) = &song_cover_tag {
                    format!("{}:{}:{}", provider_prefix, song.id, tag)
                } else {
                    format!("{}:{}:none", provider_prefix, song.id)
                };

                let replay_gain = song.replay_gain_info();
                tracks_out.push(Track {
                    path: PathBuf::from(song_path),
                    album_id: album_id_prefixed.clone(),
                    title: song.title,
                    artist: song.artist.clone().unwrap_or_else(|| album_artist.clone()),
                    album: song.album.unwrap_or_else(|| album_name.clone()),
                    duration: song.duration.unwrap_or(0),
                    khz: song.sampling_rate.unwrap_or(0),
                    bitrate: bitrate_u16,
                    bit_depth: song
                        .bit_depth
                        .and_then(|b| u8::try_from(b).ok())
                        .unwrap_or(0),
                    replay_gain,
                    format: song
                        .suffix
                        .as_deref()
                        .map(str::to_ascii_uppercase)
                        .unwrap_or_default(),
                    track_number: song.track,
                    disc_number: song.disc_number,
                    musicbrainz_release_id: None,
                    musicbrainz_recording_id: None,
                    musicbrainz_track_id: None,
                    playlist_item_id: None,
                    artists: vec![song.artist.unwrap_or_else(|| album_artist.clone())],
                });
            }
        }

        offset += count;
        if count < batch {
            break;
        }
    }

    let mut genres_out: Vec<(String, String)> = genres
        .into_iter()
        .map(|genre| (genre.clone(), genre))
        .collect();
    genres_out.sort_by_key(|a| a.0.to_lowercase());

    let recent_ids = remote
        .get_newest_album_ids(RECENT_LIST_SIZE)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|id| format!("{provider_prefix}:{id}"))
        .collect();

    Ok(SubsonicLibraryData {
        recent_ids,
        albums: albums_out,
        tracks: tracks_out,
        genres: genres_out,
        artist_images,
    })
}

/// Maximum number of `getAlbum` requests in flight at once during a sync.
const ALBUM_FETCH_CONCURRENCY: usize = 6;

/// Runs `fetch` over `items` with at most `limit` futures in flight. Results
/// keep the input order; the first error aborts and is returned.
async fn fetch_all_ordered<'a, A, T, F, Fut>(
    items: &'a [A],
    limit: usize,
    fetch: F,
) -> Result<Vec<T>, String>
where
    F: FnMut(&'a A) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    stream::iter(items)
        .map(fetch)
        .buffered(limit)
        .try_collect()
        .await
}

fn encode_cover_url_tag(url: &str) -> String {
    let mut hex = String::with_capacity(url.len() * 2);
    for b in url.as_bytes() {
        hex.push_str(&format!("{:02x}", b));
    }
    format!("urlhex_{}", hex)
}

#[cfg(test)]
mod tests {
    use super::fetch_all_ordered;

    #[tokio::test]
    async fn keeps_input_order_despite_completion_order() {
        let items: Vec<u64> = (0..10).collect();
        let out = fetch_all_ordered(&items, 6, |n| async move {
            // earlier items finish later
            tokio::time::sleep(std::time::Duration::from_millis(30 - n * 3)).await;
            Ok(*n * 10)
        })
        .await
        .unwrap();
        assert_eq!(out, (0..10).map(|n| n * 10).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn propagates_first_error() {
        let items: Vec<u64> = (0..10).collect();
        let err = fetch_all_ordered(&items, 6, |n| async move {
            if *n >= 3 { Err(format!("boom {n}")) } else { Ok(*n) }
        })
        .await
        .unwrap_err();
        assert_eq!(err, "boom 3");
    }
}
