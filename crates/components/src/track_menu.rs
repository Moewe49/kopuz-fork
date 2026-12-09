//! One shared per-track context menu.
//!
//! [`TrackMenuSpec`] describes which entries a view wants; [`build_menu_actions`]
//! turns it into an ordered list of `(TrackMenuAction, MenuAction)` pairs, so
//! dispatch matches on the enum instead of fragile positional indices.
//! [`TrackContextMenu`] renders it (wrapping [`DotsMenu`]) and handles the
//! generic actions itself; view-specific ones go through optional callbacks.
//!
//! Required contexts: `PlayerController`. Optional (feature degrades when
//! missing): `Signal<AppConfig>`, `Signal<Library>`, `NavigationController`,
//! `AddToPlaylistState`, `YtdlpPrefillUrl`.

use crate::NavigationController;
use crate::dots_menu::{DotsMenu, MENU_POS, MenuAction, set_menu_pos};
use crate::track_row::{share_to_musicbrainz, share_youtube_url};
use config::{AppConfig, MusicSource};
use dioxus::prelude::*;
use hooks::PlayerController;
use reader::models::{Album, Library, Track};
use std::collections::HashMap;

/// Number of tracks in a locally generated song radio.
const LOCAL_RADIO_LEN: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackMenuAction {
    PlayNext,
    AddToQueue,
    SongRadio,
    AddToPlaylist,
    RemoveFromPlaylist,
    /// Queue rows only: drop this entry from the play queue.
    RemoveFromQueue,
    GoToAlbum,
    GoToArtist,
    Select,
    /// Server "Download Offline" / "Remove Download" (offline cache).
    Download,
    Unfavorite,
    /// yt-dlp direct download (YouTube Music / SoundCloud, desktop only).
    DirectDownload,
    Share,
    ViewMetadata,
    Delete,
}

/// Which entries a menu shows. Build with [`TrackMenuSpec::for_track`] and
/// flip the view-specific flags.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrackMenuSpec {
    /// "Play next" + "Add to queue".
    pub has_queue: bool,
    pub can_add_to_playlist: bool,
    pub can_remove_from_playlist: bool,
    /// Queue rows: "Remove from queue".
    pub can_remove_from_queue: bool,
    pub can_go_to_album: bool,
    pub can_go_to_artist: bool,
    pub can_select: bool,
    /// Server offline-cache download toggle.
    pub can_download: bool,
    pub is_downloaded: bool,
    pub is_downloading: bool,
    pub can_unfavorite: bool,
    /// yt-dlp download URL available (see [`direct_download_url`]).
    pub can_direct_download: bool,
    pub can_view_metadata: bool,
    pub can_delete: bool,
    /// Hide "Start song radio" for tracks that cannot have one (e.g. SoundCloud
    /// tracks, which are not part of any library).
    pub hide_song_radio: bool,
}

impl TrackMenuSpec {
    /// Defaults derived from the track itself: add-to-playlist, queue entries,
    /// album/artist navigation (when known) and direct download (when supported).
    pub fn for_track(track: &Track) -> Self {
        Self {
            has_queue: true,
            can_add_to_playlist: true,
            can_go_to_album: !track.album.trim().is_empty() && !track.album_id.is_empty(),
            can_go_to_artist: !track.artist.trim().is_empty(),
            can_direct_download: direct_download_url(track).is_some(),
            hide_song_radio: server::soundcloud::is_soundcloud_path(&track.path.to_string_lossy()),
            ..Self::default()
        }
    }
}

