//! Temp-file cache for remote cover art handed to the OS media controls
//! (SMTC on Windows, MPRIS on Linux, the Android media notification).
//!
//! Files used to be named with a random id per play and were never removed, so
//! `%TEMP%` filled up with one `kopuz_cover_*.jpg` per song ever played. Now the
//! name is derived from the cover URL (re-playing a song reuses its file) and
//! everything left over from earlier sessions is purged once at startup.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const PREFIX: &str = "kopuz_cover_";

/// Stable temp-file path for the cover at `url`.
pub fn path_for_url(url: &str) -> PathBuf {
    path_in(&std::env::temp_dir(), url)
}

fn path_in(dir: &Path, url: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    dir.join(format!("{PREFIX}{:016x}.jpg", hasher.finish()))
}

/// Delete every cached cover in the temp dir. Call once at startup, before any
/// track plays; returns how many files were removed.
pub fn purge() -> usize {
    purge_in(&std::env::temp_dir())
}

fn purge_in(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(PREFIX) && name.ends_with(".jpg")
        })
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kopuz_temp_cover_test_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn same_url_maps_to_same_file() {
        let dir = Path::new("x");
        assert_eq!(
            path_in(dir, "https://a/b.jpg"),
            path_in(dir, "https://a/b.jpg")
        );
    }

    #[test]
    fn different_urls_map_to_different_files() {
        let dir = Path::new("x");
        assert_ne!(
            path_in(dir, "https://a/1.jpg"),
            path_in(dir, "https://a/2.jpg")
        );
    }

    #[test]
    fn purge_removes_only_cover_files() {
        let dir = scratch_dir("purge");
        let cover = path_in(&dir, "https://a/1.jpg");
        let legacy = dir.join("kopuz_cover_123456789.jpg");
        let other = dir.join("keep_me.jpg");
        for p in [&cover, &legacy, &other] {
            std::fs::write(p, b"x").unwrap();
        }

        assert_eq!(purge_in(&dir), 2);
        assert!(!cover.exists());
        assert!(!legacy.exists());
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_of_missing_dir_is_noop() {
        assert_eq!(purge_in(Path::new("definitely/not/here")), 0);
    }
}
