//! Chapter list and position arithmetic for a [`Book`]. "Global" seconds count
//! from the start of the whole book (all files laid end to end); a "local"
//! position is `(file_index, offset_in_file_secs)`.

use super::Book;
use config::audiobook::BookProgress;
use config::spoken::PLAYED_TAIL_SECS;

/// A chapter in book-wide coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalChapter {
    /// May be empty: the UI shows a localised "Chapter N".
    pub title: String,
    pub start_secs: u64,
    /// Start of the next chapter, or the end of the book.
    pub end_secs: u64,
    pub file_index: usize,
    pub offset_in_file_secs: u32,
}

/// Seconds a "previous chapter" press restarts the current chapter instead of
/// going back, when playback is further than this into it.
pub const RESTART_THRESHOLD_SECS: u64 = 3;

/// The chapters of `book`:
/// * For every file with embedded chapters: one [`GlobalChapter`] per embedded
///   chapter (titles as stored; start = file start + chapter start; clipped to the
///   file duration; chapters starting at or after the file duration are dropped;
///   an embedded list that does not start at 0 gets an untitled chapter at 0).
/// * For every file without embedded chapters: ONE chapter covering the file, titled
///   with the file title.
/// * Sorted by start; `end_secs` of each = next start (the last one: `total end`).
/// * A book with no files -> empty.
pub fn chapters_of(book: &Book) -> Vec<GlobalChapter> {
    let mut out: Vec<GlobalChapter> = Vec::new();
    let mut base: u64 = 0;
    for (file_index, file) in book.files.iter().enumerate() {
        let dur = file.duration_secs;
        let mut embedded: Vec<&super::FileChapter> =
            file.chapters.iter().filter(|c| c.start_secs < dur).collect();
        embedded.sort_by_key(|c| c.start_secs);
        if embedded.is_empty() {
            out.push(GlobalChapter {
                title: file.title.clone(),
                start_secs: base,
                end_secs: 0,
                file_index,
                offset_in_file_secs: 0,
            });
        } else {
            if embedded.first().is_some_and(|c| c.start_secs > 0) {
                out.push(GlobalChapter {
                    title: String::new(),
                    start_secs: base,
                    end_secs: 0,
                    file_index,
                    offset_in_file_secs: 0,
                });
            }
            for c in embedded {
                out.push(GlobalChapter {
                    title: c.title.clone(),
                    start_secs: base.saturating_add(u64::from(c.start_secs)),
                    end_secs: 0,
                    file_index,
                    offset_in_file_secs: c.start_secs,
                });
            }
        }
        base = base.saturating_add(u64::from(dur));
    }
    let total_end = base;
    let starts: Vec<u64> = out.iter().map(|c| c.start_secs).collect();
    for (i, c) in out.iter_mut().enumerate() {
        c.end_secs = starts.get(i + 1).copied().unwrap_or(total_end);
    }
    out
}

/// `(file_index, offset)` for a global position; positions at or beyond the end clamp
/// to the last file's duration. `None` for a book without files.
/// A position exactly on a file boundary belongs to the NEXT file (offset 0).
pub fn locate(book: &Book, global_secs: u64) -> Option<(usize, u32)> {
    let last = book.files.last()?;
    let mut base: u64 = 0;
    for (i, f) in book.files.iter().enumerate() {
        let end = base.saturating_add(u64::from(f.duration_secs));
        if global_secs < end {
            let offset = u32::try_from(global_secs - base).unwrap_or(f.duration_secs);
            return Some((i, offset));
        }
        base = end;
    }
    Some((book.files.len() - 1, last.duration_secs))
}

/// Global position of `offset_secs` in file `file_index` (offset clamped to the file
/// duration; an out-of-range index clamps to the last file).
pub fn global_position(book: &Book, file_index: usize, offset_secs: u32) -> u64 {
    let Some(last_index) = book.files.len().checked_sub(1) else {
        return 0;
    };
    let idx = file_index.min(last_index);
    let before: u64 = book
        .files
        .iter()
        .take(idx)
        .map(|f| u64::from(f.duration_secs))
        .sum();
    let dur = book.files.get(idx).map_or(0, |f| f.duration_secs);
    before.saturating_add(u64::from(offset_secs.min(dur)))
}

