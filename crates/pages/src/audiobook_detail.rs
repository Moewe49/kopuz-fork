//! One audiobook (SP-U3): header with cover and length, the "Resume at 3:12:05 · Chapter 7"
//! button, "mark finished" / "reset progress" and the chapter list (current chapter
//! highlighted, duration per chapter, click = play from that chapter).
//!
//! Playback queues every file of the book in order and starts at the right file/offset
//! (`reader::audiobook::chapters::locate`). Titles come from file tags and are only ever
//! rendered as text nodes.

use config::audiobook::BookProgress;
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use hooks::use_spoken::SpokenStore;
use kopuz_route::Route;
use reader::Track;
use reader::audiobook::Book;
use reader::audiobook::chapters::{
    GlobalChapter, chapter_index_at, chapters_of, locate, progress_at,
};

use crate::audiobooks::{BookLabel, book_label, format_clock, label_text, position_secs};

// ============================================================================
// Pure helpers (unit tested below)
// ============================================================================

/// What the main button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayKind {
    /// Not started: from the beginning.
    Start,
    /// Started: continue at `global_secs` (the controller applies smart rewind).
    Resume { global_secs: u64 },
    /// Finished: from the beginning again.
    Again,
}

pub fn play_kind(book: &Book, progress: Option<&BookProgress>) -> PlayKind {
    match book_label(book, progress) {
        BookLabel::NotStarted { .. } => PlayKind::Start,
        BookLabel::InProgress { .. } => PlayKind::Resume {
            global_secs: position_secs(book, progress),
        },
        BookLabel::Finished => PlayKind::Again,
    }
}

/// The title tag of a chapter if it has one (an empty one is shown as "Chapter N").
pub fn chapter_title(chapter: &GlobalChapter) -> Option<&str> {
    let title = chapter.title.trim();
    (!title.is_empty()).then_some(title)
}

/// Length of a chapter in seconds.
pub fn chapter_len(chapter: &GlobalChapter) -> u64 {
    chapter.end_secs.saturating_sub(chapter.start_secs)
}

/// The chapter to highlight: the one at the listening position of a started, unfinished book.
pub fn current_chapter(
    book: &Book,
    chapters: &[GlobalChapter],
    progress: Option<&BookProgress>,
) -> Option<usize> {
    match play_kind(book, progress) {
        PlayKind::Resume { global_secs } => chapter_index_at(chapters, global_secs),
        PlayKind::Start | PlayKind::Again => None,
    }
}

/// Queue for playing `book` from `global_secs`: one track per file in play order, the
/// index of the file to start with and the offset (seconds) inside it. `None` for a book
/// without files.
pub fn queue_from(book: &Book, global_secs: u64) -> Option<(Vec<Track>, usize, u32)> {
    let (file_index, offset) = locate(book, global_secs)?;
    let tracks: Vec<Track> = (0..book.files.len())
        .filter_map(|i| reader::spoken::book_file_track(book, i))
        .collect();
    (tracks.len() == book.files.len()).then_some((tracks, file_index, offset))
}

/// `prev` after "mark finished": at the end of the book, `finished` set, speed and
/// bookmarks kept.
pub fn mark_finished(book: &Book, prev: &BookProgress, now: u64) -> BookProgress {
    BookProgress {
        finished: true,
        ..progress_at(book, prev, book.total_secs, now)
    }
}

/// `prev` after "reset progress": back at the start, not finished, never played. Speed
/// and bookmarks are kept.
pub fn reset_progress(prev: &BookProgress) -> BookProgress {
    BookProgress {
        file_index: 0,
        offset_secs: 0,
        last_played_at: 0,
        finished: false,
        ..prev.clone()
    }
}

/// Display title of chapter number `index` (0-based).
fn chapter_display(chapter: &GlobalChapter, index: usize) -> String {
    match chapter_title(chapter) {
        Some(title) => title.to_string(),
        None => i18n::t_with("audiobook-chapter-n", &[("n", (index + 1).to_string())]),
    }
}

// ============================================================================
// Actions
// ============================================================================

/// Queues the book and starts it at `global_secs`. The position is stored first, so the
/// controller starts exactly there (no smart rewind for an explicit chapter choice).
fn play_book_at(store: SpokenStore, mut ctrl: PlayerController, book: &Book, global_secs: u64) {
    let Some((tracks, file_index, offset)) = queue_from(book, global_secs) else {
        return;
    };
    let prev = store.book_progress(&book.id).unwrap_or_default();
    store.set_book_progress(
        &book.id,
        progress_at(book, &prev, global_secs, config::plays::now_secs()),
        true,
    );
    ctrl.play_queue_at(tracks, file_index, u64::from(offset));
}

