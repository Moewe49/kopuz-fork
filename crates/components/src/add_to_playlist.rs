//! App-wide "add this track to a playlist" host.
//!
//! A single [`AddToPlaylistHost`] is mounted once near the app root and
//! watches the [`AddToPlaylistState`] context signal. Anything that wants the
//! picker — a track row, the now-playing bar's right-click menu — just drops a
//! [`Track`] into that signal; the host pops the [`PlaylistModal`] and runs the
//! correct add/create against whichever backend the track belongs to (local
//! path-based playlists, or Jellyfin / Subsonic / YouTube Music server
//! playlists). Centralizing it keeps the per-backend mutation logic in one
//! place instead of copy-pasted into every call site.

use config::{AppConfig, MusicService, MusicSource};
use dioxus::prelude::*;
use reader::PlaylistStore;
use reader::models::Track;

use crate::playlist_add::playlist_name;
use crate::playlist_modal::PlaylistModal;
use crate::toast::show_toast;

/// Drop a [`Track`] here to open the add-to-playlist picker for it.
#[derive(Clone, Copy)]
pub struct AddToPlaylistState(pub Signal<Option<Track>>);

/// Convenience for call sites that have the context in scope.
pub fn request_add_to_playlist(track: Track) {
    if let Some(state) = try_consume_context::<AddToPlaylistState>() {
        let mut sig = state.0;
        sig.set(Some(track));
    }
}