/// Index of the chapter containing `global_secs` (`start <= pos < end`); the last chapter
/// for a position at/after the end; `None` for an empty list.
pub fn chapter_index_at(chapters: &[GlobalChapter], global_secs: u64) -> Option<usize> {
    if chapters.is_empty() {
        return None;
    }
    let after = chapters.partition_point(|c| c.start_secs <= global_secs);
    Some(after.saturating_sub(1))
}

/// Start of the next chapter after `global_secs`; `None` in the last chapter.
pub fn next_chapter_start(chapters: &[GlobalChapter], global_secs: u64) -> Option<u64> {
    chapters
        .iter()
        .map(|c| c.start_secs)
        .find(|&s| s > global_secs)
}

/// Where "previous chapter" goes: more than [`RESTART_THRESHOLD_SECS`] into the current
/// chapter -> its start; otherwise the start of the chapter before it (the first
/// chapter -> 0). Empty list -> 0.
pub fn prev_chapter_start(chapters: &[GlobalChapter], global_secs: u64) -> u64 {
    let Some(idx) = chapter_index_at(chapters, global_secs) else {
        return 0;
    };
    let current = chapters.get(idx).map_or(0, |c| c.start_secs);
    if global_secs.saturating_sub(current) > RESTART_THRESHOLD_SECS {
        return current;
    }
    idx.checked_sub(1)
        .and_then(|i| chapters.get(i))
        .map_or(0, |c| c.start_secs)
}

/// Global position stored in `progress` (clamped like [`global_position`]).
pub fn progress_global_secs(book: &Book, progress: &BookProgress) -> u64 {
    let index = usize::try_from(progress.file_index).unwrap_or(usize::MAX);
    global_position(book, index, progress.offset_secs)
}