/// Continues a started book: the stored position and the smart-rewind are the
/// controller's business.
fn resume_book(mut ctrl: PlayerController, book: &Book, global_secs: u64) {
    if let Some((tracks, file_index, _)) = queue_from(book, global_secs) {
        ctrl.play_queue_at(tracks, file_index, 0);
    }
}

// ============================================================================
// Page
// ============================================================================

const ACTION_BUTTON: &str = "px-3 py-1.5 rounded-full text-sm text-white/70 hover:text-white \
    hover:bg-white/10 transition-colors flex items-center gap-2";

#[component]
pub fn AudiobookDetailPage(
    config: Signal<config::AppConfig>,
    mut selected_audiobook_id: Signal<Option<String>>,
    mut current_route: Signal<Route>,
) -> Element {
    let store = use_context::<SpokenStore>();
    let ctrl = use_context::<PlayerController>();
    let is_modern = config.read().ui_style == config::UiStyle::Modern;

    let wrapper = if cfg!(target_os = "android") {
        "px-4 pt-2 pb-28 w-full h-full overflow-y-auto"
    } else if is_modern {
        "px-6 pt-6 pb-24 w-full h-full overflow-y-auto"
    } else {
        "p-8 w-full h-full overflow-y-auto"
    };

    let book_id = selected_audiobook_id.read().clone();
    let book = book_id.as_deref().and_then(|id| {
        store
            .books
            .read()
            .books
            .iter()
            .find(|b| b.id == id)
            .cloned()
    });

    let back_button = rsx! {
        button {
            class: "mb-4 text-sm text-white/50 hover:text-white transition-colors flex items-center gap-2",
            onclick: move |_| {
                selected_audiobook_id.set(None);
                current_route.set(Route::Audiobooks);
            },
            i { class: "fa-solid fa-arrow-left text-xs" }
            "{i18n::t(\"audiobooks-title\")}"
        }
    };

    let Some(book) = book else {
        return rsx! {
            div { class: "{wrapper}",
                {back_button}
                p { class: "text-sm text-white/40", "{i18n::t(\"audiobook-not-found\")}" }
            }
        };
    };

    let progress = store.progress.read().books.get(&book.id).cloned();
    let chapters = chapters_of(&book);
    let current = current_chapter(&book, &chapters, progress.as_ref());
    let kind = play_kind(&book, progress.as_ref());
    let label = label_text(book_label(&book, progress.as_ref()));
    let has_progress = progress
        .as_ref()
        .is_some_and(|p| p.finished || p.file_index > 0 || p.offset_secs > 0);
    let is_finished = progress.as_ref().is_some_and(|p| p.finished);
    let cover = utils::format_artwork_url(book.cover_path.as_ref());

    let main_label = match kind {
        PlayKind::Start => i18n::t("audiobook-start"),
        PlayKind::Again => i18n::t("audiobook-play-again"),
        PlayKind::Resume { global_secs } => {
            let n = chapter_index_at(&chapters, global_secs).unwrap_or(0);
            let chapter = chapters
                .get(n)
                .map(|c| chapter_display(c, n))
                .unwrap_or_default();
            i18n::t_with(
                "audiobook-resume",
                &[("time", format_clock(global_secs)), ("chapter", chapter)],
            )
        }
    };

    let (book_play, book_finish, book_reset) = (book.clone(), book.clone(), book.clone());
    let rows: Vec<(usize, GlobalChapter)> = chapters.iter().cloned().enumerate().collect();
    let book_rows = book.clone();

    rsx! {
        div { class: "{wrapper}",
            {back_button}
            div { class: "flex flex-col sm:flex-row gap-6 mb-8",
                div { class: "w-48 h-48 shrink-0 rounded-2xl overflow-hidden bg-white/5 flex items-center justify-center",
                    if let Some(cover) = cover {
                        img { src: "{cover}", alt: "", class: "w-full h-full object-cover" }
                    } else {
                        i { class: "fa-solid fa-book text-4xl text-white/30" }
                    }
                }
                div { class: "min-w-0 flex-1",
                    h1 { class: "text-3xl font-bold text-white mb-1", "{book.title}" }
                    if !book.author.is_empty() {
                        p { class: "text-base text-slate-400 mb-1", "{book.author}" }
                    }
                    p { class: "text-sm text-white/40 mb-4", "{label}" }
                    div { class: "flex items-center gap-2 flex-wrap",
                        button {
                            class: "px-5 py-2 rounded-full text-sm font-semibold text-white bg-indigo-500/80 hover:bg-indigo-500 transition-colors flex items-center gap-2",
                            disabled: book.files.is_empty(),
                            onclick: move |_| match kind {
                                PlayKind::Resume { global_secs } => resume_book(ctrl, &book_play, global_secs),
                                PlayKind::Start | PlayKind::Again => play_book_at(store, ctrl, &book_play, 0),
                            },
                            i { class: "fa-solid fa-play text-xs" }
                            "{main_label}"
                        }
                        if !is_finished {
                            button {
                                class: ACTION_BUTTON,
                                onclick: move |_| {
                                    let prev = store.book_progress(&book_finish.id).unwrap_or_default();
                                    store.set_book_progress(
                                        &book_finish.id,
                                        mark_finished(&book_finish, &prev, config::plays::now_secs()),
                                        true,
                                    );
                                },
                                i { class: "fa-solid fa-check text-xs" }
                                "{i18n::t(\"audiobook-mark-finished\")}"
                            }
                        }
                        if has_progress {
                            button {
                                class: ACTION_BUTTON,
                                onclick: move |_| {
                                    let prev = store.book_progress(&book_reset.id).unwrap_or_default();
                                    store.set_book_progress(&book_reset.id, reset_progress(&prev), true);
                                },
                                i { class: "fa-solid fa-rotate-left text-xs" }
                                "{i18n::t(\"audiobook-reset\")}"
                            }
                        }
                    }
                }
            }

            h2 { class: "text-lg font-semibold text-white mb-2", "{i18n::t(\"spoken-chapters\")}" }
            if rows.is_empty() {
                p { class: "text-sm text-white/40", "{i18n::t(\"audiobook-no-chapters\")}" }
            } else {
                div { class: "flex flex-col divide-y divide-white/5",
                    for (index, chapter) in rows {
                        ChapterRow {
                            key: "{index}",
                            book: book_rows.clone(),
                            index,
                            chapter,
                            is_current: current == Some(index),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ChapterRow(book: Book, index: usize, chapter: GlobalChapter, is_current: bool) -> Element {
    let store = use_context::<SpokenStore>();
    let ctrl = use_context::<PlayerController>();
    let title = chapter_display(&chapter, index);
    let length = format_clock(chapter_len(&chapter));
    let start = chapter.start_secs;
    let row_class = if is_current {
        "py-3 px-2 flex items-center gap-3 text-left w-full bg-white/10 rounded-lg"
    } else {
        "py-3 px-2 flex items-center gap-3 text-left w-full hover:bg-white/5 rounded-lg transition-colors"
    };

    rsx! {
        button {
            class: "{row_class}",
            title: "{title}",
            aria_current: if is_current { "true" },
            onclick: move |_| play_book_at(store, ctrl, &book, start),
            span { class: "w-8 shrink-0 text-xs text-white/40 text-right", "{index + 1}" }
            span {
                class: if is_current { "min-w-0 flex-1 text-sm font-semibold text-indigo-300 truncate" } else { "min-w-0 flex-1 text-sm text-white truncate" },
                "{title}"
            }
            span { class: "text-xs text-white/40 shrink-0", "{length}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reader::audiobook::{BookFile, FileChapter};

    /// File 0: 1000 s with chapters at 0 / 400; file 1: 2000 s without chapters.
    fn book() -> Book {
        Book {
            id: "b".into(),
            title: "B".into(),
            author: "A".into(),
            files: vec![
                BookFile {
                    path: "/b/1.m4b".into(),
                    title: "One".into(),
                    duration_secs: 1000,
                    chapters: vec![
                        FileChapter {
                            title: "Intro".into(),
                            start_secs: 0,
                        },
                        FileChapter {
                            title: String::new(),
                            start_secs: 400,
                        },
                    ],
                },
                BookFile {
                    path: "/b/2.mp3".into(),
                    title: "Two".into(),
                    duration_secs: 2000,
                    chapters: vec![],
                },
            ],
            total_secs: 3000,
            ..Default::default()
        }
    }

    fn at(file_index: u32, offset_secs: u32) -> BookProgress {
        BookProgress {
            file_index,
            offset_secs,
            last_played_at: 5,
            ..Default::default()
        }
    }

    #[test]
    fn play_kind_follows_progress() {
        let b = book();
        assert_eq!(play_kind(&b, None), PlayKind::Start);
        assert_eq!(play_kind(&b, Some(&at(0, 2))), PlayKind::Start);
        assert_eq!(
            play_kind(&b, Some(&at(1, 500))),
            PlayKind::Resume { global_secs: 1500 }
        );
        let finished = BookProgress {
            finished: true,
            ..at(1, 500)
        };
        assert_eq!(play_kind(&b, Some(&finished)), PlayKind::Again);
    }

    #[test]
    fn current_chapter_is_the_one_at_the_position() {
        let b = book();
        let chapters = chapters_of(&b);
        assert_eq!(chapters.len(), 3);
        assert_eq!(current_chapter(&b, &chapters, None), None);
        assert_eq!(current_chapter(&b, &chapters, Some(&at(0, 100))), Some(0));
        assert_eq!(current_chapter(&b, &chapters, Some(&at(0, 450))), Some(1));
        assert_eq!(current_chapter(&b, &chapters, Some(&at(1, 10))), Some(2));
        let finished = BookProgress {
            finished: true,
            ..at(1, 10)
        };
        assert_eq!(current_chapter(&b, &chapters, Some(&finished)), None);
    }

    #[test]
    fn chapter_helpers() {
        let b = book();
        let chapters = chapters_of(&b);
        assert_eq!(chapter_title(&chapters[0]), Some("Intro"));
        assert_eq!(chapter_title(&chapters[1]), None);
        assert_eq!(chapter_len(&chapters[0]), 400);
        assert_eq!(chapter_len(&chapters[1]), 600);
        assert_eq!(chapter_len(&chapters[2]), 2000);
        let blank = GlobalChapter {
            title: "  ".into(),
            start_secs: 5,
            end_secs: 2,
            file_index: 0,
            offset_in_file_secs: 0,
        };
        assert_eq!(chapter_title(&blank), None);
        assert_eq!(chapter_len(&blank), 0);
    }

    #[test]
    fn queue_lists_all_files_and_starts_at_the_right_one() {
        let b = book();
        let (tracks, index, offset) = queue_from(&b, 1500).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!((index, offset), (1, 500));
        assert_eq!(tracks[0].path, std::path::PathBuf::from("/b/1.m4b"));
        assert_eq!(tracks[1].path, std::path::PathBuf::from("/b/2.mp3"));
        // the first byte of file 1 belongs to file 1
        assert_eq!(queue_from(&b, 1000).map(|(_, i, o)| (i, o)), Some((1, 0)));
        assert_eq!(queue_from(&b, 0).map(|(_, i, o)| (i, o)), Some((0, 0)));
        // beyond the end clamps to the end of the last file
        assert_eq!(
            queue_from(&b, 99_999).map(|(_, i, o)| (i, o)),
            Some((1, 2000))
        );
        assert!(queue_from(&Book::default(), 0).is_none());
    }

    #[test]
    fn mark_finished_moves_to_the_end_and_keeps_extras() {
        let b = book();
        let prev = BookProgress {
            speed: Some(1.5),
            ..at(0, 100)
        };
        let done = mark_finished(&b, &prev, 777);
        assert!(done.finished);
        assert_eq!((done.file_index, done.offset_secs), (1, 2000));
        assert_eq!(done.last_played_at, 777);
        assert_eq!(done.speed, Some(1.5));
        // even a book shorter than the "played" tail ends up finished
        let tiny = Book {
            files: vec![BookFile {
                duration_secs: 10,
                ..Default::default()
            }],
            total_secs: 10,
            ..Default::default()
        };
        assert!(mark_finished(&tiny, &BookProgress::default(), 1).finished);
    }

    #[test]
    fn reset_goes_back_to_the_start_and_keeps_extras() {
        let prev = BookProgress {
            finished: true,
            speed: Some(2.0),
            bookmarks: vec![config::audiobook::Bookmark::default()],
            ..at(1, 900)
        };
        let reset = reset_progress(&prev);
        assert_eq!(
            (reset.file_index, reset.offset_secs, reset.last_played_at),
            (0, 0, 0)
        );
        assert!(!reset.finished);
        assert_eq!(reset.speed, Some(2.0));
        assert_eq!(reset.bookmarks.len(), 1);
    }

    #[test]
    fn explicit_chapter_start_gets_progress_without_finishing() {
        // what play_book_at stores for "play from chapter 2"
        let b = book();
        let prev = at(0, 10);
        let next = progress_at(&b, &prev, 1000, 42);
        assert_eq!((next.file_index, next.offset_secs), (1, 0));
        assert!(!next.finished);
        assert_eq!(next.last_played_at, 42);
    }
}