/// Ordered `(kind, display)` pairs for a spec. The order is stable and is what
/// the user sees; the first element is how a click is dispatched.
pub fn build_menu_actions(spec: &TrackMenuSpec) -> Vec<(TrackMenuAction, MenuAction)> {
    use TrackMenuAction as A;
    let mut out: Vec<(A, MenuAction)> = Vec::new();
    if spec.has_queue {
        out.push((
            A::PlayNext,
            MenuAction::new(label("play_next", "Play Next"), "fa-solid fa-forward-step"),
        ));
        out.push((
            A::AddToQueue,
            MenuAction::new(label("add_to_queue", "Add to Queue"), "fa-solid fa-list-ul"),
        ));
    }
    if !spec.hide_song_radio {
        out.push((
            A::SongRadio,
            MenuAction::new(
                label("menu_song_radio", "Start song radio"),
                "fa-solid fa-tower-broadcast",
            ),
        ));
    }
    if spec.can_add_to_playlist {
        out.push((
            A::AddToPlaylist,
            MenuAction::new(
                label("add_to_playlist", "Add to playlist"),
                "fa-solid fa-plus",
            ),
        ));
    }
    if spec.can_remove_from_playlist {
        out.push((
            A::RemoveFromPlaylist,
            MenuAction::new(
                label("remove_from_playlist", "Remove from playlist"),
                "fa-solid fa-minus",
            ),
        ));
    }
    if spec.can_remove_from_queue {
        out.push((
            A::RemoveFromQueue,
            MenuAction::new(
                label("menu_remove_from_queue", "Remove from queue"),
                "fa-solid fa-minus",
            ),
        ));
    }
    if spec.can_go_to_album {
        out.push((
            A::GoToAlbum,
            MenuAction::new(
                label("menu_go_to_album", "Go to album"),
                "fa-solid fa-compact-disc",
            ),
        ));
    }
    if spec.can_go_to_artist {
        out.push((
            A::GoToArtist,
            MenuAction::new(
                label("menu_go_to_artist", "Go to artist"),
                "fa-solid fa-user",
            ),
        ));
    }
    if spec.can_select {
        out.push((
            A::Select,
            MenuAction::new(label("menu_select", "Select"), "fa-regular fa-square-check"),
        ));
    }
    if spec.can_download {
        let (text, icon) = if spec.is_downloading {
            ("Downloading...", "fa-solid fa-spinner fa-spin")
        } else if spec.is_downloaded {
            ("Remove Download", "fa-solid fa-trash-can")
        } else {
            ("Download Offline", "fa-solid fa-download")
        };
        let mut action = MenuAction::new(text, icon);
        if spec.is_downloaded {
            action = action.destructive();
        }
        out.push((A::Download, action));
    }
    if spec.can_unfavorite {
        out.push((
            A::Unfavorite,
            MenuAction::new(
                label("remove_from_favorites", "Remove from Favorites"),
                "fa-solid fa-heart-crack",
            ),
        ));
    }
    if spec.can_direct_download {
        out.push((
            A::DirectDownload,
            MenuAction::new(label("download_song", "Download"), "fa-solid fa-download"),
        ));
    }
    out.push((
        A::Share,
        MenuAction::new(
            label("share_musicbrainz", "Share"),
            "fa-solid fa-share-nodes",
        ),
    ));
    if spec.can_view_metadata {
        out.push((
            A::ViewMetadata,
            MenuAction::new(
                label("view_metadata", "View metadata"),
                "fa-solid fa-circle-info",
            ),
        ));
    }
    if spec.can_delete {
        out.push((
            A::Delete,
            MenuAction::new(label("delete", "Delete"), "fa-solid fa-trash").destructive(),
        ));
    }
    out
}

/// Translated label, falling back to English when the key is not translated
/// yet (the i18n lookup returns the key itself or an empty string then).
fn label(key: &str, fallback: &str) -> String {
    let text = i18n::t(key);
    if text.is_empty() || text == key {
        fallback.to_string()
    } else {
        text
    }
}

fn is_ytmusic(track: &Track) -> bool {
    track.path.to_string_lossy().starts_with("ytmusic:")
}

