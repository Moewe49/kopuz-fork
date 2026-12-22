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
    let mut picker_open = use_signal(|| false);

    // Key of the playing track for per-track offsets (stable across stream URL changes).
    let track_key = use_memo(move || {
        ctrl.current_track_snapshot
            .read()
            .as_ref()
            .map(|t| config::lyrics_track_key(&t.path.to_string_lossy()))
            .unwrap_or_default()
    });

    // Whether the user picked these lyrics by hand (offers a reset). Re-read when they change.
    let has_override = use_memo(move || {
        let _ = lyrics.read();
        let key = track_key();
        !key.is_empty() && utils::lyrics::manual::load_override(&key).is_some()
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
            "if (window.__{layout}_stopLyrics) window.__{layout}_stopLyrics(); \
             delete window.__{layout}_updateLyrics; delete window.__{layout}_stopLyrics;"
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

                // Word-timed lines hold one span per word: data-cs is its start and data-ce its
                // end in seconds. The active line's words are wiped left to right by sliding a
                // hard-edged gradient clipped to the text, driven by a requestAnimationFrame
                // loop that extrapolates the player clock between the Rust ticks.
                const UNSUNG_ALPHA = 0.45;
                const MAX_FILL_SECS = 1.2;
                const MAX_EXTRAPOLATE_SECS = 0.3;
                const FILL_STEPS = 200;
                const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
                let clock = {{ time: 0, at: performance.now(), playing: false }};
                let frame = 0;

                let clockNow = () => {{
                    if (!clock.playing) return clock.time;
                    const elapsed = (performance.now() - clock.at) / 1000;
                    return clock.time + Math.min(elapsed, MAX_EXTRAPOLATE_SECS);
                }};
                let words = (el) => el.querySelectorAll('[data-cs]');
                let mode = () => reduceMotion.matches ? 'reduced' : 'smooth';
                let primeWords = (el) => {{
                    if (!reduceMotion.matches) {{
                        const sung = 'rgba(255,255,255,1)';
                        const unsung = `rgba(255,255,255,${{UNSUNG_ALPHA}})`;
                        for (const w of words(el)) {{
                            w.style.color = 'transparent';
                            w.style.webkitTextFillColor = 'transparent';
                            w.style.backgroundImage = `linear-gradient(to right, ${{sung}} 0%, ${{sung}} 46%, ${{unsung}} 54%, ${{unsung}} 100%)`;
                            w.style.backgroundSize = '220% 100%';
                            w.style.backgroundRepeat = 'no-repeat';
                            w.style.backgroundPositionX = '99%';
                            w.style.webkitBackgroundClip = 'text';
                            w.style.backgroundClip = 'text';
                        }}
                    }}
                    el.dataset.primed = mode();
                }};
                let clearWords = (el) => {{
                    for (const w of words(el)) {{
                        w.style.cssText = '';
                        delete w.dataset.step;
                    }}
                    delete el.dataset.primed;
                }};
                let paintWords = (el, time) => {{
                    if (el.dataset.primed !== mode()) {{
                        clearWords(el);
                        primeWords(el);
                    }}
                    for (const w of words(el)) {{
                        const start = +w.dataset.cs;
                        if (reduceMotion.matches) {{
                            // no motion: the word simply lights up when it starts
                            const o = time >= start ? '' : String(UNSUNG_ALPHA);
                            if (w.style.opacity !== o) w.style.opacity = o;
                            continue;
                        }}
                        const span = Math.max(Math.min(+w.dataset.ce - start, MAX_FILL_SECS), 0.05);
                        const fill = Math.min(Math.max((time - start) / span, 0), 1);
                        const step = Math.round(fill * FILL_STEPS);
                        if (w.dataset.step !== String(step)) {{
                            w.dataset.step = String(step);
                            w.style.backgroundPositionX = (99 - (step / FILL_STEPS) * 98) + '%';
                        }}
                    }}
                }};
                let tick = () => {{
                    frame = 0;
                    if (!currEl || !currEl.isConnected || !currEl.querySelector('[data-cs]')) return;
                    paintWords(currEl, clockNow());
                    // paused: the clock stands still, so there is nothing to animate
                    if (clock.playing) frame = requestAnimationFrame(tick);
                }};
                window.__{layout}_stopLyrics = () => {{
                    if (frame) cancelAnimationFrame(frame);
                    frame = 0;
                }};

                window.__{layout}_updateLyrics = (nextIndex, time, playing) => {{
                    clock = {{ time, at: performance.now(), playing }};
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
                        if (playing && !frame && nextEl.querySelector('[data-cs]')) {{
                            frame = requestAnimationFrame(tick);
                        }}
                    }}
                }}
            "#,
        ));
    });

    use_resource(move || {
        let lyrics = lyrics.read().clone();

        // scroll to top on lyrics change
        // and forget the old song's active line: the line nodes are reused by
        // index, so a new song on the same index would otherwise neither scroll
        // to it nor prime its words (seen after a track change while hidden)
        let _scroll_to_top = eval(&format!(
            "document.getElementById('{layout}-lyrics-content')?.scrollTo({{ top: 0, left: 0, behavior: 'smooth' }}); window.__{layout}_updateLyrics?.(-1, 0, false);"
        ));

        async move {
            if let Some(Some(utils::lyrics::Lyrics::Synced(lines))) = lyrics {
                let mut sleep_duration_ms: u64;

                let times = lines.iter().map(|l| l.start_time).collect::<Vec<_>>();
                // The JS side extrapolates from the clock, so a webview call is
                // only needed when the line / play state changes or to resync.
                // Evaluating 20-60x per second even while paused or hidden
                // piles up IPC work that drains as a freeze on return.
                let mut last_sent: Option<(Option<usize>, bool)> = None;
                let mut last_sent_at = web_time::Instant::now();

                loop {
                    // Nobody sees the lines while the window is minimized or in
                    // the tray; the next visible tick scrolls to the current one.
                    if !utils::ui_visibility::visible() {
                        last_sent = None;
                        utils::sleep(std::time::Duration::from_millis(500)).await;
                        continue;
                    }
                    // peek: an offset change applies on the next tick without restarting the loop
                    let offset_secs =
                        config.peek().lyrics_offset_for(&track_key.peek()) as f64 / 1000.0;
                    let current_time = ctrl.displayed_progress_secs_f64() - offset_secs;
                    let playing = *ctrl.is_playing.peek();
                    // Binary search to find the active line.
                    // `partition_point(|t| t <= current_time)` returns the index of the first
                    // timestamp greater than `current_time`.
                    // Therefore `n - 1` is the last timestamp less than or equal to it.
                    // If the result is 0, we are before the first line.
                    let line = match times.partition_point(|&t| t <= current_time) {
                        0 => None,
                        n => Some(n - 1),
                    };
                    let changed = last_sent != Some((line, playing));
                    let due = changed
                        || (playing
                            && last_sent_at.elapsed() >= std::time::Duration::from_millis(250));
                    if !due {
                        let wait = if playing { 50 } else { 250 };
                        utils::sleep(std::time::Duration::from_millis(wait)).await;
                        continue;
                    }
                    last_sent = Some((line, playing));
                    last_sent_at = web_time::Instant::now();
                    if let Some(current_line_index) = line {
                        let _ = eval(&format!(
                            "window.__{layout}_updateLyrics({current_line_index}, {current_time}, {playing})"
                        ));

                        sleep_duration_ms = times
                            .get(current_line_index.saturating_add(1))
                            .map(|next_time| {
                                ((*next_time - current_time) * 1000.0).clamp(16.0, 50.0) as u64
                            })
                            .unwrap_or(50);
                    } else {
                        // we are before the first line, invalidate current line
                        let _ = eval(&format!(
                            "window.__{layout}_updateLyrics(-1, {current_time}, {playing})"
                        ));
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
                                                if ctrl.player.write().seek(std::time::Duration::from_secs_f64(target)) {
                                                    current_song_progress.set(target as u64);
                                                }
                                            }
                                        },
                                        if line.chunks.is_empty() {
                                            "{line.text}"
                                        } else {
                                            for (j, (chunk, end)) in line.chunks.iter().zip(utils::lyrics::chunk_end_times(lines, i)).enumerate() {
                                                span {
                                                    key: "{j}",
                                                    "data-cs": "{chunk.start_time}",
                                                    "data-ce": "{end}",
                                                    "{chunk.text}"
                                                }
                                            }
                                        }
                                        if let Some(translation) = &line.translation {
                                            span { class: "block text-sm font-normal opacity-70 leading-snug mt-0.5 whitespace-pre-wrap", "{translation}" }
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
                        Some(None) => rsx! {
                            div { class: "flex flex-col items-center gap-3 py-8",
                                p { class: "text-white/60", "{i18n::t(\"lyrics_picker_not_found\")}" }
                                button {
                                    class: "px-5 h-10 rounded-full bg-white text-black text-sm font-medium hover:bg-white/90 active:bg-white/80 transition-colors",
                                    onclick: move |_| picker_open.set(true),
                                    "{i18n::t(\"lyrics_picker_find\")}"
                                }
                            }
                        },
                        None => rsx! { "{i18n::t(\"loading_lyrics\")}" },
                    }
                }
            }
            if matches!(&*lyrics.read(), Some(Some(_))) {
                {
                    let wrong = i18n::t("lyrics_picker_wrong");
                    let reset = i18n::t("lyrics_picker_reset");
                    let btn = match layout {
                        LayoutMode::Fullscreen => "w-10 h-10 text-base",
                        LayoutMode::Rightbar => "w-8 h-8 text-xs",
                    };
                    rsx! {
                        div {
                            class: "absolute bottom-2 left-2 flex items-center gap-1 rounded-full bg-black/60 backdrop-blur px-1 text-white/70 z-10",
                            style: "margin-bottom: env(safe-area-inset-bottom);",
                            button {
                                class: "{btn} rounded-full hover:bg-white/10 active:bg-white/20 transition-colors",
                                title: "{wrong}",
                                aria_label: "{wrong}",
                                onclick: move |_| picker_open.set(true),
                                i { class: "fa-solid fa-magnifying-glass" }
                            }
                            if has_override() {
                                button {
                                    class: "{btn} rounded-full hover:bg-white/10 active:bg-white/20 transition-colors",
                                    title: "{reset}",
                                    aria_label: "{reset}",
                                    onclick: move |_| {
                                        let track = ctrl.current_track_snapshot.peek().clone();
                                        let settings = hooks::lyrics::LyricsSettings::from_config(&config.peek());
                                        crate::lyrics_picker::reset_override(&track_key.peek(), lyrics, track, settings);
                                    },
                                    i { class: "fa-solid fa-rotate-left" }
                                }
                            }
                        }
                    }
                }
            }
            if matches!(&*lyrics.read(), Some(Some(utils::lyrics::Lyrics::Synced(_)))) {
                LyricsOffsetPill { config, track_key: track_key(), layout }
            }
            if picker_open() {
                crate::lyrics_picker::LyricsPicker {
                    lyrics,
                    track_key: track_key(),
                    on_close: move |_| picker_open.set(false),
                }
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
    let reset = { move |_| config.write().set_track_lyrics_offset(&track_key, 0) };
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
