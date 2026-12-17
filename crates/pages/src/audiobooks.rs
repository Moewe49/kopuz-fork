//! Audiobooks overview (SP-U3): the grid of scanned books with cover, title, author and
//! progress, a "Rescan" button and an empty state that points to the settings.
//!
//! The catalogue is `hooks::use_spoken::SpokenStore::books` (filled by the folder scan in
//! the store); listening progress is `SpokenStore::progress.books` keyed by book id.
//! Titles and authors come from file tags: they are only ever rendered as text nodes.
//! The pure helpers at the top are shared with the detail page.

use config::audiobook::BookProgress;
use config::spoken::MIN_RESUME_SECS;
use dioxus::prelude::*;
use hooks::use_spoken::SpokenStore;
use kopuz_route::Route;
use reader::audiobook::Book;
use reader::audiobook::chapters::progress_global_secs;

// ============================================================================
// Pure helpers (unit tested below)
// ============================================================================

/// `m:ss`, or `h:mm:ss` from one hour on.
pub fn format_clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Where the listener is, in seconds from the start of the book (0 without progress).
/// Clamped to the book length.
pub fn position_secs(book: &Book, progress: Option<&BookProgress>) -> u64 {
    let Some(progress) = progress else {
        return 0;
    };
    progress_global_secs(book, progress).min(book.total_secs)
}

/// What the overview shows under a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookLabel {
    /// Not started (or barely): the total length.
    NotStarted {
        total_secs: u64,
    },
    /// Started: time left.
    InProgress {
        left_secs: u64,
    },
    Finished,
}

pub fn book_label(book: &Book, progress: Option<&BookProgress>) -> BookLabel {
    if progress.is_some_and(|p| p.finished) {
        return BookLabel::Finished;
    }
    let pos = position_secs(book, progress);
    if pos < u64::from(MIN_RESUME_SECS) {
        return BookLabel::NotStarted {
            total_secs: book.total_secs,
        };
    }
    BookLabel::InProgress {
        left_secs: book.total_secs.saturating_sub(pos),
    }
}

/// Percent (0..=100) of the book listened to, for the bar under the cover. A finished
/// book is 100, an unstarted or zero-length one 0.
pub fn progress_percent(book: &Book, progress: Option<&BookProgress>) -> u32 {
    if progress.is_some_and(|p| p.finished) {
        return 100;
    }
    if book.total_secs == 0 {
        return 0;
    }
    let pos = position_secs(book, progress);
    u32::try_from(u128::from(pos) * 100 / u128::from(book.total_secs)).map_or(100, |p| p.min(100))
}

/// The text of a [`BookLabel`].
pub fn label_text(label: BookLabel) -> String {
    match label {
        BookLabel::NotStarted { total_secs } => format_clock(total_secs),
        BookLabel::InProgress { left_secs } => {
            i18n::t_with("audiobook-time-left", &[("time", format_clock(left_secs))])
        }
        BookLabel::Finished => i18n::t("audiobook-finished"),
    }
}

// ============================================================================
// Page
// ============================================================================