/// yt-dlp download URL for YouTube Music / SoundCloud tracks. `None` on mobile
/// (no yt-dlp) and for every other source.
pub fn direct_download_url(track: &Track) -> Option<String> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return None;
    }
    let path = track.path.to_string_lossy();
    if path.starts_with("ytmusic:") {
        path.split(':')
            .nth(1)
            .filter(|s| !s.is_empty())
            .map(|vid| format!("https://music.youtube.com/watch?v={vid}"))
    } else if server::soundcloud::is_soundcloud_path(&path) {
        server::soundcloud::permalink_from_path(&path)
    } else {
        None
    }
}

/// Everything the generic actions need, resolved once per render.
#[derive(Clone, Copy)]
struct MenuContexts {
    ctrl: PlayerController,
    config: Option<Signal<AppConfig>>,
    library: Option<Signal<Library>>,
    nav: Option<NavigationController>,
}

fn run_generic(action: TrackMenuAction, track: &Track, cx: MenuContexts) {
    let mut ctrl = cx.ctrl;
    match action {
        TrackMenuAction::PlayNext => ctrl.queue_play_next(vec![track.clone()]),
        TrackMenuAction::AddToQueue => ctrl.add_to_queue(vec![track.clone()]),
        TrackMenuAction::AddToPlaylist => {
            crate::add_to_playlist::request_add_to_playlist(track.clone())
        }
        TrackMenuAction::SongRadio => start_song_radio(track, cx),
        TrackMenuAction::GoToAlbum => {
            if let Some(nav) = cx.nav {
                nav.navigate_to_album(track.album_id.clone());
            }
        }
        TrackMenuAction::GoToArtist => {
            if let Some(nav) = cx.nav {
                nav.navigate_to_artist(track.artist.clone());
            }
        }
        TrackMenuAction::Share => {
            if is_ytmusic(track) {
                if let Some(vid) = track.path.to_string_lossy().split(':').nth(1) {
                    share_youtube_url(vid);
                }
            } else {
                share_to_musicbrainz(
                    track.musicbrainz_release_id.clone(),
                    track.artist.clone(),
                    track.title.clone(),
                );
            }
        }
        TrackMenuAction::DirectDownload => {
            if let (Some(url), Some(nav)) = (direct_download_url(track), cx.nav) {
                crate::soundcloud_search::open_downloads_with(
                    url,
                    nav,
                    try_consume_context::<crate::soundcloud_search::YtdlpPrefillUrl>(),
                );
            }
        }
        // View-specific actions are handled by the caller's callbacks.
        TrackMenuAction::RemoveFromPlaylist
        | TrackMenuAction::RemoveFromQueue
        | TrackMenuAction::Select
        | TrackMenuAction::Download
        | TrackMenuAction::Unfavorite
        | TrackMenuAction::ViewMetadata
        | TrackMenuAction::Delete => {}
    }
}

fn radio_empty_toast() {
    crate::toast::show_toast(label("menu_song_radio_empty", "No similar songs found"));
}

fn radio_failed_toast() {
    crate::toast::show_toast(label("menu_song_radio_failed", "Couldn't start song radio"));
}

fn start_song_radio(track: &Track, cx: MenuContexts) {
    let (Some(config), Some(library)) = (cx.config, cx.library) else {
        // A YouTube Music radio needs only the config (for the cookies).
        match (is_ytmusic(track), cx.config) {
            (true, Some(config)) => start_radio_from(track.path.clone(), config, cx.ctrl, None),
            _ => radio_failed_toast(),
        }
        return;
    };
    start_song_radio_with(track, config, library, cx.ctrl, None);
}

/// Plays a song radio seeded by `track` — the same radio as the track menu's
/// "Song radio" entry. Used where a tile click should keep the music going in
/// the song's direction instead of playing through the list the tile sits in
/// (the "For You" home rows).
///
/// `fallback` is played instead when no radio can be built (no similar songs
/// in a local library, a failed YouTube request), so the click is never lost;
/// with `None` the listener gets the usual toast.
pub fn play_song_radio(
    track: &Track,
    config: Signal<AppConfig>,
    library: Signal<Library>,
    ctrl: PlayerController,
    fallback: Option<Vec<Track>>,
) {
    start_song_radio_with(track, config, library, ctrl, fallback);
}

