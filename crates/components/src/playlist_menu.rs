//! The one context menu for a playlist, wherever it is shown.
//!
//! Right-click a playlist in the sidebar, on the Playlists page, or press the
//! "more" button in a playlist's header: they all drop a [`MenuRequest`] into
//! [`PLAYLIST_MENU`], and the single [`PlaylistMenuHost`] mounted at the app
//! root shows the menu and runs the action. The menu offers exactly what the
//! playlist supports — a local playlist can be moved into a folder, a server
//! playlist can be downloaded, YT Music's own shelves can't be renamed — so
//! the same code path serves local, YouTube Music, Jellyfin and Subsonic
//! playlists, mixed ones included.

use config::{AppConfig, MusicSource};
use dioxus::document::eval;
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use reader::models::Track;
use reader::{Library, PlaylistStore};

use crate::dots_menu::MenuAction;
use crate::folder_picker::FolderPickerModal;
use crate::playlist_ops::{self, PlaylistKind, ServerCtx};
use crate::toast::show_toast;

const PANEL_WIDTH_PX: f64 = 248.0;
const ROW_HEIGHT_PX: f64 = 36.0;
const PANEL_PAD_PX: f64 = 16.0;

/// A request to open the menu for `playlist_id` at viewport position (x, y).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRequest {
    pub playlist_id: String,
    pub x: f64,
    pub y: f64,
    /// The folder the playlist was shown in, for "Remove from folder".
    pub folder_id: Option<String>,
}

pub static PLAYLIST_MENU: GlobalSignal<Option<MenuRequest>> = Signal::global(|| None);

#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    Rename(String),
    Delete(String),
    MoveToFolder(String),
}

static PLAYLIST_DIALOG: GlobalSignal<Option<Dialog>> = Signal::global(|| None);

/// Open the menu at the pointer. Use from `oncontextmenu` and from buttons.
pub fn open_playlist_menu(evt: &MouseEvent, playlist_id: &str, folder_id: Option<String>) {
    evt.prevent_default();
    evt.stop_propagation();
    let c = evt.client_coordinates();
    *PLAYLIST_MENU.write() = Some(MenuRequest {
        playlist_id: playlist_id.to_string(),
        x: c.x,
        y: c.y,
        folder_id,
    });
}

/// Ask for the rename dialog directly (e.g. from a header button).
pub fn request_rename(playlist_id: &str) {
    *PLAYLIST_DIALOG.write() = Some(Dialog::Rename(playlist_id.to_string()));
}

/// Ask for the delete confirmation directly.
pub fn request_delete(playlist_id: &str) {
    *PLAYLIST_DIALOG.write() = Some(Dialog::Delete(playlist_id.to_string()));
}

/// What the menu can do. Order here is the order on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Play,
    Shuffle,
    PlayNext,
    AddToQueue,
    Rename,
    ChangeCover,
    MoveToFolder,
    RemoveFromFolder,
    Duplicate,
    Download,
    Delete,
}

impl Action {
    fn menu_action(self) -> MenuAction {
        let (key, icon) = match self {
            Action::Play => ("play", "fa-solid fa-play"),
            Action::Shuffle => ("shuffle_play", "fa-solid fa-shuffle"),
            Action::PlayNext => ("play_next", "fa-solid fa-forward"),
            Action::AddToQueue => ("add_to_queue", "fa-solid fa-list"),
            Action::Rename => ("rename_playlist", "fa-solid fa-pen"),
            Action::ChangeCover => ("change_playlist_cover", "fa-solid fa-image"),
            Action::MoveToFolder => ("move_to_folder", "fa-solid fa-folder-open"),
            Action::RemoveFromFolder => ("remove_from_folder", "fa-solid fa-folder-minus"),
            Action::Duplicate => ("duplicate_playlist", "fa-solid fa-copy"),
            Action::Download => ("download_playlist", "fa-solid fa-download"),
            Action::Delete => ("delete_playlist", "fa-solid fa-trash"),
        };
        let a = MenuAction::new(i18n::t(key), icon);
        if self == Action::Delete {
            a.destructive()
        } else {
            a
        }
    }
}

/// Facts about a playlist that decide which actions apply.
#[derive(Clone, Copy, Debug)]
struct Caps {
    kind: PlaylistKind,
    editable: bool,
    in_folder: bool,
    local_mode: bool,
    can_download: bool,
    can_pick_cover: bool,
}