/// The YT/Jellyfin/Subsonic server track id is segment 1 of the synthetic
/// path (`<service>:<id>:…`); local tracks use the real filesystem path.
fn server_track_id(track: &Track) -> Option<String> {
    track
        .path
        .to_str()
        .and_then(|s| s.split(':').nth(1))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

#[component]
pub fn AddToPlaylistHost(
    config: Signal<AppConfig>,
    playlist_store: Signal<PlaylistStore>,
) -> Element {
    let state = use_context::<AddToPlaylistState>();
    let mut pending = state.0;

    let Some(track) = pending.read().clone() else {
        return rsx! {};
    };

    // SoundCloud (and any non-server) tracks can't be stored server-side —
    // YT/Jellyfin/Subsonic only accept their own catalog ids. So the modal
    // still lists the ACTIVE backend's playlists (so you can drop a SoundCloud
    // song into a YouTube Music playlist), but the add is routed to a local
    // overlay keyed by that playlist id. The playlist view merges the overlay
    // back in, so the song shows + plays inside the YT playlist anyway.
    let is_external = server::soundcloud::is_soundcloud_path(&track.path.to_string_lossy());
    let is_server = config.read().active_source == MusicSource::Server;
    // A YT Music server can hold a matched YT video for a cross-service track,
    // so it syncs across devices; Jellyfin/Subsonic can only hold their own
    // catalog, so those keep the local overlay.
    let is_ytmusic = matches!(
        config.read().server.as_ref().map(|s| s.service),
        Some(MusicService::YtMusic)
    );

    // Cross-service: try to match an external (SoundCloud) track to a YT video
    // and add THAT to the YT playlist so it syncs everywhere. Falls back to the
    // local overlay (the real SC track) when there's no confident match.
    let attach_external_matched = move |playlist_id: String, track: Track| {
        let mut store = playlist_store;
        let cfg = config;
        spawn(async move {
            let artists = if track.artists.is_empty() {
                vec![track.artist.clone()]
            } else {
                track.artists.clone()
            };
            let matched = server::spotify::matcher::match_external_to_yt(
                &track.title,
                &artists,
                track.duration,
            )
            .await;
            let video_id = matched.as_ref().and_then(|t| {
                t.path
                    .to_str()
                    .and_then(|s| s.split(':').nth(1))
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
            });
            match video_id {
                Some(vid) => {
                    show_toast(i18n::t("added_as_youtube_match"));
                    // Optimistic local reflect + remote add to the YT playlist.
                    {
                        let mut s = store.write();
                        if let Some(pl) = s
                            .jellyfin_playlists
                            .iter_mut()
                            .find(|p| p.id == playlist_id)
                            && !pl.tracks.contains(&vid)
                        {
                            pl.tracks.push(vid.clone());
                        }
                    }
                    let conf = cfg.peek().clone();
                    if let Some(token) = conf.server.as_ref().and_then(|s| s.access_token.clone()) {
                        let yt = server::ytmusic::YouTubeMusicClient::with_cookies(token);
                        let _ = yt.add_to_playlist(&playlist_id, &vid).await;
                    }
                }
                None => {
                    // No confident YT match → keep the real SoundCloud track in
                    // the overlay (plays natively; syncs once overlay sync lands).
                    let mut s = store.write();
                    let entry = s.external_tracks.entry(playlist_id).or_default();
                    if !entry.contains(&track.path) {
                        entry.push(track.path.clone());
                    }
                }
            }
        });
    };

    // Attach an external track to a (server or local) playlist via the overlay.
    let mut add_external = move |playlist_id: String, track: Track| {
        let mut store = playlist_store.write();
        let entry = store.external_tracks.entry(playlist_id).or_default();
        if !entry.contains(&track.path) {
            entry.push(track.path);
        }
    };

    // Local playlists store any path — library files and portable YouTube /
    // SoundCloud entries alike — so a local playlist is where truly mixed
    // playlists live. Portable entries get their title remembered, since a
    // bare `ytmusic:<id>` path carries none.
    let mut add_local = move |playlist_id: String, track: Track| {
        let mut store = playlist_store.write();
        let Some(pl) = store.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return;
        };
        if pl.tracks.contains(&track.path) {
            return;
        }
        pl.tracks.push(track.path.clone());
        store.remember_entry(&track);
    };
    let mut create_local = move |name: String, track: Track| {
        let mut store = playlist_store.write();
        store.remember_entry(&track);
        store.playlists.push(reader::models::Playlist {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            tracks: vec![track.path],
            cover_path: None,
        });
    };

    // Server add/create: dispatch on the active service. Optimistically
    // reflects the change in the local jellyfin_playlists store so the UI
    // updates without a full resync.
    let mut server_add = move |playlist_id: String, track: Track| {
        let Some(item_id) = server_track_id(&track) else {
            return;
        };
        {
            let mut store = playlist_store.write();
            if let Some(pl) = store
                .jellyfin_playlists
                .iter_mut()
                .find(|p| p.id == playlist_id)
                && !pl.tracks.contains(&item_id)
            {
                pl.tracks.push(item_id.clone());
            }
        }
        spawn(async move {
            let conf = config.peek().clone();
            let Some(server) = conf.server.as_ref() else {
                return;
            };
            let Some(token) = server.access_token.as_ref() else {
                return;
            };
            match server.service {
                MusicService::Jellyfin => {
                    let Some(user_id) = server.user_id.as_ref() else {
                        return;
                    };
                    let remote = server::jellyfin::JellyfinClient::new(
                        &server.url,
                        Some(token),
                        &conf.device_id,
                        Some(user_id),
                    );
                    let _ = remote.add_to_playlist(&playlist_id, &item_id).await;
                }
                MusicService::Subsonic | MusicService::Custom => {
                    let Some(user_id) = server.user_id.as_ref() else {
                        return;
                    };
                    let remote = server::subsonic::SubsonicClient::new(&server.url, user_id, token);
                    let _ = remote.add_to_playlist(&playlist_id, &item_id).await;
                }
                MusicService::YtMusic => {
                    let yt = server::ytmusic::YouTubeMusicClient::with_cookies(token.clone());
                    let _ = yt.add_to_playlist(&playlist_id, &item_id).await;
                }
            }
        });
    };
    // Unlike `server_add`, this used to throw the result away AND never touch
    // the local store — so a successful create showed up nowhere until the next
    // full resync, and a failed one said nothing at all. Both read as "creating
    // a playlist doesn't work". Now the new playlist is inserted on success and
    // the backend's own error is surfaced on failure.
    let server_create = move |name: String, track: Track| {
        let Some(item_id) = server_track_id(&track) else {
            show_toast(i18n::t("playlist_create_unsupported"));
            return;
        };
        spawn(async move {
            let conf = config.peek().clone();
            let Some(server) = conf.server.as_ref() else {
                return;
            };
            let Some(token) = server.access_token.as_ref() else {
                return;
            };
            let created = match server.service {
                MusicService::Jellyfin => {
                    let Some(user_id) = server.user_id.as_ref() else {
                        return;
                    };
                    let remote = server::jellyfin::JellyfinClient::new(
                        &server.url,
                        Some(token),
                        &conf.device_id,
                        Some(user_id),
                    );
                    remote.create_playlist(&name, &[item_id.as_str()]).await
                }
                MusicService::Subsonic | MusicService::Custom => {
                    let Some(user_id) = server.user_id.as_ref() else {
                        return;
                    };
                    let remote = server::subsonic::SubsonicClient::new(&server.url, user_id, token);
                    remote.create_playlist(&name, &[item_id.as_str()]).await
                }
                MusicService::YtMusic => {
                    // Create EMPTY, then add — deliberately two calls.
                    //
                    // Passing the video inline via `videoIds` creates the
                    // playlist but silently drops the track: the playlist shows
                    // up and is empty. (The Spotify import gets away with inline
                    // ids because it only ever passes tracks it matched to real
                    // YT Music *songs*; an arbitrary right-clicked track can be
                    // a UGC video, which `playlist/create` appears to ignore.)
                    // `edit_playlist` is the endpoint the import already relies
                    // on for everything past its first batch, so it is the
                    // proven one. Starting empty means no risk of duplicates.
                    let yt = server::ytmusic::YouTubeMusicClient::with_cookies(token.clone());
                    match yt.create_playlist(&name, "", &[]).await {
                        Ok(id) => match yt.add_to_playlist(&id, &item_id).await {
                            Ok(()) => Ok(id),
                            // The playlist exists but is empty — say so rather
                            // than reporting success over a half-done job.
                            Err(e) => Err(format!(
                                "playlist created, but the track could not be added: {e}"
                            )),
                        },
                        Err(e) => Err(e),
                    }
                }
            };
            match created {
                Ok(id) => {
                    // Show it straight away, the way `server_add` reflects an
                    // add — waiting for a resync looks like nothing happened.
                    let mut store = playlist_store;
                    store
                        .write()
                        .jellyfin_playlists
                        .push(reader::models::JellyfinPlaylist {
                            id,
                            name,
                            tracks: vec![item_id],
                            image_tag: None,
                            cover_path: None,
                        });
                }
                Err(e) => show_toast(i18n::t_with("playlist_create_failed", &[("error", e)])),
            }
        });
    };

    let track_path_for_modal = track.path.clone();
    let track_for_add = track.clone();
    let track_for_create = track;

    rsx! {
        PlaylistModal {
            playlist_store,
            is_jellyfin: is_server,
            // Only a portable (YouTube/SoundCloud) song may go into a mixed
            // local playlist from server mode: a Jellyfin/Subsonic entry
            // can't play outside its server and would make the playlist
            // disappear from server mode.
            include_portable: reader::models::is_portable_entry(&track_path_for_modal),
            on_close: move |_| pending.set(None),
            on_add_to_playlist: move |playlist_id: String| {
                let target_is_local = playlist_store
                    .peek()
                    .playlists
                    .iter()
                    .any(|p| p.id == playlist_id);
                let (pl_name, already_held) = {
                    let store = playlist_store.peek();
                    let held = if target_is_local {
                        store
                            .playlists
                            .iter()
                            .any(|p| p.id == playlist_id && p.tracks.contains(&track_for_add.path))
                    } else if is_external {
                        store
                            .external_tracks
                            .get(&playlist_id)
                            .is_some_and(|v| v.contains(&track_for_add.path))
                    } else if is_server {
                        server_track_id(&track_for_add).is_some_and(|id| {
                            store
                                .jellyfin_playlists
                                .iter()
                                .any(|p| p.id == playlist_id && p.tracks.contains(&id))
                        })
                    } else {
                        store
                            .playlists
                            .iter()
                            .any(|p| p.id == playlist_id && p.tracks.contains(&track_for_add.path))
                    };
                    (playlist_name(&store, &playlist_id), held)
                };
                if already_held {
                    show_toast(i18n::t_with(
                        "playlist_track_already_holds",
                        &[("playlist", pl_name)],
                    ));
                    pending.set(None);
                    return;
                }
                if target_is_local {
                    // Any track — file, YouTube or SoundCloud — goes straight
                    // into a local playlist. (SoundCloud songs used to be put
                    // in the server overlay here, where the local playlist
                    // view never looked, so they silently vanished.)
                    add_local(playlist_id, track_for_add.clone());
                } else if is_external && is_server && is_ytmusic {
                    // Match to a YT video (syncs across devices); overlay fallback.
                    attach_external_matched(playlist_id, track_for_add.clone());
                } else if is_external {
                    // Jellyfin/Subsonic can't hold a SoundCloud song: keep it
                    // in the overlay for this server playlist.
                    add_external(playlist_id, track_for_add.clone());
                } else {
                    server_add(playlist_id, track_for_add.clone());
                }
                show_toast(i18n::t_with(
                    "added_to_playlist_toast",
                    &[("name", pl_name)],
                ));
                pending.set(None);
            },
            on_create_playlist: move |name: String| {
                if is_external {
                    // A brand-new playlist holding only an external track is a
                    // local, portable playlist: it shows in server mode too
                    // and takes YouTube songs as well as SoundCloud ones.
                    create_local(name.clone(), track_for_create.clone());
                } else if is_server {
                    server_create(name.clone(), track_for_create.clone());
                } else {
                    create_local(name.clone(), track_for_create.clone());
                }
                show_toast(i18n::t_with(
                    "added_to_playlist_toast",
                    &[("name", name)],
                ));
                pending.set(None);
            },
        }
    }
}