/// Plays `fallback` if there is one, otherwise reports `toast`.
fn play_fallback_or(mut ctrl: PlayerController, fallback: Option<Vec<Track>>, toast: fn()) {
    match fallback {
        Some(queue) if !queue.is_empty() => ctrl.play_queue_linear(queue),
        _ => toast(),
    }
}

fn start_song_radio_with(
    track: &Track,
    config: Signal<AppConfig>,
    library: Signal<Library>,
    ctrl: PlayerController,
    fallback: Option<Vec<Track>>,
) {
    if is_ytmusic(track) {
        start_radio_from(track.path.clone(), config, ctrl, fallback);
        return;
    }
    let mut ctrl = ctrl;
    let (is_server, play_counts) = {
        let cfg = config.peek();
        (
            cfg.active_source == MusicSource::Server,
            cfg.listen_counts.clone(),
        )
    };
    let queue = {
        let lib = library.peek();
        let (tracks, albums): (&[Track], &[Album]) = if is_server {
            (&lib.jellyfin_tracks, &lib.jellyfin_albums)
        } else {
            (&lib.tracks, &lib.albums)
        };
        build_local_radio(track, tracks, albums, &play_counts)
    };
    // `build` always starts with the seed, so a lone seed means no matches.
    if queue.len() <= 1 {
        play_fallback_or(ctrl, fallback, radio_empty_toast);
    } else {
        ctrl.play_queue_linear(queue);
    }
}

fn build_local_radio(
    seed: &Track,
    tracks: &[Track],
    albums: &[Album],
    play_counts: &HashMap<String, u64>,
) -> Vec<Track> {
    let rng_seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    reader::song_radio::build(seed, tracks, albums, play_counts, rng_seed, LOCAL_RADIO_LEN)
}

fn start_radio_from(
    track_path: std::path::PathBuf,
    config: Signal<AppConfig>,
    mut ctrl: PlayerController,
    fallback: Option<Vec<Track>>,
) {
    let video_id = match track_path
        .to_string_lossy()
        .split(':')
        .nth(1)
        .map(|s| s.to_string())
    {
        Some(id) if !id.is_empty() => id,
        _ => {
            play_fallback_or(ctrl, fallback, radio_failed_toast);
            return;
        }
    };
    // Mix radio works anonymously — start_mix hits /next with no auth
    // when cookies are empty. Pass whatever token we have (empty for
    // anonymous mode) instead of bailing on missing cookies.
    let cookies = config
        .peek()
        .server
        .as_ref()
        .and_then(|s| s.access_token.clone())
        .unwrap_or_default();
    let epoch = config::services::current_epoch();
    spawn(async move {
        let yt = server::ytmusic::YouTubeMusicClient::with_cookies(cookies);
        let started = yt.start_mix(&video_id).await;
        // The profile changed while the radio loaded: its queue is gone.
        if !config::services::epoch_is_current(epoch) {
            return;
        }
        match started {
            Ok(tracks) if !tracks.is_empty() => {
                ctrl.play_queue_linear(tracks.clone());
                // The radio is playing; now fetch a second opinion from the
                // artist graph and weave it into what has not been reached
                // yet. Doing this before starting playback would put several
                // seconds of MusicBrainz between a button press and any sound.
                // Dropped if the profile changes while this is fetched: the queue
                // it was meant for is gone.
                dioxus::core::spawn_forever(async move {
                    let extra = server::recommend::song_radio_companion(
                        &tracks,
                        &std::collections::HashSet::new(),
                    )
                    .await;
                    if !config::services::epoch_is_current(epoch) {
                        return;
                    }
                    let mut ctrl = ctrl;
                    ctrl.blend_into_upcoming(extra);
                });
            }
            Ok(_) => {
                eprintln!("[yt-mix] empty queue for seed {video_id}");
                play_fallback_or(ctrl, fallback, radio_empty_toast);
            }
            Err(e) => {
                eprintln!("[yt-mix] failed for seed {video_id}: {e}");
                play_fallback_or(ctrl, fallback, radio_failed_toast);
            }
        }
    });
}

