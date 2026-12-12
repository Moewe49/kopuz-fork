//! Player-bar pieces that only exist while a podcast episode / audiobook plays (SP-U4):
//! skip buttons, the speed chip, the chapter line and chapter stepping.
//!
//! The decisions (which chapter is current, where "previous chapter" goes, how a speed or a
//! skip is labelled) are pure functions at the top of the file and unit-tested; the
//! components below only draw them and call the controller (`set_playback_speed`, a seek).
//! For music nothing here is used: [`spoken_bar_data`] returns `None`.

use config::podcast::Chapter;
use config::spoken::{SPEED_PRESETS, format_speed, next_speed_preset, skip_target};
use dioxus::prelude::*;
use hooks::spoken_policy::{effective_speed, policy_for};
use hooks::use_player_controller::PlayerController;
use reader::audiobook::chapters::{GlobalChapter, RESTART_THRESHOLD_SECS};

use crate::shared::fmt_time;

// ---- pure helpers ------------------------------------------------------------------

/// One chapter of the playing item: start in seconds inside the playing file, title (may be
/// empty; the UI then shows "Chapter N").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterEntry {
    pub start_secs: u64,
    pub title: String,
}

/// What a chapter button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterMove {
    /// Seek inside the playing file.
    Seek(u64),
    /// No chapter left in this direction: the previous / next queue entry (audiobook file,
    /// episode).
    PreviousItem,
    NextItem,
}

/// Label on a skip button: the seconds, e.g. `"15"`.
pub fn skip_label(secs: u32) -> String {
    secs.to_string()
}

/// Whether `speed` is the preset `preset` (speeds live on a 0.05 grid).
pub fn is_preset(speed: f32, preset: f32) -> bool {
    (speed - preset).abs() < 0.01
}

fn sorted_unique(mut entries: Vec<ChapterEntry>) -> Vec<ChapterEntry> {
    entries.sort_by_key(|e| e.start_secs);
    entries.dedup_by_key(|e| e.start_secs);
    entries
}

/// Chapters of a podcast episode, sorted, one per start second.
pub fn entries_from_podcast(chapters: &[Chapter]) -> Vec<ChapterEntry> {
    sorted_unique(
        chapters
            .iter()
            .map(|c| ChapterEntry {
                start_secs: c.start_ms / 1000,
                title: c.title.trim().to_string(),
            })
            .collect(),
    )
}

/// Chapters of an audiobook that lie in file `file_index`, positions relative to that file.
pub fn entries_from_book(chapters: &[GlobalChapter], file_index: usize) -> Vec<ChapterEntry> {
    sorted_unique(
        chapters
            .iter()
            .filter(|c| c.file_index == file_index)
            .map(|c| ChapterEntry {
                start_secs: u64::from(c.offset_in_file_secs),
                title: c.title.trim().to_string(),
            })
            .collect(),
    )
}

/// Index of the chapter containing `pos_secs` (the first one before the first start).
pub fn chapter_index(entries: &[ChapterEntry], pos_secs: u64) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let after = entries.partition_point(|e| e.start_secs <= pos_secs);
    Some(after.saturating_sub(1))
}

/// Text for the chapter line: the chapter's title, or `fallback(n)` (1-based) when it has
/// none. `None` without chapters.
pub fn chapter_display(
    entries: &[ChapterEntry],
    pos_secs: u64,
    fallback: impl Fn(usize) -> String,
) -> Option<String> {
    let idx = chapter_index(entries, pos_secs)?;
    let title = entries[idx].title.as_str();
    Some(if title.is_empty() {
        fallback(idx + 1)
    } else {
        title.to_string()
    })
}

/// "Previous chapter": more than [`RESTART_THRESHOLD_SECS`] into a chapter -> its start;
/// otherwise the chapter before it; before the first one -> the previous queue entry.
pub fn prev_chapter_move(entries: &[ChapterEntry], pos_secs: u64) -> ChapterMove {
    let Some(idx) = chapter_index(entries, pos_secs) else {
        return ChapterMove::PreviousItem;
    };
    let start = entries[idx].start_secs;
    if pos_secs.saturating_sub(start) > RESTART_THRESHOLD_SECS {
        return ChapterMove::Seek(start);
    }
    match idx.checked_sub(1) {
        Some(before) => ChapterMove::Seek(entries[before].start_secs),
        None => ChapterMove::PreviousItem,
    }
}