fn actions_for(caps: Caps) -> Vec<Action> {
    let mut out = vec![
        Action::Play,
        Action::Shuffle,
        Action::PlayNext,
        Action::AddToQueue,
    ];
    if caps.editable {
        out.push(Action::Rename);
    }
    if caps.can_pick_cover {
        out.push(Action::ChangeCover);
    }
    // Folders are a local-mode feature: the server page has no folder view.
    if caps.kind == PlaylistKind::Local && caps.local_mode {
        out.push(Action::MoveToFolder);
        if caps.in_folder {
            out.push(Action::RemoveFromFolder);
        }
    }
    // Jellyfin/Subsonic entries only play from their server, so a local copy
    // of those would be useless; local and YouTube ones copy fine.
    if matches!(
        caps.kind,
        PlaylistKind::Local | PlaylistKind::Server(config::MusicService::YtMusic)
    ) {
        out.push(Action::Duplicate);
    }
    if caps.can_download && matches!(caps.kind, PlaylistKind::Server(_)) {
        out.push(Action::Download);
    }
    if caps.editable {
        out.push(Action::Delete);
    }
    out
}

const CAN_PICK_FILES: bool = cfg!(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
));

#[component]
pub fn PlaylistMenuHost(
    config: Signal<AppConfig>,
    playlist_store: Signal<PlaylistStore>,
    library: Signal<Library>,
    selected_playlist_id: Signal<Option<String>>,
    /// Queues a server playlist for offline download (lives in `pages`).
    on_download: Option<EventHandler<String>>,
) -> Element {
    let ctrl = use_context::<PlayerController>();
    let request = PLAYLIST_MENU.read().clone();
    let dialog = PLAYLIST_DIALOG.read().clone();

    let menu = request.and_then(|req| {
        let store = playlist_store.read();
        let conf = config.read();
        let kind = playlist_ops::playlist_kind(&store, &conf, &req.playlist_id)?;
        let caps = Caps {
            kind,
            editable: playlist_ops::can_edit(kind, &req.playlist_id),
            in_folder: req.folder_id.is_some(),
            local_mode: conf.active_source == MusicSource::Local,
            can_download: on_download.is_some(),
            can_pick_cover: CAN_PICK_FILES,
        };
        Some((req, actions_for(caps)))
    });

    rsx! {
        if let Some((req, actions)) = menu {
            MenuPanel {
                request: req.clone(),
                labels: actions.iter().map(|a| a.menu_action()).collect::<Vec<_>>(),
                on_pick: move |idx: usize| {
                    *PLAYLIST_MENU.write() = None;
                    if let Some(action) = actions.get(idx) {
                        run_action(
                            *action,
                            &req,
                            ctrl,
                            config,
                            playlist_store,
                            library,
                            on_download,
                        );
                    }
                },
            }
        }
        match dialog {
            Some(Dialog::Rename(id)) => rsx! {
                RenameDialog { key: "{id}", playlist_id: id.clone(), config, playlist_store }
            },
            Some(Dialog::Delete(id)) => rsx! {
                DeleteDialog {
                    key: "{id}",
                    playlist_id: id.clone(),
                    config,
                    playlist_store,
                    selected_playlist_id,
                }
            },
            Some(Dialog::MoveToFolder(id)) => rsx! {
                FolderPickerModal {
                    playlist_store,
                    playlist_id: id,
                    on_close: move |_| *PLAYLIST_DIALOG.write() = None,
                }
            },
            None => rsx! {},
        }
    }
}

fn run_action(
    action: Action,
    req: &MenuRequest,
    ctrl: PlayerController,
    config: Signal<AppConfig>,
    mut playlist_store: Signal<PlaylistStore>,
    library: Signal<Library>,
    on_download: Option<EventHandler<String>>,
) {
    let id = req.playlist_id.clone();
    match action {
        Action::Play | Action::Shuffle | Action::PlayNext | Action::AddToQueue => {
            play_action(action, id, ctrl, config, playlist_store, library);
        }
        Action::Rename => request_rename(&id),
        Action::Delete => request_delete(&id),
        Action::MoveToFolder => *PLAYLIST_DIALOG.write() = Some(Dialog::MoveToFolder(id)),
        Action::RemoveFromFolder => {
            if let Some(fid) = &req.folder_id {
                let mut store = playlist_store.write();
                if let Some(f) = store.folders.iter_mut().find(|f| f.id == *fid) {
                    f.playlist_ids.retain(|p| *p != id);
                }
            }
        }
        Action::ChangeCover => pick_playlist_cover(id, config, playlist_store),
        Action::Duplicate => duplicate(id, config, playlist_store, library),
        Action::Download => {
            if let Some(h) = on_download {
                h.call(id);
            }
        }
    }
}