/// Hold time before a touch press counts as a long-press.
const LONG_PRESS_MS: u64 = 600;
/// Window in which a second open request (native contextmenu + timer, which
/// fire within milliseconds of each other) is ignored.
const MENU_REOPEN_GUARD_MS: u64 = 300;
/// Finger travel (px) after which a touch counts as a scroll, not a press.
pub(crate) const TOUCH_SLOP_PX: f64 = 10.0;

pub(crate) fn touch_point(evt: &TouchEvent) -> Option<(f64, f64)> {
    evt.touches().first().map(|t| {
        let c = t.client_coordinates();
        (c.x, c.y)
    })
}

/// Right-click and long-press handling for rows that host a
/// [`TrackContextMenu`]. Create with [`use_menu_gestures`]; wire
/// `oncontextmenu` to `on_context_menu`, the touch events to
/// `on_touch_start` / `on_touch_move` / `on_touch_end` / `cancel`, and let the
/// row's click handler return early when `take_consumed` is true.
#[derive(Clone, Copy)]
pub struct MenuGestures {
    task: Signal<Option<dioxus::core::Task>>,
    just_opened: Signal<bool>,
    /// A long-press opened the menu; the click that follows the finger lift
    /// must not play the track or hit the backdrop.
    consumed: Signal<bool>,
    touch_origin: Signal<Option<(f64, f64)>>,
    on_open: EventHandler<()>,
}

impl MenuGestures {
    /// Opens the menu once; a duplicate request right after it is ignored
    /// (Android fires `contextmenu` on long-press in addition to our timer).
    pub fn open(mut self) {
        if *self.just_opened.peek() {
            return;
        }
        self.just_opened.set(true);
        let mut just_opened = self.just_opened;
        spawn(async move {
            utils::sleep(std::time::Duration::from_millis(MENU_REOPEN_GUARD_MS)).await;
            just_opened.set(false);
        });
        self.on_open.call(());
    }

    pub fn on_touch_start(mut self, evt: &TouchEvent) {
        self.consumed.set(false);
        self.touch_origin.set(touch_point(evt));
        self.cancel();
        let mut this = self;
        let task = spawn(async move {
            utils::sleep(std::time::Duration::from_millis(LONG_PRESS_MS)).await;
            this.consumed.set(true);
            this.open();
        });
        self.task.set(Some(task));
    }

    /// Cancels the press once the finger has travelled past the slop radius.
    pub fn on_touch_move(self, evt: &TouchEvent) {
        let (Some(origin), Some(now)) = (*self.touch_origin.peek(), touch_point(evt)) else {
            self.cancel();
            return;
        };
        if (now.0 - origin.0).hypot(now.1 - origin.1) > TOUCH_SLOP_PX {
            self.cancel();
        }
    }

    /// Cancels the timer; after a long-press, suppresses the synthesized click.
    pub fn on_touch_end(self, evt: &TouchEvent) {
        self.cancel();
        if *self.consumed.peek() {
            evt.prevent_default();
        }
    }

    pub fn cancel(mut self) {
        if let Some(task) = self.task.write().take() {
            task.cancel();
        }
    }

    /// True (once) when a click should be swallowed because it belongs to a
    /// long-press that already opened the menu.
    pub fn take_consumed(mut self) -> bool {
        let consumed = *self.consumed.peek();
        if consumed {
            self.consumed.set(false);
        }
        consumed
    }

    /// For `oncontextmenu`: suppresses the native menu and opens ours.
    pub fn on_context_menu(mut self, evt: &MouseEvent) {
        evt.prevent_default();
        set_menu_pos(evt);
        self.cancel();
        if cfg!(target_os = "android") {
            self.consumed.set(true);
        }
        self.open();
    }
}