/// "Next chapter": the next start after `pos_secs`, else the next queue entry.
pub fn next_chapter_move(entries: &[ChapterEntry], pos_secs: u64) -> ChapterMove {
    entries
        .iter()
        .map(|e| e.start_secs)
        .find(|&s| s > pos_secs)
        .map_or(ChapterMove::NextItem, ChapterMove::Seek)
}

/// `"12:03"` style position for the chapter list.
fn chapter_time(secs: u64) -> String {
    let hours = secs / 3600;
    if hours == 0 {
        fmt_time(secs)
    } else {
        format!("{hours}:{:02}:{:02}", (secs % 3600) / 60, secs % 60)
    }
}

// ---- what the bar needs from the controller ------------------------------------------

/// Everything the spoken variant of a player bar shows.
#[derive(Debug, Clone, PartialEq)]
pub struct SpokenBar {
    pub skip_back_secs: u32,
    pub skip_forward_secs: u32,
    pub speed: f32,
    pub chapters: Vec<ChapterEntry>,
}

impl SpokenBar {
    /// Chapter buttons only make sense with something to step between.
    pub fn has_chapters(&self) -> bool {
        self.chapters.len() >= 2
    }
}

/// `None` while music (or nothing) plays - and then no spoken signal is subscribed, so the
/// music bars re-render exactly as before.
pub fn spoken_bar_data(ctrl: &PlayerController) -> Option<SpokenBar> {
    let track = ctrl.current_track_snapshot.read().clone()?;
    let spoken = reader::spoken::spoken_ref(&track)?;
    if !policy_for(Some(spoken.kind)).speed_controls {
        return None;
    }
    // Subscribe: speed and chapters change in the store while the item plays.
    let _ = ctrl.spoken.progress.read();
    let _ = ctrl.spoken.episodes.read();
    let _ = ctrl.spoken.books.read();

    let settings = ctrl.spoken.settings();
    let (item_speed, show_speed, chapters) = match spoken.kind {
        config::spoken::SpokenKind::Podcast => (
            ctrl.spoken
                .episode_progress(&spoken.container, &spoken.item)
                .and_then(|p| p.speed),
            ctrl.spoken
                .subscription(&spoken.container)
                .and_then(|s| s.speed),
            ctrl.spoken
                .episode(&spoken.container, &spoken.item)
                .map(|e| entries_from_podcast(&e.chapters))
                .unwrap_or_default(),
        ),
        config::spoken::SpokenKind::Audiobook => (
            ctrl.spoken
                .book_progress(&spoken.container)
                .and_then(|p| p.speed),
            None,
            hooks::spoken_playback::file_index_of(&spoken)
                .zip(ctrl.spoken.book(&spoken.container))
                .map(|(index, book)| {
                    entries_from_book(&reader::audiobook::chapters_of(&book), index)
                })
                .unwrap_or_default(),
        ),
    };
    Some(SpokenBar {
        skip_back_secs: settings.skip_back_secs,
        skip_forward_secs: settings.skip_forward_secs,
        speed: effective_speed(Some(spoken.kind), item_speed, show_speed, &settings),
        chapters,
    })
}

fn seek_to(ctrl: &PlayerController, secs: u64) {
    let mut player = ctrl.player;
    let mut progress = ctrl.current_song_progress;
    // Only show the new position when the player accepted the seek.
    if player.write().seek(std::time::Duration::from_secs(secs)) {
        progress.set(secs);
    }
}

/// Seeks `delta` seconds from the current position (clamped like `skip_target`).
fn skip_by(ctrl: &PlayerController, delta: i64) {
    let duration = *ctrl.current_song_duration.peek();
    let known = (duration > 0 && duration != u64::MAX).then_some(duration);
    let target = skip_target(*ctrl.current_song_progress.peek(), delta, known);
    seek_to(ctrl, target);
}

fn chapter_fallback(n: usize) -> String {
    i18n::t_with("audiobook-chapter-n", &[("n", n.to_string())])
}

// ---- components --------------------------------------------------------------------

