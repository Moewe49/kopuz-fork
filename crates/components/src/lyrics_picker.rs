//! Manual lyrics: search every provider, paste or import lyrics, and pick the right ones for the
//! playing track. The pick is stored as a per-track override (`utils::lyrics::manual`).

use crate::toast::show_toast;
use dioxus::prelude::*;
use hooks::PlayerController;
use utils::lyrics::Lyrics;
use utils::lyrics::manual::{self, LyricsCandidate};

/// Number of non-empty lines shown as a candidate preview.
const PREVIEW_LINES: usize = 2;

/// `m:ss` for a length in seconds.
fn format_duration(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The first non-empty lines of `lyrics`, joined by newlines.
fn preview_text(lyrics: &Lyrics) -> String {
    let lines: Vec<&str> = match lyrics {
        Lyrics::Synced(lines) => lines
            .iter()
            .map(|l| l.text.trim())
            .filter(|t| !t.is_empty())
            .take(PREVIEW_LINES)
            .collect(),
        Lyrics::Plain(text) => text
            .lines()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .take(PREVIEW_LINES)
            .collect(),
    };
    lines.join("\n")
}

/// Drop the user's override for `track_key` and look the track's lyrics up again.
pub fn reset_override(
    track_key: &str,
    mut lyrics: Signal<Option<Option<Lyrics>>>,
    track: Option<reader::Track>,
    settings: hooks::lyrics::LyricsSettings,
) {
    if let Err(e) = manual::clear_override(track_key) {
        show_toast(i18n::t_with(
            "lyrics_picker_save_failed",
            &[("error", e.to_string())],
        ));
        return;
    }
    lyrics.set(None);
    let Some(track) = track else {
        lyrics.set(Some(None));
        return;
    };
    spawn(async move {
        let lt = hooks::lyrics::LyricsTrack::from_track(&track);
        let result = hooks::lyrics::reload(&lt, &settings).await;
        lyrics.set(Some(hooks::lyrics::display(result)));
    });
}

#[component]
pub fn LyricsPicker(
    lyrics: Signal<Option<Option<Lyrics>>>,
    track_key: String,
    on_close: EventHandler<()>,
) -> Element {
    let ctrl = use_context::<PlayerController>();
    let (init_artist, init_title, duration) = ctrl
        .current_track_snapshot
        .peek()
        .as_ref()
        .map(|t| (t.artist.clone(), t.title.clone(), t.duration))
        .unwrap_or_default();

    let mut artist = use_signal(|| init_artist);
    let mut title = use_signal(|| init_title);
    let mut paste = use_signal(String::new);
    let mut results = use_signal(|| None::<Vec<LyricsCandidate>>);
    let mut searching = use_signal(|| false);
    let mut search_id = use_signal(|| 0u64);

    let mut search = move || {
        let id = *search_id.peek() + 1;
        search_id.set(id);
        searching.set(true);
        let (a, t) = (
            artist.peek().trim().to_string(),
            title.peek().trim().to_string(),
        );
        spawn(async move {
            let found = manual::search_candidates(&a, &t, duration).await;
            // a newer search started meanwhile: its result wins
            if *search_id.peek() == id {
                results.set(Some(found));
                searching.set(false);
            }
        });
    };

    let apply = {
        let track_key = track_key.clone();
        move |found: Lyrics| match manual::save_override(&track_key, &found) {
            Ok(()) => {
                lyrics.set(Some(Some(found)));
                on_close.call(());
            }
            Err(e) => show_toast(i18n::t_with(
                "lyrics_picker_save_failed",
                &[("error", e.to_string())],
            )),
        }
    };

    let save_paste = {
        let mut apply = apply.clone();
        move |_| match manual::parse_user_lyrics(&paste.peek()) {
            Some(found) => apply(found),
            None => show_toast(i18n::t("lyrics_picker_paste_empty")),
        }
    };

    let load_file = move |_: MouseEvent| {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        spawn(async move {
            let file = rfd::AsyncFileDialog::new()
                .add_filter("Lyrics", &["lrc", "txt"])
                .pick_file()
                .await;
            if let Some(file) = file {
                let bytes = file.read().await;
                paste.set(String::from_utf8_lossy(&bytes).into_owned());
            }
        });
    };

    let busy = *searching.read();
    let on_enter = move |e: KeyboardEvent| {
        e.stop_propagation();
        match e.key() {
            Key::Enter => search(),
            Key::Escape => on_close.call(()),
            _ => {}
        }
    };

    rsx! {
        div {
            class: "overlay",
            style: "z-index: 100;",
            onclick: move |_| on_close.call(()),
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div {
                class: "popup",
                role: "dialog",
                "aria-modal": "true",
                style: "max-width: 640px; width: 100%; max-height: 90vh;",
                onclick: |e| e.stop_propagation(),

                h2 { "{i18n::t(\"lyrics_picker_title\")}" }

                div { class: "flex flex-col sm:flex-row gap-2",
                    input {
                        class: "flex-1 min-w-0",
                        r#type: "text",
                        placeholder: "{i18n::t(\"lyrics_picker_artist\")}",
                        aria_label: "{i18n::t(\"lyrics_picker_artist\")}",
                        value: "{artist}",
                        oninput: move |e| artist.set(e.value()),
                        onkeydown: on_enter,
                    }
                    input {
                        class: "flex-1 min-w-0",
                        r#type: "text",
                        placeholder: "{i18n::t(\"lyrics_picker_track\")}",
                        aria_label: "{i18n::t(\"lyrics_picker_track\")}",
                        value: "{title}",
                        oninput: move |e| title.set(e.value()),
                        onkeydown: on_enter,
                    }
                    button {
                        class: "px-4 h-10 rounded-lg bg-white text-black text-sm font-medium disabled:opacity-50 shrink-0",
                        disabled: busy,
                        onclick: move |_| search(),
                        "{i18n::t(\"lyrics_picker_search\")}"
                    }
                }

                div { class: "flex flex-col gap-2 overflow-y-auto min-h-24 max-h-72",
                    if busy {
                        div { class: "flex items-center justify-center gap-2 py-6 text-white/60 text-sm",
                            i { class: "fa-solid fa-spinner fa-spin" }
                            "{i18n::t(\"lyrics_picker_searching\")}"
                        }
                    } else if let Some(found) = results.read().as_ref() {
                        if found.is_empty() {
                            p { class: "text-center text-white/60 text-sm py-6",
                                "{i18n::t(\"lyrics_picker_no_results\")}"
                            }
                        }
                        for (i, cand) in found.iter().enumerate() {
                            {
                                let mut apply = apply.clone();
                                let picked = cand.lyrics.clone();
                                let synced = matches!(cand.lyrics, Lyrics::Synced(_));
                                let kind = if synced {
                                    i18n::t("lyrics_picker_synced")
                                } else {
                                    i18n::t("lyrics_picker_text")
                                };
                                let preview = preview_text(&cand.lyrics);
                                rsx! {
                                    button {
                                        key: "{i}",
                                        class: "text-left w-full rounded-lg border border-white/10 bg-white/5 hover:bg-white/10 active:bg-white/15 p-3 flex flex-col gap-1 transition-colors",
                                        onclick: move |_| apply(picked.clone()),
                                        div { class: "flex flex-wrap items-center gap-2 text-xs",
                                            span { class: "px-2 py-0.5 rounded-full bg-white/10 text-white/80",
                                                "{cand.source.label()}"
                                            }
                                            span {
                                                class: if synced { "px-2 py-0.5 rounded-full bg-emerald-500/20 text-emerald-300" } else { "px-2 py-0.5 rounded-full bg-white/10 text-white/60" },
                                                "{kind}"
                                            }
                                            if let Some(d) = cand.duration {
                                                span { class: "text-white/50 tabular-nums", "{format_duration(d)}" }
                                            }
                                        }
                                        span { class: "text-sm text-white font-medium truncate",
                                            "{cand.artist} \u{2013} {cand.title}"
                                        }
                                        span { class: "text-xs text-white/50 whitespace-pre-line line-clamp-2",
                                            "{preview}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "flex flex-col gap-2",
                    h3 { class: "text-sm font-semibold text-white/80", "{i18n::t(\"lyrics_picker_paste\")}" }
                    textarea {
                        class: "w-full h-28 bg-white/5 border border-white/10 rounded-lg px-3 py-2 text-white text-sm font-mono resize-y focus:outline-none focus:border-white/40",
                        placeholder: "{i18n::t(\"lyrics_picker_paste_placeholder\")}",
                        value: "{paste}",
                        oninput: move |e| paste.set(e.value()),
                        // typing here must not trigger playback shortcuts
                        onkeydown: move |e| e.stop_propagation(),
                    }
                    div { class: "flex flex-wrap gap-2 justify-end",
                        {
                            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                            {
                                rsx! {
                                    button {
                                        class: "px-4 h-10 rounded-lg bg-white/10 hover:bg-white/20 text-white text-sm",
                                        onclick: load_file,
                                        "{i18n::t(\"lyrics_picker_load_file\")}"
                                    }
                                }
                            }
                            #[cfg(any(target_os = "android", target_arch = "wasm32"))]
                            {
                                let _ = load_file;
                                rsx! {}
                            }
                        }
                        button {
                            class: "px-4 h-10 rounded-lg bg-white text-black text-sm font-medium",
                            onclick: save_paste,
                            "{i18n::t(\"lyrics_picker_save\")}"
                        }
                    }
                }

                div { class: "flex justify-end",
                    button {
                        class: "px-4 h-10 rounded-lg bg-white/10 hover:bg-white/20 text-white text-sm",
                        onclick: move |_| on_close.call(()),
                        "{i18n::t(\"lyrics_picker_close\")}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utils::lyrics::LyricLine;

    #[test]
    fn formats_duration() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(3600), "60:00");
    }

    #[test]
    fn preview_takes_first_non_empty_lines() {
        let plain = Lyrics::Plain("\n  one \n\ntwo\nthree".into());
        assert_eq!(preview_text(&plain), "one\ntwo");
        let line = |t: &str| LyricLine {
            start_time: 0.0,
            text: t.into(),
            chunks: Vec::new(),
            translation: None,
        };
        let synced = Lyrics::Synced(vec![line(""), line("a"), line("b"), line("c")]);
        assert_eq!(preview_text(&synced), "a\nb");
    }
}