pub fn use_menu_gestures(on_open: EventHandler<()>) -> MenuGestures {
    MenuGestures {
        task: use_signal(|| None),
        just_opened: use_signal(|| false),
        consumed: use_signal(|| false),
        touch_origin: use_signal(|| None),
        on_open,
    }
}

/// Shared per-track context menu (three-dots button + dropdown).
///
/// Generic actions (play next, queue, add to playlist via the app-wide
/// `AddToPlaylistHost` incl. "new playlist", radio, go to album/artist, share,
/// direct download) work with no callbacks. Callbacks override or supply the
/// view-specific ones; the menu closes itself after every action except
/// `on_queue` override / `on_add_to_playlist` override / `on_delete` /
/// `on_download`, whose handlers decide (they usually close it anyway).
#[component]
pub fn TrackContextMenu(
    track: Track,
    spec: TrackMenuSpec,
    is_open: bool,
    on_open: EventHandler<()>,
    on_close: EventHandler<()>,
    #[props(default)] button_class: String,
    #[props(default = "right".to_string())] anchor: String,
    on_queue: Option<EventHandler<()>>,
    on_add_to_playlist: Option<EventHandler<()>>,
    on_remove_from_playlist: Option<EventHandler<()>>,
    on_remove_from_queue: Option<EventHandler<()>>,
    on_select: Option<EventHandler<()>>,
    on_download: Option<EventHandler<()>>,
    on_unfavorite: Option<EventHandler<()>>,
    on_view_metadata: Option<EventHandler<()>>,
    on_delete: Option<EventHandler<()>>,
) -> Element {
    let cx = MenuContexts {
        ctrl: use_context::<PlayerController>(),
        config: try_consume_context::<Signal<AppConfig>>(),
        library: try_consume_context::<Signal<Library>>(),
        nav: try_consume_context::<NavigationController>(),
    };
    let entries = build_menu_actions(&spec);
    let kinds: Vec<TrackMenuAction> = entries.iter().map(|(k, _)| *k).collect();
    let actions: Vec<MenuAction> = entries.into_iter().map(|(_, a)| a).collect();

    rsx! {
        DotsMenu {
            actions,
            is_open,
            pos: if is_open { *MENU_POS.read() } else { None },
            // The three-dots button anchors the menu under itself again.
            on_open: move |_| {
                *MENU_POS.write() = None;
                on_open.call(());
            },
            on_close: move |_| {
                *MENU_POS.write() = None;
                on_close.call(());
            },
            button_class,
            anchor,
            on_action: move |idx: usize| {
                let Some(&kind) = kinds.get(idx) else { return };
                // Handlers that own closing the menu themselves.
                let delegated = match kind {
                    TrackMenuAction::AddToQueue => on_queue,
                    TrackMenuAction::AddToPlaylist => on_add_to_playlist,
                    TrackMenuAction::RemoveFromPlaylist => on_remove_from_playlist,
                    TrackMenuAction::RemoveFromQueue => on_remove_from_queue,
                    TrackMenuAction::Select => on_select,
                    TrackMenuAction::Download => on_download,
                    TrackMenuAction::Unfavorite => on_unfavorite,
                    TrackMenuAction::ViewMetadata => on_view_metadata,
                    TrackMenuAction::Delete => on_delete,
                    _ => None,
                };
                if let Some(handler) = delegated {
                    handler.call(());
                    // Delete / download keep the menu open on purpose (the
                    // caller shows a confirmation or progress); the rest close.
                    if !matches!(kind, TrackMenuAction::Delete | TrackMenuAction::Download) {
                        on_close.call(());
                    }
                    return;
                }
                run_generic(kind, &track, cx);
                on_close.call(());
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TrackMenuAction as A;

    fn kinds(spec: &TrackMenuSpec) -> Vec<A> {
        build_menu_actions(spec)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    }

    #[test]
    fn radio_is_present_for_every_spec() {
        assert!(kinds(&TrackMenuSpec::default()).contains(&A::SongRadio));
        let full = TrackMenuSpec {
            has_queue: true,
            can_add_to_playlist: true,
            can_remove_from_playlist: true,
            can_go_to_album: true,
            can_go_to_artist: true,
            can_select: true,
            can_download: true,
            can_unfavorite: true,
            can_direct_download: true,
            can_view_metadata: true,
            can_delete: true,
            ..Default::default()
        };
        assert!(kinds(&full).contains(&A::SongRadio));
    }

    #[test]
    fn remove_only_when_allowed() {
        let mut spec = TrackMenuSpec::default();
        assert!(!kinds(&spec).contains(&A::RemoveFromPlaylist));
        spec.can_remove_from_playlist = true;
        assert!(kinds(&spec).contains(&A::RemoveFromPlaylist));
    }

    #[test]
    fn remove_from_queue_only_when_allowed() {
        let mut spec = TrackMenuSpec::default();
        assert!(!kinds(&spec).contains(&A::RemoveFromQueue));
        spec.can_remove_from_queue = true;
        let k = kinds(&spec);
        assert!(k.contains(&A::RemoveFromQueue));
        assert!(!k.contains(&A::RemoveFromPlaylist));
    }

    #[test]
    fn remove_from_queue_sits_after_remove_from_playlist() {
        let spec = TrackMenuSpec {
            can_remove_from_playlist: true,
            can_remove_from_queue: true,
            can_go_to_album: true,
            ..Default::default()
        };
        let k = kinds(&spec);
        let pl = k.iter().position(|a| *a == A::RemoveFromPlaylist).unwrap();
        let q = k.iter().position(|a| *a == A::RemoveFromQueue).unwrap();
        let alb = k.iter().position(|a| *a == A::GoToAlbum).unwrap();
        assert!(pl < q && q < alb);
    }

    #[test]
    fn queue_entries_follow_has_queue() {
        let mut spec = TrackMenuSpec::default();
        assert!(!kinds(&spec).contains(&A::PlayNext));
        spec.has_queue = true;
        let k = kinds(&spec);
        assert_eq!(&k[..2], &[A::PlayNext, A::AddToQueue]);
    }

    #[test]
    fn order_is_stable_and_delete_is_last() {
        let spec = TrackMenuSpec {
            has_queue: true,
            can_add_to_playlist: true,
            can_remove_from_playlist: true,
            can_go_to_album: true,
            can_go_to_artist: true,
            can_select: true,
            can_download: true,
            can_unfavorite: true,
            can_direct_download: true,
            can_view_metadata: true,
            can_delete: true,
            ..Default::default()
        };
        assert_eq!(
            kinds(&spec),
            vec![
                A::PlayNext,
                A::AddToQueue,
                A::SongRadio,
                A::AddToPlaylist,
                A::RemoveFromPlaylist,
                A::GoToAlbum,
                A::GoToArtist,
                A::Select,
                A::Download,
                A::Unfavorite,
                A::DirectDownload,
                A::Share,
                A::ViewMetadata,
                A::Delete,
            ]
        );
        assert_eq!(kinds(&spec), kinds(&spec));
    }

    #[test]
    fn delete_and_downloaded_are_destructive() {
        let spec = TrackMenuSpec {
            can_download: true,
            is_downloaded: true,
            can_delete: true,
            ..Default::default()
        };
        let entries = build_menu_actions(&spec);
        for (kind, action) in entries {
            match kind {
                A::Delete | A::Download => assert!(action.destructive),
                _ => assert!(!action.destructive),
            }
        }
    }

    #[test]
    fn hidden_song_radio_is_not_listed() {
        let spec = TrackMenuSpec {
            hide_song_radio: true,
            ..Default::default()
        };
        assert!(!kinds(&spec).contains(&A::SongRadio));
    }

    #[test]
    fn labels_fall_back_to_english() {
        assert_eq!(label("definitely_missing_key_xyz", "Fallback"), "Fallback");
    }
}
