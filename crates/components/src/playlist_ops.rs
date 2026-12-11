//! Playlist operations shared by every place a playlist can be acted on: the
//! sidebar, the Playlists overview, the detail view and the context menu.
//!
//! Three kinds of playlist exist side by side:
//! - **local** playlists (`PlaylistStore::playlists`) hold paths: library
//!   files, and portable entries (`ytmusic:<id>…`, `soundcloud:…`). A local
//!   playlist made only of portable entries is a *mixed* playlist that works
//!   in every source mode.
//! - **server** playlists (`jellyfin_playlists`) live on YT Music, Jellyfin or
//!   Subsonic and hold bare catalog ids.
//! - the **overlay** (`external_tracks`) attaches SoundCloud songs to a server
//!   playlist that cannot store them itself.
//!
//! Everything here speaks all three, so a caller never has to care which one a
//! playlist id belongs to.

use config::{AppConfig, MusicService};
use reader::models::{Playlist, Track};
use reader::{Library, PlaylistStore};
use std::path::{Path, PathBuf};

/// Where a playlist lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistKind {
    Local,
    Server(MusicService),
}

/// Credentials of the active server, as every remote call needs them.
#[derive(Debug, Clone)]
pub struct ServerCtx {
    pub service: MusicService,
    pub url: String,
    pub token: String,
    pub user_id: String,
    pub device_id: String,
}

impl ServerCtx {
    pub fn from_config(config: &AppConfig) -> Option<Self> {
        let server = config.server.as_ref()?;
        Some(Self {
            service: server.service,
            url: server.url.clone(),
            token: server.access_token.clone()?,
            user_id: server.user_id.clone().unwrap_or_default(),
            device_id: config.device_id.clone(),
        })
    }

    fn jellyfin(&self) -> server::jellyfin::JellyfinClient {
        server::jellyfin::JellyfinClient::new(
            &self.url,
            Some(&self.token),
            &self.device_id,
            Some(&self.user_id),
        )
    }

    fn subsonic(&self) -> server::subsonic::SubsonicClient {
        server::subsonic::SubsonicClient::new(&self.url, &self.user_id, &self.token)
    }

    fn ytmusic(&self) -> server::ytmusic::YouTubeMusicClient {
        server::ytmusic::YouTubeMusicClient::with_cookies(self.token.clone())
    }
}

/// Which kind of playlist `id` is, given the active server.
pub fn playlist_kind(store: &PlaylistStore, config: &AppConfig, id: &str) -> Option<PlaylistKind> {
    if store.playlists.iter().any(|p| p.id == id) {
        return Some(PlaylistKind::Local);
    }
    if store.jellyfin_playlists.iter().any(|p| p.id == id) {
        let service = config.server.as_ref().map(|s| s.service)?;
        return Some(PlaylistKind::Server(service));
    }
    None
}

/// YT Music's own shelves (Liked Music, Episodes for later, …) appear in the
/// playlist list but are not user playlists: they can't be renamed or deleted.
pub fn is_system_playlist(id: &str) -> bool {
    let bare = id.strip_prefix("VL").unwrap_or(id);
    matches!(bare, "LM" | "SE" | "LL" | "WL")
}

/// Whether the playlist's name and existence can be changed from this app.
pub fn can_edit(kind: PlaylistKind, id: &str) -> bool {
    match kind {
        PlaylistKind::Local => true,
        PlaylistKind::Server(MusicService::YtMusic) => !is_system_playlist(id),
        PlaylistKind::Server(_) => true,
    }
}