/// Skip button with the seconds in its label. `large` = fullscreen sizing.
#[component]
pub fn SkipButton(forward: bool, secs: u32, #[props(default = false)] large: bool) -> Element {
    let ctrl = use_context::<PlayerController>();
    let label = if forward {
        i18n::t("spoken-skip-forward")
    } else {
        i18n::t("spoken-skip-back")
    };
    let (wrap, icon, num) = if large {
        (
            "relative w-12 h-12 flex items-center justify-center text-white hover:text-white/80 transition-colors flex-shrink-0 active:scale-90",
            "fa-solid text-3xl",
            "absolute text-[11px] font-bold leading-none pt-0.5",
        )
    } else {
        (
            "relative w-8 h-8 flex items-center justify-center text-slate-400 hover:text-white transition-all active:scale-90 shrink-0",
            "fa-solid text-lg",
            "absolute text-[8px] font-bold leading-none pt-px",
        )
    };
    let icon = format!(
        "{icon} {}",
        if forward {
            "fa-rotate-right"
        } else {
            "fa-rotate-left"
        }
    );
    let delta = i64::from(secs) * if forward { 1 } else { -1 };
    rsx! {
        button {
            class: "{wrap}",
            title: "{label} ({skip_label(secs)})",
            "aria-label": "{label}",
            onclick: move |evt| {
                evt.stop_propagation();
                skip_by(&ctrl, delta);
            },
            i { class: "{icon}", "aria-hidden": "true" }
            span { class: "{num}", "{skip_label(secs)}" }
        }
    }
}

/// The speed chip: click = next preset, right-click / long-press = preset menu.
#[component]
pub fn SpeedChip(
    speed: f32,
    #[props(default = false)] large: bool,
    /// Open the menu downwards (player bar at the top of the window).
    #[props(default = false)]
    down: bool,
) -> Element {
    let mut ctrl = use_context::<PlayerController>();
    let mut open = use_signal(|| false);
    let title = i18n::t("spoken-speed-chip");
    let chip = if large {
        "px-3 h-9 rounded-full bg-white/10 hover:bg-white/20 text-white text-sm font-semibold tabular-nums transition-colors active:scale-95 flex-shrink-0"
    } else {
        "px-2 h-6 rounded-full bg-white/10 hover:bg-white/20 text-white/90 text-[11px] font-semibold tabular-nums transition-colors active:scale-95 shrink-0"
    };
    let menu_pos = if down {
        "top-full mt-2"
    } else {
        "bottom-full mb-2"
    };
    rsx! {
        div { class: "relative shrink-0",
            button {
                class: "{chip}",
                title: "{title}",
                "aria-label": "{title}",
                onclick: move |evt| {
                    evt.stop_propagation();
                    ctrl.set_playback_speed(next_speed_preset(speed));
                },
                oncontextmenu: move |evt| {
                    evt.prevent_default();
                    evt.stop_propagation();
                    open.set(true);
                },
                "{format_speed(speed)}"
            }
            if *open.read() {
                div {
                    class: "fixed inset-0 z-40",
                    onclick: move |evt| {
                        evt.stop_propagation();
                        open.set(false);
                    },
                    oncontextmenu: move |evt| {
                        evt.prevent_default();
                        open.set(false);
                    },
                }
                div {
                    class: "absolute {menu_pos} left-1/2 -translate-x-1/2 z-50 flex flex-col p-1 rounded-lg bg-black/90 border border-white/10 shadow-xl",
                    for preset in SPEED_PRESETS {
                        button {
                            key: "{preset}",
                            class: if is_preset(speed, preset) {
                                "px-4 py-1 rounded text-xs font-semibold text-white bg-white/15 tabular-nums"
                            } else {
                                "px-4 py-1 rounded text-xs text-white/70 hover:bg-white/10 hover:text-white tabular-nums"
                            },
                            onclick: move |evt| {
                                evt.stop_propagation();
                                ctrl.set_playback_speed(preset);
                                open.set(false);
                            },
                            "{format_speed(preset)}"
                        }
                    }
                }
            }
        }
    }
}

/// Title of the current chapter (nothing without chapters).
#[component]
pub fn ChapterLine(
    chapters: Vec<ChapterEntry>,
    #[props(default = "")] class: &'static str,
) -> Element {
    let ctrl = use_context::<PlayerController>();
    let position = *ctrl.current_song_progress.read();
    match chapter_display(&chapters, position, chapter_fallback) {
        Some(text) => rsx! { span { class: "{class}", title: "{text}", "{text}" } },
        None => rsx! {},
    }
}

