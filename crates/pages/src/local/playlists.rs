use components::dots_menu::{DotsMenu, MenuAction};
use config::AppConfig;
use dioxus::prelude::*;
use reader::{Library, PlaylistStore};

#[component]
pub fn LocalPlaylists(
    mut playlist_store: Signal<PlaylistStore>,
    library: Signal<Library>,
    config: Signal<AppConfig>,
    mut selected_playlist_id: Signal<Option<String>>,
    on_select_folder: EventHandler<String>,
) -> Element {
    let mut active_menu = use_signal(|| Option::<String>::None);
    let mut open_folder_id = use_signal(|| Option::<String>::None);
    let mut rename_folder_id = use_signal(|| Option::<String>::None);
    let mut rename_folder_name = use_signal(String::new);

    let store = playlist_store.read();
    let lib = library.read();

    let folders = store.folders.clone();
    let all_playlists = store.playlists.clone();

    let root_playlists: Vec<_> = all_playlists
        .iter()
        .filter(|p| !folders.iter().any(|f| f.playlist_ids.contains(&p.id)))
        .cloned()
        .collect();

    let open_folder = open_folder_id
        .read()
        .as_ref()
        .and_then(|id| folders.iter().find(|f| f.id == *id).cloned());

    let folder_playlists: Vec<_> = if let Some(ref folder) = open_folder {
        folder
            .playlist_ids
            .iter()
            .filter_map(|pid| all_playlists.iter().find(|p| p.id == *pid).cloned())
            .collect()
    } else {
        vec![]
    };

    let rename_folder_text = i18n::t("rename_folder");
    let delete_folder_text = i18n::t("delete_folder");

    let folder_actions = vec![
        MenuAction::new(rename_folder_text.as_str(), "fa-solid fa-pen"),
        MenuAction::new(delete_folder_text.as_str(), "fa-solid fa-trash").destructive(),
    ];

    drop(store);
    drop(lib);

    let lib = library.read();

    let cover_for = |pid: &str| -> Option<utils::CoverUrl> {
        let store = playlist_store.read();
        let playlist = store.playlists.iter().find(|p| p.id == pid)?;
        components::sidebar_playlists::local_playlist_cover(playlist, &lib, None)
    };

    rsx! {
        div {
            if let Some(rename_id) = rename_folder_id.read().clone() {
                RenameTextModal {
                    title: rename_folder_text,
                    value: rename_folder_name,
                    on_close: move |_| {
                        rename_folder_id.set(None);
                        rename_folder_name.set(String::new());
                    },
                    on_save: move |_| {
                        let name = rename_folder_name.read().trim().to_string();
                        if name.is_empty() {
                            return;
                        }
                        if let Some(folder) = playlist_store
                            .write()
                            .folders
                            .iter_mut()
                            .find(|folder| folder.id == rename_id)
                        {
                            folder.name = name;
                        }
                        rename_folder_id.set(None);
                        rename_folder_name.set(String::new());
                    },
                }
            }

            if let Some(ref folder) = open_folder {
                div {
                    div { class: "flex items-center gap-3 mb-8",
                        // Rendered on all platforms: the folder view is component-local
                        // state the Android top-header back button doesn't reach, so
                        // without this control there'd be no way out of an open folder.
                        button {
                            class: "flex items-center gap-2 text-slate-400 hover:text-white transition-colors",
                            onclick: move |_| open_folder_id.set(None),
                            i { class: "fa-solid fa-arrow-left" }
                            "{i18n::t(\"back_to_playlists\")}"
                        }
                        span { class: "text-white/30", "/" }
                        span { class: "text-white font-semibold", "{folder.name}" }
                    }

                    if folder_playlists.is_empty() {
                        div { class: "flex flex-col items-center justify-center h-48 text-slate-500",
                            i { class: "fa-regular fa-folder-open text-4xl mb-4 opacity-50" }
                            p { "{i18n::t(\"no_playlists_yet\")}" }
                        }
                    } else {
                        div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-6",
                            {
                                folder_playlists
                                    .iter()
                                    .map(|playlist| {
                                        let cover_url = cover_for(&playlist.id);
                                        let pid = playlist.id.clone();
                                        let pid_click = playlist.id.clone();
                                        let pid_menu = playlist.id.clone();
                                        let pid_action = playlist.id.clone();
                                        let fid_remove = folder.id.clone();
                                        let fid_ctx = folder.id.clone();
                                        rsx! {
                                            div {
                                                key: "{pid}",
                                                class: "bg-white/5 border border-white/5 rounded-2xl p-4 hover:bg-white/10 transition-all cursor-pointer group relative",
                                                onclick: move |_| selected_playlist_id.set(Some(pid_click.clone())),
                                                oncontextmenu: move |evt| {
                                                    components::playlist_menu::open_playlist_menu(&evt, &pid_action, Some(fid_ctx.clone()));
                                                },
                                                div { class: "mb-4 w-full h-32 rounded-xl flex items-center justify-center overflow-hidden transition-all bg-white/5",
                                                    if let Some(url) = cover_url {
                                                        img {
                                                            src: "{url.as_ref()}",
                                                            class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500",
                                                            decoding: "async",
                                                            loading: "lazy",
                                                        }
                                                    } else {
                                                        div {
                                                            class: "w-full h-full flex items-center justify-center",
                                                            style: "background: color-mix(in srgb, var(--color-indigo-500), transparent 80%); color: var(--color-indigo-400)",
                                                            i { class: "fa-solid fa-list-ul text-2xl" }
                                                        }
                                                    }
                                                }
                                                div { class: "flex items-start justify-between gap-2",
                                                    div { class: "min-w-0 flex-1",
                                                            h3 { class: "text-xl font-bold text-white mb-1 truncate", title: "{playlist.name}", "{playlist.name}" }
                                                        {
                                                            let count = playlist.tracks.len();
                                                            let track_text = i18n::t_with(
                                                                "playlist_track_count",
                                                                &[("count", count.to_string())],
                                                            );
                                                            rsx! {
                                                                p { class: "text-sm text-slate-400", "{track_text}" }
                                                            }
                                                        }
                                                    }
                                                    PlaylistMoreButton { playlist_id: pid_menu.clone(), folder_id: Some(fid_remove.clone()) }
                                                }
                                            }
                                        }
                                    })
                            }
                        }
                    }
                }
            } else {
                div {
                    if folders.is_empty() && root_playlists.is_empty() {
                        div { class: "flex flex-col items-center justify-center h-64 text-slate-500",
                            i { class: "fa-regular fa-folder-open text-4xl mb-4 opacity-50" }
                            p { "{i18n::t(\"no_playlists_yet\")}" }
                        }
                    } else {
                        if !folders.is_empty() {
                            div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-6 mb-8",
                                {
                                    folders
                                        .iter()
                                        .map(|folder| {
                                            let fid = folder.id.clone();
                                            let fid_open = folder.id.clone();
                                            let fid_menu = folder.id.clone();
                                            let fid_del = folder.id.clone();
                                            let fid_rename = folder.id.clone();
                                            let fname = folder.name.clone();
                                            let fname_rename = folder.name.clone();
                                            let count = folder.playlist_ids.len();
                                            let is_menu_open = active_menu.read().as_deref()
                                                == Some(folder.id.as_str());
                                            let cover_url = folder
                                                .playlist_ids
                                                .first()
                                                .and_then(|pid| cover_for(pid));
                                            rsx! {
                                                div {
                                                    key: "{fid}",
                                                    class: "bg-white/5 border border-white/5 rounded-2xl p-4 hover:bg-white/10 transition-all cursor-pointer group relative",
                                                    onclick: move |_| open_folder_id.set(Some(fid_open.clone())),
                                                    div { class: "mb-4 w-full h-32 rounded-xl flex items-center justify-center overflow-hidden transition-all bg-white/5",
                                                        if let Some(url) = cover_url {
                                                            img {
                                                                src: "{url.as_ref()}",
                                                                class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500",
                                                                decoding: "async",
                                                                loading: "lazy",
                                                            }
                                                        } else {
                                                            div {
                                                                class: "w-full h-full flex items-center justify-center",
                                                                style: "background: color-mix(in srgb, var(--color-amber-500), transparent 80%); color: var(--color-amber-400)",
                                                                i { class: "fa-solid fa-folder text-2xl" }
                                                            }
                                                        }
                                                    }
                                                    div { class: "flex items-start justify-between gap-2",
                                                        div { class: "min-w-0 flex-1",
                                                            h3 { class: "text-xl font-bold text-white mb-1 truncate", title: "{fname}", "{fname}" }
                                                            p { class: "text-sm text-slate-400", "{count} playlists" }
                                                        }
                                                        div { onclick: move |evt| evt.stop_propagation(),
                                                            DotsMenu {
                                                                actions: folder_actions.clone(),
                                                                is_open: is_menu_open,
                                                                on_open: move |_| active_menu.set(Some(fid_menu.clone())),
                                                                on_close: move |_| active_menu.set(None),
                                                                button_class: "opacity-0 group-hover:opacity-100 focus:opacity-100".to_string(),
                                                                anchor: "right".to_string(),
                                                                on_action: move |idx: usize| {
                                                                    match idx {
                                                                        0 => {
                                                                            rename_folder_id.set(Some(fid_rename.clone()));
                                                                            rename_folder_name.set(fname_rename.clone());
                                                                            active_menu.set(None);
                                                                        }
                                                                        _ => {
                                                                            let mut store = playlist_store.write();
                                                                            store.folders.retain(|f| f.id != fid_del);
                                                                            active_menu.set(None);
                                                                        }
                                                                    }
                                                                },
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        })
                                }
                            }
                        }

                        if !root_playlists.is_empty() {
                            if !folders.is_empty() {
                                h2 { class: "text-sm font-semibold text-white/40 uppercase tracking-widest mb-4",
                                    "{i18n::t(\"playlists\")}"
                                }
                            }
                            div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-6",
                                {
                                    root_playlists
                                        .iter()
                                        .map(|playlist| {
                                            let cover_url = cover_for(&playlist.id);
                                            let pid = playlist.id.clone();
                                            let pid_click = playlist.id.clone();
                                            let pid_menu = playlist.id.clone();
                                            let pid_action = playlist.id.clone();
                                            rsx! {
                                                div {
                                                    key: "{pid}",
                                                    class: "bg-white/5 border border-white/5 rounded-2xl p-4 hover:bg-white/10 transition-all cursor-pointer group relative",
                                                    onclick: move |_| selected_playlist_id.set(Some(pid_click.clone())),
                                                    oncontextmenu: move |evt| {
                                                        components::playlist_menu::open_playlist_menu(&evt, &pid_action, None);
                                                    },
                                                    div { class: "mb-4 w-full h-32 rounded-xl flex items-center justify-center overflow-hidden transition-all bg-white/5",
                                                        if let Some(url) = cover_url {
                                                            img {
                                                                src: "{url.as_ref()}",
                                                                class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500",
                                                                decoding: "async",
                                                                loading: "lazy",
                                                            }
                                                        } else {
                                                            div {
                                                                class: "w-full h-full flex items-center justify-center",
                                                                style: "background: color-mix(in srgb, var(--color-amber-500), transparent 80%); color: var(--color-amber-400)",
                                                                i { class: "fa-solid fa-folder text-2xl" }
                                                            }
                                                        }
                                                    }
                                                    div { class: "flex items-start justify-between gap-2",
                                                        div { class: "min-w-0 flex-1",
                                                        h3 { class: "text-xl font-bold text-white mb-1 truncate", title: "{playlist.name}", "{playlist.name}" }
                                                            {
                                                                let count = playlist.tracks.len();
                                                                let track_text = i18n::t_with(
                                                                    "playlist_track_count",
                                                                    &[("count", count.to_string())],
                                                                );
                                                                rsx! {
                                                                    p { class: "text-sm text-slate-400", "{track_text}" }
                                                                }
                                                            }
                                                        }
                                                        PlaylistMoreButton { playlist_id: pid_menu.clone(), folder_id: None }
                                                    }
                                                }
                                            }
                                        })
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn RenameTextModal(
    title: String,
    value: Signal<String>,
    on_close: EventHandler<()>,
    on_save: EventHandler<()>,
) -> Element {
    rsx! {
        div {
            class: "fixed inset-0 bg-black/70 flex items-center justify-center z-50",
            onclick: move |_| on_close.call(()),
            div {
                class: "bg-neutral-900 border border-white/10 rounded-2xl p-6 w-80 shadow-2xl",
                onclick: move |evt| evt.stop_propagation(),
                h2 { class: "text-lg font-bold text-white mb-4", "{title}" }
                input {
                    class: "w-full bg-white/5 border border-white/10 rounded-lg px-3 py-2 text-sm text-white placeholder-slate-500 focus:outline-none focus:border-indigo-500 mb-4",
                    value: "{value()}",
                    oninput: move |evt| value.set(evt.value()),
                    onkeydown: move |evt| {
                        evt.stop_propagation();
                        if evt.key() == Key::Enter {
                            on_save.call(());
                        }
                    },
                }
                div { class: "flex justify-end gap-2",
                    button {
                        class: "px-3 py-2 rounded-lg text-sm text-slate-400 hover:text-white hover:bg-white/10 transition-colors",
                        onclick: move |_| on_close.call(()),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-3 py-2 bg-white text-black rounded-lg text-sm font-medium hover:bg-slate-200 transition-colors disabled:opacity-50 disabled:cursor-not-allowed",
                        disabled: value.read().trim().is_empty(),
                        onclick: move |_| on_save.call(()),
                        "{i18n::t(\"save\")}"
                    }
                }
            }
        }
    }
}

/// The "more" button on a playlist card: opens the shared playlist menu.
#[component]
fn PlaylistMoreButton(playlist_id: String, folder_id: Option<String>) -> Element {
    rsx! {
        button {
            class: "w-8 h-8 shrink-0 flex items-center justify-center rounded-full hover:bg-white/10 text-slate-400 hover:text-white transition-colors opacity-0 group-hover:opacity-100 focus:opacity-100",
            title: i18n::t("playlist_more"),
            aria_label: i18n::t("playlist_more"),
            onclick: move |evt| {
                components::playlist_menu::open_playlist_menu(&evt, &playlist_id, folder_id.clone());
            },
            i { class: "fa-solid fa-ellipsis-vertical" }
        }
    }
}
