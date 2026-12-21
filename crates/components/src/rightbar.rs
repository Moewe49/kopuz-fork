use crate::lyrics_view::LyricsView;
use crate::queue_list_view::QueueListView;
use config::AppConfig;
use dioxus::document::eval;
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use reader::Library;
use serde_json::Value;

#[component]
pub fn Rightbar(
    library: Signal<Library>,
    mut is_rightbar_open: Signal<bool>,
    mut width: Signal<usize>,
    mut current_song_duration: Signal<u64>,
    mut current_song_progress: Signal<u64>,
    queue: Signal<Vec<reader::Track>>,
    mut current_queue_index: Signal<usize>,
    mut current_song_title: Signal<String>,
    mut current_song_artist: Signal<String>,
    mut current_song_album: Signal<String>,
) -> Element {
    let mut active_tab = use_signal(|| 0usize);
    let ctrl = use_context::<PlayerController>();
    let config = use_context::<Signal<AppConfig>>();

    let mut lyrics: Signal<Option<Option<utils::lyrics::Lyrics>>> = use_signal(|| None);
    let mut fetch_gen: Signal<u32> = use_signal(|| 0);
    let mut last_key: Signal<String> = use_signal(String::new);

    use_effect(move || {
        let current_track = ctrl.current_track_snapshot.read().clone();
        // Podcast / audiobook titles are not sent to the lyrics providers.
        if current_track.as_ref().is_some_and(reader::spoken::is_spoken) {
            last_key.set(String::new());
            lyrics.set(Some(None));
            return;
        }

        let (title, artist, album, duration, track_path) = if let Some(track) = current_track {
            (
                track.title,
                track.artist,
                track.album,
                track.duration,
                track.path.to_string_lossy().into_owned(),
            )
        } else {
            (
                current_song_title.read().clone(),
                current_song_artist.read().clone(),
                current_song_album.read().clone(),
                *current_song_duration.read(),
                String::new(),
            )
        };

        // read (not peek): toggling word-sync must reload the lyrics on screen
        let word_sync = config.read().prefer_word_synced_lyrics;
        let new_key = format!("{title}|{track_path}|ws{word_sync}");
        if *last_key.peek() == new_key {
            return;
        }
        last_key.set(new_key);
        let settings = hooks::lyrics::LyricsSettings::from_config(&config.peek());

        let fetch_id = fetch_gen.peek().wrapping_add(1);
        fetch_gen.set(fetch_id);

        if title.is_empty() {
            lyrics.set(Some(None));
            return;
        }

        let track = hooks::lyrics::LyricsTrack {
            artist,
            title,
            album,
            duration,
            path: track_path,
        };

        if let Some(cached) = hooks::lyrics::cached(&track, &settings) {
            lyrics.set(Some(hooks::lyrics::display_cached(cached)));
            return;
        }

        lyrics.set(None);

        spawn(async move {
            let result = hooks::lyrics::load(&track, &settings).await;
            if *fetch_gen.peek() == fetch_id {
                lyrics.set(Some(hooks::lyrics::display(result)));
            }
        });
    });

    let mut is_resizing = use_signal(|| false);

    use_effect(move || {
        if *is_resizing.read() {
            spawn(async move {
                let mut eval = eval(
                    r#"
                    const handleMouseMove = (e) => {
                        dioxus.send(window.innerWidth - e.clientX);
                    };
                    const handleMouseUp = () => {
                        dioxus.send("stop");
                        window.removeEventListener('mousemove', handleMouseMove);
                        window.removeEventListener('mouseup', handleMouseUp);
                    };
                    window.addEventListener('mousemove', handleMouseMove);
                    window.addEventListener('mouseup', handleMouseUp);
                    "#,
                );

                while let Ok(val) = eval.recv::<Value>().await {
                    if let Some(w) = val.as_f64() {
                        let new_width = w.clamp(280.0, 600.0);
                        width.set(new_width as usize);
                    } else if val.as_str() == Some("stop") {
                        is_resizing.set(false);
                        break;
                    }
                }
            });
        }
    });

    let up_next_text = i18n::t("up_next");
    // Podcast / audiobook: chapters (when there are some) instead of lyrics.
    let spoken_bar = crate::spoken_bar::spoken_bar_data(&ctrl);
    let is_spoken = spoken_bar.is_some();
    let chapters = spoken_bar
        .filter(|bar| bar.has_chapters())
        .map(|bar| bar.chapters);
    let second_tab_text = if chapters.is_some() {
        i18n::t("spoken-chapters")
    } else {
        i18n::t("lyrics")
    };

    // Before the queue is copied below: closed, this also must not follow queue edits.
    if !*is_rightbar_open.read() {
        return rsx! { div {} };
    }

    let items = {
        let q = queue.read();
        let is_shuffle = *ctrl.shuffle.read();

        if is_shuffle {
            ctrl.shuffle_order
                .read()
                .iter()
                .filter_map(|&qi| q.get(qi).cloned())
                .collect::<Vec<_>>()
        } else {
            (0..q.len())
                .filter_map(|qi| q.get(qi).cloned())
                .collect::<Vec<_>>()
        }
    };

    rsx! {
        div {
            id: "rightbar-root",
            class: "bg-black/40 border-l border-white/5 flex flex-col h-full flex-shrink-0 z-10 relative",
            style: "width: {width}px; min-width: {width}px;",

            div {
                class: "absolute -left-1 top-0 w-3 h-full cursor-col-resize hover:bg-white/20 transition-colors z-50 group/handle",
                onmousedown: move |evt| {
                    evt.stop_propagation();
                    is_resizing.set(true);
                },
                div { class: "w-[1px] h-full bg-white/0 group-hover/handle:bg-white/10 mx-auto" }
            }

            div {
                class: "flex items-center justify-between px-4 py-4 border-b border-white/10",
                div {
                    class: "flex items-center gap-1",
                    button {
                        class: if *active_tab.read() == 0 {
                            "px-2 py-1 text-[10px] font-medium tracking-wider text-white border-b-2 border-white"
                        } else {
                            "px-2 py-1 text-[10px] font-medium tracking-wider text-white/40 hover:text-white/70 transition-colors"
                        },
                        onclick: move |_| active_tab.set(0),
                        "{up_next_text}"
                    }
                    if !is_spoken || chapters.is_some() {
                        button {
                            class: if *active_tab.read() == 1 {
                                "px-2 py-1 text-[10px] font-medium tracking-wider text-white border-b-2 border-white"
                            } else {
                                "px-2 py-1 text-[10px] font-medium tracking-wider text-white/40 hover:text-white/70 transition-colors"
                            },
                            onclick: move |_| active_tab.set(1),
                            "{second_tab_text}"
                        }
                    }
                }
                button {
                    class: "text-white/40 hover:text-white",
                    aria_label: i18n::t("close"),
                    onclick: move |_| is_rightbar_open.set(false),
                    i { class: "fa-solid fa-xmark text-sm" }
                }
            }

            if *active_tab.read() == 0 {
                QueueListView {
                    items,
                    library,
                    config,
                    current_queue_index,
                    layout: crate::queue_list_view::LayoutMode::Rightbar,
                }
            } else if *active_tab.read() == 1 && !is_spoken {
                LyricsView {
                    lyrics,
                    current_song_progress,
                    config,
                    layout: crate::lyrics_view::LayoutMode::Rightbar,
                }
            } else if *active_tab.read() == 1 {
                if let Some(chapters) = chapters {
                    crate::spoken_bar::ChapterList { chapters }
                }
            }
        }
    }
}