/// `progress` moved to the global position `global_secs` (file index + offset updated,
/// everything else kept; `finished` set when within `PLAYED_TAIL_SECS` of the end
/// of a book longer than that, cleared otherwise).
pub fn progress_at(book: &Book, prev: &BookProgress, global_secs: u64, now: u64) -> BookProgress {
    let total: u64 = book.files.iter().map(|f| u64::from(f.duration_secs)).sum();
    let (file_index, offset) = locate(book, global_secs).unwrap_or((0, 0));
    let clamped = global_secs.min(total);
    let tail = u64::from(PLAYED_TAIL_SECS);
    BookProgress {
        file_index: u32::try_from(file_index).unwrap_or(u32::MAX),
        offset_secs: offset,
        last_played_at: now,
        finished: total > tail && total - clamped <= tail,
        ..prev.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiobook::{BookFile, FileChapter};
    use std::path::PathBuf;

    fn file(name: &str, dur: u32, chapters: Vec<FileChapter>) -> BookFile {
        BookFile {
            path: PathBuf::from(name),
            title: name.trim_end_matches(".mp3").into(),
            duration_secs: dur,
            chapters,
        }
    }

    fn ch(title: &str, start: u32) -> FileChapter {
        FileChapter {
            title: title.into(),
            start_secs: start,
        }
    }

    fn book(files: Vec<BookFile>) -> Book {
        let total = files.iter().map(|f| u64::from(f.duration_secs)).sum();
        Book {
            id: "b".into(),
            title: "B".into(),
            files,
            total_secs: total,
            ..Default::default()
        }
    }

    fn three_files() -> Book {
        book(vec![
            file("a.mp3", 100, vec![]),
            file("b.mp3", 200, vec![]),
            file("c.mp3", 50, vec![]),
        ])
    }

    // ---- chapters_of ---------------------------------------------------------

    #[test]
    fn one_chapter_per_file_when_no_embedded_chapters() {
        let c = chapters_of(&three_files());
        let got: Vec<(&str, u64, u64, usize, u32)> = c
            .iter()
            .map(|x| {
                (
                    x.title.as_str(),
                    x.start_secs,
                    x.end_secs,
                    x.file_index,
                    x.offset_in_file_secs,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("a", 0, 100, 0, 0),
                ("b", 100, 300, 1, 0),
                ("c", 300, 350, 2, 0)
            ]
        );
    }

    #[test]
    fn embedded_chapters_in_one_file() {
        let b = book(vec![file(
            "x.m4b",
            1000,
            vec![ch("One", 0), ch("Two", 400), ch("Three", 900)],
        )]);
        let c = chapters_of(&b);
        let got: Vec<(&str, u64, u64, u32)> = c
            .iter()
            .map(|x| {
                (
                    x.title.as_str(),
                    x.start_secs,
                    x.end_secs,
                    x.offset_in_file_secs,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("One", 0, 400, 0),
                ("Two", 400, 900, 400),
                ("Three", 900, 1000, 900)
            ]
        );
    }

    #[test]
    fn embedded_chapters_are_offset_by_earlier_files() {
        let b = book(vec![
            file("a.mp3", 100, vec![]),
            file("b.m4b", 500, vec![ch("X", 0), ch("Y", 250)]),
        ]);
        let c = chapters_of(&b);
        assert_eq!(c.len(), 3);
        assert_eq!(
            (c[1].start_secs, c[1].file_index, c[1].offset_in_file_secs),
            (100, 1, 0)
        );
        assert_eq!(
            (c[2].start_secs, c[2].file_index, c[2].offset_in_file_secs),
            (350, 1, 250)
        );
        assert_eq!(c[2].end_secs, 600);
    }

    #[test]
    fn embedded_list_not_starting_at_zero_gets_an_untitled_lead_chapter() {
        let b = book(vec![file("x.m4b", 300, vec![ch("Later", 60)])]);
        let c = chapters_of(&b);
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].title.as_str(), c[0].start_secs, c[0].end_secs),
            ("", 0, 60)
        );
        assert_eq!(c[1].title, "Later");
    }

    #[test]
    fn chapters_past_the_file_end_are_dropped() {
        let b = book(vec![file(
            "x.m4b",
            100,
            vec![ch("A", 0), ch("Ghost", 100), ch("Ghost2", 500)],
        )]);
        let c = chapters_of(&b);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].end_secs, 100);
    }

    #[test]
    fn unsorted_embedded_chapters_are_sorted() {
        let b = book(vec![file("x.m4b", 100, vec![ch("B", 50), ch("A", 0)])]);
        let titles: Vec<String> = chapters_of(&b).into_iter().map(|c| c.title).collect();
        assert_eq!(titles, ["A", "B"]);
    }

    #[test]
    fn empty_book_has_no_chapters() {
        assert!(chapters_of(&book(vec![])).is_empty());
    }

    // ---- locate / global_position -------------------------------------------

    #[test]
    fn locate_positions() {
        let b = three_files();
        assert_eq!(locate(&b, 0), Some((0, 0)));
        assert_eq!(locate(&b, 99), Some((0, 99)));
        assert_eq!(locate(&b, 100), Some((1, 0))); // boundary belongs to the next file
        assert_eq!(locate(&b, 299), Some((1, 199)));
        assert_eq!(locate(&b, 300), Some((2, 0)));
        assert_eq!(locate(&b, 349), Some((2, 49)));
        assert_eq!(locate(&b, 350), Some((2, 50))); // end clamps to last file's duration
        assert_eq!(locate(&b, 99_999), Some((2, 50)));
        assert_eq!(locate(&book(vec![]), 5), None);
    }

    #[test]
    fn global_position_inverse() {
        let b = three_files();
        assert_eq!(global_position(&b, 0, 10), 10);
        assert_eq!(global_position(&b, 1, 0), 100);
        assert_eq!(global_position(&b, 1, 150), 250);
        assert_eq!(global_position(&b, 2, 9999), 350); // offset clamped
        assert_eq!(global_position(&b, 99, 5), 305); // index clamped to the last file, offset kept
        assert_eq!(global_position(&book(vec![]), 0, 5), 0);
    }

    #[test]
    fn locate_and_global_position_round_trip() {
        let b = three_files();
        for g in [0u64, 1, 99, 100, 101, 299, 300, 349] {
            let (i, o) = locate(&b, g).unwrap();
            assert_eq!(global_position(&b, i, o), g);
        }
    }

    // ---- chapter navigation --------------------------------------------------

    fn nav() -> Vec<GlobalChapter> {
        chapters_of(&three_files())
    }

    #[test]
    fn chapter_index_at_positions() {
        let c = nav();
        assert_eq!(chapter_index_at(&c, 0), Some(0));
        assert_eq!(chapter_index_at(&c, 99), Some(0));
        assert_eq!(chapter_index_at(&c, 100), Some(1));
        assert_eq!(chapter_index_at(&c, 349), Some(2));
        assert_eq!(chapter_index_at(&c, 350), Some(2));
        assert_eq!(chapter_index_at(&c, 1_000_000), Some(2));
        assert_eq!(chapter_index_at(&[], 5), None);
    }

    #[test]
    fn next_chapter() {
        let c = nav();
        assert_eq!(next_chapter_start(&c, 0), Some(100));
        assert_eq!(next_chapter_start(&c, 150), Some(300));
        assert_eq!(next_chapter_start(&c, 320), None);
        assert_eq!(next_chapter_start(&[], 0), None);
    }

    #[test]
    fn previous_chapter_restarts_then_goes_back() {
        let c = nav();
        assert_eq!(prev_chapter_start(&c, 150), 100); // 50 s in: restart this chapter
        assert_eq!(prev_chapter_start(&c, 103), 0); // exactly 3 s in: not MORE than 3 -> go back
        assert_eq!(prev_chapter_start(&c, 104), 100); // 4 s in: restart
        assert_eq!(prev_chapter_start(&c, 301), 100); // 1 s into chapter 2 -> start of chapter 1
        assert_eq!(prev_chapter_start(&c, 2), 0);
        assert_eq!(prev_chapter_start(&c, 50), 0);
        assert_eq!(prev_chapter_start(&[], 50), 0);
    }

    // ---- progress ------------------------------------------------------------

    #[test]
    fn progress_global_secs_from_file_and_offset() {
        let b = three_files();
        let p = BookProgress {
            file_index: 1,
            offset_secs: 30,
            ..Default::default()
        };
        assert_eq!(progress_global_secs(&b, &p), 130);
        let past = BookProgress {
            file_index: 9,
            offset_secs: 5,
            ..Default::default()
        };
        assert_eq!(progress_global_secs(&b, &past), 305); // index clamps to the last file (300 + 5)
    }

    #[test]
    fn progress_at_moves_and_keeps_other_fields() {
        let b = three_files();
        let prev = BookProgress {
            speed: Some(1.5),
            last_played_at: 1,
            ..Default::default()
        };
        let p = progress_at(&b, &prev, 130, 999);
        assert_eq!(
            (p.file_index, p.offset_secs, p.last_played_at),
            (1, 30, 999)
        );
        assert_eq!(p.speed, Some(1.5));
        assert!(!p.finished);
    }

    #[test]
    fn progress_at_marks_finished_near_the_end_and_clears_it_again() {
        let b = three_files(); // 350 s
        let near = progress_at(&b, &BookProgress::default(), 320, 1); // 30 s left
        assert!(near.finished);
        let back = progress_at(&b, &near, 100, 2);
        assert!(!back.finished);
        let short = book(vec![file("t.mp3", 20, vec![])]); // shorter than the tail: never auto-finished
        assert!(!progress_at(&short, &BookProgress::default(), 19, 1).finished);
    }
}
