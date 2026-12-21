use ::server::jellyfin::JellyfinClient;
use ::server::subsonic::SubsonicClient;
use config::{AppConfig, ListenNowStyle, MusicService, UiStyle};
use dioxus::prelude::*;
use rand::rng;
use rand::seq::SliceRandom;
use reader::{Album, FavoritesStore, Library, PlaylistStore, Track};
use std::collections::HashMap;

use crate::for_you_view::{self, ForYouRow};
use crate::server::discover::ShelfRow;
use crate::server::home_rows::{self, Release};
use crate::server::mix_pipeline::{self, MIX_STATE};
use crate::server::new_releases_fetch;

type AlbumCard = (String, String, String, Option<String>);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn normalize_artist_key(value: &str) -> String {
    value.trim().to_lowercase()
}

fn is_unknown_artist(value: &str) -> bool {
    let normalized = value.trim().to_lowercase();
    normalized.is_empty() || normalized == "unknown artist"
}

fn is_unknown_album(value: &str) -> bool {
    let normalized = value.trim().to_lowercase();
    normalized.is_empty() || normalized == "unknown album"
}

fn section_label(key: &str) -> String {
    let i18n_key = match key {
        "hero" => "home_section_hero",
        "for_you" => "home_section_for_you",
        "continue_listening" => "home_section_continue_listening",
        "listen_now" => "home_section_listen_now",
        "top_artists" => "home_section_top_artists",
        "new_releases" => "home_section_new_releases",
        "made_for_you" => "home_section_made_for_you",
        "recently_added" => "home_section_recently_added",
        "playlists" => "home_section_playlists",
        _ => return key.to_string(),
    };
    i18n::t(i18n_key)
}

fn server_track_id(path: &str) -> Option<String> {
    let mut parts = path.split(':');
    let prefix = parts.next()?;
    let id = parts.next()?;
    if prefix == "jellyfin" || prefix == "subsonic" || prefix == "ytmusic" {
        Some(id.to_string())
    } else {
        None
    }
}

fn album_cover_url(conf: &AppConfig, album: &Album) -> Option<String> {
    let server = conf.server.as_ref()?;
    let cover_path = album.cover_path.as_ref()?;
    utils::jellyfin_image::jellyfin_image_url_from_path(
        &cover_path.to_string_lossy(),
        &server.url,
        server.access_token.as_deref(),
        384,
        80,
    )
}

/// The generated mixes, shared app-wide.
///
/// A context rather than a signal local to the home screen, because the mix
/// detail page is a different route and would otherwise have to re-read the
/// file on every navigation — and because a second copy could disagree with
/// the first after a refresh.
#[derive(Clone, Copy)]
pub struct GeneratedMixes(pub Signal<server::mixes::MixSet>);

fn track_cover_url(conf: &AppConfig, track: &Track) -> Option<String> {
    let server = conf.server.as_ref()?;
    let path_str = track.path.to_string_lossy();
    utils::jellyfin_image::track_cover_url_with_album_fallback(
        &path_str,
        &track.album_id,
        &server.url,
        server.access_token.as_deref(),
        384,
        80,
    )
}

