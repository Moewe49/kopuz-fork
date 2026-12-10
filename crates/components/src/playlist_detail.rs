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
    // Rows on screen: for a server playlist, the server's rows followed by the
    // SoundCloud songs attached to it (the overlay); for a local playlist,
    // its entries. Derived by the effects below — handlers edit the sources
    // (`remote_tracks`, the store), never this list directly.
    let mut tracks = use_signal(Vec::<reader::models::Track>::new);
    // A server playlist's own rows, as fetched (and as edited since).
    let mut remote_tracks = use_signal(Vec::<reader::models::Track>::new);
    let mut has_loaded_jellyfin_tracks = use_signal(|| false);

    // YT Music's InnerTube has no playlist-reorder mutation, so reorder
    // affordances need to be hidden / no-op on YT server playlists. Doing the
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

    let found = if let Some(p) = store.playlists.iter().find(|p| p.id == playlist_id) {
        Some((p.name.clone(), false, p.cover_path.clone(), None::<String>))
    } else {
        store
            .jellyfin_playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| {
                (
                    p.name.clone(),
                    true,
                    p.cover_path.clone(),
                    p.image_tag.clone(),
                )
            })
    };
    let is_jellyfin = found.as_ref().is_some_and(|f| f.1);
    let is_local = found.as_ref().is_some_and(|f| !f.1);

    // All hooks run on every render, whatever the playlist kind (and also on
    // the render right after a delete, when the playlist is already gone);
    // each effect decides for itself whether it applies.

    // Local playlist: reactive on the store and library, so removing,
    // reordering or adding a song (here or from another page) shows at once.
    let pid_local = playlist_id.clone();
    use_effect(move || {
        if !is_local {
            return;
        }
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
            playlist_store.write().absorb_overlay_into_local(&pid_local);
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

    // Server playlist: fetch its own rows once.
    let pid_fetch = playlist_id.clone();
    use_effect(move || {
        if !is_jellyfin || *has_loaded_jellyfin_tracks.read() {
            return;
        }
        let pid = pid_fetch.clone();
        spawn(async move {
            let Some(ctx) = crate::playlist_ops::ServerCtx::from_config(&config.peek()) else {
                return;
            };
            match crate::playlist_ops::fetch_server_tracks(&ctx, &pid, &[]).await {
                Ok(list) => remote_tracks.set(list),
                // The attached SoundCloud songs still show below.
                Err(e) => {
                    crate::toast::show_toast(i18n::t_with("playlist_load_failed", &[("error", e)]))
                }
            }
            has_loaded_jellyfin_tracks.set(true);
        });
    });

    // Server playlist: its rows, then the SoundCloud songs attached to it
    // (YT/Jellyfin/Subsonic can't store them). Reactive on the overlay, so a
    // song attached while the playlist is open appears right away.
    let pid_merge = playlist_id.clone();
    use_effect(move || {
        if !is_jellyfin {
            return;
        }
        let mut list = remote_tracks.read().clone();
        let overlay = crate::playlist_ops::overlay_paths(&playlist_store.read(), &pid_merge);
        list.extend(
            overlay
                .iter()
                .filter_map(|p| server::soundcloud::track_from_path(&p.to_string_lossy())),
        );
        tracks.set(list);
    });

    let Some((playlist_name, _, playlist_custom_cover, playlist_image_tag)) = found else {
        return rsx! { div { "{i18n::t(\"playlist_not_found\")}" } };
    };

    let lib = library.read();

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
    // Only a YT Music *server* playlist can't be reordered; a local (or
    // mixed) playlist can, even while YT Music is the configured server.
    let cant_reorder = is_jellyfin && active_service_is_ytmusic;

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
                remove_row(idx, &pid_for_remove, is_jellyfin, tracks, remote_tracks, playlist_store, config);
            },
            is_reorderable: !cant_reorder,
            on_move_up: move |idx: usize| {
                if idx == 0 || cant_reorder {
                    return;
                }
                move_rows(idx - 1, idx, idx - 1, &pid_for_move_up, is_jellyfin, tracks, remote_tracks, playlist_store, config);
            },
            on_move_down: move |idx: usize| {
                if idx + 1 >= tracks.peek().len() || cant_reorder {
                    return;
                }
                move_rows(idx, idx + 1, idx + 1, &pid_for_move_down, is_jellyfin, tracks, remote_tracks, playlist_store, config);
            },
            on_download_all: if is_jellyfin { on_download_all } else { None },
            on_download_track: if is_jellyfin { on_download_track } else { None },
            on_delete_all: if is_jellyfin { on_delete_all } else { None },
            is_downloading_all,
            show_delete_in_selection: !is_jellyfin,
        }

    }
}

