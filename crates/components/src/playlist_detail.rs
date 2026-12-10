use config::MusicService;
use dioxus::prelude::*;
use reader::{Library, PlaylistStore};
use std::path::PathBuf;

#[component]
pub fn PlaylistDetail(
    playlist_id: String,
    mut playlist_store: Signal<PlaylistStore>,
    mut library: Signal<Library>,
    config: Signal<config::AppConfig>,
    on_close: EventHandler<()>,
    on_download_all: Option<EventHandler<()>>,
    on_delete_all: Option<EventHandler<()>>,
    on_download_track: Option<EventHandler<usize>>,
    #[props(default = false)] is_downloading_all: bool,
) -> Element {
    let store = playlist_store.read();
    let mut tracks = use_signal(Vec::<reader::models::Track>::new);
    let mut has_loaded_jellyfin_tracks = use_signal(|| false);

    // YT Music's InnerTube has no playlist-reorder mutation, so reorder
    // affordances need to be hidden / no-op on YT playlists. Doing the
    // optimistic local swap and then no-op'ing the server side leaves a
    // visual ghost that reverts on next sync — silent UX loss.
    let active_service_is_ytmusic = config
        .peek()
        .server
        .as_ref()
        .map(|s| s.service == MusicService::YtMusic)
        .unwrap_or(false);

    // Warm the first couple of streams the moment a YT playlist's tracks land,
    // so pressing Play (or clicking the top track) starts without the cold
    // ~5s resolve — the user spends a few seconds reading the list, which is
    // exactly the head start the resolve needs. Best-effort, cached, and skips
    // tracks already on disk (those play locally, no resolve). Reads `tracks`
    // reactively so it re-warms when the user opens a different playlist.
    use_effect(move || {
        if !active_service_is_ytmusic {
            return;
        }
        let conf = config.peek();
        let token = conf
            .server
            .as_ref()
            .and_then(|s| s.access_token.clone())
            .unwrap_or_default();
        let vids: Vec<String> = tracks
            .read()
            .iter()
            .filter_map(|t| {
                let p = t.path.to_string_lossy();
                if !p.starts_with("ytmusic:") {
                    return None;
                }
                let vid = p.split(':').nth(1).filter(|s| !s.is_empty())?;
                if conf.offline_tracks.contains_key(vid) {
                    return None;
                }
                Some(vid.to_string())
            })
            .take(2)
            .collect();
        if vids.is_empty() {
            return;
        }
        spawn(async move {
            let yt = server::ytmusic::YouTubeMusicClient::with_cookies(token);
            for vid in vids {
                yt.prewarm_stream(&vid).await;
            }
        });
    });

    let (playlist_name, is_jellyfin, playlist_custom_cover, playlist_image_tag) =
        if let Some(p) = store.playlists.iter().find(|p| p.id == playlist_id) {
            (
                p.name.clone(),
                false,
                p.cover_path.clone(),
                None::<String>,
            )
        } else if let Some(p) = store
            .jellyfin_playlists
            .iter()
            .find(|p| p.id == playlist_id)
        {
            (
                p.name.clone(),
                true,
                p.cover_path.clone(),
                p.image_tag.clone(),
            )
        } else {
            return rsx! { div { "{i18n::t(\"playlist_not_found\")}" } };
        };

    let lib = library.read();

    if !is_jellyfin {
        let pid_local = playlist_id.clone();
        // Reactive on the store and library: removing, reordering or adding a
        // song (here or from another page) shows up without reopening.
        use_effect(move || {
            // Older builds parked SoundCloud songs for LOCAL playlists in the
            // server overlay, where this view never looked. Fold them into the
            // playlist itself once, so they show, reorder and copy like every
            // other entry.
            let has_stray_overlay = playlist_store
                .peek()
                .external_tracks
                .get(&pid_local)
                .is_some_and(|v| !v.is_empty());
            if has_stray_overlay {
                playlist_store
                    .write()
                    .absorb_overlay_into_local(&pid_local);
            }
            let list = {
                let store = playlist_store.read();
                let lib = library.read();
                store
                    .playlists
                    .iter()
                    .find(|p| p.id == pid_local)
                    .map(|p| crate::playlist_ops::local_playlist_tracks(p, &lib, &store))
                    .unwrap_or_default()
            };
            tracks.set(list);
        });
    } else {
        let pid = playlist_id.clone();
        use_effect(move || {
            if !*has_loaded_jellyfin_tracks.read() {
                let pid_clone = pid.clone();
                spawn(async move {
                    let Some(ctx) = crate::playlist_ops::ServerCtx::from_config(&config.peek())
                    else {
                        return;
                    };
                    // Server tracks first, then the SoundCloud songs attached
                    // to this playlist (YT/Jellyfin/Subsonic can't store
                    // them). The overlay still shows if the server call fails.
                    let overlay =
                        crate::playlist_ops::overlay_paths(&playlist_store.peek(), &pid_clone);
                    match crate::playlist_ops::fetch_server_tracks(&ctx, &pid_clone, &overlay).await
                    {
                        Ok(list) => {
                            tracks.set(list);
                            has_loaded_jellyfin_tracks.set(true);
                        }
                        Err(e) => {
                            crate::toast::show_toast(i18n::t_with(
                                "playlist_load_failed",
                                &[("error", e)],
                            ));
                        }
                    }
                });
            }
        });
    }

    let tracks_val = tracks.read().clone();

    let playlist_cover = if !is_jellyfin {
        playlist_custom_cover
            .as_ref()
            .and_then(|p| utils::format_artwork_url(Some(p)))
            .or_else(|| {
                tracks_val.first().and_then(|t| {
                    lib.albums
                        .iter()
                        .find(|a| a.id == t.album_id)
                        .and_then(|a| utils::format_artwork_url(a.cover_path.as_ref()))
                })
            })
    } else if let Some(server) = &config.read().server {
        if let Some(path) = &playlist_custom_cover {
            utils::format_artwork_url(Some(path))
        } else if let Some(tag) = &playlist_image_tag {
            Some(std::sync::Arc::from(
                utils::jellyfin_image::jellyfin_image_url(
                    &server.url,
                    &playlist_id,
                    Some(tag.as_str()),
                    server.access_token.as_deref(),
                    512,
                    90,
                )
                .as_str(),
            ))
        } else {
            tracks_val.first().and_then(|t| {
                let path_str = t.path.to_string_lossy();
                utils::jellyfin_image::track_cover_url_with_album_fallback(
                    &path_str,
                    &t.album_id,
                    &server.url,
                    server.access_token.as_deref(),
                    512,
                    90,
                )
                .map(|s| std::sync::Arc::from(s.as_str()))
            })
        }
    } else {
        None
    };

    let pid_for_remove = playlist_id.clone();
    let pid_for_move_up = playlist_id.clone();
    let pid_for_move_down = playlist_id.clone();
    let pid_for_cover = playlist_id.clone();

    let pid_for_menu = playlist_id.clone();

    rsx! {
        crate::track_list_view::TrackListView {
            name: playlist_name.clone(),
            on_playlist_menu: move |evt: MouseEvent| {
                crate::playlist_menu::open_playlist_menu(&evt, &pid_for_menu, None);
            },
            description: if is_jellyfin { i18n::t("server_playlist") } else { String::new() },
            cover_url: playlist_cover,
            back_label: i18n::t("back_to_playlists"),
            tracks: tracks_val,
            library,
            playlist_store,
            on_close,
            enable_metadata: !is_jellyfin,
            on_cover_click: move |_| {
                crate::playlist_menu::pick_playlist_cover(pid_for_cover.clone(), config, playlist_store);
            },
            on_delete_track: move |idx: usize| {
                if !is_jellyfin
                    && let Some(t) = tracks.read().get(idx).cloned() {
                        #[cfg(not(target_arch = "wasm32"))]
                        if std::fs::remove_file(&t.path).is_ok() {
                            library.write().remove_track(&t.path);
                            let lib_path = directories::ProjectDirs::from("com", "temidaradev", "kopuz")
                                .map(|d| d.config_dir().join("library.json"))
                                .unwrap_or_else(|| PathBuf::from("./config/library.json"));
                            let _ = library.read().save(&lib_path);
                        }
                    }
            },
            on_selection_delete: move |paths: Vec<PathBuf>| {
                if !is_jellyfin {
                    #[cfg(not(target_arch = "wasm32"))]
                    for path in &paths {
                        if std::fs::remove_file(path).is_ok() {
                            library.write().remove_track(path);
                        }
                    }
                }
            },
            on_remove_from_playlist: move |idx: usize| {
                let row = tracks.read().get(idx).cloned();
                if let Some(t) = row {
                    // A SoundCloud song attached to the playlist lives in the
                    // local overlay, never on the server: asking YouTube or
                    // Jellyfin to remove it would fail (or hit a song that
                    // happens to share the id). Drop it from the overlay.
                    if crate::playlist_ops::is_overlay_row(&playlist_store.peek(), &pid_for_remove, &t.path) {
                        let removed = crate::playlist_ops::remove_overlay_entry(
                            &mut playlist_store.write(),
                            &pid_for_remove,
                            &t.path,
                        );
                        if removed {
                            let mut tw = tracks.write();
                            if idx < tw.len() {
                                tw.remove(idx);
                            }
                        }
                        return;
                    }
                    if !is_jellyfin {
                        // Remove only the clicked row: with duplicate entries
                        // `retain` would drop every copy of the track.
                        let ui_paths: Vec<PathBuf> =
                            tracks.read().iter().map(|x| x.path.clone()).collect();
                        let mut store = playlist_store.write();
                        if let Some(playlist) =
                            store.playlists.iter_mut().find(|p| p.id == pid_for_remove)
                            && let Some(pos) = store_index_for_row(&playlist.tracks, &ui_paths, idx)
                            {
                                playlist.tracks.remove(pos);
                            }
                    } else {
                        let pid_clone = pid_for_remove.clone();
                        let entry_id_opt = t.playlist_item_id.clone();
                        let track_video_id = t
                            .path
                            .to_string_lossy()
                            .split(':')
                            .nth(1)
                            .map(|s| s.to_string());
                        let remove_idx = idx;
                        spawn(async move {
                            let server = config.peek().server.clone();
                            let device_id = config.peek().device_id.clone();
                            if let Some(server) = &server
                                && let (Some(token), Some(user_id)) =
                                    (&server.access_token, &server.user_id)
                                {
                                    let removed = match server.service {
                                        MusicService::YtMusic => {
                                            if let Some(vid) = track_video_id.as_deref() {
                                                let yt =
                                                    server::ytmusic::YouTubeMusicClient::with_cookies(
                                                        token.clone(),
                                                    );
                                                yt.remove_from_playlist(&pid_clone, vid)
                                                    .await
                                                    .is_ok()
                                            } else {
                                                false
                                            }
                                        }
                                        MusicService::Jellyfin => {
                                            if let Some(entry_id) = entry_id_opt {
                                                let remote = server::jellyfin::JellyfinClient::new(
                                                    &server.url,
                                                    Some(token),
                                                    &device_id,
                                                    Some(user_id),
                                                );
                                                remote
                                                    .remove_from_playlist(&pid_clone, &entry_id)
                                                    .await
                                                    .is_ok()
                                            } else {
                                                false
                                            }
                                        }
                                        MusicService::Subsonic | MusicService::Custom => {
                                            let remote = server::subsonic::SubsonicClient::new(
                                                &server.url,
                                                user_id,
                                                token,
                                            );
                                            remote
                                                .remove_from_playlist(&pid_clone, remove_idx)
                                                .await
                                                .is_ok()
                                        }
                                    };
                                    if removed {
                                        let mut tw = tracks.write();
                                        if remove_idx < tw.len() {
                                            tw.remove(remove_idx);
                                        }
                                        drop(tw);
                                        // Keep the cached id list (overview count,
                                        // add-dedup, downloads) in step.
                                        if let Some(id) = track_video_id.as_deref() {
                                            let mut store = playlist_store.write();
                                            if let Some(pl) = store
                                                .jellyfin_playlists
                                                .iter_mut()
                                                .find(|p| p.id == pid_clone)
                                                && let Some(pos) = pl.tracks.iter().position(|x| x == id)
                                            {
                                                pl.tracks.remove(pos);
                                            }
                                        }
                                    } else {
                                        crate::toast::show_toast(i18n::t("playlist_remove_failed"));
                                    }
                                }
                        });
                    }
                }
            },
            is_reorderable: !active_service_is_ytmusic,
            on_move_up: move |idx: usize| {
                if idx == 0 || active_service_is_ytmusic { return; }
                let ui_paths: Vec<PathBuf> =
                    tracks.read().iter().map(|x| x.path.clone()).collect();
                tracks.write().swap(idx - 1, idx);
                if !is_jellyfin {
                    let mut store = playlist_store.write();
                    if let Some(pl) =
                        store.playlists.iter_mut().find(|p| p.id == pid_for_move_up)
                    {
                        swap_store_rows(&mut pl.tracks, &ui_paths, idx - 1, idx);
                    }
                } else {
                    let track_list = tracks.read().clone();
                    let pid = pid_for_move_up.clone();
                    spawn(async move {
                        let server = config.peek().server.clone();
                        let device_id = config.peek().device_id.clone();
                        if let Some(server) = &server
                            && let (Some(token), Some(user_id)) =
                                (&server.access_token, &server.user_id)
                            {
                                let moved_item =
                                    track_list.get(idx - 1).and_then(|t| t.playlist_item_id.clone());
                                match server.service {
                                    MusicService::YtMusic => {}
                                    MusicService::Jellyfin => {
                                        if let Some(item_id) = moved_item {
                                            let remote = server::jellyfin::JellyfinClient::new(
                                                &server.url,
                                                Some(token),
                                                    &device_id,
                                                    Some(user_id),
                                                );
                                                let _ = remote
                                                    .move_playlist_item(&pid, &item_id, idx - 1)
                                                .await;
                                        }
                                    }
                                    MusicService::Subsonic | MusicService::Custom => {
                                        let remote = server::subsonic::SubsonicClient::new(
                                            &server.url,
                                            user_id,
                                            token,
                                        );
                                        let ids: Vec<String> = track_list
                                            .iter()
                                            .filter_map(|t| {
                                                let s = t.path.to_string_lossy();
                                                let parts: Vec<&str> = s.split(':').collect();
                                                if parts.len() >= 2 {
                                                    Some(parts[1].to_string())
                                                } else {
                                                    None
                                                }
                                            })
                                            .collect();
                                        let id_refs: Vec<&str> =
                                            ids.iter().map(|s| s.as_str()).collect();
                                        let _ = remote
                                            .reorder_playlist(&pid, &id_refs, id_refs.len())
                                            .await;
                                    }
                                }
                            }
                    });
                }
            },
            on_move_down: move |idx: usize| {
                let len = tracks.read().len();
                if idx + 1 >= len || active_service_is_ytmusic { return; }
                let ui_paths: Vec<PathBuf> =
                    tracks.read().iter().map(|x| x.path.clone()).collect();
                tracks.write().swap(idx, idx + 1);
                if !is_jellyfin {
                    let mut store = playlist_store.write();
                    if let Some(pl) =
                        store.playlists.iter_mut().find(|p| p.id == pid_for_move_down)
                    {
                        swap_store_rows(&mut pl.tracks, &ui_paths, idx, idx + 1);
                    }
                } else {
                    let track_list = tracks.read().clone();
                    let pid = pid_for_move_down.clone();
                    spawn(async move {
                        let server = config.peek().server.clone();
                        let device_id = config.peek().device_id.clone();
                        if let Some(server) = &server
                            && let (Some(token), Some(user_id)) =
                                (&server.access_token, &server.user_id)
                            {
                                let moved_item =
                                    track_list.get(idx + 1).and_then(|t| t.playlist_item_id.clone());
                                match server.service {
                                    MusicService::YtMusic => {}
                                    MusicService::Jellyfin => {
                                        if let Some(item_id) = moved_item {
                                            let remote = server::jellyfin::JellyfinClient::new(
                                                &server.url,
                                                Some(token),
                                                    &device_id,
                                                    Some(user_id),
                                                );
                                                let _ = remote
                                                    .move_playlist_item(&pid, &item_id, idx + 1)
                                                .await;
                                        }
                                    }
                                    MusicService::Subsonic | MusicService::Custom => {
                                        let remote = server::subsonic::SubsonicClient::new(
                                            &server.url,
                                            user_id,
                                            token,
                                        );
                                        let ids: Vec<String> = track_list
                                            .iter()
                                            .filter_map(|t| {
                                                let s = t.path.to_string_lossy();
                                                let parts: Vec<&str> = s.split(':').collect();
                                                if parts.len() >= 2 {
                                                    Some(parts[1].to_string())
                                                } else {
                                                    None
                                                }
                                            })
                                            .collect();
                                        let id_refs: Vec<&str> =
                                            ids.iter().map(|s| s.as_str()).collect();
                                        let _ = remote
                                            .reorder_playlist(&pid, &id_refs, id_refs.len())
                                            .await;
                                    }
                                }
                            }
                    });
                }
            },
            on_download_all: if is_jellyfin { on_download_all } else { None },
            on_download_track: if is_jellyfin { on_download_track } else { None },
            on_delete_all: if is_jellyfin { on_delete_all } else { None },
            is_downloading_all,
            show_delete_in_selection: !is_jellyfin,
        }

    }
}

