//! Grouping scanned audio files into books.

use super::{Book, BookFile, ScannedFile};
use crate::podcast::ids::book_id;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Natural, case-insensitive ordering: digit runs compare by numeric value
/// (`"Chapter 2" < "Chapter 10"`), everything else by lower-cased character.
/// If two strings are equal under those rules, fall back to plain `a.cmp(b)` so
/// the order is total and deterministic (`"01" < "1"` when both are equal numerically
/// is NOT required — only that equal-by-rules strings are ordered consistently).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let ra = take_digits(&mut ai);
                let rb = take_digits(&mut bi);
                let (ta, tb) = (ra.trim_start_matches('0'), rb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                ai.next();
                bi.next();
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
    a.cmp(b)
}

/// Consumes a run of ASCII digits from `it`.
fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = it.next_if(char::is_ascii_digit) {
        out.push(c);
    }
    out
}

/// Lower-cased, whitespace runs collapsed to single spaces, trimmed.
fn normalize(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Trimmed `album_artist`, else trimmed `artist` (may be empty).
fn effective_author(f: &ScannedFile) -> &str {
    let aa = f.album_artist.trim();
    if aa.is_empty() { f.artist.trim() } else { aa }
}

/// Non-empty parent folder of `path`.
fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent().filter(|p| !p.as_os_str().is_empty())
}

fn grouping_key(f: &ScannedFile) -> String {
    let album = f.album.trim();
    if !album.is_empty() {
        return format!("{}|{}", normalize(album), normalize(effective_author(f)));
    }
    match parent_dir(&f.path) {
        Some(dir) => format!("dir:{}", dir.to_string_lossy()),
        None => f.path.to_string_lossy().into_owned(),
    }
}