/// Remove one row of the open playlist from wherever it is stored: the
/// overlay (a SoundCloud song attached to a server playlist), the local
/// playlist, or the server.
fn remove_row(
    idx: usize,
    pid: &str,
    is_server: bool,
    tracks: Signal<Vec<reader::models::Track>>,
    mut remote_tracks: Signal<Vec<reader::models::Track>>,
    mut playlist_store: Signal<PlaylistStore>,
    config: Signal<config::AppConfig>,
) {
    let Some(t) = tracks.peek().get(idx).cloned() else {
        return;
    };
    // An attached SoundCloud song lives only in the local overlay: asking
    // YouTube or Jellyfin to remove it would fail (or hit a song that happens
    // to share the id). The merge effect redraws the list.
    if crate::playlist_ops::is_overlay_row(&playlist_store.peek(), pid, &t.path) {
        crate::playlist_ops::remove_overlay_entry(&mut playlist_store.write(), pid, &t.path);
        return;
    }
    if !is_server {
        // Remove only the clicked row: with duplicate entries `retain` would
        // drop every copy. The local effect redraws the list.
        let ui_paths: Vec<PathBuf> = tracks.peek().iter().map(|x| x.path.clone()).collect();
        let mut store = playlist_store.write();
        if let Some(playlist) = store.playlists.iter_mut().find(|p| p.id == pid)
            && let Some(pos) = store_index_for_row(&playlist.tracks, &ui_paths, idx)
        {
            playlist.tracks.remove(pos);
        }
        drop(store);
        playlist_store.write().prune_entry_meta();
        return;
    }
    // Server rows come first, so the row index is also the server index.
    if idx >= remote_tracks.peek().len() {
        return;
    }
    let pid = pid.to_string();
    let entry_id = t.playlist_item_id.clone();
    let item_id = crate::playlist_ops::yt_video_id(&t.path).or_else(|| {
        t.path
            .to_string_lossy()
            .split(':')
            .nth(1)
            .map(str::to_string)
    });
    spawn(async move {
        let Some(ctx) = crate::playlist_ops::ServerCtx::from_config(&config.peek()) else {
            return;
        };
        let result = match ctx.service {
            MusicService::YtMusic => match item_id.as_deref() {
                Some(vid) => {
                    server::ytmusic::YouTubeMusicClient::with_cookies(ctx.token.clone())
                        .remove_from_playlist(&pid, vid)
                        .await
                }
                None => Err(String::new()),
            },
            MusicService::Jellyfin => match entry_id {
                Some(entry) => {
                    server::jellyfin::JellyfinClient::new(
                        &ctx.url,
                        Some(&ctx.token),
                        &ctx.device_id,
                        Some(&ctx.user_id),
                    )
                    .remove_from_playlist(&pid, &entry)
                    .await
                }
                None => Err(String::new()),
            },
            MusicService::Subsonic | MusicService::Custom => {
                server::subsonic::SubsonicClient::new(&ctx.url, &ctx.user_id, &ctx.token)
                    .remove_from_playlist(&pid, idx)
                    .await
            }
        };
        if result.is_err() {
            crate::toast::show_toast(i18n::t("playlist_remove_failed"));
            return;
        }
        {
            let mut rows = remote_tracks.write();
            if idx < rows.len() {
                rows.remove(idx);
            }
        }
        // Keep the cached id list (overview count, add-dedup, downloads) in step.
        if let Some(id) = item_id {
            let mut store = playlist_store.write();
            if let Some(pl) = store.jellyfin_playlists.iter_mut().find(|p| p.id == pid)
                && let Some(pos) = pl.tracks.iter().position(|x| *x == id)
            {
                pl.tracks.remove(pos);
            }
        }
    });
}

/// Swap two adjacent rows `a < b` of the open playlist; `moved_to` is the
/// index the moved row ends up at (the server APIs want that one).
///
/// A server playlist's own rows and its attached SoundCloud rows are kept in
/// two places, and the server can't hold the SoundCloud ones, so a move
/// within each group is stored where that group lives and a move across the
/// boundary is refused (it could not be saved anywhere).
#[allow(clippy::too_many_arguments)]
fn move_rows(
    a: usize,
    b: usize,
    moved_to: usize,
    pid: &str,
    is_server: bool,
    mut tracks: Signal<Vec<reader::models::Track>>,
    mut remote_tracks: Signal<Vec<reader::models::Track>>,
    mut playlist_store: Signal<PlaylistStore>,
    config: Signal<config::AppConfig>,
) {
    if !is_server {
        let ui_paths: Vec<PathBuf> = tracks.peek().iter().map(|x| x.path.clone()).collect();
        tracks.write().swap(a, b);
        let mut store = playlist_store.write();
        if let Some(pl) = store.playlists.iter_mut().find(|p| p.id == pid) {
            swap_store_rows(&mut pl.tracks, &ui_paths, a, b);
        }
        return;
    }
    let server_rows = remote_tracks.peek().len();
    if a >= server_rows {
        // Both rows are attached SoundCloud songs: reorder the overlay.
        let mut store = playlist_store.write();
        if let Some(list) = store.external_tracks.get_mut(pid)
            && b - server_rows < list.len()
        {
            list.swap(a - server_rows, b - server_rows);
        }
        return;
    }
    if b >= server_rows {
        return;
    }
    remote_tracks.write().swap(a, b);
    let rows = remote_tracks.peek().clone();
    let pid = pid.to_string();
    spawn(async move {
        let Some(ctx) = crate::playlist_ops::ServerCtx::from_config(&config.peek()) else {
            return;
        };
        match ctx.service {
            MusicService::YtMusic => {}
            MusicService::Jellyfin => {
                if let Some(item_id) = rows.get(moved_to).and_then(|t| t.playlist_item_id.clone()) {
                    let _ = server::jellyfin::JellyfinClient::new(
                        &ctx.url,
                        Some(&ctx.token),
                        &ctx.device_id,
                        Some(&ctx.user_id),
                    )
                    .move_playlist_item(&pid, &item_id, moved_to)
                    .await;
                }
            }
            MusicService::Subsonic | MusicService::Custom => {
                // Only the server's own rows: attached SoundCloud ids are not
                // Subsonic song ids.
                let ids: Vec<String> = rows
                    .iter()
                    .filter_map(|t| {
                        t.path
                            .to_string_lossy()
                            .split(':')
                            .nth(1)
                            .map(str::to_string)
                    })
                    .collect();
                let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                let _ = server::subsonic::SubsonicClient::new(&ctx.url, &ctx.user_id, &ctx.token)
                    .reorder_playlist(&pid, &id_refs, rows.len())
                    .await;
            }
        }
    });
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
