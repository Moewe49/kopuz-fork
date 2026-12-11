//! App-wide pieces of the smart-playlist UI that are opened from several
//! places (sidebar, Playlists page, detail header): the context menu, the
//! delete confirmation and the create/edit dialog.
//!
//! Like [`crate::playlist_menu`], callers drop a request into a global signal
//! and the single [`SmartPlaylistHost`] mounted at the app root shows it.

use config::AppConfig;
use config::smart_playlist::SmartPlaylist;
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use reader::{FavoritesStore, Library};

use crate::dots_menu::MenuAction;
use crate::smart_playlist_editor::SmartPlaylistEditor;
use crate::smart_playlist_model as model;
use crate::toast::show_toast;

const PANEL_WIDTH_PX: f64 = 232.0;
const ROW_HEIGHT_PX: f64 = 36.0;
const PANEL_PAD_PX: f64 = 16.0;

#[derive(Clone, Debug, PartialEq)]
enum EditorRequest {
    New,
    Edit(String),
}

#[derive(Clone, Debug, PartialEq)]
struct MenuRequest {
    id: String,
    x: f64,
    y: f64,
}

static SMART_EDITOR: GlobalSignal<Option<EditorRequest>> = Signal::global(|| None);
static SMART_MENU: GlobalSignal<Option<MenuRequest>> = Signal::global(|| None);
static SMART_DELETE: GlobalSignal<Option<String>> = Signal::global(|| None);

/// Open the "new smart playlist" dialog.
pub fn request_new() {
    *SMART_EDITOR.write() = Some(EditorRequest::New);
}

/// Open the editor for an existing smart playlist.
pub fn request_edit(id: &str) {
    *SMART_EDITOR.write() = Some(EditorRequest::Edit(id.to_string()));
}

/// Ask for the delete confirmation.
pub fn request_delete(id: &str) {
    *SMART_DELETE.write() = Some(id.to_string());
}

