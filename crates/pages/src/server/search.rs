use components::playlist_modal::PlaylistModal;
use components::search_genre_detail::SearchGenreDetail;
use components::search_genres::SearchGenres;
use components::search_results::SearchResults;
use config::{AppConfig, MusicService, UiStyle};
use dioxus::prelude::*;
use hooks::use_search_data::use_search_data;
use player::player;
use reader::Library;

use crate::server::discover::ShelfRow;

#[component]
pub fn JellyfinSearch(
    library: Signal<Library>,
    config: Signal<AppConfig>,
    playlist_store: Signal<reader::PlaylistStore>,
    search_query: Signal<String>,
    player: Signal<player::Player>,
    is_playing: Signal<bool>,
    current_playing: Signal<u64>,
    current_song_cover_url: Signal<String>,
    current_song_title: Signal<String>,
    current_song_artist: Signal<String>,
    current_song_duration: Signal<u64>,
    current_song_progress: Signal<u64>,
    queue: Signal<Vec<reader::models::Track>>,
    current_queue_index: Signal<usize>,
    on_select_album: EventHandler<String>,
    on_select_playlist: EventHandler<(String, String)>,
    on_open_artist: EventHandler<(String, String)>,
    on_search_artist: EventHandler<String>,
) -> Element {
    let data = use_search_data(library, search_query, config);
    let mut selected_genre = use_signal(|| None::<String>);
    // The search bar stays visible above an open genre; typing there leaves the genre.
    use_effect(move || {
        if !search_query.read().trim().is_empty() && selected_genre.peek().is_some() {
            selected_genre.set(None);
        }
    });

    let mut active_menu_track = use_signal(|| None::<std::path::PathBuf>);
    let mut active_menu_index = use_signal(|| None::<usize>);
    let mut show_playlist_modal = use_signal(|| false);
    let selected_track_for_playlist = use_signal(|| None::<std::path::PathBuf>);

    let genre_tracks = use_memo(move || {
        let genre = selected_genre.read();

        if let Some(g) = &*genre {
            let lib = library.read();

            let valid_album_ids: std::collections::HashSet<&String> = lib
                .jellyfin_albums
                .iter()
                .filter(|a| a.genre.to_lowercase().contains(&g.to_lowercase()))
                .map(|a| &a.id)
                .collect();

            let mut matching_tracks = Vec::new();
            for track in &lib.jellyfin_tracks {
                if valid_album_ids.contains(&track.album_id) {
                    let cover = if let Some(server) = &config.read().server {
                        let path_str = track.path.to_string_lossy();
                        utils::map_cover_url(
                            utils::jellyfin_image::track_cover_url_with_album_fallback(
                                &path_str,
                                &track.album_id,
                                &server.url,
                                server.access_token.as_deref(),
                                80,
                                80,
                            ),
                        )
                    } else {
                        None
                    };
                    matching_tracks.push((track.clone(), cover));
                }
            }
            matching_tracks
        } else {
            Vec::new()
        }
    });

    let is_modern = config.read().ui_style == UiStyle::Modern;
    // Tracks render as soon as they're ready; the entity shelves load
    // independently and fill in when they arrive (no longer gating the tracks).
    let tracks_ready = data.tracks.cloned().flatten();
    let yt_sections = data.sections.cloned().unwrap_or_default();

    rsx! {
        div {
            class: if is_modern { "px-6 pt-4 absolute inset-0 flex flex-col" } else { "px-8 pt-4 pb-8 absolute inset-0 flex flex-col" },

            if *show_playlist_modal.read() {
                PlaylistModal {
                    playlist_store: playlist_store,
                    is_jellyfin: true,
                    on_close: move |_| show_playlist_modal.set(false),
                    on_add_to_playlist: move |playlist_id: String| {
                        if let Some(path) = selected_track_for_playlist.read().clone() {
                            let path_clone = path;
                            let pid = playlist_id;
                            spawn(async move {
                                let mut tally = components::playlist_add::PlaylistAddTally::for_server(&playlist_store.peek(), &pid);
                                let server = config.peek().server.clone();
                                let device_id = config.peek().device_id.clone();
                                if let Some(server) = &server {
                                    let Some(token) = server.access_token.as_ref() else { return; };
                                    let parts: Vec<&str> = path_clone
                                        .to_str()
                                        .unwrap_or_default()
                                        .split(':')
                                        .collect();
                                    if parts.len() >= 2 {
                                        let item_id = parts[1];
                                        match server.service {
                                            MusicService::Jellyfin => {
                                                let Some(user_id) = server.user_id.as_ref() else { return; };
                                                let remote = server::jellyfin::JellyfinClient::new(
                                                    &server.url,
                                                    Some(token),
                                                    &device_id,
                                                    Some(user_id),
                                                );
                                                tally.add(item_id, remote.add_to_playlist(&pid, item_id)).await;
                                            }
                                            MusicService::Subsonic | MusicService::Custom => {
                                                let Some(user_id) = server.user_id.as_ref() else { return; };
                                                let remote = server::subsonic::SubsonicClient::new(
                                                    &server.url,
                                                    user_id,
                                                    token,
                                                );
                                                tally.add(item_id, remote.add_to_playlist(&pid, item_id)).await;
                                            }
                                            MusicService::YtMusic => {
                                                let yt = server::ytmusic::YouTubeMusicClient::with_cookies(
                                                    token.clone(),
                                                );
                                                tally.add(item_id, yt.add_to_playlist(&pid, item_id)).await;
                                            }
                                        }
                                    }
                                }
                                tally.report();
                                tally.sync_store(playlist_store);
                            });
                        }
                        show_playlist_modal.set(false);
                        active_menu_track.set(None);
                        active_menu_index.set(None);
                    },
                    on_create_playlist: move |name: String| {
                        if let Some(path) = selected_track_for_playlist.read().clone() {
                            let path_clone = path;
                            let playlist_name = name;
                            spawn(async move {
                                let server = config.peek().server.clone();
                                let device_id = config.peek().device_id.clone();
                                if let Some(server) = &server {
                                    let Some(token) = server.access_token.as_ref() else { return; };
                                    let parts: Vec<&str> = path_clone
                                        .to_str()
                                        .unwrap_or_default()
                                        .split(':')
                                        .collect();
                                    if parts.len() >= 2 {
                                        let item_id = parts[1];
                                        match server.service {
                                            MusicService::Jellyfin => {
                                                let Some(user_id) = server.user_id.as_ref() else { return; };
                                                let remote = server::jellyfin::JellyfinClient::new(
                                                    &server.url,
                                                    Some(token),
                                                    &device_id,
                                                    Some(user_id),
                                                );
                                                let _ = remote
                                                    .create_playlist(&playlist_name, &[item_id])
                                                    .await;
                                            }
                                            MusicService::Subsonic | MusicService::Custom => {
                                                let Some(user_id) = server.user_id.as_ref() else { return; };
                                                let remote = server::subsonic::SubsonicClient::new(
                                                    &server.url,
                                                    user_id,
                                                    token,
                                                );
                                                let _ = remote.create_playlist(&playlist_name, &[item_id]).await;
                                            }
                                            MusicService::YtMusic => {
                                                let yt = server::ytmusic::YouTubeMusicClient::with_cookies(
                                                    token.clone(),
                                                );
                                                let _ = yt
                                                    .create_playlist(
                                                        &playlist_name,
                                                        "",
                                                        &[item_id],
                                                    )
                                                    .await;
                                            }
                                        }
                                    }
                                }
                            });
                        }
                        show_playlist_modal.set(false);
                        active_menu_track.set(None);
                        active_menu_index.set(None);
                    },
                }
            }

            if let Some(genre) = selected_genre.read().as_ref() {
                SearchGenreDetail {
                    genre: genre.clone(),
                    genre_tracks: genre_tracks.read().clone(),
                    genres: (data.genres)(),
                    on_back: move |_| selected_genre.set(None),
                    library,
                    playlist_store,
                    player,
                    is_playing,
                    current_song_cover_url,
                    current_song_title,
                    current_song_artist,
                    current_song_duration,
                    current_song_progress,
                    queue,
                    current_queue_index,
                    active_menu_index,
                    show_playlist_modal,
                    selected_track_for_playlist,
                }
            } else {
                // Visible feedback while a search is running (results below may
                // still be the previous ones for a moment).
                if !data.search_query.read().trim().is_empty()
                    && (!data.tracks.finished() || !data.sections.finished())
                {
                    div { class: "flex items-center gap-2 text-sm text-white/60 mt-4",
                        i { class: "fa-solid fa-circle-notch fa-spin" }
                        "{i18n::t(\"search_loading\")}"
                    }
                }

                if let Some((tracks, albums)) = tracks_ready {
                    // One scroll: songs at the top, then the playlist / album /
                    // artist shelves right below in the SAME scroll (passed as
                    // extra_below). Scrolling down reaches everything — no more
                    // cramped, separately-scrolling shelf box.
                    SearchResults {
                        search_query: data.search_query.read().clone(),
                        tracks: tracks.clone(),
                        albums: albums.clone(),
                        library,
                        playlist_store,
                        player,
                        is_playing,
                        current_song_cover_url,
                        current_song_title,
                        current_song_artist,
                        current_song_duration,
                        current_song_progress,
                        queue,
                        current_queue_index,
                        active_menu_track,
                        show_playlist_modal,
                        selected_track_for_playlist,
                        on_select_album,
                        extra_below: Some(rsx! {
                            // Nothing on this backend → offer what the other
                            // sources have for the same query, so a track the
                            // selected server simply doesn't carry is still one
                            // click away instead of a dead end.
                            if tracks.is_empty() && albums.is_empty() {
                                components::cross_source_search::CrossSourceFallback {
                                    query: data.search_query.read().clone(),
                                    library,
                                }
                            }
                            if !yt_sections.is_empty() {
                                div { class: "mt-10 space-y-4",
                                    for (title_key, items) in [
                                        ("albums", yt_sections.albums.clone()),
                                        ("playlists", yt_sections.playlists.clone()),
                                        ("artists", yt_sections.artists),
                                    ] {
                                        if !items.is_empty() {
                                            ShelfRow {
                                                shelf: server::ytmusic::discover::DiscoverShelf {
                                                    title: i18n::t(title_key),
                                                    strapline: None,
                                                    more_browse_id: None,
                                                    items,
                                                    is_song_list: false,
                                                },
                                                scroll_id: format!("search-shelf-{title_key}"),
                                                on_select_album: on_select_album,
                                                on_select_playlist: on_select_playlist,
                                                on_open_artist: on_open_artist,
                                                on_search_artist: on_search_artist,
                                            }
                                        }
                                    }
                                }
                            }
                        }),
                    }
                } else {
                    SearchGenres {
                        genres: (data.genres)(),
                        on_select_genre: move |genre| selected_genre.set(Some(genre)),
                    }
                }
            }
        }
    }
}

pub use JellyfinSearch as ServerSearch;