/// See the one-off stamping sync in the Home effect.
static STAMP_SYNC_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[component]
pub fn JellyfinHome(
    library: Signal<Library>,
    playlist_store: Signal<PlaylistStore>,
    favorites_store: Signal<FavoritesStore>,
    edit_mode: Signal<bool>,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    on_select_playlist: EventHandler<String>,
    /// Opening a playlist from the YT "For You" shelves, which is NOT the same
    /// action as opening a saved one: those ids only exist on YouTube, so the
    /// saved-playlist route looks them up in the local store, finds nothing and
    /// renders "playlist not found" — which is what every For You tile did.
    on_select_discover_playlist: EventHandler<(String, String)>,
    /// Open a generated mix's tracklist.
    on_open_mix: EventHandler<String>,
    on_search_artist: EventHandler<String>,
) -> Element {
    let is_offline = use_context::<Signal<bool>>();
    let mut config = use_context::<Signal<AppConfig>>();
    let mut has_fetched = use_signal(|| false);

    // Play a single track now (Continue listening tiles). These are individual
    // songs — many YT singles have no album, so routing the click through an
    // album id left them dead.
    let ctrl = use_context::<hooks::use_player_controller::PlayerController>();
    let on_play_track = EventHandler::new(move |t: Track| {
        let mut ctrl = ctrl;
        ctrl.play_queue_linear(vec![t]);
    });

    // YT Music "For You": the personalized home feed (new releases, mixed-for-
    // you, listen again, quick picks…) shown in the "For you" section slot for
    // YT accounts. Fetched once via the same FEmusic_home browse the Discover page
    // uses, rendered with the shared ShelfRow tiles.
    let active_service_is_ytmusic = config
        .peek()
        .server
        .as_ref()
        .map(|s| s.service == MusicService::YtMusic)
        .unwrap_or(false);
    let mut for_you = use_signal(Vec::<server::ytmusic::discover::DiscoverShelf>::new);
    use_effect(move || {
        let is_yt = config
            .read()
            .server
            .as_ref()
            .map(|s| s.service == MusicService::YtMusic)
            .unwrap_or(false);
        if !is_yt || !for_you.peek().is_empty() {
            return;
        }
        let cookies = config
            .peek()
            .server
            .as_ref()
            .and_then(|s| s.access_token.clone())
            .unwrap_or_default();
        spawn(async move {
            let yt = server::ytmusic::YouTubeMusicClient::with_cookies(cookies);
            if let Ok(home) = yt.discover_home().await {
                let shelves = home
                    .shelves
                    .into_iter()
                    .filter(|s| !server::ytmusic::discover::is_junk_home_shelf(s))
                    .collect();
                for_you.set(shelves);
            }
        });
    });
    // YouTube puts the K-pop charts in front of everybody. Hidden from people who
    // play none, along with a shelf that has nothing else in it.
    let for_you = use_memo(move || {
        let families = mix_pipeline::PLAYED_FAMILIES.read();
        let mut shelves = for_you.read().clone();
        if !families.is_empty() {
            use server::ytmusic::discover::{DiscoverItem, is_library_home_shelf};
            // The listener's own playlists stay, whatever they are called.
            for shelf in shelves.iter_mut().filter(|s| !is_library_home_shelf(s)) {
                shelf.items.retain(|item| match item {
                    DiscoverItem::Playlist { title, .. } | DiscoverItem::Album { title, .. } => {
                        !server::genres::announces_unplayed_region(title, &families)
                    }
                    DiscoverItem::Artist { name, .. } => {
                        !server::genres::announces_unplayed_region(name, &families)
                    }
                    _ => true,
                });
            }
            shelves.retain(|s| {
                !s.items.is_empty()
                    && (is_library_home_shelf(s)
                        || !server::genres::announces_unplayed_region(&s.title, &families))
            });
        }
        shelves
    });
    // Generated mixes: a daily mix, one per genre this listener plays, and a few
    // directions from their own history. See `server::taste_mixes`.
    // Persisted, because building them costs eight paced radio requests and
    // the shelf should be a fixture the listener recognises, not a slot machine.
    let mixes = use_context::<GeneratedMixes>().0;
    let mut mixes_loaded = use_signal(|| false);
    let liked_ids = move || favorites_store.peek().jellyfin_favorites.clone();
    use_effect(move || {
        // Config is loaded asynchronously at startup. On a slow phone the home
        // screen can mount first, and with a default config there is no server
        // and so no anchors; since this runs once, the mixes would then never
        // be built. Reading the server here also re-runs the effect once the
        // real config arrives.
        if config.read().server.is_none() || *mixes_loaded.peek() {
            return;
        }
        mixes_loaded.set(true);
        mix_pipeline::start(mixes, config, library, liked_ids(), false);
    });
    let on_refresh_mixes = EventHandler::new(move |_: ()| {
        mix_pipeline::start(mixes, config, library, liked_ids(), true);
    });

    // Mixes as shelf cards. They reuse the album tile — same shape, same
    // hover, same play button — so a new visual is not invented for something
    // that behaves like the rows around it.
    let mix_cards = use_memo(move || -> Vec<AlbumCard> {
        let conf = config.read();
        mixes
            .read()
            .mixes
            .iter()
            .map(|m| {
                (
                    m.id.clone(),
                    crate::server::mixes_shelf::title(m),
                    crate::server::mixes_shelf::subtitle(m),
                    m.tracks.first().and_then(|t| track_cover_url(&conf, t)),
                )
            })
            .collect()
    });
    let on_play_mix = EventHandler::new(move |id: String| {
        let tracks = mixes
            .peek()
            .mixes
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.tracks.clone())
            .unwrap_or_default();
        if !tracks.is_empty() {
            let mut ctrl = ctrl;
            ctrl.play_queue_linear(tracks);
        }
    });

    // For You song tiles start a song radio from the clicked song.
    let on_play_tracks = EventHandler::new(move |(tracks, idx): (Vec<Track>, usize)| {
        for_you_view::play_tile(tracks, idx, config, library, ctrl);
    });

    // Personal "For You" rows ranked on-device. Computed in a memo, not per
    // render; the play log loads off-thread and until then only the play
    // history is used.
    let play_events = for_you_view::use_play_events(config);
    let for_you_rows = use_memo(move || -> Vec<ForYouRow> {
        let lib = library.read();
        let conf = config.read();
        let favs = favorites_store.read().jellyfin_favorites.clone();
        let events = play_events.read();
        let sections = for_you_view::build_sections(
            &lib.jellyfin_tracks,
            &lib.jellyfin_albums,
            &conf.play_history,
            &conf.recently_played_server,
            &favs,
            events.as_ref().map(|v| v.as_slice()),
        );
        let rows = for_you_view::rows_from_sections(
            &sections,
            |t| track_cover_url(&conf, t),
            |a| album_cover_url(&conf, a),
        );
        for_you_view::with_cold_start_hint(
            rows,
            &conf.play_history,
            events.as_ref().map(|v| v.as_slice()),
        )
    });

    // ShelfRow wants pair handlers; the home only has single-arg ones. Adapt:
    // artist → search by name. Playlists keep both halves, because the title is
    // what the detail view shows before its own fetch returns.
    let on_open_artist_pair =
        EventHandler::new(move |(_cid, name): (String, String)| on_search_artist.call(name));

    let mut fetch_jellyfin = move || {
        has_fetched.set(true);
        spawn(async move {
            let _ = crate::server::subsonic_sync::sync_server_library(library, config, false).await;
        });
    };

    use_effect(move || {
        if !*has_fetched.read() {
            if library.read().jellyfin_tracks.is_empty()
                && library.read().jellyfin_albums.is_empty()
            {
                fetch_jellyfin();
            } else if library.read().album_added.is_empty()
                && !library.read().jellyfin_albums.is_empty()
                && !*is_offline.peek()
                && !STAMP_SYNC_DONE.swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                // A library synced before first-seen times were recorded:
                // sync once per session so "Recently added" has something to
                // order by. Once per session, because has_fetched is per mount
                // and an empty result would otherwise re-sync on every visit.
                fetch_jellyfin();
            } else {
                has_fetched.set(true);
            }
        }
    });

    let jellyfin_albums_all = use_memo(move || -> Vec<AlbumCard> {
        let lib = library.read();
        let conf = config.read();

        let mut albums = lib.jellyfin_albums.clone();
        albums.sort_by(|a, b| {
            a.title
                .trim()
                .to_lowercase()
                .cmp(&b.title.trim().to_lowercase())
        });

        let mut unique_albums = Vec::new();
        let mut seen_titles = std::collections::HashSet::new();

        let offline = *is_offline.read();
        let downloaded_album_ids: std::collections::HashSet<String> = if offline {
            lib.jellyfin_tracks
                .iter()
                .filter(|t| {
                    let id = t.path.to_string_lossy();
                    let id_str = id.split(':').nth(1).unwrap_or(&id);
                    if let Some(path_str) = conf.offline_tracks.get(id_str) {
                        std::path::Path::new(path_str).exists()
                    } else {
                        false
                    }
                })
                .map(|t| t.album_id.clone())
                .collect()
        } else {
            std::collections::HashSet::new()
        };

        for album in albums {
            if is_unknown_album(&album.title) || is_unknown_artist(&album.artist) {
                continue;
            }
            if offline && !downloaded_album_ids.contains(&album.id) {
                continue;
            }
            if seen_titles.insert((
                album.title.trim().to_lowercase(),
                album.artist.trim().to_lowercase(),
            )) {
                unique_albums.push(album);
            }
        }

        unique_albums
            .into_iter()
            .map(|album| {
                let cover = album_cover_url(&conf, &album);
                (album.id.clone(), album.title.clone(), album.artist, cover)
            })
            .collect::<Vec<_>>()
    });

    let jellyfin_shuffled = use_memo(move || {
        let albums = jellyfin_albums_all();
        if albums.is_empty() {
            return Vec::new();
        }
        let mut rng = rng();
        let mut shuffled = albums;
        shuffled.shuffle(&mut rng);
        shuffled
    });

    // Who the listener likes: likes plus plays, per artist. Drives which new
    // releases are worth showing (and, on YT, whose pages are looked up).
    let artist_affinity = use_memo(move || -> HashMap<String, f32> {
        let lib = library.read();
        let conf = config.read();
        let favs: std::collections::HashSet<String> = favorites_store
            .read()
            .jellyfin_favorites
            .iter()
            .cloned()
            .collect();
        let liked = lib
            .jellyfin_tracks
            .iter()
            .filter(|t| {
                server_track_id(&t.path.to_string_lossy()).is_some_and(|id| favs.contains(&id))
            })
            .map(|t| t.artist.as_str());
        let plays = conf
            .play_history
            .values()
            .map(|r| (r.artist.as_str(), r.plays));
        home_rows::artist_affinity(liked, plays)
    });

    // YT's fresh releases, persisted with a TTL (see `new_releases_fetch`).
    // Loaded off the UI thread; the artist lookups behind it are paced and
    // capped, and only run when the stored set is older than the TTL.
    let mut yt_releases = use_signal(Vec::<Release>::new);
    let mut yt_releases_started = use_signal(|| false);
    use_effect(move || {
        let conf = config.read();
        let Some(server) = conf.server.as_ref() else {
            return;
        };
        // Wait for the library: without likes there is no affinity to look up.
        if server.service != MusicService::YtMusic
            || *yt_releases_started.peek()
            || *is_offline.peek()
            || library.read().jellyfin_tracks.is_empty()
        {
            return;
        }
        yt_releases_started.set(true);
        let cookies = server.access_token.clone().unwrap_or_default();
        let source = format!(
            "{}|{}",
            server.url,
            server.user_id.clone().unwrap_or_default()
        );
        let affinity = artist_affinity.peek().clone();
        spawn(async move {
            let items = new_releases_fetch::refresh_detached(cookies, source, affinity).await;
            yt_releases.set(items);
        });
    });

    let new_releases = use_memo(move || -> Vec<AlbumCard> {
        let lib = library.read();
        let conf = config.read();
        let affinity = artist_affinity.read();
        let is_yt = conf
            .server
            .as_ref()
            .is_some_and(|s| s.service == MusicService::YtMusic);
        // YT albums carry no year in the library, so the row comes from the
        // browse results; Jellyfin/Subsonic albums are filtered by year.
        let candidates = if is_yt {
            yt_releases.read().clone()
        } else {
            home_rows::library_candidates(&lib.jellyfin_albums, |a| album_cover_url(&conf, a))
        };
        let now_year = home_rows::year_from_secs(now_secs());
        home_rows::rank_releases(candidates, &affinity, now_year, home_rows::ROW_LIMIT)
            .into_iter()
            .map(|r| (r.id, r.title, r.artist, r.cover))
            .collect()
    });

    // YT release tiles are album browse ids (`MPRE…`), which only exist on
    // YouTube: they open through the discover path like the For You tiles, and
    // play by fetching the album's tracks. Library ids take the normal path.
    let on_select_release = EventHandler::new(move |id: String| {
        if id.starts_with("MPRE") {
            let title = new_releases
                .peek()
                .iter()
                .find(|c| c.0 == id)
                .map(|c| c.1.clone())
                .unwrap_or_default();
            on_select_discover_playlist.call((id, title));
        } else {
            on_select_album.call(id);
        }
    });
    let on_play_release = EventHandler::new(move |id: String| {
        if !id.starts_with("MPRE") {
            on_play_album.call(id);
            return;
        }
        let cookies = config
            .peek()
            .server
            .as_ref()
            .and_then(|s| s.access_token.clone())
            .unwrap_or_default();
        spawn(async move {
            let yt = server::ytmusic::YouTubeMusicClient::with_cookies(cookies);
            if let Ok(tracks) = yt.fetch_album_tracks(&id).await
                && !tracks.is_empty()
            {
                let mut ctrl = ctrl;
                ctrl.play_queue_linear(tracks);
            }
        });
    });

    // Newest additions by first-seen time (see `home_rows::stamp_albums`),
    // not by library order, which is name or sync order.
    let recently_added = use_memo(move || -> Vec<AlbumCard> {
        let lib = library.read();
        let conf = config.read();
        home_rows::select_recently_added(
            &lib.jellyfin_albums,
            &lib.album_added,
            home_rows::ROW_LIMIT,
        )
        .into_iter()
        .map(|album| {
            let cover = album_cover_url(&conf, &album);
            (album.id, album.title, album.artist, cover)
        })
        .collect()
    });

    let continue_listening = use_memo(move || {
        let lib = library.read();
        let conf = config.read();
        let track_by_id: HashMap<String, &Track> = lib
            .jellyfin_tracks
            .iter()
            .filter_map(|t| server_track_id(&t.path.to_string_lossy()).map(|id| (id, t)))
            .collect();
        let album_by_id: HashMap<&str, &Album> = lib
            .jellyfin_albums
            .iter()
            .map(|a| (a.id.as_str(), a))
            .collect();
        let mut out: Vec<(Track, Option<Album>, Option<String>)> = Vec::new();
        let mut seen_albums = std::collections::HashSet::new();
        for id in conf.recently_played_server.iter() {
            if let Some(track) = track_by_id.get(id) {
                if track.title.trim().is_empty() {
                    continue;
                }
                let album = album_by_id.get(track.album_id.as_str()).copied().cloned();
                if let Some(ref album_ref) = album {
                    if is_unknown_album(&album_ref.title) || is_unknown_artist(&album_ref.artist) {
                        continue;
                    }
                } else if is_unknown_artist(&track.artist) {
                    continue;
                }
                if let Some(ref a) = album
                    && !seen_albums.insert(a.id.clone())
                {
                    continue;
                }
                let cover = track_cover_url(&conf, track);
                out.push(((*track).clone(), album, cover));
                if out.len() >= 10 {
                    break;
                }
            }
        }
        out
    });

    let hero_entry = use_memo(move || {
        let lib = library.read();
        let conf = config.read();
        let track_by_id: HashMap<String, &Track> = lib
            .jellyfin_tracks
            .iter()
            .filter_map(|t| server_track_id(&t.path.to_string_lossy()).map(|id| (id, t)))
            .collect();
        let album_by_id: HashMap<&str, &Album> = lib
            .jellyfin_albums
            .iter()
            .map(|a| (a.id.as_str(), a))
            .collect();

        for id in conf.recently_played_server.iter() {
            if let Some(track) = track_by_id.get(id) {
                if track.title.trim().is_empty() {
                    continue;
                }
                let album = album_by_id.get(track.album_id.as_str()).copied().cloned();
                let cover = track_cover_url(&conf, track);
                return Some(((*track).clone(), album, cover));
            }
        }
        None
    });

    let made_for_you = use_memo(move || -> (String, Vec<AlbumCard>) {
        let lib = library.read();
        let conf = config.read();
        let mut genre_scores: HashMap<String, u64> = HashMap::new();
        let album_genre: HashMap<&str, &str> = lib
            .jellyfin_albums
            .iter()
            .map(|a| (a.id.as_str(), a.genre.as_str()))
            .collect();
        for track in &lib.jellyfin_tracks {
            let path = track.path.to_string_lossy().to_string();
            let plays = conf.listen_counts.get(&path).copied().unwrap_or(0);
            if plays == 0 {
                continue;
            }
            if let Some(genre) = album_genre.get(track.album_id.as_str()) {
                if genre.trim().is_empty() {
                    continue;
                }
                *genre_scores.entry(genre.to_string()).or_insert(0) += plays;
            }
        }
        let top_genre = genre_scores
            .into_iter()
            .max_by_key(|(_, v)| *v)
            .map(|(k, _)| k);
        let Some(top_genre) = top_genre else {
            return (String::new(), Vec::new());
        };
        let mut albums: Vec<Album> = lib
            .jellyfin_albums
            .iter()
            .filter(|a| {
                a.genre == top_genre && !is_unknown_album(&a.title) && !is_unknown_artist(&a.artist)
            })
            .cloned()
            .collect();
        let mut rng = rng();
        albums.shuffle(&mut rng);
        albums.truncate(12);
        let cards = albums
            .into_iter()
            .map(|album| {
                let cover = album_cover_url(&conf, &album);
                (album.id.clone(), album.title.clone(), album.artist, cover)
            })
            .collect();
        (top_genre, cards)
    });

    let jellyfin_artists = use_memo(move || {
        let lib = library.read();
        let conf = config.read();
        // Most-played artists first; ties keep library order.
        // Keyed by the normalised name so "Foo" / "foo" count as one artist.
        let mut artist_plays: HashMap<String, u64> = HashMap::new();
        for track in &lib.jellyfin_tracks {
            if let Some(rec) = conf.play_history.get(track.path.to_string_lossy().as_ref()) {
                *artist_plays
                    .entry(normalize_artist_key(&track.artist))
                    .or_insert(0) += rec.plays;
            }
        }
        let mut ranked: Vec<&Track> = lib.jellyfin_tracks.iter().collect();
        ranked.sort_by_key(|t| {
            std::cmp::Reverse(
                artist_plays
                    .get(&normalize_artist_key(&t.artist))
                    .copied()
                    .unwrap_or(0),
            )
        });
        let mut unique_artists = std::collections::HashSet::new();
        let mut artist_list = Vec::new();
        let offline = *is_offline.read();
        for track in ranked {
            if offline {
                let s = track.path.to_string_lossy();
                let id = s.split(':').nth(1).unwrap_or(&s);
                let is_downloaded = if let Some(path_str) = conf.offline_tracks.get(id) {
                    std::path::Path::new(path_str).exists()
                } else {
                    false
                };
                if !is_downloaded {
                    continue;
                }
            }
            if is_unknown_artist(&track.artist) {
                continue;
            }
            if unique_artists.insert(normalize_artist_key(&track.artist)) {
                let cover_url = track_cover_url(&conf, track);
                artist_list.push((track.artist.clone(), cover_url));
            }
            if artist_list.len() >= 10 {
                break;
            }
        }
        artist_list
    });

    let recent_playlists = use_memo(move || {
        let store = playlist_store.read();
        let conf = config.read();
        let offline = *is_offline.read();
        store
            .jellyfin_playlists
            .iter()
            .filter(|p| {
                if !offline {
                    return true;
                }
                !p.tracks.is_empty()
                    && p.tracks.iter().all(|tid| {
                        if let Some(path_str) = conf.offline_tracks.get(tid) {
                            std::path::Path::new(path_str).exists()
                        } else {
                            false
                        }
                    })
            })
            .rev()
            .take(10)
            .cloned()
            .map(|p| (p.id, p.name, p.tracks.len(), p.tracks.first().cloned()))
            .collect::<Vec<_>>()
    });

    let jellyfin_hero_cover = use_memo(move || {
        let conf = config.read();
        let Some(server) = &conf.server else {
            return None;
        };
        let entry = hero_entry.read();
        let (_, album_opt, _) = entry.as_ref()?;
        let album = album_opt.as_ref()?;
        album.cover_path.as_ref().and_then(|cover_path| {
            utils::jellyfin_image::jellyfin_image_url_from_path(
                &cover_path.to_string_lossy(),
                &server.url,
                server.access_token.as_deref(),
                1400,
                96,
            )
        })
    });

    let conf_snapshot = config.read();
    let is_modern = conf_snapshot.ui_style == UiStyle::Modern;
    let listen_now_style = conf_snapshot.listen_now_style;
    let sections: Vec<(String, bool)> = conf_snapshot
        .home_sections
        .iter()
        .map(|s| (s.key.clone(), s.enabled))
        .collect();
    drop(conf_snapshot);

    let scroll_container = move |id: &str, direction: i32| {
        let script = format!(
            "document.getElementById('{}').scrollBy({{ left: {}, behavior: 'smooth' }})",
            id,
            direction * 300
        );
        let _ = document::eval(&script);
    };

    let edit = *edit_mode.read();
    let total = sections.len();

    rsx! {
        div {
            // YT's "From your library" (the listener's own playlists) leads the
            // home, above every section; it replaces the playlists section.
            if active_service_is_ytmusic {
                for shelf in for_you.read().iter().filter(|s| server::ytmusic::discover::is_library_home_shelf(s)) {
                    div { class: "mb-10",
                        ShelfRow {
                            shelf: shelf.clone(),
                            scroll_id: format!("home-library-{}", shelf.title),
                            on_select_album,
                            on_select_playlist: on_select_discover_playlist,
                            on_open_artist: on_open_artist_pair,
                            on_search_artist,
                        }
                    }
                }
            }
            for (idx, (key, enabled)) in sections.into_iter().enumerate() {
                {
                    let key_for_render = key.clone();
                    let key_toggle = key.clone();
                    let key_up = key.clone();
                    let key_down = key.clone();
                    if !enabled && !edit {
                        rsx! {}
                    } else {
                        rsx! {
                            div {
                                key: "{key}",
                                class: if !enabled { "opacity-40" } else { "" },
                                if edit {
                                    div { class: "flex items-center justify-between gap-2 mb-2 px-2 py-2 rounded-lg bg-white/5 border border-white/10",
                                        div { class: "flex items-center gap-2 text-white/80 text-xs font-bold uppercase tracking-wider",
                                            i { class: "fa-solid fa-grip-vertical text-white/30" }
                                            span { "{section_label(&key)}" }
                                        }
                                        div { class: "flex items-center gap-1",
                                            if key == "listen_now" {
                                                button {
                                                    class: "px-3 h-7 rounded-md bg-white/5 hover:bg-white/15 text-white/70 hover:text-white text-xs font-semibold transition-colors",
                                                    title: i18n::t("listen_now_layout"),
                                                    onclick: move |_| {
                                                        let mut conf = config.write();
                                                        conf.listen_now_style = match conf.listen_now_style {
                                                            ListenNowStyle::List => ListenNowStyle::Cards,
                                                            ListenNowStyle::Cards => ListenNowStyle::List,
                                                        };
                                                    },
                                                    i { class: if listen_now_style == ListenNowStyle::Cards { "fa-solid fa-grip-horizontal mr-1" } else { "fa-solid fa-list mr-1" } }
                                                    if listen_now_style == ListenNowStyle::Cards { {i18n::t("layout_cards")} } else { {i18n::t("layout_list")} }
                                                }
                                            }
                                            button {
                                                class: "w-7 h-7 rounded-md bg-white/5 hover:bg-white/15 text-white/70 hover:text-white transition-colors",
                                                title: i18n::t("move_up"),
                                                disabled: idx == 0,
                                                onclick: move |_| {
                                                    let mut conf = config.write();
                                                    if let Some(i) = conf.home_sections.iter().position(|s| s.key == key_up)
                                                        && i > 0 { conf.home_sections.swap(i, i - 1); }
                                                },
                                                i { class: "fa-solid fa-chevron-up text-xs" }
                                            }
                                            button {
                                                class: "w-7 h-7 rounded-md bg-white/5 hover:bg-white/15 text-white/70 hover:text-white transition-colors",
                                                title: i18n::t("move_down"),
                                                disabled: idx + 1 >= total,
                                                onclick: move |_| {
                                                    let mut conf = config.write();
                                                    if let Some(i) = conf.home_sections.iter().position(|s| s.key == key_down)
                                                        && i + 1 < conf.home_sections.len() { conf.home_sections.swap(i, i + 1); }
                                                },
                                                i { class: "fa-solid fa-chevron-down text-xs" }
                                            }
                                            button {
                                                class: if enabled {
                                                    "px-3 h-7 rounded-md bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-300 text-xs font-semibold transition-colors"
                                                } else {
                                                    "px-3 h-7 rounded-md bg-white/5 hover:bg-white/15 text-white/60 text-xs font-semibold transition-colors"
                                                },
                                                onclick: move |_| {
                                                    let mut conf = config.write();
                                                    if let Some(s) = conf.home_sections.iter_mut().find(|s| s.key == key_toggle) {
                                                        s.enabled = !s.enabled;
                                                    }
                                                },
                                                i { class: if enabled { "fa-solid fa-eye mr-1" } else { "fa-solid fa-eye-slash mr-1" } }
                                                if enabled { {i18n::t("hide_section")} } else { {i18n::t("show_section")} }
                                            }
                                        }
                                    }
                                }
                                // YT Music's personalised home feed belongs to the "For you"
                                // slot. It used to be pinned above every section, so it
                                // ignored the section order (Playlists could never be on top)
                                // and no section toggle could hide it.
                                if key_for_render == "for_you" && active_service_is_ytmusic && for_you.read().iter().any(|s| !server::ytmusic::discover::is_library_home_shelf(s)) {
                                    div { class: "mb-10 space-y-4",
                                        for shelf in for_you.read().iter().filter(|s| !server::ytmusic::discover::is_library_home_shelf(s)) {
                                            ShelfRow {
                                                shelf: shelf.clone(),
                                                scroll_id: format!("home-foryou-{}", shelf.title),
                                                on_select_album,
                                                on_select_playlist: on_select_discover_playlist,
                                                on_open_artist: on_open_artist_pair,
                                                on_search_artist,
                                            }
                                        }
                                    }
                                }
                                {render_server_section(
                                    &key_for_render,
                                    library,
                                    favorites_store,
                                    config,
                                    edit,
                                    is_modern,
                                    listen_now_style,
                                    jellyfin_shuffled(),
                                    jellyfin_hero_cover(),
                                    continue_listening(),
                                    hero_entry(),
                                    for_you_rows(),
                                    jellyfin_artists(),
                                    new_releases(),
                                    on_select_release,
                                    on_play_release,
                                    made_for_you(),
                                    mix_cards(),
                                    recently_added(),
                                    recent_playlists(),
                                    on_select_album,
                                    on_play_album,
                                    on_play_track,
                                    on_play_tracks,
                                    on_select_playlist,
                                    on_search_artist,
                                    on_play_mix,
                                    on_open_mix,
                                    on_refresh_mixes,
                                    scroll_container,
                                )}
                            }
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_server_section(
    key: &str,
    library: Signal<Library>,
    favorites_store: Signal<FavoritesStore>,
    config: Signal<AppConfig>,
    edit: bool,
    is_modern: bool,
    listen_now_style: ListenNowStyle,
    jellyfin_shuffled: Vec<AlbumCard>,
    hero_cover: Option<String>,
    continue_listening: Vec<(Track, Option<Album>, Option<String>)>,
    hero_entry: Option<(Track, Option<Album>, Option<String>)>,
    for_you_rows: Vec<ForYouRow>,
    artists: Vec<(String, Option<String>)>,
    new_releases: Vec<AlbumCard>,
    on_select_release: EventHandler<String>,
    on_play_release: EventHandler<String>,
    made_for_you: (String, Vec<AlbumCard>),
    // Generated mixes, as cards. When there are any they take over the
    // "Made for you" slot from the genre shelf — see the arm below.
    mixes: Vec<AlbumCard>,
    recently_added: Vec<AlbumCard>,
    recent_playlists: Vec<(String, String, usize, Option<String>)>,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    on_play_track: EventHandler<Track>,
    on_play_tracks: EventHandler<(Vec<Track>, usize)>,
    on_select_playlist: EventHandler<String>,
    on_search_artist: EventHandler<String>,
    on_play_mix: EventHandler<String>,
    on_open_mix: EventHandler<String>,
    on_refresh_mixes: EventHandler<()>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    match key {
        "for_you" => for_you_view::render_for_you(
            for_you_rows,
            is_modern,
            on_select_album,
            on_play_album,
            on_play_tracks,
            scroll_container,
        ),
        "hero" => rsx! {
            ServerHeroBanner {
                library,
                favorites_store,
                config,
                edit,
                is_modern,
                hero_entry,
                hero_cover,
                on_play_album,
                on_play_track,
            }
        },
        "continue_listening" => render_continue_listening(
            is_modern,
            continue_listening,
            on_play_track,
            scroll_container,
        ),
        "listen_now" => render_listen_now(
            is_modern,
            listen_now_style,
            jellyfin_shuffled,
            on_select_album,
            on_play_album,
        ),
        "top_artists" => render_top_artists(is_modern, artists, on_search_artist, scroll_container),
        "new_releases" => render_albums_row(
            "jelly-albums-scroll",
            i18n::t("new_releases"),
            i18n::t("albums"),
            is_modern,
            new_releases,
            on_select_release,
            on_play_release,
            scroll_container,
        ),
        "made_for_you" => {
            // Mixes take this slot when there are any. The genre shelf they
            // replace could only ever offer more of one label, and it read
            // `jellyfin_albums`, so for a YouTube Music account it was empty.
            // Reusing the existing key rather than adding one keeps the shelf
            // order the listener already arranged, and needs no new string in
            // twenty-one locale files.
            if !mixes.is_empty() {
                return render_albums_row_with(
                    "jelly-mixes-scroll",
                    i18n::t("made_for_you"),
                    i18n::t("music"),
                    is_modern,
                    mixes,
                    // Tile opens the tracklist, the hover button plays — the
                    // same split every album tile on this screen already uses.
                    on_open_mix,
                    on_play_mix,
                    scroll_container,
                    Some(crate::server::mixes_shelf::refresh_button(on_refresh_mixes)),
                );
            }
            if let Some(el) = crate::server::mixes_shelf::placeholder(
                *MIX_STATE.read(),
                is_modern,
                on_refresh_mixes,
            ) {
                return el;
            }
            let (genre, albums) = made_for_you;
            let eyebrow = if genre.is_empty() {
                i18n::t("music")
            } else {
                genre
            };
            render_albums_row(
                "jelly-made-for-you-scroll",
                i18n::t("made_for_you"),
                eyebrow,
                is_modern,
                albums,
                on_select_album,
                on_play_album,
                scroll_container,
            )
        }
        "recently_added" => render_albums_row(
            "jelly-recently-added-scroll",
            i18n::t("recently_added"),
            i18n::t("library"),
            is_modern,
            recently_added,
            on_select_album,
            on_play_album,
            scroll_container,
        ),
        "playlists" => render_playlists(
            library,
            config,
            is_modern,
            recent_playlists,
            on_select_playlist,
            scroll_container,
        ),
        _ => rsx! {},
    }
}

#[component]
fn ServerHeroBanner(
    library: Signal<Library>,
    favorites_store: Signal<FavoritesStore>,
    mut config: Signal<AppConfig>,
    edit: bool,
    is_modern: bool,
    hero_entry: Option<(Track, Option<Album>, Option<String>)>,
    hero_cover: Option<String>,
    on_play_album: EventHandler<String>,
    /// Fallback for a hero whose album is unknown — see the button handler.
    on_play_track: EventHandler<Track>,
) -> Element {
    let mut is_resizing = use_signal(|| false);
    let mut start_y = use_signal(|| 0.0_f64);
    let mut start_h = use_signal(|| 0_u32);

    use_effect(move || {
        if *is_resizing.read() {
            let sy = *start_y.peek();
            let sh = *start_h.peek();
            spawn(async move {
                let mut eval = dioxus::document::eval(
                    r#"
                    const handleMouseMove = (e) => { dioxus.send(e.clientY); };
                    const handleMouseUp = () => {
                        dioxus.send("stop");
                        window.removeEventListener('mousemove', handleMouseMove);
                        window.removeEventListener('mouseup', handleMouseUp);
                    };
                    window.addEventListener('mousemove', handleMouseMove);
                    window.addEventListener('mouseup', handleMouseUp);
                    "#,
                );

                while let Ok(val) = eval.recv::<serde_json::Value>().await {
                    if let Some(y) = val.as_f64() {
                        let delta = y - sy;
                        let new_h = ((sh as f64) + delta).clamp(140.0, 800.0) as u32;
                        config.write().hero_height = new_h;
                    } else if val.as_str() == Some("stop") {
                        is_resizing.set(false);
                        break;
                    }
                }
            });
        }
    });

    let hero_height = config.read().hero_height;
    let section_class = if is_modern {
        "relative rounded-xl overflow-hidden mb-10"
    } else {
        "relative rounded-3xl overflow-hidden mb-12"
    };
    let section_style = format!("height: {hero_height}px;");

    let show_empty_state = hero_entry.is_none();
    let hero_title = hero_entry
        .as_ref()
        .map(|(track, _, _)| track.title.clone())
        .unwrap_or_default();
    let hero_artist = hero_entry
        .as_ref()
        .map(|(track, album_opt, _)| {
            if !is_unknown_artist(&track.artist) {
                return track.artist.clone();
            }
            album_opt
                .as_ref()
                .map(|a| a.artist.clone())
                .unwrap_or_default()
        })
        .unwrap_or_default();

    rsx! {
        section { class: "{section_class}", style: "{section_style}",
            if !show_empty_state {
                if let Some((_, _album_opt, entry_cover)) = hero_entry.as_ref() {
                    div { class: "absolute inset-0",
                        if let Some(url) = hero_cover.or(entry_cover.clone()) {
                            img { src: "{url}", class: "w-full h-full object-cover", decoding: "async" }
                        }
                        div { class: "absolute inset-0 bg-gradient-to-r from-black/90 via-black/40 to-transparent" }
                    }
                }
                div { class: "relative h-full flex flex-col justify-center p-8 md:p-12",
                    span { class: "text-indigo-400 font-bold tracking-widest uppercase text-[10px] mb-3 flex items-center gap-2",
                        i { class: "fa-solid fa-star text-[8px]" }
                        if hero_entry.as_ref().is_some_and(|(_, a, _)| a.is_some()) {
                            "{i18n::t(\"featured_album\")}"
                        } else {
                            // No album backs this entry — it came from
                            // recently-played. Calling it a featured ALBUM was
                            // the visible half of the same bug as the dead
                            // button below.
                            "{i18n::t(\"continue_listening\")}"
                        }
                    }
                    h1 { class: "text-3xl md:text-5xl font-black text-white mb-4 leading-tight max-w-xl break-words", "{hero_title}" }
                    if !hero_artist.is_empty() {
                        p { class: "text-base md:text-lg text-white/60 mb-8 font-medium line-clamp-1 max-w-md", "{i18n::t_with(\"by_artist_full\", &[(\"artist\", hero_artist.clone())])}" }
                    }
                    div { class: "flex items-center gap-4",
                        button {
                            class: "flex items-center gap-3 bg-white text-black px-8 py-3 rounded-full font-bold hover:bg-white/90 hover:scale-105 active:scale-95 transition-all w-fit",
                            onclick: {
                                // A hero without an album must still play.
                                //
                                // The album is looked up by `track.album_id` in
                                // `jellyfin_albums`, and YouTube Music tracks
                                // frequently have no entry there. This handler
                                // used to call `on_play_album` only when that
                                // lookup succeeded and do NOTHING otherwise — no
                                // error, no feedback, a button that silently
                                // ignores the click. The track itself was in
                                // hand the whole time.
                                let album_id = hero_entry
                                    .as_ref()
                                    .and_then(|(_, a, _)| a.as_ref().map(|a| a.id.clone()));
                                let track = hero_entry.as_ref().map(|(t, _, _)| t.clone());
                                move |_| match (album_id.clone(), track.clone()) {
                                    (Some(id), _) => on_play_album.call(id),
                                    (None, Some(t)) => on_play_track.call(t),
                                    (None, None) => {}
                                }
                            },
                            i { class: "fa-solid fa-play text-[10px]" }
                            span { class: "text-sm", "{i18n::t(\"start_listening\")}" }
                        }
                        {
                            let album_id_hero = hero_entry.as_ref().and_then(|(_, a, _)| a.as_ref().map(|a| a.id.clone()));
                            let jelly_hero_fav = {
                                let lib = library.read();
                                let store = favorites_store.read();
                                let tracks: Vec<_> = lib.jellyfin_tracks.iter()
                                    .filter(|t| album_id_hero.as_deref() == Some(t.album_id.as_str()))
                                    .collect();
                                !tracks.is_empty() && tracks.iter().all(|t| {
                                    let path_str = t.path.to_string_lossy();
                                    let parts: Vec<&str> = path_str.split(':').collect();
                                    parts.len() >= 2 && store.is_jellyfin_favorite(parts[1])
                                })
                            };
                            let hero_heart_class = if jelly_hero_fav {
                                "w-11 h-11 rounded-full bg-white/10 border border-white/20 flex items-center justify-center text-red-400 hover:bg-white/20 transition-all"
                            } else {
                                "w-11 h-11 rounded-full bg-white/10 border border-white/20 flex items-center justify-center text-white hover:bg-white/20 transition-all"
                            };
                            let hero_heart_icon = if jelly_hero_fav { "fa-solid fa-heart" } else { "fa-regular fa-heart" };
                            let mut favorites_store = favorites_store;
                            rsx! {
                                button {
                                    class: "{hero_heart_class}",
                                    onclick: move |_| {
                                        let tracks: Vec<_> = {
                                            let lib = library.read();
                                            lib.jellyfin_tracks.iter()
                                                .filter(|t| album_id_hero.as_deref() == Some(t.album_id.as_str()))
                                                .cloned()
                                                .collect()
                                        };
                                        let new_fav = !jelly_hero_fav;
                                        for track in &tracks {
                                            let path_str = track.path.to_string_lossy().to_string();
                                            let parts: Vec<&str> = path_str.split(':').collect();
                                            if parts.len() >= 2 {
                                                favorites_store.write().set_jellyfin(parts[1].to_string(), new_fav);
                                            }
                                        }
                                        let track_ids: Vec<String> = tracks.iter().filter_map(|t| {
                                            let path_str = t.path.to_string_lossy().to_string();
                                            let parts: Vec<&str> = path_str.split(':').collect();
                                            if parts.len() >= 2 { Some(parts[1].to_string()) } else { None }
                                        }).collect();
                                        spawn(async move {
                                            let server_config = {
                                                let conf = config.peek();
                                                if let Some(server) = &conf.server {
                                                    if let (Some(token), Some(user_id)) = (&server.access_token, &server.user_id) {
                                                        Some((
                                                            server.service,
                                                            server.url.clone(),
                                                            token.clone(),
                                                            user_id.clone(),
                                                            conf.device_id.clone(),
                                                        ))
                                                    } else { None }
                                                } else { None }
                                            };
                                            if let Some((service, url, token, user_id, device_id)) = server_config {
                                                for id in &track_ids {
                                                    let result = match service {
                                                        MusicService::Jellyfin => {
                                                            let remote = JellyfinClient::new(
                                                                &url,
                                                                Some(&token),
                                                                &device_id,
                                                                Some(&user_id),
                                                            );
                                                            if new_fav {
                                                                remote.mark_favorite(id).await
                                                            } else {
                                                                remote.unmark_favorite(id).await
                                                            }
                                                        }
                                                        MusicService::Subsonic | MusicService::Custom => {
                                                            let remote = SubsonicClient::new(&url, &user_id, &token);
                                                            if new_fav {
                                                                remote.star(id).await
                                                            } else {
                                                                remote.unstar(id).await
                                                            }
                                                        }
                                                        MusicService::YtMusic => Ok(()),
                                                    };
                                                    if let Err(e) = result {
                                                        eprintln!("Failed to sync favorite: {e}");
                                                    }
                                                }
                                            }
                                        });
                                    },
                                    i { class: "{hero_heart_icon}" }
                                }
                            }
                        }
                    }
                }
            }

            if edit {
                div {
                    class: "absolute bottom-0 left-0 right-0 h-3 cursor-ns-resize flex items-center justify-center bg-black/40 hover:bg-indigo-500/40 transition-colors z-10",
                    title: "Drag to resize",
                    onmousedown: move |evt| {
                        evt.stop_propagation();
                        start_y.set(evt.client_coordinates().y);
                        start_h.set(config.peek().hero_height);
                        is_resizing.set(true);
                    },
                    div { class: "w-10 h-1 rounded-full bg-white/60" }
                }
            }
        }
    }
}

fn render_continue_listening(
    is_modern: bool,
    tracks: Vec<(Track, Option<Album>, Option<String>)>,
    on_play_track: EventHandler<Track>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    if tracks.is_empty() {
        return rsx! { div {} };
    }
    rsx! {
        section { class: if is_modern { "mb-10" } else { "mb-12" },
            div { class: "flex items-center justify-between mb-6",
                div {
                    if is_modern {
                        p { class: "text-[10px] font-bold tracking-widest uppercase mb-0.5", style: "color: rgba(255,255,255,0.35);", "{i18n::t(\"library\")}" }
                    }
                    h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-2xl font-bold text-white tracking-tight" }, "{i18n::t(\"continue_listening\")}" }
                }
                div { class: "flex gap-2",
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                        onclick: move |_| scroll_container("jelly-continue-scroll", -1),
                        i { class: "fa-solid fa-chevron-left text-sm" }
                    }
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                        onclick: move |_| scroll_container("jelly-continue-scroll", 1),
                        i { class: "fa-solid fa-chevron-right text-sm" }
                    }
                }
            }
            div {
                id: "jelly-continue-scroll",
                class: "flex overflow-x-auto gap-5 pb-6 pt-2 scrollbar-hide scroll-smooth -mx-2 px-2",
                for (track, album_opt, cover_url) in tracks {
                    {
                        let title = track.title.clone();
                        let artist = track.artist.clone();
                        let album_title = album_opt
                            .as_ref()
                            .map(|a| a.title.clone())
                            .unwrap_or_else(|| track.album.clone());
                        let key = track.path.to_string_lossy().to_string();
                        // Play the track directly — these are individual songs,
                        // and YT singles often have no album, which used to make
                        // the tile do nothing (it required an album id).
                        let track_click = track.clone();
                        let track_play = track;
                        let subtitle_tooltip = format!("{} — {}", artist, album_title);
                        rsx! {
                            div {
                                key: "{key}",
                                class: "flex-none w-44 group cursor-pointer",
                                onclick: move |_| on_play_track.call(track_click.clone()),
                                div { class: "aspect-square rounded-xl bg-stone-800 mb-3 overflow-hidden relative",
                                    if let Some(url) = cover_url {
                                        img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500", decoding: "async", loading: "lazy" }
                                    } else {
                                        div { class: "w-full h-full flex items-center justify-center",
                                            i { class: "fa-solid fa-music text-3xl text-white/20" }
                                        }
                                    }
                                    div {
                                        class: "absolute right-2 bottom-2 w-10 h-10 rounded-full flex items-center justify-center opacity-0 group-hover:opacity-100 transition-all translate-y-2 group-hover:translate-y-0",
                                        style: "background: var(--color-indigo-500);",
                                        onclick: move |evt| {
                                            evt.stop_propagation();
                                            on_play_track.call(track_play.clone());
                                        },
                                        i { class: "fa-solid fa-play text-white text-xs ml-0.5" }
                                    }
                                }
                                h3 { class: "text-white font-semibold truncate text-sm", title: "{title}", "{title}" }
                                p { class: "text-xs truncate mt-0.5 text-white/50", title: "{subtitle_tooltip}", "{artist} — {album_title}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_listen_now(
    is_modern: bool,
    listen_now_style: ListenNowStyle,
    jellyfin_shuffled: Vec<AlbumCard>,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
) -> Element {
    if jellyfin_shuffled.is_empty() {
        return rsx! { div {} };
    }
    let use_cards = listen_now_style == ListenNowStyle::Cards;
    rsx! {
        section { class: if is_modern { "mb-10" } else { "mb-12" },
            div { class: "flex items-end justify-between mb-6",
                div {
                    if is_modern {
                        p { class: "text-[10px] font-bold tracking-widest uppercase mb-0.5", style: "color: rgba(255,255,255,0.35);", "{i18n::t(\"music\")}" }
                    }
                    h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-3xl font-extrabold text-white tracking-tight leading-none" }, "{i18n::t(\"listen_now\")}" }
                }
            }
            if use_cards {
                div { class: "flex overflow-x-auto gap-4 pb-4 scrollbar-hide scroll-smooth -mx-2 px-2",
                    for (album_id, title, artist, cover_url) in jellyfin_shuffled.iter().skip(1).take(10).cloned() {
                        div {
                            class: "flex-none w-40 group cursor-pointer",
                            onclick: {
                                let id = album_id.clone();
                                move |_| on_select_album.call(id.clone())
                            },
                            div { class: "aspect-square rounded-lg bg-stone-800 mb-2 overflow-hidden relative",
                                if let Some(url) = cover_url {
                                    img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500", decoding: "async", loading: "lazy" }
                                } else {
                                    div { class: "w-full h-full flex items-center justify-center",
                                        i { class: "fa-solid fa-compact-disc text-2xl text-white/20" }
                                    }
                                }
                                div {
                                    class: "absolute right-2 bottom-2 w-9 h-9 rounded-full flex items-center justify-center opacity-0 group-hover:opacity-100 transition-all translate-y-2 group-hover:translate-y-0",
                                    style: "background: var(--color-indigo-500);",
                                    onclick: {
                                        let id = album_id;
                                        move |evt| { evt.stop_propagation(); on_play_album.call(id.clone()); }
                                    },
                                    i { class: "fa-solid fa-play text-white text-xs ml-0.5" }
                                }
                            }
                            h3 { class: "text-white font-semibold truncate text-sm", title: "{title}", "{title}" }
                            p { class: "text-xs truncate mt-0.5", style: "color: rgba(255,255,255,0.45);", title: "{artist}", "{artist}" }
                        }
                    }
                }
            } else {
                div { class: "grid grid-cols-[repeat(auto-fill,minmax(350px,1fr))] gap-4",
                    for (album_id, title, artist, cover_url) in jellyfin_shuffled.iter().skip(1).take(8).cloned() {
                        div {
                            class: "flex items-center bg-white/5 hover:bg-white/10 border border-white/5 rounded-2xl cursor-pointer transition-all duration-300 group overflow-hidden pr-4",
                            onclick: {
                                let id = album_id.clone();
                                move |_| on_select_album.call(id.clone())
                            },
                            div { class: "w-16 h-16 md:w-20 md:h-20 flex-shrink-0 bg-stone-800/50 relative overflow-hidden",
                                if let Some(url) = cover_url {
                                    img { src: "{url}", class: "w-full h-full object-cover", decoding: "async", loading: "lazy" }
                                } else {
                                    div { class: "w-full h-full flex items-center justify-center",
                                        i { class: "fa-solid fa-compact-disc text-xl text-white/20" }
                                    }
                                }
                                div { class: "absolute inset-0 bg-black/0 group-hover:bg-black/20 transition-colors duration-300" }
                            }
                            div { class: "p-4 flex-1 min-w-0 flex flex-col justify-center",
                                h3 { class: "text-white font-bold truncate text-sm md:text-base", title: "{title}", "{title}" }
                                p { class: "text-xs text-white/50 truncate font-semibold mt-1", title: "{artist}", "{artist}" }
                            }
                            div { class: "opacity-0 group-hover:opacity-100 transition-all duration-300 translate-x-2 group-hover:translate-x-0",
                                div {
                                    class: "w-8 h-8 rounded-full bg-white/10 flex items-center justify-center hover:bg-white/20 transition-colors",
                                    onclick: {
                                        let id = album_id;
                                        move |evt| {
                                            evt.stop_propagation();
                                            on_play_album.call(id.clone());
                                        }
                                    },
                                    i { class: "fa-solid fa-play text-white/80 text-xs" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_top_artists(
    is_modern: bool,
    artists: Vec<(String, Option<String>)>,
    on_search_artist: EventHandler<String>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    if artists.is_empty() {
        return rsx! { div {} };
    }
    rsx! {
        section { class: if is_modern { "mt-10" } else { "mt-12" },
            div { class: "flex items-center justify-between mb-6",
                div {
                    if is_modern {
                        p { class: "text-[10px] font-bold tracking-widest uppercase mb-0.5", style: "color: rgba(255,255,255,0.35);", "{i18n::t(\"artists\")}" }
                    }
                    h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-2xl font-bold text-white tracking-tight" }, "{i18n::t(\"top_artists\")}" }
                }
                div { class: "flex gap-2",
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all hover:scale-105",
                        onclick: move |_| scroll_container("jelly-artists-scroll", -1),
                        i { class: "fa-solid fa-chevron-left text-sm" }
                    }
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all hover:scale-105",
                        onclick: move |_| scroll_container("jelly-artists-scroll", 1),
                        i { class: "fa-solid fa-chevron-right text-sm" }
                    }
                }
            }
            div {
                id: "jelly-artists-scroll",
                class: "flex overflow-x-auto gap-6 pb-6 pt-2 overflow-y-visible scrollbar-hide scroll-smooth -mx-2 px-2",
                for (artist, cover_url) in artists {
                    div {
                        class: "flex-none w-32 md:w-40 group cursor-pointer",
                        onclick: {
                            let artist = artist.clone();
                            move |_| on_search_artist.call(artist.clone())
                        },
                        div { class: "w-32 h-32 md:w-40 md:h-40 rounded-full bg-stone-800/80 mb-4 overflow-hidden transition-all duration-500 relative mx-auto",
                            if let Some(url) = cover_url {
                                img { src: "{url}", class: "w-full h-full object-cover", decoding: "async", loading: "lazy" }
                            } else {
                                div { class: "w-full h-full flex items-center justify-center",
                                    i { class: "fa-solid fa-microphone text-4xl text-white/20" }
                                }
                            }
                            div { class: "absolute inset-0 bg-black/0 group-hover:bg-black/20 transition-colors duration-300 rounded-full" }
                        }
                        h3 { class: "text-white font-bold truncate text-center px-2 text-sm md:text-base group-hover:text-indigo-400 transition-colors", title: "{artist}", "{artist}" }
                    }
                }
            }
        }
    }
}

fn render_albums_row(
    scroll_id: &'static str,
    title: String,
    eyebrow: String,
    is_modern: bool,
    albums: Vec<AlbumCard>,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    render_albums_row_with(
        scroll_id,
        title,
        eyebrow,
        is_modern,
        albums,
        on_select_album,
        on_play_album,
        scroll_container,
        None,
    )
}

/// [`render_albums_row`] with an optional extra control in the header.
#[allow(clippy::too_many_arguments)]
fn render_albums_row_with(
    scroll_id: &'static str,
    title: String,
    eyebrow: String,
    is_modern: bool,
    albums: Vec<AlbumCard>,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
    extra: Option<Element>,
) -> Element {
    if albums.is_empty() {
        return rsx! { div {} };
    }
    rsx! {
        section { class: if is_modern { "mt-10" } else { "mt-12" },
            div { class: "flex items-center justify-between mb-6",
                div {
                    if is_modern {
                        p { class: "text-[10px] font-bold tracking-widest uppercase mb-0.5", style: "color: rgba(255,255,255,0.35);", "{eyebrow}" }
                    }
                    h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-2xl font-bold text-white tracking-tight" }, "{title}" }
                }
                div { class: "flex gap-2",
                    if let Some(extra) = extra {
                        {extra}
                    }
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all hover:scale-105",
                        onclick: move |_| scroll_container(scroll_id, -1),
                        i { class: "fa-solid fa-chevron-left text-sm" }
                    }
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all hover:scale-105",
                        onclick: move |_| scroll_container(scroll_id, 1),
                        i { class: "fa-solid fa-chevron-right text-sm" }
                    }
                }
            }
            div {
                id: "{scroll_id}",
                class: "flex overflow-x-auto gap-5 pb-6 pt-2 overflow-y-visible scrollbar-hide scroll-smooth -mx-2 px-2",
                for (album_id, title, artist, cover_url) in albums {
                    div {
                        class: "flex-none w-36 md:w-48 group cursor-pointer",
                        onclick: {
                            let id = album_id.clone();
                            move |_| on_select_album.call(id.clone())
                        },
                        div { class: "aspect-square rounded-2xl bg-stone-800/80 mb-4 overflow-hidden transition-all duration-300 relative",
                            if let Some(url) = cover_url {
                                img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500", decoding: "async", loading: "lazy" }
                            } else {
                                div { class: "w-full h-full flex items-center justify-center border border-white/5 rounded-2xl",
                                    i { class: "fa-solid fa-compact-disc text-4xl text-white/20" }
                                }
                            }
                            div { class: "absolute inset-0 bg-black/0 group-hover:bg-black/20 transition-colors duration-300" }
                            div {
                                class: "absolute right-3 bottom-3 w-10 h-10 bg-white text-black rounded-full flex items-center justify-center translate-y-4 opacity-0 group-hover:translate-y-0 group-hover:opacity-100 transition-all duration-300",
                                // Tailwind's hover: variants never fire on a touch
                                // screen, so on Android the button would stay
                                // invisible and unreachable.
                                style: if cfg!(target_os = "android") { "opacity: 1; translate: 0 0;" } else { "" },
                                onclick: {
                                    let id = album_id;
                                    move |evt| {
                                        evt.stop_propagation();
                                        on_play_album.call(id.clone());
                                    }
                                },
                                i { class: "fa-solid fa-play ml-0.5 text-sm" }
                            }
                        }
                        h3 { class: "text-white font-bold truncate text-sm md:text-base px-1", title: "{title}", "{title}" }
                        p { class: "text-xs md:text-sm text-white/50 truncate px-1 font-semibold mt-1", title: "{artist}", "{artist}" }
                    }
                }
            }
        }
    }
}

fn render_playlists(
    library: Signal<Library>,
    config: Signal<AppConfig>,
    is_modern: bool,
    recent_playlists: Vec<(String, String, usize, Option<String>)>,
    on_select_playlist: EventHandler<String>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    if recent_playlists.is_empty() {
        return rsx! { div {} };
    }
    rsx! {
        section { class: if is_modern { "mt-10" } else { "mt-16" },
            div { class: "flex items-center justify-between mb-6",
                div {
                    if is_modern {
                        p { class: "text-[10px] font-bold tracking-widest uppercase mb-0.5", style: "color: rgba(255,255,255,0.35);", "{i18n::t(\"library\")}" }
                    }
                    h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-2xl font-bold text-white tracking-tight" }, "{i18n::t(\"playlists\")}" }
                }
                div { class: "flex gap-2",
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                        onclick: move |_| scroll_container("jelly-playlists-scroll", -1),
                        i { class: "fa-solid fa-chevron-left text-sm" }
                    }
                    button {
                        class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                        onclick: move |_| scroll_container("jelly-playlists-scroll", 1),
                        i { class: "fa-solid fa-chevron-right text-sm" }
                    }
                }
            }
            div {
                id: "jelly-playlists-scroll",
                class: "flex overflow-x-auto gap-6 pb-6 pt-2 scrollbar-hide scroll-smooth -mx-2 px-2",
                for (id, name, track_count, first_track_id) in recent_playlists {
                    {
                        let cover_url = if let Some(tid) = first_track_id {
                            let lib = library.peek();
                            lib.jellyfin_tracks
                                .iter()
                                .find(|t| {
                                    let s = t.path.to_string_lossy();
                                    s.split(':').nth(1).map(|id| id == tid).unwrap_or(false)
                                })
                                .and_then(|t| {
                                    let conf = config.peek();
                                    if let Some(server) = &conf.server {
                                        let path_str = t.path.to_string_lossy();
                                        utils::jellyfin_image::track_cover_url_with_album_fallback(
                                            &path_str,
                                            &t.album_id,
                                            &server.url,
                                            server.access_token.as_deref(),
                                            384,
                                            80,
                                        )
                                    } else {
                                        None
                                    }
                                })
                        } else {
                            None
                        };
                        let track_text = i18n::t_with("music_playlist_count", &[("count", track_count.to_string())]);
                        rsx! {
                            div {
                                key: "{id}",
                                class: "flex-none w-40 md:w-48 group cursor-pointer",
                                onclick: {
                                    move |_| on_select_playlist.call(id.clone())
                                },
                                div { class: "aspect-square rounded-2xl bg-white/5 mb-4 overflow-hidden transition-all duration-500 relative",
                                    if let Some(url) = cover_url {
                                        img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-110 transition-transform duration-700", decoding: "async", loading: "lazy" }
                                    } else {
                                        div { class: "w-full h-full flex items-center justify-center bg-gradient-to-br from-indigo-600/20 to-purple-600/20 group-hover:scale-110 transition-transform duration-700",
                                            i { class: "fa-solid fa-music text-5xl opacity-40 text-white" }
                                        }
                                    }
                                    div { class: "absolute inset-0 bg-black/0 group-hover:bg-black/20 transition-colors duration-300" }
                                }
                                div {
                                    h3 { class: "text-white font-bold truncate text-sm md:text-base px-1 group-hover:text-indigo-400 transition-colors", title: "{name}", "{name}" }
                                    p { class: "text-xs md:text-sm text-white/40 truncate px-1 font-semibold mt-1",
                                        title: "{track_text}",
                                        "{track_text}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub use JellyfinHome as ServerHome;