/// Open the context menu at the pointer. Use from `oncontextmenu` and buttons.
pub fn open_smart_menu(evt: &MouseEvent, id: &str) {
    evt.prevent_default();
    evt.stop_propagation();
    let c = evt.client_coordinates();
    *SMART_MENU.write() = Some(MenuRequest {
        id: id.to_string(),
        x: c.x,
        y: c.y,
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Play,
    Shuffle,
    Edit,
    Duplicate,
    Delete,
}

/// Menu entries in on-screen order.
const ACTIONS: [Action; 5] = [
    Action::Play,
    Action::Shuffle,
    Action::Edit,
    Action::Duplicate,
    Action::Delete,
];

impl Action {
    fn menu_action(self) -> MenuAction {
        let (key, icon) = match self {
            Action::Play => ("play", "fa-solid fa-play"),
            Action::Shuffle => ("shuffle_play", "fa-solid fa-shuffle"),
            Action::Edit => ("edit", "fa-solid fa-pen"),
            Action::Duplicate => ("duplicate_playlist", "fa-solid fa-copy"),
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

/// Evaluate the playlist now (fresh, never cached) and hand it to the player.
pub fn play_smart_playlist(
    id: String,
    shuffle: bool,
    mut ctrl: PlayerController,
    config: Signal<AppConfig>,
    library: Signal<Library>,
    favorites: Signal<FavoritesStore>,
) {
    spawn(async move {
        let Some(playlist) = config
            .peek()
            .smart_playlists
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return;
        };
        if model::library_source(&config.peek()) == model::LibrarySource::Unsupported {
            show_toast(i18n::t("smart_unsupported_source"));
            return;
        }
        let skips = tokio::task::spawn_blocking(model::load_skip_counts)
            .await
            .unwrap_or_default();
        let tracks = model::evaluate_playlist(
            &playlist,
            &library.peek(),
            &config.peek(),
            &favorites.peek(),
            &skips,
        );
        if tracks.is_empty() {
            show_toast(i18n::t("smart_no_matches"));
            return;
        }
        if shuffle {
            ctrl.play_queue_shuffled(tracks);
            if !*ctrl.shuffle.peek() {
                ctrl.toggle_shuffle();
            }
        } else {
            if *ctrl.shuffle.peek() {
                ctrl.toggle_shuffle();
            }
            ctrl.play_queue_linear(tracks);
        }
    });
}

/// Store a copy of `id` named "<name> (copy)".
pub fn duplicate_smart_playlist(id: &str, mut config: Signal<AppConfig>) {
    let mut conf = config.write();
    let Some(source) = conf.smart_playlists.iter().find(|p| p.id == id).cloned() else {
        return;
    };
    let name = i18n::t_with("playlist_copy_name", &[("name", source.name.clone())]);
    let copy = model::duplicate_of(
        &source,
        &conf.smart_playlists,
        name.clone(),
        model::now_millis(),
    );
    conf.smart_playlists.push(copy);
    drop(conf);
    show_toast(i18n::t_with("playlist_copied", &[("name", name)]));
}

#[component]
pub fn SmartPlaylistHost(
    config: Signal<AppConfig>,
    library: Signal<Library>,
    mut selected_playlist_id: Signal<Option<String>>,
) -> Element {
    let ctrl = use_context::<PlayerController>();
    let favorites = use_context::<Signal<FavoritesStore>>();
    let menu = SMART_MENU.read().clone();
    let editor = SMART_EDITOR.read().clone();
    let delete = SMART_DELETE.read().clone();
    // An edit request for a playlist that no longer exists shows nothing.
    let editor_state = editor.and_then(|req| match req {
        EditorRequest::New => Some((String::new(), None)),
        EditorRequest::Edit(id) => config
            .read()
            .smart_playlists
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .map(|p| (id, Some(p))),
    });

    rsx! {
        if let Some(req) = menu {
            MenuPanel {
                request: req.clone(),
                on_pick: move |action: Action| {
                    *SMART_MENU.write() = None;
                    match action {
                        Action::Play | Action::Shuffle => play_smart_playlist(
                            req.id.clone(),
                            action == Action::Shuffle,
                            ctrl,
                            config,
                            library,
                            favorites,
                        ),
                        Action::Edit => request_edit(&req.id),
                        Action::Duplicate => duplicate_smart_playlist(&req.id, config),
                        Action::Delete => request_delete(&req.id),
                    }
                },
            }
        }
        if let Some((key, editing)) = editor_state {
            SmartPlaylistEditor {
                key: "{key}",
                config,
                library,
                favorites,
                editing,
                on_close: move |_| *SMART_EDITOR.write() = None,
                on_saved: move |_| {},
            }
        }
        if let Some(id) = delete {
            DeleteDialog { key: "{id}", id, config, selected_playlist_id }
        }
    }
}

#[component]
fn MenuPanel(request: MenuRequest, on_pick: EventHandler<Action>) -> Element {
    let panel_height = ACTIONS.len() as f64 * ROW_HEIGHT_PX + PANEL_PAD_PX;
    let (x, y) = (request.x, request.y);
    let style = format!(
        "left: max(8px, min({x}px, calc(100vw - {PANEL_WIDTH_PX}px))); top: max(8px, min({y}px, calc(100vh - {panel_height}px)));"
    );
    rsx! {
        div {
            class: "fixed inset-0 z-[60]",
            onclick: move |_| *SMART_MENU.write() = None,
            oncontextmenu: move |evt| {
                evt.prevent_default();
                *SMART_MENU.write() = None;
            },
        }
        div {
            class: "fixed z-[61] min-w-52 bg-neutral-900 border border-white/10 rounded-lg py-1 shadow-xl dots-menu-panel outline-none",
            style: "{style}",
            role: "menu",
            tabindex: "-1",
            onmounted: move |evt| async move {
                let _ = evt.set_focus(true).await;
            },
            onkeydown: move |evt| {
                if evt.key() == Key::Escape {
                    evt.stop_propagation();
                    *SMART_MENU.write() = None;
                }
            },
            onclick: move |evt| evt.stop_propagation(),
            oncontextmenu: move |evt| evt.prevent_default(),
            for action in ACTIONS {
                {
                    let entry = action.menu_action();
                    rsx! {
                        div { key: "{entry.label}",
                        if action == Action::Delete {
                            div { class: "my-1 border-t border-white/10" }
                        }
                        button {
                            role: "menuitem",
                            class: if entry.destructive {
                                "w-full text-left px-4 py-2 text-sm text-red-400 hover:text-red-300 hover:bg-white/10 flex items-center gap-2.5 transition-colors whitespace-nowrap"
                            } else {
                                "w-full text-left px-4 py-2 text-sm text-white hover:bg-white/10 flex items-center gap-2.5 transition-colors whitespace-nowrap"
                            },
                            onclick: move |_| on_pick.call(action),
                            i { class: "{entry.icon} w-4 text-center opacity-80" }
                            "{entry.label}"
                        }
                        }
                    }
                }
            }
        }
    }
}

fn close_delete() {
    *SMART_DELETE.write() = None;
}

#[component]
fn DeleteDialog(
    id: String,
    mut config: Signal<AppConfig>,
    mut selected_playlist_id: Signal<Option<String>>,
) -> Element {
    let name = config
        .peek()
        .smart_playlists
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.clone())
        .unwrap_or_default();
    let deleted_name = name.clone();
    let confirm = move |_| {
        // Leave the playlist's page before it disappears.
        if selected_playlist_id.peek().as_deref() == Some(id.as_str()) {
            selected_playlist_id.set(None);
        }
        config.write().smart_playlists.retain(|p| p.id != id);
        close_delete();
        show_toast(i18n::t_with(
            "playlist_deleted",
            &[("name", deleted_name.clone())],
        ));
    };
    rsx! {
        div {
            class: "fixed inset-0 bg-black/70 flex items-center justify-center z-[70]",
            onclick: move |_| close_delete(),
            div {
                class: "bg-neutral-900 border border-white/10 rounded-xl p-5 max-w-sm w-full mx-4 shadow-2xl",
                onclick: move |e| e.stop_propagation(),
                h3 { class: "text-lg font-semibold text-white mb-1", "{i18n::t(\"delete_playlist\")}" }
                p { class: "text-sm text-white/60 mb-2",
                    "{i18n::t_with(\"delete_playlist_confirm\", &[(\"name\", name.clone())])}"
                }
                div { class: "flex justify-end gap-2 mt-4",
                    button {
                        class: "px-4 py-2 rounded-lg bg-white/10 hover:bg-white/20 text-white text-sm transition-colors",
                        onclick: move |_| close_delete(),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-4 py-2 rounded-lg bg-red-500/90 hover:bg-red-500 text-white text-sm font-medium transition-colors",
                        onclick: confirm,
                        i { class: "fa-solid fa-trash mr-1.5" }
                        "{i18n::t(\"delete\")}"
                    }
                }
            }
        }
    }
}

/// One-line description of a smart playlist: "All of 3 rules".
pub fn summary(p: &SmartPlaylist) -> String {
    let mode = match p.match_mode {
        config::smart_playlist::MatchMode::All => i18n::t("smart_summary_all"),
        config::smart_playlist::MatchMode::Any => i18n::t("smart_summary_any"),
    };
    i18n::t_with(
        "smart_summary",
        &[("mode", mode), ("count", p.rules.len().to_string())],
    )
}
