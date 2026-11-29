use config::AppConfig;
use dioxus::{document::eval, prelude::*};
use hooks::PlayerController;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayoutMode {
    Rightbar,
    Fullscreen,
}

impl fmt::Display for LayoutMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutMode::Rightbar => write!(f, "rightbar"),
            LayoutMode::Fullscreen => write!(f, "fullscreen"),
        }
    }
}

#[component]
pub fn LyricsView(
    lyrics: Signal<Option<Option<utils::lyrics::Lyrics>>>,
    current_song_progress: Signal<u64>,
    config: Signal<AppConfig>,
    layout: LayoutMode,
) -> Element {
    let mut ctrl = use_context::<PlayerController>();

    // Key of the playing track for per-track offsets (stable across stream URL changes).
    let track_key = use_memo(move || {
        ctrl.current_track_snapshot
            .read()
            .as_ref()
            .map(|t| config::lyrics_track_key(&t.path.to_string_lossy()))
            .unwrap_or_default()
    });

    // Latin readings under the lines; empty when the setting is off or nothing needs one.
    let readings = use_memo(move || {
        if !config.read().romanize_lyrics {
            return Vec::new();
        }
        match &*lyrics.read() {
            Some(Some(found)) => utils::romanize::lyrics_readings(found),
            _ => Vec::new(),
        }
    });

    // Clear functions when the component is dropped
    use_drop(move || {
        let _cleanup = eval(&format!(
            "if (window.__{layout}_updateLyrics) delete window.__{layout}_updateLyrics"
        ));
    });

    use_hook(move || {
        let (inactive_class, active_class) = match layout {
            LayoutMode::Fullscreen => (
                "text-white/40 transition-all duration-300 hover:text-white/60 cursor-pointer whitespace-pre-wrap",
                "text-white text-2xl font-bold transition-all duration-300 whitespace-pre-wrap",
            ),
            LayoutMode::Rightbar => (
                "text-white/40 transition-all duration-300 hover:text-white/60 cursor-pointer whitespace-pre-wrap",
                "text-white text-lg font-bold transition-all duration-300 whitespace-pre-wrap",
            ),
        };

        let _update_func = eval(&format!(
            r#"
                let currEl;
                let activeClass = "{active_class}";
                let inactiveClass = "{inactive_class}";

                // Word-timed lines hold one span per word with its start in data-cs.
                let paintWords = (el, time) => {{
                    for (const w of el.querySelectorAll('[data-cs]')) {{
                        w.style.opacity = time >= +w.dataset.cs ? '' : '0.45';
                    }}
                }};
                let clearWords = (el) => {{
                    for (const w of el.querySelectorAll('[data-cs]')) {{
                        w.style.opacity = '';
                    }}
                }};

                window.__{layout}_updateLyrics = (nextIndex, time) => {{
                    let nextEl = document.getElementById(`{layout}-lyrics-${{nextIndex}}`)
                    if (currEl != nextEl) {{
                        if (currEl) {{
                            currEl.className = inactiveClass;
                            clearWords(currEl);
                        }}

                        if (nextEl) {{
                            nextEl.className = activeClass;
                            nextEl.scrollIntoView({{ behavior: 'smooth', block: 'center' }});
                        }}

                        currEl = nextEl;
                    }}
                    if (nextEl) {{
                        paintWords(nextEl, time);
                    }}
                }}
            "#,
        ));
    });

    use_resource(move || {
        let lyrics = lyrics.read().clone();

        // scroll to top on lyrics change
        let _scroll_to_top = eval(&format!(
            "document.getElementById('{layout}-lyrics-content')?.scrollTo({{ top: 0, left: 0, behavior: 'smooth' }});"
        ));

        async move {
            if let Some(Some(utils::lyrics::Lyrics::Synced(lines))) = lyrics {
                let mut sleep_duration_ms: u64;

                let times = lines.iter().map(|l| l.start_time).collect::<Vec<_>>();

                loop {
                    // peek: an offset change applies on the next tick without restarting the loop
                    let offset_secs =
                        config.peek().lyrics_offset_for(&track_key.peek()) as f64 / 1000.0;
                    let current_time = ctrl.displayed_progress_secs_f64() - offset_secs;
                    // Binary search to find the active line.
                    // `partition_point(|t| t <= current_time)` returns the index of the first
                    // timestamp greater than `current_time`.
                    // Therefore `n - 1` is the last timestamp less than or equal to it.
                    // If the result is 0, we are before the first line.
                    if let Some(current_line_index) =
                        match times.partition_point(|&t| t <= current_time) {
                            0 => None,
                            n => Some(n - 1),
                        }
                    {
                        let _ = eval(&format!(
                            "window.__{layout}_updateLyrics({current_line_index}, {current_time})"
                        ));

                        sleep_duration_ms = times
                            .get(current_line_index.saturating_add(1))
                            .map(|next_time| {
                                ((*next_time - current_time) * 1000.0).max(16.0).min(50.0) as u64
                            })
                            .unwrap_or(50);
                    } else {
                        // we are before the first line, invalidate current line
                        let _ = eval(&format!("window.__{layout}_updateLyrics(-1, 0)"));
                        sleep_duration_ms = 50;
                    }

                    utils::sleep(std::time::Duration::from_millis(sleep_duration_ms)).await;
                }
            }
        }
    });

    rsx! {
        div { class: "relative flex-1 min-h-0 flex flex-col",
            div {
                id: "{layout}-lyrics-content",
                class: match layout {
                    LayoutMode::Fullscreen => "flex-1 overflow-y-auto px-4 py-2 pb-14 space-y-1",
                    LayoutMode::Rightbar => "flex-1 overflow-y-auto px-2 py-2 pb-14 space-y-1",
                },

                div {
                    class: match layout {
                        LayoutMode::Fullscreen => "text-white/70 text-center py-4 px-8 leading-relaxed font-medium text-lg w-full max-w-2xl mx-auto flex flex-col gap-4",
                        LayoutMode::Rightbar =>
                        "text-white/70 text-center py-4 px-4 leading-relaxed font-medium text-sm flex flex-col gap-4"
                    },
                    match &*lyrics.read() {
                        Some(Some(utils::lyrics::Lyrics::Synced(lines))) => {
                            rsx! {
                                for (i, line) in lines.iter().enumerate() {
                                    div {
                                        key: "{i}",
                                        id: "{layout}-lyrics-{i}",
                                        class: "text-white/40 transition-all duration-300 hover:text-white/60 cursor-pointer whitespace-pre-wrap",
                                        onclick: {
                                            let st = line.start_time;
                                            move |_| {
                                                // seek to where the offset makes this line the active one
                                                let offset_secs = config.peek().lyrics_offset_for(&track_key.peek()) as f64 / 1000.0;
                                                let target = (st + offset_secs).max(0.0);
                                                ctrl.player.write().seek(std::time::Duration::from_secs_f64(target));
                                                current_song_progress.set(target as u64);
                                            }
                                        },
                                        if line.chunks.is_empty() {
                                            "{line.text}"
                                        } else {
                                            for (j, chunk) in line.chunks.iter().enumerate() {
                                                span {
                                                    key: "{j}",
                                                    "data-cs": "{chunk.start_time}",
                                                    "{chunk.text}"
                                                }
                                            }
                                        }
                                        if let Some(Some(reading)) = readings.read().get(i) {
                                            span { class: "block text-sm font-normal opacity-70 leading-snug mt-0.5", "{reading}" }
                                        }
                                    }
                                }
                            }
                        }
                        Some(Some(utils::lyrics::Lyrics::Plain(text))) => rsx! {
                            if readings.read().is_empty() {
                                div { class: "whitespace-pre-wrap", "{text}" }
                            } else {
                                for (i, line) in text.lines().enumerate() {
                                    div { key: "{i}", class: "whitespace-pre-wrap",
                                        // a blank line keeps the stanza gap
                                        if line.is_empty() { "\u{a0}" } else { "{line}" }
                                        if let Some(Some(reading)) = readings.read().get(i) {
                                            span { class: "block text-xs opacity-70 leading-snug", "{reading}" }
                                        }
                                    }
                                }
                            }
                        },
                        Some(None) => rsx! { "" },
                        None => rsx! { "{i18n::t(\"loading_lyrics\")}" },
                    }
                }
            }
            if matches!(&*lyrics.read(), Some(Some(utils::lyrics::Lyrics::Synced(_)))) {
                LyricsOffsetPill { config, track_key: track_key(), layout }
            }
        }
    }
}