fn file_name_lossy(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem_lossy(path: &Path) -> String {
    path.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn play_order(a: &ScannedFile, b: &ScannedFile) -> Ordering {
    let dir = |f: &ScannedFile| {
        parent_dir(&f.path)
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let track = |f: &ScannedFile| (f.track_number.is_none(), f.track_number.unwrap_or(0));
    a.disc_number
        .unwrap_or(0)
        .cmp(&b.disc_number.unwrap_or(0))
        .then_with(|| natural_cmp(&dir(a), &dir(b)))
        .then_with(|| track(a).cmp(&track(b)))
        .then_with(|| natural_cmp(&file_name_lossy(&a.path), &file_name_lossy(&b.path)))
        .then_with(|| a.path.cmp(&b.path))
}

/// The most frequent non-empty string; ties go to the one first by [`natural_cmp`].
fn most_frequent<'a>(items: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for item in items.filter(|s| !s.is_empty()) {
        *counts.entry(item).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|x, y| x.1.cmp(&y.1).then_with(|| natural_cmp(y.0, x.0)))
        .map(|(s, _)| s)
}

fn build_book(key: &str, mut files: Vec<&ScannedFile>) -> Book {
    files.sort_by(|a, b| play_order(a, b));
    let book_files: Vec<BookFile> = files
        .iter()
        .map(|f| {
            let tag = f.title.trim();
            BookFile {
                path: f.path.clone(),
                title: if tag.is_empty() {
                    file_stem_lossy(&f.path)
                } else {
                    tag.to_string()
                },
                duration_secs: f.duration_secs,
                chapters: f.chapters.clone(),
            }
        })
        .collect();
    let first = files.first();
    let folder_name = first
        .and_then(|f| parent_dir(&f.path))
        .and_then(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty());
    let title = match most_frequent(files.iter().map(|f| f.album.trim())) {
        Some(album) => album.to_string(),
        None => folder_name
            .or_else(|| book_files.first().map(|f| f.title.clone()))
            .unwrap_or_default(),
    };
    let author = most_frequent(files.iter().map(|f| effective_author(f)))
        .unwrap_or_default()
        .to_string();
    Book {
        id: book_id(key),
        title,
        author,
        total_secs: files.iter().map(|f| u64::from(f.duration_secs)).sum(),
        files: book_files,
        cover_path: None,
        added_at: 0,
    }
}

/// Groups `files` into books. Output does not depend on the input order.
///
/// **Grouping key** of a file: if `album` (trimmed) is non-empty: the album and the
/// author, both lower-cased with whitespace runs collapsed
/// (`"{album}|{author}"`), where author = `album_artist`, else `artist`.
/// Otherwise the file's parent folder path (`"dir:{path}"`); a file whose parent is
/// `None` or the empty path (`loose.m4b`) and that has no album forms its own book,
/// keyed by its full path.
/// `Book::id = ids::book_id(key)`.
///
/// **Book fields:** `title` = the most frequent trimmed `album` of the group
/// (ties: the one that sorts first), or the parent folder's name for folder groups,
/// or the first file's title (else its file stem) for a file without folder.
/// `author` = most frequent effective author of its files (effective = trimmed
/// `album_artist`, else trimmed `artist`; empty ones ignored; ties: first by
/// `natural_cmp`); may be empty. `total_secs` = sum of durations. `cover_path` None,
/// `added_at` 0.
///
/// **File order** inside a book, by this key tuple: `disc_number` (None = 0), the
/// parent folder (`natural_cmp`), `track_number` (None = last), the file name
/// (`natural_cmp`). Each [`super::BookFile`] copies path, title (tag, else file stem),
/// duration and chapters.
///
/// **Book order:** by `natural_cmp` on title, ties by id.
pub fn group_books(files: &[ScannedFile]) -> Vec<Book> {
    let mut groups: BTreeMap<String, Vec<&ScannedFile>> = BTreeMap::new();
    for f in files {
        groups.entry(grouping_key(f)).or_default().push(f);
    }
    let mut books: Vec<Book> = groups
        .into_iter()
        .map(|(key, group)| build_book(&key, group))
        .collect();
    books.sort_by(|a, b| natural_cmp(&a.title, &b.title).then_with(|| a.id.cmp(&b.id)));
    books
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiobook::FileChapter;
    use crate::podcast::ids::book_id;
    use std::path::PathBuf;

    fn f(path: &str, album: &str, artist: &str, track: Option<u32>, dur: u32) -> ScannedFile {
        ScannedFile {
            path: PathBuf::from(path),
            title: String::new(),
            album: album.into(),
            artist: artist.into(),
            album_artist: String::new(),
            duration_secs: dur,
            track_number: track,
            disc_number: None,
            chapters: vec![],
        }
    }

    fn names(b: &Book) -> Vec<String> {
        b.files
            .iter()
            .map(|x| x.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    // ---- natural_cmp ---------------------------------------------------------

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("Chapter 2", "Chapter 10"), Ordering::Less);
        assert_eq!(natural_cmp("Chapter 10", "Chapter 2"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("track9", "track10"), Ordering::Less);
        assert_eq!(natural_cmp("01 Intro", "2 Next"), Ordering::Less);
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
    }

    #[test]
    fn natural_order_is_total_and_consistent() {
        let a = natural_cmp("a", "A");
        let b = natural_cmp("A", "a");
        assert_eq!(a, b.reverse());
        assert_ne!(a, Ordering::Equal); // deterministic tie-break
        // huge digit runs must not overflow
        let big = "9".repeat(60);
        let _ = natural_cmp(&format!("x{big}"), &format!("x{big}1"));
    }

    // ---- grouping ------------------------------------------------------------

    #[test]
    fn single_m4b_with_chapters_is_one_book() {
        let mut file = f("/books/Dune.m4b", "Dune", "Frank Herbert", None, 72_000);
        file.album_artist = "Frank Herbert".into();
        file.chapters = vec![
            FileChapter {
                title: "Book One".into(),
                start_secs: 0,
            },
            FileChapter {
                title: "Book Two".into(),
                start_secs: 36_000,
            },
        ];
        let books = group_books(&[file]);
        assert_eq!(books.len(), 1);
        let b = &books[0];
        assert_eq!(
            (b.title.as_str(), b.author.as_str(), b.total_secs),
            ("Dune", "Frank Herbert", 72_000)
        );
        assert_eq!(b.files.len(), 1);
        assert_eq!(b.files[0].chapters.len(), 2);
        assert_eq!(b.files[0].title, "Dune"); // no title tag -> file stem
        assert_eq!(b.id, book_id("dune|frank herbert"));
        assert_eq!(b.cover_path, None);
        assert_eq!(b.added_at, 0);
    }

    #[test]
    fn multi_file_book_is_ordered_by_track_then_natural_name() {
        let files = vec![
            f("/b/Dune/03.mp3", "Dune", "FH", Some(3), 10),
            f("/b/Dune/01.mp3", "Dune", "FH", Some(1), 10),
            f("/b/Dune/02.mp3", "Dune", "FH", Some(2), 10),
        ];
        let books = group_books(&files);
        assert_eq!(books.len(), 1);
        assert_eq!(names(&books[0]), ["01.mp3", "02.mp3", "03.mp3"]);
        assert_eq!(books[0].total_secs, 30);
    }

    #[test]
    fn files_without_track_numbers_use_natural_file_name_order() {
        let files = vec![
            f("/b/X/Chapter 10.mp3", "X", "A", None, 1),
            f("/b/X/Chapter 2.mp3", "X", "A", None, 1),
            f("/b/X/Chapter 1.mp3", "X", "A", None, 1),
        ];
        assert_eq!(
            names(&group_books(&files)[0]),
            ["Chapter 1.mp3", "Chapter 2.mp3", "Chapter 10.mp3"]
        );
    }

    #[test]
    fn tracks_without_numbers_come_after_numbered_ones() {
        let files = vec![
            f("/b/X/bonus.mp3", "X", "A", None, 1),
            f("/b/X/b.mp3", "X", "A", Some(2), 1),
            f("/b/X/a.mp3", "X", "A", Some(1), 1),
        ];
        assert_eq!(
            names(&group_books(&files)[0]),
            ["a.mp3", "b.mp3", "bonus.mp3"]
        );
    }

    #[test]
    fn two_albums_in_one_folder_are_two_books() {
        let files = vec![
            f("/b/mix/1.mp3", "Book A", "X", Some(1), 5),
            f("/b/mix/2.mp3", "Book B", "X", Some(1), 5),
        ];
        let books = group_books(&files);
        assert_eq!(books.len(), 2);
        assert_eq!(books[0].title, "Book A");
        assert_eq!(books[1].title, "Book B");
    }

    #[test]
    fn disc_subfolders_with_same_album_are_one_book_in_folder_order() {
        let files = vec![
            f("/b/Book/CD2/01.mp3", "Book", "X", Some(1), 5),
            f("/b/Book/CD1/02.mp3", "Book", "X", Some(2), 5),
            f("/b/Book/CD1/01.mp3", "Book", "X", Some(1), 5),
            f("/b/Book/CD10/01.mp3", "Book", "X", Some(1), 5),
        ];
        let books = group_books(&files);
        assert_eq!(books.len(), 1);
        let order: Vec<String> = books[0]
            .files
            .iter()
            .map(|x| x.path.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            order,
            [
                "/b/Book/CD1/01.mp3",
                "/b/Book/CD1/02.mp3",
                "/b/Book/CD2/01.mp3",
                "/b/Book/CD10/01.mp3"
            ]
        );
    }

    #[test]
    fn disc_numbers_win_over_folders() {
        let mut a = f("/b/Book/z/01.mp3", "Book", "X", Some(1), 5);
        a.disc_number = Some(1);
        let mut b = f("/b/Book/a/01.mp3", "Book", "X", Some(1), 5);
        b.disc_number = Some(2);
        let books = group_books(&[b, a]);
        assert!(
            books[0].files[0]
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .contains("/z/")
        );
    }

    #[test]
    fn no_album_tag_groups_by_folder_and_uses_folder_name() {
        let files = vec![
            f("/books/The Hobbit/02.mp3", "", "Tolkien", None, 10),
            f("/books/The Hobbit/01.mp3", "", "Tolkien", None, 10),
            f("/books/Dune/01.mp3", "", "", None, 10),
        ];
        let books = group_books(&files);
        assert_eq!(books.len(), 2);
        assert_eq!(books[0].title, "Dune");
        assert_eq!(books[0].author, "");
        assert_eq!(books[1].title, "The Hobbit");
        assert_eq!(books[1].author, "Tolkien");
        assert_eq!(names(&books[1]), ["01.mp3", "02.mp3"]);
    }

    #[test]
    fn album_and_author_matching_ignores_case_and_spacing() {
        let files = vec![
            f("/a/1.mp3", "Dune", "Frank  Herbert", Some(1), 1),
            f("/b/2.mp3", "  dune ", "frank herbert", Some(2), 1),
        ];
        let books = group_books(&files);
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].files.len(), 2);
    }

    #[test]
    fn same_album_different_author_is_a_different_book() {
        let files = vec![
            f("/a/1.mp3", "Dune", "Author One", Some(1), 1),
            f("/a/2.mp3", "Dune", "Author Two", Some(1), 1),
        ];
        assert_eq!(group_books(&files).len(), 2);
    }

    #[test]
    fn author_is_the_most_frequent_effective_author() {
        // effective author = album_artist, else artist
        let mut a = f("/a/1.mp3", "B", "Narrator", Some(1), 1);
        a.album_artist = "Real Author".into();
        let b = f("/a/2.mp3", "B", "Real Author", Some(2), 1); // no album_artist: artist counts
        let mut c = f("/a/3.mp3", "B", "Narrator", Some(3), 1);
        c.album_artist = "Real Author".into();
        let books = group_books(&[a, b, c]);
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].author, "Real Author");
    }

    #[test]
    fn id_is_stable_when_files_are_added() {
        let one = group_books(&[f("/a/1.mp3", "Dune", "FH", Some(1), 1)]);
        let two = group_books(&[
            f("/a/1.mp3", "Dune", "FH", Some(1), 1),
            f("/a/2.mp3", "Dune", "FH", Some(2), 1),
        ]);
        assert_eq!(one[0].id, two[0].id);
        assert_eq!(one[0].id, book_id("dune|fh"));
    }

    #[test]
    fn output_does_not_depend_on_input_order() {
        let files = vec![
            f("/b/A/2.mp3", "A", "x", Some(2), 1),
            f("/b/B/1.mp3", "B", "y", Some(1), 1),
            f("/b/A/1.mp3", "A", "x", Some(1), 1),
            f("/b/C/1.mp3", "", "", None, 1),
        ];
        let mut reversed = files.clone();
        reversed.reverse();
        assert_eq!(group_books(&files), group_books(&reversed));
    }

    #[test]
    fn books_are_ordered_naturally_by_title() {
        let files = vec![
            f("/b/1/1.mp3", "Book 10", "x", Some(1), 1),
            f("/b/2/1.mp3", "book 2", "x", Some(1), 1),
            f("/b/3/1.mp3", "Alpha", "x", Some(1), 1),
        ];
        let titles: Vec<String> = group_books(&files).into_iter().map(|b| b.title).collect();
        assert_eq!(titles, ["Alpha", "book 2", "Book 10"]);
    }

    #[test]
    fn file_title_tag_wins_over_stem() {
        let mut file = f("/b/X/01.mp3", "X", "A", Some(1), 1);
        file.title = "Prologue".into();
        assert_eq!(group_books(&[file])[0].files[0].title, "Prologue");
    }

    #[test]
    fn file_without_folder_and_album_forms_its_own_book() {
        let mut file = f("loose.m4b", "", "", None, 7);
        file.title = "Loose Story".into();
        let books = group_books(&[file]);
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].title, "Loose Story");
        assert_eq!(books[0].total_secs, 7);
    }

    #[test]
    fn empty_input_gives_no_books() {
        assert!(group_books(&[]).is_empty());
    }

    #[test]
    fn unknown_durations_count_as_zero() {
        let files = vec![
            f("/b/X/1.mp3", "X", "A", Some(1), 0),
            f("/b/X/2.mp3", "X", "A", Some(2), 90),
        ];
        assert_eq!(group_books(&files)[0].total_secs, 90);
    }
}
