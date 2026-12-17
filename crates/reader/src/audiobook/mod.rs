//! Audiobooks: local folders and files grouped into books, with chapters and a
//! position model that works for both "one big m4b" and "folder of mp3s".
//!
//! Pipeline: the scanner (`SP-R14`, uses `lofty`) turns every file under
//! `SpokenSettings::audiobook_roots` into a [`ScannedFile`]; [`group::group_books`]
//! groups those into [`Book`]s (pure); [`BookLibrary`] is saved shared in
//! `audiobooks.json`; per-listener position is `config::audiobook::BookProgress`.
//! Audiobook files never enter `reader::Library` / the music scan.
//!
//! Work packages: `SP-R11` group, `SP-R12` chapters/positions, `SP-R13` mp4 chapters,
//! `SP-R14` scan.

pub mod chapters;
pub mod group;
pub mod mp4;
#[cfg(not(target_arch = "wasm32"))]
pub mod scan;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use chapters::{GlobalChapter, chapters_of};
pub use group::{group_books, natural_cmp};

/// A chapter inside ONE file; `start_secs` counts from the start of that file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChapter {
    pub title: String,
    pub start_secs: u32,
}

/// What the scanner read from one audio file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScannedFile {
    pub path: PathBuf,
    /// Track title tag (may be empty).
    pub title: String,
    pub album: String,
    pub artist: String,
    pub album_artist: String,
    pub duration_secs: u32,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    /// Embedded chapters (m4b `chpl`), empty when none.
    pub chapters: Vec<FileChapter>,
}

/// One file of a book, in play order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookFile {
    pub path: PathBuf,
    /// Track title tag or file stem; may be empty.
    pub title: String,
    pub duration_secs: u32,
    #[serde(default)]
    pub chapters: Vec<FileChapter>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Book {
    /// `ids::book_id(group key)`, see [`group::group_books`].
    pub id: String,
    pub title: String,
    /// May be empty.
    #[serde(default)]
    pub author: String,
    pub files: Vec<BookFile>,
    /// Sum of the file durations.
    pub total_secs: u64,
    /// Folder art (`cover.jpg`, `folder.png`, …) or embedded cover cache, set by the scanner.
    #[serde(default)]
    pub cover_path: Option<PathBuf>,
    /// Unix seconds when first seen; set by the scanner, not by grouping.
    #[serde(default)]
    pub added_at: u64,
}

/// `audiobooks.json` (shared by all profiles).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookLibrary {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub books: Vec<Book>,
}

impl Default for BookLibrary {
    fn default() -> Self {
        Self {
            version: config::spoken::STORE_VERSION,
            books: Vec::new(),
        }
    }
}