/// Load the playlist's tracks (a network call for server playlists) and hand
/// them to the player.
fn play_action(
    action: Action,
    id: String,
    mut ctrl: PlayerController,
    config: Signal<AppConfig>,
    playlist_store: Signal<PlaylistStore>,
    library: Signal<Library>,
) {
    spawn(async move {
        let loaded = {
            let store = playlist_store.peek().clone();
            let lib = library.peek().clone();
            let conf = config.peek().clone();
            playlist_ops::load_tracks(&store, &lib, &conf, &id).await
        };
        let tracks: Vec<Track> = match loaded {
            Ok(t) if t.is_empty() => {
                show_toast(i18n::t("playlist_is_empty"));
                return;
            }
            Ok(t) => t,
            Err(e) => {
                show_toast(i18n::t_with("playlist_load_failed", &[("error", e)]));
                return;
            }
        };
        let count = tracks.len().to_string();
        match action {
            Action::Play => {
                if *ctrl.shuffle.peek() {
                    ctrl.toggle_shuffle();
                }
                ctrl.play_queue_linear(tracks);
            }
            Action::Shuffle => {
                ctrl.play_queue_shuffled(tracks);
                if !*ctrl.shuffle.peek() {
                    ctrl.toggle_shuffle();
                }
            }
            Action::PlayNext => {
                ctrl.queue_play_next(tracks);
                show_toast(i18n::t_with("playlist_playing_next", &[("count", count)]));
            }
            _ => {
                ctrl.add_to_queue(tracks);
                show_toast(i18n::t_with("playlist_added_to_queue", &[("count", count)]));
            }
        }
    });
}

fn duplicate(
    id: String,
    config: Signal<AppConfig>,
    mut playlist_store: Signal<PlaylistStore>,
    library: Signal<Library>,
) {
    spawn(async move {
        let name = crate::playlist_add::playlist_name(&playlist_store.peek(), &id);
        let loaded = {
            let store = playlist_store.peek().clone();
            let lib = library.peek().clone();
            let conf = config.peek().clone();
            playlist_ops::load_tracks(&store, &lib, &conf, &id).await
        };
        let tracks = match loaded {
            Ok(t) => t,
            Err(e) => {
                show_toast(i18n::t_with("playlist_load_failed", &[("error", e)]));
                return;
            }
        };
        // A local playlist copies its stored paths verbatim (files included);
        // anything else copies what the server returned.
        let copy_name = i18n::t_with("playlist_copy_name", &[("name", name)]);
        let mut store = playlist_store.write();
        let skipped = if let Some(src) = store.playlists.iter().find(|p| p.id == id).cloned() {
            store.playlists.push(reader::models::Playlist {
                id: uuid::Uuid::new_v4().to_string(),
                name: copy_name.clone(),
                tracks: src.tracks,
                cover_path: src.cover_path,
            });
            if let Some(overlay) = store.external_tracks.get(&id).cloned()
                && let Some(new) = store.playlists.last_mut()
            {
                new.tracks.extend(overlay);
            }
            0
        } else {
            playlist_ops::local_copy(&mut store, copy_name.clone(), &tracks).1
        };
        drop(store);
        let mut msg = i18n::t_with("playlist_copied", &[("name", copy_name)]);
        if skipped > 0 {
            msg.push(' ');
            msg.push_str(&i18n::t_with(
                "playlist_copy_skipped",
                &[("count", skipped.to_string())],
            ));
        }
        show_toast(msg);
    });
}