/// The YouTube video id of a `ytmusic:<id>[:…]` path.
pub fn yt_video_id(path: &Path) -> Option<String> {
    path.to_str()?
        .strip_prefix("ytmusic:")?
        .split(':')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn bare_track(path: PathBuf, title: String) -> Track {
    Track {
        path,
        album_id: String::new(),
        title,
        artist: String::new(),
        album: String::new(),
        duration: 0,
        khz: 0,
        bitrate: 0,
        bit_depth: 0,
        format: String::new(),
        track_number: None,
        disc_number: None,
        musicbrainz_release_id: None,
        musicbrainz_recording_id: None,
        musicbrainz_track_id: None,
        playlist_item_id: None,
        artists: Vec::new(),
        replay_gain: Default::default(),
    }
}

/// The playable track for one entry of a local playlist.
///
/// Library files resolve through the library, as before. Portable entries
/// resolve through, in order: metadata remembered when they were added, the
/// self-describing SoundCloud path, a synced YouTube track with the same video
/// id, and finally a bare YouTube track that still plays (its title is filled
/// in by the player once the stream resolves). Only a library file that no
/// longer exists yields `None`.
pub fn resolve_entry(path: &Path, library: &Library, store: &PlaylistStore) -> Option<Track> {
    if let Some(t) = library.tracks.iter().find(|t| t.path == path) {
        return Some(t.clone());
    }
    if !reader::models::is_portable_entry(path) {
        return None;
    }
    let key = path.to_string_lossy();
    if let Some(meta) = store.entry_meta.get(key.as_ref()) {
        let mut t = bare_track(path.to_path_buf(), meta.title.clone());
        t.artist = meta.artist.clone();
        t.artists = if meta.artist.is_empty() {
            Vec::new()
        } else {
            vec![meta.artist.clone()]
        };
        t.album = meta.album.clone();
        t.album_id = meta.album_id.clone();
        t.duration = meta.duration;
        return Some(t);
    }
    if let Some(t) = server::soundcloud::track_from_path(&key) {
        return Some(t);
    }
    let vid = yt_video_id(path)?;
    let synced = library
        .jellyfin_tracks
        .iter()
        .find(|t| yt_video_id(&t.path).as_deref() == Some(vid.as_str()));
    match synced {
        // Keep the entry's own path so removal/reorder still match the store.
        Some(t) => Some(Track {
            path: path.to_path_buf(),
            ..t.clone()
        }),
        None => Some(bare_track(path.to_path_buf(), format!("YouTube · {vid}"))),
    }
}

/// All rows of a local playlist: its own entries, then any overlay entries
/// stored under its id (older builds put SoundCloud songs there by mistake).
pub fn local_playlist_tracks(
    playlist: &Playlist,
    library: &Library,
    store: &PlaylistStore,
) -> Vec<Track> {
    playlist
        .tracks
        .iter()
        .chain(overlay_paths(store, &playlist.id).iter())
        .filter_map(|p| resolve_entry(p, library, store))
        .collect()
}

/// SoundCloud (or other external) entries attached to a playlist's id.
pub fn overlay_paths(store: &PlaylistStore, playlist_id: &str) -> Vec<PathBuf> {
    store
        .external_tracks
        .get(playlist_id)
        .cloned()
        .unwrap_or_default()
}

/// Whether a row of a playlist is an overlay entry rather than one the
/// playlist (local list or server) stores itself.
pub fn is_overlay_row(store: &PlaylistStore, playlist_id: &str, path: &Path) -> bool {
    store
        .external_tracks
        .get(playlist_id)
        .is_some_and(|v| v.iter().any(|p| p == path))
}

/// Remove one overlay entry. Returns whether it was there.
pub fn remove_overlay_entry(store: &mut PlaylistStore, playlist_id: &str, path: &Path) -> bool {
    let Some(list) = store.external_tracks.get_mut(playlist_id) else {
        return false;
    };
    let Some(pos) = list.iter().position(|p| p == path) else {
        return false;
    };
    list.remove(pos);
    if list.is_empty() {
        store.external_tracks.remove(playlist_id);
    }
    store.prune_entry_meta();
    true
}

/// Fetch a server playlist's tracks and append its overlay entries, so a
/// mixed playlist plays (and copies) YouTube/Jellyfin/Subsonic songs and the
/// SoundCloud songs attached to it alike. Strict: if the server call fails
/// this is an error, never a silently partial list — "Duplicate" or "Play"
/// on half a playlist would look like success.
pub async fn fetch_server_tracks(
    ctx: &ServerCtx,
    playlist_id: &str,
    overlay: &[PathBuf],
) -> Result<Vec<Track>, String> {
    let remote = match ctx.service {
        MusicService::YtMusic => ctx.ytmusic().get_playlist_entries(playlist_id).await,
        MusicService::Jellyfin => ctx
            .jellyfin()
            .get_playlist_items(playlist_id)
            .await
            .map(|items| items.into_iter().map(jellyfin_item_to_track).collect()),
        MusicService::Subsonic | MusicService::Custom => {
            let remote = ctx.subsonic();
            remote.get_playlist_entries(playlist_id).await.map(|items| {
                items
                    .into_iter()
                    .map(|item| subsonic_song_to_track(&remote, item))
                    .collect()
            })
        }
    };
    let overlay_tracks = overlay
        .iter()
        .filter_map(|p| server::soundcloud::track_from_path(&p.to_string_lossy()));
    let mut tracks = remote?;
    tracks.extend(overlay_tracks);
    Ok(tracks)
}

fn jellyfin_item_to_track(item: server::jellyfin::Item) -> Track {
    let duration_secs = item.run_time_ticks.unwrap_or(0) / 10_000_000;
    let mut path_str = format!("jellyfin:{}", item.id);
    if let Some(tags) = &item.image_tags
        && let Some(tag) = tags.get("Primary")
    {
        path_str.push_str(&format!(":{tag}"));
    }
    let bitrate_kbps = item.audio_bitrate() / 1000;
    let bit_depth = item.audio_bit_depth();
    let format = item.audio_format();
    let sample_rate = item.audio_sample_rate();
    let artist_str = item
        .album_artist
        .clone()
        .or_else(|| item.artists.as_ref().map(|a| a.join(", ")))
        .unwrap_or_default();
    let replay_gain = item.replay_gain_info();
    Track {
        path: PathBuf::from(path_str),
        album_id: item
            .album_id
            .map(|id| format!("jellyfin:{id}"))
            .unwrap_or_default(),
        title: item.name,
        artist: artist_str,
        album: item.album.unwrap_or_default(),
        duration: duration_secs,
        khz: sample_rate,
        bitrate: bitrate_kbps.min(u16::MAX as u32) as u16,
        bit_depth,
        replay_gain,
        format,
        track_number: item.index_number,
        disc_number: item.parent_index_number,
        musicbrainz_release_id: None,
        musicbrainz_recording_id: None,
        musicbrainz_track_id: None,
        playlist_item_id: item.playlist_item_id,
        artists: item.artists.unwrap_or_default(),
    }
}

fn subsonic_song_to_track(
    remote: &server::subsonic::SubsonicClient,
    item: server::subsonic::SubsonicSong,
) -> Track {
    let cover_tag = item
        .cover_art
        .as_ref()
        .and_then(|id| remote.cover_art_url(id, Some(512)).ok())
        .map(|url| {
            let mut hex = String::with_capacity(url.len() * 2);
            for b in url.as_bytes() {
                hex.push_str(&format!("{b:02x}"));
            }
            format!("urlhex_{hex}")
        });
    let path = match &cover_tag {
        Some(tag) => PathBuf::from(format!("jellyfin:{}:{tag}", item.id)),
        None => PathBuf::from(format!("jellyfin:{}", item.id)),
    };
    let album_id = match (&item.album_id, &cover_tag) {
        (Some(id), Some(tag)) => format!("jellyfin:{id}:{tag}"),
        (Some(id), None) => format!("jellyfin:{id}:none"),
        (None, _) => format!("jellyfin:{}:none", item.id),
    };
    let replay_gain = item.replay_gain_info();
    Track {
        path,
        album_id,
        title: item.title,
        artist: item.artist.clone().unwrap_or_default(),
        album: item.album.unwrap_or_default(),
        duration: item.duration.unwrap_or(0),
        khz: item.sampling_rate.unwrap_or(0),
        bitrate: item.bit_rate.unwrap_or(0).min(u16::MAX as u32) as u16,
        bit_depth: item
            .bit_depth
            .and_then(|b| u8::try_from(b).ok())
            .unwrap_or(0),
        replay_gain,
        format: item
            .suffix
            .as_deref()
            .map(str::to_ascii_uppercase)
            .unwrap_or_default(),
        track_number: item.track,
        disc_number: item.disc_number,
        musicbrainz_release_id: None,
        musicbrainz_recording_id: None,
        musicbrainz_track_id: None,
        playlist_item_id: None,
        artists: vec![item.artist.unwrap_or_default()],
    }
}

/// Every track of any playlist, ready to queue.
pub async fn load_tracks(
    store: &PlaylistStore,
    library: &Library,
    config: &AppConfig,
    playlist_id: &str,
) -> Result<Vec<Track>, String> {
    if let Some(pl) = store.playlists.iter().find(|p| p.id == playlist_id) {
        return Ok(local_playlist_tracks(pl, library, store));
    }
    if !store.jellyfin_playlists.iter().any(|p| p.id == playlist_id) {
        return Err(i18n::t("playlist_not_found"));
    }
    let ctx =
        ServerCtx::from_config(config).ok_or_else(|| i18n::t("error_server_not_configured"))?;
    fetch_server_tracks(&ctx, playlist_id, &overlay_paths(store, playlist_id)).await
}

/// Rename on the server. Local playlists have nothing remote to do.
pub async fn rename_remote(
    ctx: Option<&ServerCtx>,
    kind: PlaylistKind,
    id: &str,
    name: &str,
) -> Result<(), String> {
    let PlaylistKind::Server(service) = kind else {
        return Ok(());
    };
    let ctx = ctx.ok_or_else(|| i18n::t("error_server_not_configured"))?;
    match service {
        MusicService::YtMusic => ctx.ytmusic().rename_playlist(id, name).await,
        MusicService::Jellyfin => ctx.jellyfin().rename_playlist(id, name).await,
        MusicService::Subsonic | MusicService::Custom => {
            ctx.subsonic().rename_playlist(id, name).await
        }
    }
}

/// Delete on the server. Local playlists have nothing remote to do.
pub async fn delete_remote(
    ctx: Option<&ServerCtx>,
    kind: PlaylistKind,
    id: &str,
) -> Result<(), String> {
    let PlaylistKind::Server(service) = kind else {
        return Ok(());
    };
    let ctx = ctx.ok_or_else(|| i18n::t("error_server_not_configured"))?;
    match service {
        MusicService::YtMusic => ctx.ytmusic().delete_playlist(id).await,
        MusicService::Jellyfin => ctx.jellyfin().delete_playlist(id).await,
        MusicService::Subsonic | MusicService::Custom => ctx.subsonic().delete_playlist(id).await,
    }
}

/// A local copy of `tracks` named `name`. Portable entries keep their display
/// data, so a copy of a YouTube playlist shows titles even offline from YT.
/// Server entries that can't play outside their server (Jellyfin/Subsonic)
/// are left out; the count of those is returned alongside.
pub fn local_copy(store: &mut PlaylistStore, name: String, tracks: &[Track]) -> (String, usize) {
    let mut paths = Vec::with_capacity(tracks.len());
    let mut skipped = 0;
    for t in tracks {
        let s = t.path.to_string_lossy();
        if s.starts_with("jellyfin:") {
            skipped += 1;
            continue;
        }
        store.remember_entry(t);
        paths.push(t.path.clone());
    }
    let id = uuid::Uuid::new_v4().to_string();
    store.playlists.push(Playlist {
        id: id.clone(),
        name,
        tracks: paths,
        cover_path: None,
    });
    (id, skipped)
}

/// Local playlists the sidebar and pickers offer for the active source: in
/// local mode all of them; in server mode the ones that play there too, i.e.
/// every entry portable (YouTube/SoundCloud). An emptied one stays listed, or
/// removing its last song would make it unreachable until a mode switch.
pub fn visible_local_playlists(store: &PlaylistStore, server_mode: bool) -> Vec<&Playlist> {
    store
        .playlists
        .iter()
        .filter(|p| {
            !server_mode
                || p.tracks
                    .iter()
                    .all(|t| reader::models::is_portable_entry(t))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reader::models::EntryMeta;

    fn file_track(path: &str, title: &str) -> Track {
        let mut t = bare_track(PathBuf::from(path), title.into());
        t.artist = "Artist".into();
        t
    }

    fn library_with(tracks: Vec<Track>, yt: Vec<Track>) -> Library {
        Library {
            tracks,
            jellyfin_tracks: yt,
            ..Default::default()
        }
    }

    fn sc_path(title: &str) -> String {
        format!(
            "soundcloud:{}::t{}:a{}:d180",
            hex::encode("https://soundcloud.com/a/b"),
            hex::encode(title),
            hex::encode("SC Artist")
        )
    }

    #[test]
    fn a_mixed_local_playlist_shows_every_kind_of_entry() {
        let lib = library_with(
            vec![file_track("C:/m/a.flac", "Local song")],
            vec![file_track("ytmusic:VID1:urlhex_00", "Synced YT song")],
        );
        let mut store = PlaylistStore::default();
        store.entry_meta.insert(
            "ytmusic:VID2".into(),
            EntryMeta {
                title: "Remembered YT song".into(),
                artist: "R".into(),
                ..Default::default()
            },
        );
        let pl = Playlist {
            id: "p".into(),
            name: "Mixed".into(),
            tracks: vec![
                PathBuf::from("C:/m/a.flac"),
                PathBuf::from("ytmusic:VID1"),
                PathBuf::from("ytmusic:VID2"),
                PathBuf::from(sc_path("Cloud song")),
                PathBuf::from("ytmusic:VID3"),
                PathBuf::from("C:/m/deleted.flac"),
            ],
            cover_path: None,
        };
        let titles: Vec<String> = local_playlist_tracks(&pl, &lib, &store)
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(
            titles,
            vec![
                "Local song",
                "Synced YT song",
                "Remembered YT song",
                "Cloud song",
                "YouTube · VID3",
            ],
            "every portable entry must show; only a vanished file may drop out"
        );
    }

    #[test]
    fn a_synced_yt_match_keeps_the_entrys_own_path() {
        let lib = library_with(vec![], vec![file_track("ytmusic:VID1:urlhex_00", "S")]);
        let t = resolve_entry(Path::new("ytmusic:VID1"), &lib, &PlaylistStore::default()).unwrap();
        assert_eq!(t.path, PathBuf::from("ytmusic:VID1"));
    }

    #[test]
    fn overlay_entries_under_a_local_id_are_not_lost() {
        let lib = Library::default();
        let mut store = PlaylistStore::default();
        let sc = PathBuf::from(sc_path("Stray"));
        store.external_tracks.insert("p".into(), vec![sc.clone()]);
        let pl = Playlist {
            id: "p".into(),
            name: "x".into(),
            tracks: vec![],
            cover_path: None,
        };
        let rows = local_playlist_tracks(&pl, &lib, &store);
        assert_eq!(rows.len(), 1);
        assert!(is_overlay_row(&store, "p", &sc));
        assert!(remove_overlay_entry(&mut store, "p", &sc));
        assert!(!store.external_tracks.contains_key("p"));
        assert!(!remove_overlay_entry(&mut store, "p", &sc));
    }

    #[test]
    fn video_ids_come_from_the_first_segment_only() {
        assert_eq!(
            yt_video_id(Path::new("ytmusic:abc:urlhex_ff")).as_deref(),
            Some("abc")
        );
        assert_eq!(
            yt_video_id(Path::new("ytmusic:abc")).as_deref(),
            Some("abc")
        );
        assert_eq!(yt_video_id(Path::new("ytmusic:")), None);
        assert_eq!(yt_video_id(Path::new("soundcloud:abc")), None);
    }

    #[test]
    fn system_shelves_are_not_editable() {
        let yt = PlaylistKind::Server(MusicService::YtMusic);
        assert!(!can_edit(yt, "LM"));
        assert!(!can_edit(yt, "VLLM"));
        assert!(can_edit(yt, "PLabc"));
        assert!(can_edit(PlaylistKind::Local, "LM"));
        assert!(can_edit(PlaylistKind::Server(MusicService::Jellyfin), "LM"));
    }

    #[test]
    fn a_local_copy_keeps_portable_entries_and_their_titles() {
        let mut store = PlaylistStore::default();
        let tracks = vec![
            file_track("ytmusic:VID1:urlhex_00", "YT"),
            file_track(&sc_path("SC"), "SC"),
            file_track("jellyfin:123", "Server-only"),
            file_track("C:/m/a.flac", "File"),
        ];
        let (id, skipped) = local_copy(&mut store, "Copy".into(), &tracks);
        assert_eq!(skipped, 1);
        let pl = store.playlists.iter().find(|p| p.id == id).unwrap();
        assert_eq!(pl.tracks.len(), 3);
        assert_eq!(store.entry_meta["ytmusic:VID1:urlhex_00"].title, "YT");
    }

    #[test]
    fn server_mode_offers_only_mixed_local_playlists() {
        let store = PlaylistStore {
            playlists: vec![
                Playlist {
                    id: "files".into(),
                    name: "f".into(),
                    tracks: vec![PathBuf::from("C:/m/a.flac")],
                    cover_path: None,
                },
                Playlist {
                    id: "mixed".into(),
                    name: "m".into(),
                    tracks: vec![PathBuf::from("ytmusic:a"), PathBuf::from(sc_path("x"))],
                    cover_path: None,
                },
            ],
            ..Default::default()
        };
        let ids = |v: Vec<&Playlist>| v.into_iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(visible_local_playlists(&store, true)), vec!["mixed"]);
        assert_eq!(
            ids(visible_local_playlists(&store, false)),
            vec!["files", "mixed"]
        );
        let mut emptied = store.clone();
        emptied.playlists[1].tracks.clear();
        assert_eq!(
            ids(visible_local_playlists(&emptied, true)),
            vec!["mixed"],
            "an emptied mixed playlist must stay reachable in server mode"
        );
    }
}
