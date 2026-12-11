use components::dots_menu::{DotsMenu, MenuAction};
use dioxus::prelude::*;
use reader::{Library, PlaylistStore};

/// Deletes the files of every track belonging to `album_id` and drops the
/// matching library entries. Tracks whose file could not be removed stay in the
/// library (a file that is already gone counts as removed). Returns the number
/// of files that could not be deleted.
pub fn delete_album_from_disk(library: &mut Library, album_id: &str) -> usize {
    let mut removed = std::collections::HashSet::new();
    let mut failed = 0;
    for track in library.tracks.iter().filter(|t| t.album_id == album_id) {
        match std::fs::remove_file(&track.path) {
            Ok(()) => {
                removed.insert(track.path.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                removed.insert(track.path.clone());
            }
            Err(_) => failed += 1,
        }
    }
    library
        .tracks
        .retain(|t| !(t.album_id == album_id && removed.contains(&t.path)));
    if !library.tracks.iter().any(|t| t.album_id == album_id) {
        library.albums.retain(|a| a.id != album_id);
    }
    failed
}

/// Runs the delete and shows a toast if any file survived.
pub fn confirm_delete_album(mut library: Signal<Library>, album_id: &str) {
    let failed = delete_album_from_disk(&mut library.write(), album_id);
    if failed > 0 {
        components::toast::show_toast(i18n::t_with(
            "delete_album_failed",
            &[("count", failed.to_string())],
        ));
    }
}

/// Modal asking the user to confirm a destructive action.
#[component]
pub fn ConfirmDialog(
    title: String,
    message: String,
    on_confirm: EventHandler<()>,
    on_cancel: EventHandler<()>,
) -> Element {
    rsx! {
        div {
            class: "overlay",
            onclick: move |_| on_cancel.call(()),
            div {
                class: "bg-neutral-900 border border-white/10 rounded-xl p-5 max-w-sm w-full mx-4 shadow-2xl",
                onclick: move |e| e.stop_propagation(),
                h3 { class: "text-lg font-semibold text-white mb-1", "{title}" }
                p { class: "text-sm text-white/60 mb-4 break-words", "{message}" }
                div { class: "flex justify-end gap-2",
                    button {
                        class: "px-4 py-2 rounded-lg bg-white/10 hover:bg-white/20 text-white text-sm transition-colors",
                        onclick: move |_| on_cancel.call(()),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-4 py-2 rounded-lg bg-red-500/90 hover:bg-red-500 text-white text-sm font-medium transition-colors",
                        onclick: move |_| on_confirm.call(()),
                        "{i18n::t(\"delete\")}"
                    }
                }
            }
        }
    }
}

#[component]
pub fn LocalAlbum(
    library: Signal<Library>,
    album_id: Signal<String>,
    playlist_store: Signal<PlaylistStore>,
    mut queue: Signal<Vec<reader::models::Track>>,
    mut open_album_menu: Signal<Option<String>>,
    mut show_album_playlist_modal: Signal<bool>,
    mut pending_album_id_for_playlist: Signal<Option<String>>,
) -> Element {
    let local_albums = use_memo(move || {
        let mut albums = library.read().albums.clone();
        albums.sort_by(|a, b| {
            a.title
                .trim()
                .to_lowercase()
                .cmp(&b.title.trim().to_lowercase())
        });

        let mut unique_albums = Vec::new();
        let mut seen_titles = std::collections::HashSet::new();
        for album in albums {
            let title_key = (
                album.title.trim().to_lowercase(),
                album.artist.trim().to_lowercase(),
            );
            if seen_titles.insert(title_key) {
                unique_albums.push(album);
            }
        }
        unique_albums
    });

    let mut ctrl = use_context::<hooks::use_player_controller::PlayerController>();
    // (album id, title) awaiting delete confirmation.
    let mut pending_delete = use_signal(|| None::<(String, String)>);

    let add_all_to_queue_text = i18n::t("add_all_to_queue");
    let add_all_to_playlist_text = i18n::t("add_all_to_playlist");
    let delete_album_text = i18n::t("delete_album");

    let album_menu_actions = vec![
        MenuAction::new(add_all_to_queue_text.as_str(), "fa-solid fa-list-ul"),
        MenuAction::new(add_all_to_playlist_text.as_str(), "fa-solid fa-plus"),
        MenuAction::new(delete_album_text.as_str(), "fa-solid fa-trash").destructive(),
    ];

    rsx! {
        div {
            if let Some((del_id, del_title)) = pending_delete() {
                ConfirmDialog {
                    title: i18n::t("delete_album"),
                    message: i18n::t_with("delete_album_confirm", &[("name", del_title)]),
                    on_cancel: move |_| pending_delete.set(None),
                    on_confirm: move |_| {
                        confirm_delete_album(library, &del_id);
                        pending_delete.set(None);
                    },
                }
            }
            if local_albums().is_empty() {
                p { class: "text-slate-500", "{i18n::t(\"no_albums_found\")}" }
            } else {
                div { class: "grid grid-cols-[repeat(auto-fill,minmax(180px,1fr))] gap-6",
                    for album in local_albums() {
                        {
                            let id_for_nav    = album.id.clone();
                            let id_for_menu   = album.id.clone();
                            let id_for_action = album.id.clone();
                            let title_for_action = album.title.clone();
                            let is_open = open_album_menu.read().as_deref() == Some(&album.id);
                            let cover_url = utils::format_artwork_url(album.cover_path.as_ref());
                            rsx! {
                                div {
                                    key: "{album.id}",
                                    class: if is_open { "group relative z-50 p-4 bg-white/5 rounded-xl hover:bg-white/10 transition-colors" } else { "group relative p-4 bg-white/5 rounded-xl hover:bg-white/10 transition-colors" },
                                    style: if is_open { "content-visibility: visible; contain: none; contain-intrinsic-size: 0 230px;" } else { "content-visibility: auto; contain-intrinsic-size: 0 230px;" },
                                    oncontextmenu: {
                                        let id = id_for_menu;
                                        move |evt| {
                                            evt.prevent_default();
                                            open_album_menu.set(Some(id.clone()));
                                        }
                                    },

                                    div {
                                        class: "cursor-pointer",
                                        onclick: {
                                            let id = id_for_nav;
                                            move |_| album_id.set(id.clone())
                                        },
                                        div {
                                            class: "aspect-square rounded-lg bg-stone-800 mb-3 overflow-hidden relative",
                                            style: "-webkit-user-drag: none;",
                                            ondragstart: move |evt| evt.prevent_default(),
                                            if let Some(url) = &cover_url {
                                                img {
                                                    src: "{url.as_ref()}",
                                                    loading: "lazy",
                                                    decoding: "async",
                                                    draggable: "false",
                                                    ondragstart: move |evt| evt.prevent_default(),
                                                    class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-300"
                                                }
                                            } else {
                                                div { class: "w-full h-full flex items-center justify-center",
                                                    i { class: "fa-solid fa-compact-disc text-4xl text-white/20" }
                                                }
                                            }
                                        }
                                        h3 { class: "text-white font-medium truncate", title: "{album.title}", "{album.title}" }
                                        p { class: "text-sm text-stone-400 truncate", title: "{album.artist}", "{album.artist}" }
                                    }

                                    div {
                                        class: "absolute bottom-3 right-3",
                                        DotsMenu {
                                            actions: album_menu_actions.clone(),
                                            is_open,
                                            on_open: {
                                                let id = id_for_menu.clone();
                                                move |_| open_album_menu.set(Some(id.clone()))
                                            },
                                            on_close: move |_| open_album_menu.set(None),
                                            button_class: "opacity-0 group-hover:opacity-100 focus:opacity-100 bg-black/40".to_string(),
                                            anchor: "right".to_string(),
                                            on_action: {
                                                let id = id_for_action;
                                                let title = title_for_action;
                                                move |idx: usize| {
                                                    open_album_menu.set(None);
                                                    match idx {
                                                        0 => {
                                                            let mut tracks_for_queue: Vec<_> = library
                                                                .read()
                                                                .tracks
                                                                .iter()
                                                                .filter(|t| t.album_id == id)
                                                                .cloned()
                                                                .collect();
                                                            tracks_for_queue.sort_by(|a, b| {
                                                                a.track_number
                                                                    .cmp(&b.track_number)
                                                                    .then_with(|| a.title.cmp(&b.title))
                                                            });
                                                            ctrl.add_to_queue(tracks_for_queue);
                                                        }
                                                        1 => {
                                                            pending_album_id_for_playlist.set(Some(id.clone()));
                                                            show_album_playlist_modal.set(true);
                                                        }
                                                        2 => pending_delete.set(Some((id.clone(), title.clone()))),
                                                        _ => {}
                                                    }
                                                }
                                            },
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
}

#[cfg(test)]
mod tests {
    use super::delete_album_from_disk;
    use reader::Library;
    use reader::models::{Album, Track};
    use std::path::PathBuf;

    fn track(path: PathBuf, album_id: &str) -> Track {
        Track {
            path,
            album_id: album_id.to_string(),
            title: "t".into(),
            artist: "a".into(),
            album: "Greatest Hits".into(),
            duration: 0,
            khz: 0,
            bitrate: 0,
            bit_depth: 0,
            replay_gain: Default::default(),
            format: String::new(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: vec![],
        }
    }

    fn album(id: &str) -> Album {
        Album {
            id: id.into(),
            title: "Greatest Hits".into(),
            artist: "a".into(),
            genre: String::new(),
            year: 0,
            cover_path: None,
            manual_cover: false,
        }
    }

    #[test]
    fn only_deletes_tracks_of_the_given_album_id() {
        let dir = std::env::temp_dir().join(format!("kopuz-del-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mine = dir.join("mine.mp3");
        let other = dir.join("other.mp3");
        std::fs::write(&mine, b"x").unwrap();
        std::fs::write(&other, b"x").unwrap();
        let mut lib = Library::default();
        lib.tracks = vec![track(mine.clone(), "a1"), track(other.clone(), "a2")];
        lib.albums = vec![album("a1"), album("a2")];

        let failed = delete_album_from_disk(&mut lib, "a1");

        assert_eq!(failed, 0);
        assert!(!mine.exists());
        assert!(other.exists());
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.albums.len(), 1);
        assert_eq!(lib.albums[0].id, "a2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_entries_whose_file_could_not_be_removed() {
        // remove_file on a directory fails with something other than NotFound.
        let dir = std::env::temp_dir().join(format!("kopuz-del-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::default();
        lib.tracks = vec![track(dir.clone(), "a1")];
        lib.albums = vec![album("a1")];

        let failed = delete_album_from_disk(&mut lib, "a1");

        assert_eq!(failed, 1);
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.albums.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