/// Let the user pick an image as the playlist's cover. Jellyfin also gets the
/// image uploaded; every other kind keeps it as a local override.
pub fn pick_playlist_cover(
    id: String,
    config: Signal<AppConfig>,
    mut playlist_store: Signal<PlaylistStore>,
) {
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        not(target_os = "ios")
    ))]
    spawn(async move {
        let Some(file) = rfd::AsyncFileDialog::new()
            .add_filter("Images", &["jpg", "jpeg", "png", "webp"])
            .pick_file()
            .await
        else {
            return;
        };
        let path = file.path().to_path_buf();
        let is_jellyfin = matches!(
            playlist_ops::playlist_kind(&playlist_store.peek(), &config.peek(), &id),
            Some(PlaylistKind::Server(config::MusicService::Jellyfin))
        );
        let ctx = ServerCtx::from_config(&config.peek());
        if is_jellyfin
            && let Some(ctx) = ctx
            && let Ok(bytes) = std::fs::read(&path)
        {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            let ct = if ext == "png" {
                "image/png"
            } else {
                "image/jpeg"
            };
            let remote = server::jellyfin::JellyfinClient::new(
                &ctx.url,
                Some(&ctx.token),
                &ctx.device_id,
                Some(&ctx.user_id),
            );
            if let Err(e) = remote.set_playlist_image(&id, bytes, ct).await {
                show_toast(e);
            }
        }
        let mut store = playlist_store.write();
        if let Some(p) = store.playlists.iter_mut().find(|p| p.id == id) {
            p.cover_path = Some(path);
        } else if let Some(p) = store.jellyfin_playlists.iter_mut().find(|p| p.id == id) {
            p.cover_path = Some(path);
        }
    });
    #[cfg(not(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        not(target_os = "ios")
    )))]
    {
        let _ = (id, config, playlist_store);
    }
}

#[component]
fn MenuPanel(
    request: MenuRequest,
    labels: Vec<MenuAction>,
    on_pick: EventHandler<usize>,
) -> Element {
    let panel_height = labels.len() as f64 * ROW_HEIGHT_PX + PANEL_PAD_PX;
    let (x, y) = (request.x, request.y);
    let style = format!(
        "left: max(8px, min({x}px, calc(100vw - {PANEL_WIDTH_PX}px))); top: max(8px, min({y}px, calc(100vh - {panel_height}px)));"
    );
    // Separators after the queue group and before the destructive entry.
    let queue_group_end = 3;
    let last = labels.len().saturating_sub(1);
    let last_is_destructive = labels.last().is_some_and(|a| a.destructive);

    rsx! {
        div {
            class: "fixed inset-0 z-[60]",
            onclick: move |_| *PLAYLIST_MENU.write() = None,
            // Right-click elsewhere closes this menu and replays the click on
            // whatever is underneath, so the next playlist's menu opens there.
            oncontextmenu: move |evt| {
                evt.prevent_default();
                let c = evt.client_coordinates();
                *PLAYLIST_MENU.write() = None;
                let _ = eval(&format!(
                    "setTimeout(() => {{ const el = document.elementFromPoint({x}, {y}); if (el) el.dispatchEvent(new MouseEvent('contextmenu', {{ bubbles: true, cancelable: true, clientX: {x}, clientY: {y}, button: 2, view: window }})); }}, 50);",
                    x = c.x,
                    y = c.y
                ));
            },
        }
        div {
            class: "fixed z-[61] min-w-52 bg-neutral-900 border border-white/10 rounded-lg py-1 shadow-xl dots-menu-panel outline-none",
            style: "{style}",
            role: "menu",
            // Focused on open so Escape closes it.
            tabindex: "-1",
            onmounted: move |evt| async move {
                let _ = evt.set_focus(true).await;
            },
            onkeydown: move |evt| {
                if evt.key() == Key::Escape {
                    evt.stop_propagation();
                    *PLAYLIST_MENU.write() = None;
                }
            },
            onclick: move |evt| evt.stop_propagation(),
            oncontextmenu: move |evt| evt.prevent_default(),
            for (idx, action) in labels.into_iter().enumerate() {
                div { key: "{idx}",
                if (idx == queue_group_end + 1 && idx <= last)
                    || (idx == last && last_is_destructive && idx > queue_group_end + 1)
                {
                    div { class: "my-1 border-t border-white/10" }
                }
                button {
                    role: "menuitem",
                    class: if action.destructive {
                        "w-full text-left px-4 py-2 text-sm text-red-400 hover:text-red-300 hover:bg-white/10 flex items-center gap-2.5 transition-colors whitespace-nowrap"
                    } else {
                        "w-full text-left px-4 py-2 text-sm text-white hover:bg-white/10 flex items-center gap-2.5 transition-colors whitespace-nowrap"
                    },
                    onclick: move |_| on_pick.call(idx),
                    i { class: "{action.icon} w-4 text-center opacity-80" }
                    "{action.label}"
                }
                }
            }
        }
    }
}

fn close_dialog() {
    *PLAYLIST_DIALOG.write() = None;
}