/// Maps a row of the UI list (which omits playlist entries missing from the
/// library) to its index in the stored playlist, matching the n-th occurrence
/// of the row's path so duplicates resolve to the clicked copy.
fn store_index_for_row(
    store_tracks: &[PathBuf],
    ui_tracks: &[PathBuf],
    row: usize,
) -> Option<usize> {
    let path = ui_tracks.get(row)?;
    let nth = ui_tracks[..row].iter().filter(|p| *p == path).count();
    store_tracks
        .iter()
        .enumerate()
        .filter(|(_, p)| *p == path)
        .nth(nth)
        .map(|(i, _)| i)
}

/// Swaps two UI rows in the stored playlist; no-op if either row can't be mapped.
fn swap_store_rows(store_tracks: &mut [PathBuf], ui_tracks: &[PathBuf], a: usize, b: usize) {
    if let (Some(ia), Some(ib)) = (
        store_index_for_row(store_tracks, ui_tracks, a),
        store_index_for_row(store_tracks, ui_tracks, b),
    ) {
        store_tracks.swap(ia, ib);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn maps_rows_with_missing_paths() {
        let store = p(&["a", "gone", "b", "c"]);
        let ui = p(&["a", "b", "c"]);
        assert_eq!(store_index_for_row(&store, &ui, 0), Some(0));
        assert_eq!(store_index_for_row(&store, &ui, 1), Some(2));
        assert_eq!(store_index_for_row(&store, &ui, 2), Some(3));
    }

    #[test]
    fn maps_duplicates_by_occurrence() {
        let store = p(&["a", "x", "a", "a"]);
        let ui = p(&["a", "x", "a", "a"]);
        assert_eq!(store_index_for_row(&store, &ui, 2), Some(2));
        assert_eq!(store_index_for_row(&store, &ui, 3), Some(3));
        let store = p(&["a", "gone", "a"]);
        let ui = p(&["a", "a"]);
        assert_eq!(store_index_for_row(&store, &ui, 1), Some(2));
    }

    #[test]
    fn out_of_range_or_unmatched_is_none() {
        let store = p(&["a"]);
        assert_eq!(store_index_for_row(&store, &p(&["a"]), 5), None);
        assert_eq!(store_index_for_row(&store, &p(&["z"]), 0), None);
    }

    #[test]
    fn swap_skips_missing_entries() {
        let mut store = p(&["a", "gone", "b", "c"]);
        let ui = p(&["a", "b", "c"]);
        swap_store_rows(&mut store, &ui, 1, 2);
        assert_eq!(store, p(&["a", "gone", "c", "b"]));
    }
}
