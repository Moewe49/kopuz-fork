//! Persisted audiobook listening state (per profile, inside `progress.json`).
//! The book catalogue itself (files, chapters) is `reader::audiobook::BookLibrary`:
//! it describes files on this machine and is shared by all profiles, while the
//! position in a book belongs to the listener.

use serde::{Deserialize, Serialize};

/// A saved spot in a book.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    /// Seconds from the start of the whole book.
    pub global_secs: u64,
    #[serde(default)]
    pub note: String,
    /// Unix seconds.
    #[serde(default)]
    pub created_at: u64,
}

/// Where the listener is in one book.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookProgress {
    /// Index into `Book::files` of the file being listened to.
    #[serde(default)]
    pub file_index: u32,
    /// Seconds into that file.
    #[serde(default)]
    pub offset_secs: u32,
    /// Unix seconds of the last time it was playing.
    #[serde(default)]
    pub last_played_at: u64,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
}