/// Previous / next chapter button (fullscreen).
#[component]
pub fn ChapterStep(forward: bool, chapters: Vec<ChapterEntry>) -> Element {
    let mut ctrl = use_context::<PlayerController>();
    let label = if forward {
        i18n::t("spoken-chapter-next")
    } else {
        i18n::t("spoken-chapter-prev")
    };
    let icon = if forward {
        "fa-solid fa-forward-step text-3xl"
    } else {
        "fa-solid fa-backward-step text-3xl"
    };
    rsx! {
        button {
            class: "text-white hover:text-white/80 transition-colors flex-shrink-0",
            title: "{label}",
            "aria-label": "{label}",
            onclick: move |_| {
                let pos = *ctrl.current_song_progress.peek();
                let step = if forward {
                    next_chapter_move(&chapters, pos)
                } else {
                    prev_chapter_move(&chapters, pos)
                };
                match step {
                    ChapterMove::Seek(secs) => seek_to(&ctrl, secs),
                    ChapterMove::PreviousItem => ctrl.play_prev(),
                    ChapterMove::NextItem => ctrl.play_next(),
                }
            },
            i { class: "{icon}" }
        }
    }
}

/// Chapter list (side panel / queue tab): the current chapter is highlighted, a click seeks.
#[component]
pub fn ChapterList(chapters: Vec<ChapterEntry>) -> Element {
    let ctrl = use_context::<PlayerController>();
    let position = *ctrl.current_song_progress.read();
    let current = chapter_index(&chapters, position);
    rsx! {
        div { class: "flex-1 overflow-y-auto py-2",
            for (idx, chapter) in chapters.iter().enumerate() {
                button {
                    key: "{idx}",
                    class: if Some(idx) == current {
                        "w-full flex items-center gap-3 px-4 py-2 text-left bg-white/10 text-white"
                    } else {
                        "w-full flex items-center gap-3 px-4 py-2 text-left text-white/70 hover:bg-white/5 hover:text-white"
                    },
                    onclick: {
                        let start = chapter.start_secs;
                        move |_| seek_to(&ctrl, start)
                    },
                    span { class: "text-[11px] font-mono text-white/40 shrink-0 w-14", "{chapter_time(chapter.start_secs)}" }
                    span { class: "text-sm truncate",
                        if chapter.title.is_empty() {
                            "{chapter_fallback(idx + 1)}"
                        } else {
                            "{chapter.title}"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(start_secs: u64, title: &str) -> ChapterEntry {
        ChapterEntry {
            start_secs,
            title: title.to_string(),
        }
    }

    fn sample() -> Vec<ChapterEntry> {
        vec![entry(0, "Intro"), entry(300, ""), entry(900, "End")]
    }

    #[test]
    fn skip_label_is_the_plain_number() {
        assert_eq!(skip_label(15), "15");
        assert_eq!(skip_label(30), "30");
        assert_eq!(skip_label(0), "0");
    }

    #[test]
    fn speed_chip_cycles_through_presets_and_wraps() {
        let mut speed = 1.0;
        let mut seen = Vec::new();
        for _ in 0..SPEED_PRESETS.len() {
            speed = next_speed_preset(speed);
            seen.push(format_speed(speed));
        }
        assert_eq!(
            seen,
            [
                "1.25×", "1.5×", "1.75×", "2×", "2.5×", "3×", "0.5×", "0.75×", "1×"
            ]
        );
        // An off-preset speed (set elsewhere) jumps to the next preset above it.
        assert_eq!(format_speed(next_speed_preset(1.1)), "1.25×");
    }

    #[test]
    fn preset_match_tolerates_float_noise() {
        assert!(is_preset(1.5, 1.5));
        assert!(is_preset(1.500_000_2, 1.5));
        assert!(!is_preset(1.55, 1.5));
    }

    #[test]
    fn chapter_index_finds_the_containing_chapter() {
        let list = sample();
        assert_eq!(chapter_index(&list, 0), Some(0));
        assert_eq!(chapter_index(&list, 299), Some(0));
        assert_eq!(chapter_index(&list, 300), Some(1));
        assert_eq!(chapter_index(&list, 5000), Some(2));
        assert_eq!(chapter_index(&[], 10), None);
        // Before the first start (chapters not starting at 0): the first chapter.
        assert_eq!(
            chapter_index(&[entry(60, "a"), entry(120, "b")], 10),
            Some(0)
        );
    }

    #[test]
    fn chapter_display_uses_title_or_numbered_fallback() {
        let list = sample();
        let fallback = |n: usize| format!("Chapter {n}");
        assert_eq!(
            chapter_display(&list, 10, fallback).as_deref(),
            Some("Intro")
        );
        assert_eq!(
            chapter_display(&list, 400, fallback).as_deref(),
            Some("Chapter 2")
        );
        assert_eq!(
            chapter_display(&list, 901, fallback).as_deref(),
            Some("End")
        );
        assert_eq!(chapter_display(&[], 10, fallback), None);
    }

    #[test]
    fn prev_chapter_restarts_then_steps_back_then_leaves_the_item() {
        let list = sample();
        // Well inside chapter 2: back to its start.
        assert_eq!(prev_chapter_move(&list, 500), ChapterMove::Seek(300));
        // Just after a start: the chapter before.
        assert_eq!(prev_chapter_move(&list, 302), ChapterMove::Seek(0));
        // Exactly the restart threshold still counts as "just started".
        assert_eq!(
            prev_chapter_move(&list, 300 + RESTART_THRESHOLD_SECS),
            ChapterMove::Seek(0)
        );
        // First chapter, just started: the previous queue entry.
        assert_eq!(prev_chapter_move(&list, 2), ChapterMove::PreviousItem);
        // First chapter, well in: restart it.
        assert_eq!(prev_chapter_move(&list, 100), ChapterMove::Seek(0));
        assert_eq!(prev_chapter_move(&[], 100), ChapterMove::PreviousItem);
    }

    #[test]
    fn next_chapter_seeks_or_leaves_the_item() {
        let list = sample();
        assert_eq!(next_chapter_move(&list, 0), ChapterMove::Seek(300));
        assert_eq!(next_chapter_move(&list, 300), ChapterMove::Seek(900));
        assert_eq!(next_chapter_move(&list, 900), ChapterMove::NextItem);
        assert_eq!(next_chapter_move(&[], 0), ChapterMove::NextItem);
    }

    #[test]
    fn podcast_entries_are_sorted_unique_and_trimmed() {
        let chapters = [
            Chapter {
                start_ms: 600_000,
                title: " Later ".into(),
                ..Default::default()
            },
            Chapter {
                start_ms: 0,
                title: "First".into(),
                ..Default::default()
            },
            Chapter {
                start_ms: 600_400,
                title: "Dup".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            entries_from_podcast(&chapters),
            vec![entry(0, "First"), entry(600, "Later")]
        );
    }

    #[test]
    fn book_entries_only_cover_the_playing_file() {
        let gc = |file_index: usize, offset: u32, title: &str| GlobalChapter {
            title: title.into(),
            start_secs: 0,
            end_secs: 0,
            file_index,
            offset_in_file_secs: offset,
        };
        let list = [gc(0, 0, "A"), gc(0, 300, "B"), gc(1, 0, "C")];
        assert_eq!(
            entries_from_book(&list, 0),
            vec![entry(0, "A"), entry(300, "B")]
        );
        assert_eq!(entries_from_book(&list, 1), vec![entry(0, "C")]);
        assert!(entries_from_book(&list, 2).is_empty());
    }

    #[test]
    fn chapter_time_adds_hours_only_when_needed() {
        assert_eq!(chapter_time(65), "1:05");
        assert_eq!(chapter_time(3600), "1:00:00");
        assert_eq!(chapter_time(3 * 3600 + 12 * 60 + 5), "3:12:05");
    }

    #[test]
    fn has_chapters_needs_two() {
        let bar = |chapters| SpokenBar {
            skip_back_secs: 15,
            skip_forward_secs: 30,
            speed: 1.0,
            chapters,
        };
        assert!(!bar(vec![]).has_chapters());
        assert!(!bar(vec![entry(0, "a")]).has_chapters());
        assert!(bar(sample()).has_chapters());
    }
}