/// Per-track nudge for lyric timing: `-` shows lyrics earlier, `+` later, and tapping the value
/// resets this track's part of the offset. Touch-sized so it works on a phone.
#[component]
fn LyricsOffsetPill(config: Signal<AppConfig>, track_key: String, layout: LayoutMode) -> Element {
    const STEP_MS: i32 = 100;

    let total = config.read().lyrics_offset_for(&track_key);
    let own = config
        .read()
        .lyrics_track_offsets
        .get(&track_key)
        .copied()
        .unwrap_or(0);
    let label = if total.abs() >= 1000 {
        format!("{:+.1} s", total as f64 / 1000.0)
    } else {
        format!("{total:+} ms")
    };
    let size = match layout {
        LayoutMode::Fullscreen => "w-10 h-10 text-lg",
        LayoutMode::Rightbar => "w-8 h-8 text-sm",
    };
    let nudge = {
        let track_key = track_key.clone();
        move |delta: i32| {
            let current = config
                .peek()
                .lyrics_track_offsets
                .get(&track_key)
                .copied()
                .unwrap_or(0);
            config
                .write()
                .set_track_lyrics_offset(&track_key, current + delta);
        }
    };
    let reset = {
        let track_key = track_key.clone();
        move |_| config.write().set_track_lyrics_offset(&track_key, 0)
    };
    let earlier = i18n::t("lyrics_offset_earlier");
    let later = i18n::t("lyrics_offset_later");
    let reset_title = i18n::t("lyrics_offset_reset");

    rsx! {
        div {
            class: "absolute bottom-2 right-2 flex items-center gap-1 rounded-full bg-black/60 backdrop-blur px-1 text-white/80 z-10",
            style: "margin-bottom: env(safe-area-inset-bottom);",
            button {
                class: "{size} rounded-full hover:bg-white/10 active:bg-white/20 transition-colors",
                title: "{earlier}",
                aria_label: "{earlier}",
                onclick: {
                    let mut nudge = nudge.clone();
                    move |_| nudge(-STEP_MS)
                },
                "-"
            }
            button {
                class: "min-w-14 h-8 px-1 text-xs font-mono tabular-nums rounded-full hover:bg-white/10 transition-colors",
                title: "{reset_title}",
                aria_label: "{reset_title}",
                disabled: own == 0,
                onclick: reset,
                "{label}"
            }
            button {
                class: "{size} rounded-full hover:bg-white/10 active:bg-white/20 transition-colors",
                title: "{later}",
                aria_label: "{later}",
                onclick: {
                    let mut nudge = nudge;
                    move |_| nudge(STEP_MS)
                },
                "+"
            }
        }
    }
}