#[component]
fn RenameDialog(
    playlist_id: String,
    config: Signal<AppConfig>,
    mut playlist_store: Signal<PlaylistStore>,
) -> Element {
    let initial = crate::playlist_add::playlist_name(&playlist_store.peek(), &playlist_id);
    let mut name = use_signal(move || initial);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let id = playlist_id.clone();

    let save = use_callback(move |_: ()| {
        let new_name = name.peek().trim().to_string();
        if new_name.is_empty() || *busy.peek() {
            return;
        }
        let Some(kind) = playlist_ops::playlist_kind(&playlist_store.peek(), &config.peek(), &id)
        else {
            close_dialog();
            return;
        };
        let id = id.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let ctx = ServerCtx::from_config(&config.peek());
            // Server first: a name that only changed locally would snap back
            // on the next sync and look like the rename never worked.
            match playlist_ops::rename_remote(ctx.as_ref(), kind, &id, &new_name).await {
                Ok(()) => {
                    playlist_store.write().rename_playlist(&id, &new_name);
                    close_dialog();
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });

    rsx! {
        div {
            class: "fixed inset-0 bg-black/70 flex items-center justify-center z-[70]",
            onclick: move |_| close_dialog(),
            div {
                class: "bg-neutral-900 border border-white/10 rounded-2xl p-6 w-80 shadow-2xl",
                onclick: move |evt| evt.stop_propagation(),
                h2 { class: "text-lg font-bold text-white mb-4", "{i18n::t(\"rename_playlist\")}" }
                input {
                    class: "w-full bg-white/5 border border-white/10 rounded-lg px-3 py-2 text-sm text-white placeholder-slate-500 focus:outline-none focus:border-indigo-500 mb-3",
                    value: "{name}",
                    autofocus: true,
                    onmounted: move |evt| async move {
                        let _ = evt.set_focus(true).await;
                    },
                    oninput: move |evt| name.set(evt.value()),
                    onkeydown: move |evt| {
                        evt.stop_propagation();
                        match evt.key() {
                            Key::Enter => save.call(()),
                            Key::Escape => close_dialog(),
                            _ => {}
                        }
                    },
                }
                if let Some(err) = error.read().clone() {
                    p { class: "text-xs text-rose-300 mb-3 break-words",
                        i { class: "fa-solid fa-triangle-exclamation mr-1" }
                        "{err}"
                    }
                }
                div { class: "flex justify-end gap-2",
                    button {
                        class: "px-3 py-2 rounded-lg text-sm text-slate-400 hover:text-white hover:bg-white/10 transition-colors",
                        onclick: move |_| close_dialog(),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-3 py-2 bg-white text-black rounded-lg text-sm font-medium hover:bg-slate-200 transition-colors disabled:opacity-50 disabled:cursor-not-allowed",
                        disabled: name.read().trim().is_empty() || busy(),
                        onclick: move |_| save.call(()),
                        if busy() {
                            i { class: "fa-solid fa-arrows-rotate fa-spin mr-1.5" }
                        }
                        "{i18n::t(\"save\")}"
                    }
                }
            }
        }
    }
}

#[component]
fn DeleteDialog(
    playlist_id: String,
    config: Signal<AppConfig>,
    mut playlist_store: Signal<PlaylistStore>,
    mut selected_playlist_id: Signal<Option<String>>,
) -> Element {
    let name = crate::playlist_add::playlist_name(&playlist_store.peek(), &playlist_id);
    let kind = playlist_ops::playlist_kind(&playlist_store.peek(), &config.peek(), &playlist_id);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let server_note = match kind {
        Some(PlaylistKind::Server(service)) => Some(i18n::t_with(
            "delete_playlist_server_note",
            &[("service", service.display_name().to_string())],
        )),
        _ => None,
    };
    let id = playlist_id.clone();
    let deleted_name = name.clone();

    let confirm = move |_| {
        let Some(kind) = kind else {
            close_dialog();
            return;
        };
        let id = id.clone();
        let deleted_name = deleted_name.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let ctx = ServerCtx::from_config(&config.peek());
            // Server first; drop it locally only once the server agreed, or a
            // failed delete would reappear on the next refresh.
            match playlist_ops::delete_remote(ctx.as_ref(), kind, &id).await {
                Ok(()) => {
                    // Leave the playlist's page before it disappears, so its
                    // detail view never renders a missing playlist.
                    if selected_playlist_id.peek().as_deref() == Some(id.as_str()) {
                        selected_playlist_id.set(None);
                    }
                    playlist_store.write().remove_playlist(&id);
                    close_dialog();
                    show_toast(i18n::t_with("playlist_deleted", &[("name", deleted_name)]));
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    };

    rsx! {
        div {
            class: "fixed inset-0 bg-black/70 flex items-center justify-center z-[70]",
            onclick: move |_| if !busy() { close_dialog() },
            div {
                class: "bg-neutral-900 border border-white/10 rounded-xl p-5 max-w-sm w-full mx-4 shadow-2xl",
                onclick: move |e| e.stop_propagation(),
                h3 { class: "text-lg font-semibold text-white mb-1", "{i18n::t(\"delete_playlist\")}" }
                p { class: "text-sm text-white/60 mb-2",
                    "{i18n::t_with(\"delete_playlist_confirm\", &[(\"name\", name.clone())])}"
                }
                if let Some(note) = server_note {
                    p { class: "text-xs text-amber-300/80 mb-3",
                        i { class: "fa-solid fa-cloud mr-1" }
                        "{note}"
                    }
                }
                if let Some(err) = error.read().clone() {
                    p { class: "text-xs text-rose-300 mb-3 break-words",
                        i { class: "fa-solid fa-triangle-exclamation mr-1" }
                        "{err}"
                    }
                }
                div { class: "flex justify-end gap-2 mt-4",
                    button {
                        class: "px-4 py-2 rounded-lg bg-white/10 hover:bg-white/20 text-white text-sm transition-colors disabled:opacity-50",
                        disabled: busy(),
                        onclick: move |_| close_dialog(),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-4 py-2 rounded-lg bg-red-500/90 hover:bg-red-500 text-white text-sm font-medium transition-colors disabled:opacity-50",
                        disabled: busy(),
                        onclick: confirm,
                        if busy() {
                            i { class: "fa-solid fa-arrows-rotate fa-spin mr-1.5" }
                        } else {
                            i { class: "fa-solid fa-trash mr-1.5" }
                        }
                        "{i18n::t(\"delete\")}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::MusicService;

    fn caps(kind: PlaylistKind) -> Caps {
        Caps {
            kind,
            editable: true,
            in_folder: false,
            local_mode: true,
            can_download: true,
            can_pick_cover: true,
        }
    }

    #[test]
    fn every_playlist_can_be_played_queued_renamed_and_deleted() {
        for kind in [
            PlaylistKind::Local,
            PlaylistKind::Server(MusicService::YtMusic),
            PlaylistKind::Server(MusicService::Jellyfin),
            PlaylistKind::Server(MusicService::Subsonic),
        ] {
            let a = actions_for(caps(kind));
            for must in [
                Action::Play,
                Action::Shuffle,
                Action::PlayNext,
                Action::AddToQueue,
                Action::Rename,
                Action::Delete,
            ] {
                assert!(a.contains(&must), "{kind:?} lacks {must:?}");
            }
            assert_eq!(a.last(), Some(&Action::Delete), "delete goes last");
        }
    }

    #[test]
    fn folders_only_for_local_playlists_in_local_mode() {
        let mut c = caps(PlaylistKind::Local);
        c.in_folder = true;
        let a = actions_for(c);
        assert!(a.contains(&Action::MoveToFolder) && a.contains(&Action::RemoveFromFolder));
        c.local_mode = false;
        assert!(!actions_for(c).contains(&Action::MoveToFolder));
        assert!(
            !actions_for(caps(PlaylistKind::Server(MusicService::YtMusic)))
                .contains(&Action::MoveToFolder)
        );
    }

    #[test]
    fn download_only_for_server_playlists_and_duplicate_not_for_server_only_entries() {
        assert!(!actions_for(caps(PlaylistKind::Local)).contains(&Action::Download));
        assert!(
            actions_for(caps(PlaylistKind::Server(MusicService::Jellyfin)))
                .contains(&Action::Download)
        );
        assert!(
            !actions_for(caps(PlaylistKind::Server(MusicService::Jellyfin)))
                .contains(&Action::Duplicate)
        );
        assert!(
            actions_for(caps(PlaylistKind::Server(MusicService::YtMusic)))
                .contains(&Action::Duplicate)
        );
    }

    #[test]
    fn system_shelves_keep_playback_but_lose_rename_and_delete() {
        let mut c = caps(PlaylistKind::Server(MusicService::YtMusic));
        c.editable = false;
        let a = actions_for(c);
        assert!(a.contains(&Action::Play));
        assert!(!a.contains(&Action::Rename) && !a.contains(&Action::Delete));
    }
}