#[component]
pub fn AudiobooksPage(
    config: Signal<config::AppConfig>,
    mut selected_audiobook_id: Signal<Option<String>>,
    mut current_route: Signal<Route>,
) -> Element {
    let store = use_context::<SpokenStore>();
    let is_modern = config.read().ui_style == config::UiStyle::Modern;

    let wrapper = if cfg!(target_os = "android") {
        "px-4 pt-2 pb-28 w-full h-full overflow-y-auto"
    } else if is_modern {
        "px-6 pt-6 pb-24 w-full h-full overflow-y-auto"
    } else {
        "p-8 w-full h-full overflow-y-auto"
    };

    let loaded = *store.loaded.read();
    let scanning = *store.scanning.read();
    let books: Vec<Book> = store.books.read().books.clone();
    let has_folders = !config.read().spoken.audiobook_roots.is_empty();

    rsx! {
        div { class: "{wrapper}",
            div { class: "mb-6 flex items-end justify-between flex-wrap gap-3",
                h1 { class: "text-3xl font-bold text-white", "{i18n::t(\"audiobooks-title\")}" }
                button {
                    class: "px-3 py-1.5 rounded-full text-sm text-indigo-300 hover:text-indigo-200 hover:bg-white/10 disabled:opacity-40 transition-colors flex items-center gap-2",
                    disabled: scanning || !loaded,
                    onclick: move |_| store.rescan_audiobooks(),
                    i { class: if scanning { "fa-solid fa-arrows-rotate text-xs fa-spin" } else { "fa-solid fa-arrows-rotate text-xs" } }
                    if scanning {
                        "{i18n::t(\"audiobooks-scanning\")}"
                    } else {
                        "{i18n::t(\"audiobooks-rescan\")}"
                    }
                }
            }

            if books.is_empty() {
                div { class: "max-w-xl",
                    if scanning {
                        p { class: "text-sm text-white/50", "{i18n::t(\"audiobooks-scanning\")}" }
                    } else if has_folders {
                        p { class: "text-sm text-white/40", "{i18n::t(\"audiobooks-none-found\")}" }
                    } else {
                        p { class: "text-sm text-white/40 mb-4", "{i18n::t(\"audiobooks-empty\")}" }
                        button {
                            class: "px-4 py-2 rounded-lg text-sm font-semibold text-white bg-indigo-500/80 hover:bg-indigo-500 transition-colors flex items-center gap-2",
                            onclick: move |_| current_route.set(Route::Settings),
                            i { class: "fa-solid fa-gear text-xs" }
                            "{i18n::t(\"audiobooks-open-settings\")}"
                        }
                    }
                }
            } else {
                div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-6",
                    for book in books {
                        BookCard {
                            key: "{book.id}",
                            book,
                            on_open: move |id: String| {
                                selected_audiobook_id.set(Some(id));
                                current_route.set(Route::Audiobook);
                            },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn BookCard(book: Book, on_open: EventHandler<String>) -> Element {
    let store = use_context::<SpokenStore>();
    let progress = store.progress.read().books.get(&book.id).cloned();
    let label = book_label(&book, progress.as_ref());
    let percent = progress_percent(&book, progress.as_ref());
    let text = label_text(label);
    let cover = utils::format_artwork_thumb_url(book.cover_path.as_ref(), 400);
    let id = book.id.clone();
    let title = if book.title.is_empty() {
        book.files
            .first()
            .and_then(|f| f.path.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        book.title.clone()
    };

    rsx! {
        button {
            class: "text-left p-4 rounded-2xl bg-white/5 hover:bg-white/10 transition-colors w-full",
            title: "{title}",
            onclick: move |_| on_open.call(id.clone()),
            div { class: "relative mb-4 w-full aspect-square rounded-xl overflow-hidden bg-white/5 flex items-center justify-center",
                if let Some(cover) = cover {
                    img {
                        src: "{cover}",
                        alt: "",
                        class: "w-full h-full object-cover",
                    }
                } else {
                    i { class: "fa-solid fa-book text-3xl text-white/30" }
                }
                if matches!(label, BookLabel::InProgress { .. }) && percent > 0 {
                    div { class: "absolute left-0 right-0 bottom-0 h-1 bg-black/40",
                        div {
                            class: "h-full bg-indigo-400",
                            style: "width: {percent}%;",
                        }
                    }
                }
            }
            h3 { class: "text-base font-bold text-white mb-1 truncate", "{title}" }
            if !book.author.is_empty() {
                p { class: "text-sm text-slate-400 truncate", "{book.author}" }
            }
            p {
                class: if label == BookLabel::Finished { "text-xs text-emerald-400 mt-1" } else { "text-xs text-white/40 mt-1" },
                "{text}"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reader::audiobook::BookFile;

    /// Two files of 1000 s and 2000 s.
    fn book() -> Book {
        Book {
            id: "b".into(),
            title: "B".into(),
            files: vec![
                BookFile {
                    duration_secs: 1000,
                    ..Default::default()
                },
                BookFile {
                    duration_secs: 2000,
                    ..Default::default()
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
            ..Default::default()
        }
    }

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(format_clock(0), "0:00");
        assert_eq!(format_clock(65), "1:05");
        assert_eq!(format_clock(3600), "1:00:00");
        assert_eq!(format_clock(11_525), "3:12:05");
        assert_eq!(format_clock(100 * 3600 + 59), "100:00:59");
    }

    #[test]
    fn position_counts_earlier_files_and_clamps() {
        let b = book();
        assert_eq!(position_secs(&b, None), 0);
        assert_eq!(position_secs(&b, Some(&at(1, 500))), 1500);
        // an offset beyond the file and an index beyond the book never overshoot
        assert_eq!(position_secs(&b, Some(&at(0, 9999))), 1000);
        assert_eq!(position_secs(&b, Some(&at(7, 9999))), 3000);
        assert_eq!(position_secs(&Book::default(), Some(&at(1, 5))), 0);
    }

    #[test]
    fn label_follows_progress() {
        let b = book();
        assert_eq!(
            book_label(&b, None),
            BookLabel::NotStarted { total_secs: 3000 }
        );
        // below the resume threshold counts as not started
        assert_eq!(
            book_label(&b, Some(&at(0, MIN_RESUME_SECS - 1))),
            BookLabel::NotStarted { total_secs: 3000 }
        );
        assert_eq!(
            book_label(&b, Some(&at(1, 500))),
            BookLabel::InProgress { left_secs: 1500 }
        );
        let finished = BookProgress {
            finished: true,
            ..at(0, 10)
        };
        assert_eq!(book_label(&b, Some(&finished)), BookLabel::Finished);
    }

    #[test]
    fn percent_is_bounded() {
        let b = book();
        assert_eq!(progress_percent(&b, None), 0);
        assert_eq!(progress_percent(&b, Some(&at(1, 500))), 50);
        assert_eq!(progress_percent(&b, Some(&at(9, 9999))), 100);
        let finished = BookProgress {
            finished: true,
            ..at(0, 0)
        };
        assert_eq!(progress_percent(&b, Some(&finished)), 100);
        assert_eq!(progress_percent(&Book::default(), Some(&at(0, 5))), 0);
    }
}
