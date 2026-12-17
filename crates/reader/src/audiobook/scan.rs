//! Finding and reading audiobook files under `SpokenSettings::audiobook_roots`.
//! Reading uses `lofty` (tags, duration) and `mp4::read_mp4_chapters`. The result
//! feeds `group::group_books`. Nothing here touches the music `Library`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lofty::file::TaggedFileExt;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::ItemKey;

use super::ScannedFile;
use super::mp4::read_mp4_chapters;

/// Cover file base names, best first.
const COVER_STEMS: [&str; 5] = ["cover", "folder", "front", "album", "artwork"];
/// Cover file extensions, best first.
const COVER_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];

/// Extensions treated as audiobook audio (lower-case, without dot).
pub const AUDIO_EXTENSIONS: [&str; 8] = ["m4b", "m4a", "mp3", "ogg", "opus", "flac", "aac", "wav"];
/// Folders deeper than this below a root are not visited.
pub const MAX_SCAN_DEPTH: usize = 8;
/// At most this many files are collected (a mistyped root such as `C:\` must not hang the app).
pub const MAX_SCAN_FILES: usize = 20_000;

/// Is `name` (a file NAME, not a path) an audio file we scan? Extension from
/// [`AUDIO_EXTENSIONS`], case-insensitive. Hidden files (leading `.`, including macOS
/// `._foo.mp3` resource forks) and names without a real extension are not.
pub fn is_audiobook_file_name(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && AUDIO_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
}

/// Is the file (or symlink to a file) at `path` a regular file?
fn is_file(entry: &std::fs::DirEntry) -> bool {
    match entry.file_type() {
        Ok(t) if t.is_file() => true,
        Ok(t) if t.is_symlink() => std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()),
        _ => false,
    }
}

/// Depth-first walk of `dir` (entries in name order, so hitting the file limit is
/// deterministic). `depth` is 0 for a root.
fn walk(dir: &Path, depth: usize, out: &mut BTreeSet<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<std::fs::DirEntry> = read.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= MAX_SCAN_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // `DirEntry::file_type` does not follow symlinks, so linked directories are skipped.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            if depth < MAX_SCAN_DEPTH && !name.starts_with('.') {
                walk(&entry.path(), depth + 1, out);
            }
        } else if is_audiobook_file_name(&name) && is_file(&entry) {
            out.insert(entry.path());
        }
    }
}

/// Audio files below `roots`, recursively, sorted by path (deterministic), without
/// duplicates (a root inside another root yields each file once). Skips hidden
/// directories (leading `.`), does not follow symbolic links to directories (no loops),
/// stops descending at [`MAX_SCAN_DEPTH`] and collecting at [`MAX_SCAN_FILES`].
/// Missing/unreadable roots and folders are skipped silently.
pub fn collect_audio_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = BTreeSet::new();
    for root in roots {
        walk(root, 0, &mut found);
    }
    found.into_iter().collect()
}

/// Reads one file with lofty. `None` when it cannot be opened or probed (junk file).
/// `title`, `album`, `artist`, `album_artist` from the primary tag (empty if absent),
/// `track_number`/`disc_number` from tags, `duration_secs` = duration rounded to the
/// nearest second, `chapters` = `mp4::read_mp4_chapters(path)` for `.m4b`/`.m4a`
/// (empty for other formats).
pub fn read_file(path: &Path) -> Option<ScannedFile> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let text = |value: Option<std::borrow::Cow<'_, str>>| value.map(|v| v.into_owned());
    let duration = tagged.properties().duration();
    let secs = duration.as_secs() + u64::from(duration.subsec_millis() >= 500);
    let is_mp4 = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("m4b") || e.eq_ignore_ascii_case("m4a"));
    Some(ScannedFile {
        path: path.to_path_buf(),
        title: tag.and_then(|t| text(t.title())).unwrap_or_default(),
        album: tag.and_then(|t| text(t.album())).unwrap_or_default(),
        artist: tag.and_then(|t| text(t.artist())).unwrap_or_default(),
        album_artist: tag
            .and_then(|t| t.get_string(ItemKey::AlbumArtist))
            .map(str::to_string)
            .unwrap_or_default(),
        duration_secs: u32::try_from(secs).unwrap_or(u32::MAX),
        track_number: tag.and_then(|t| t.track()),
        disc_number: tag.and_then(|t| t.disk()),
        chapters: if is_mp4 {
            read_mp4_chapters(path)
        } else {
            Vec::new()
        },
    })
}

/// Folder art: the first existing FILE (not a directory) in `dir`, by priority
/// `cover`, `folder`, `front`, `album`, `artwork`, each with extension `jpg`, `jpeg`
/// or `png`; names and extensions are matched case-insensitively. Not recursive.
pub fn find_cover(dir: &Path) -> Option<PathBuf> {
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| std::fs::metadata(e.path()).is_ok_and(|m| m.is_file()))
        .map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path()))
        .collect();
    files.sort();
    COVER_STEMS
        .iter()
        .flat_map(|stem| {
            COVER_EXTENSIONS
                .iter()
                .map(move |ext| format!("{stem}.{ext}"))
        })
        .find_map(|wanted| {
            files
                .iter()
                .find(|(name, _)| *name == wanted)
                .map(|(_, path)| path.clone())
        })
}

/// `collect_audio_files` + `read_file` (unreadable files dropped), same order.
pub fn scan_roots(roots: &[PathBuf]) -> Vec<ScannedFile> {
    collect_audio_files(roots)
        .iter()
        .filter_map(|p| read_file(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("kopuz-scan-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A valid PCM WAV: 8 kHz, mono, 8 bit, `secs` seconds of silence, no tags.
    fn wav(secs: u32) -> Vec<u8> {
        let data_len = 8000 * secs;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&8000u32.to_le_bytes()); // sample rate
        v.extend_from_slice(&8000u32.to_le_bytes()); // byte rate
        v.extend_from_slice(&1u16.to_le_bytes()); // block align
        v.extend_from_slice(&8u16.to_le_bytes()); // bits per sample
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.extend(std::iter::repeat_n(0x80u8, data_len as usize));
        v
    }

    fn touch(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn rel(root: &Path, paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn file_name_filter() {
        for ok in [
            "a.mp3", "A.MP3", "b.m4b", "c.M4A", "d.flac", "e.ogg", "f.opus", "g.aac", "h.wav",
            "x.y.mp3",
        ] {
            assert!(is_audiobook_file_name(ok), "{ok}");
        }
        for bad in [
            "a.txt",
            "a.jpg",
            ".hidden.mp3",
            "._a.mp3",
            "noext",
            "a.mp3.part",
            "mp3",
            ".mp3",
            "",
            "a.",
        ] {
            assert!(!is_audiobook_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn collects_sorted_recursive_and_skips_hidden_dirs() {
        let root = temp_dir("collect");
        touch(&root.join("b/02.mp3"), b"x");
        touch(&root.join("b/01.mp3"), b"x");
        touch(&root.join("a/cover.jpg"), b"x");
        touch(&root.join("a/book.m4b"), b"x");
        touch(&root.join(".git/hidden.mp3"), b"x");
        touch(&root.join("notes.txt"), b"x");
        let files = collect_audio_files(std::slice::from_ref(&root));
        assert_eq!(rel(&root, &files), ["a/book.m4b", "b/01.mp3", "b/02.mp3"]);
    }

    #[test]
    fn overlapping_roots_give_each_file_once_and_missing_roots_are_ignored() {
        let root = temp_dir("overlap");
        touch(&root.join("sub/a.mp3"), b"x");
        let roots = vec![root.clone(), root.join("sub"), root.join("does-not-exist")];
        assert_eq!(collect_audio_files(&roots).len(), 1);
        assert!(collect_audio_files(&[]).is_empty());
    }

    #[test]
    fn depth_is_limited() {
        let root = temp_dir("depth");
        let mut deep = root.clone();
        for i in 0..(MAX_SCAN_DEPTH + 2) {
            deep = deep.join(format!("d{i}"));
        }
        touch(&deep.join("too-deep.mp3"), b"x");
        let mut ok = root.clone();
        for i in 0..MAX_SCAN_DEPTH {
            ok = ok.join(format!("d{i}"));
        }
        touch(&ok.join("just-ok.mp3"), b"x");
        let files = collect_audio_files(std::slice::from_ref(&root));
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].ends_with("just-ok.mp3"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_are_not_followed() {
        let root = temp_dir("loop");
        touch(&root.join("a/x.mp3"), b"x");
        std::os::unix::fs::symlink(&root, root.join("a/back")).unwrap();
        assert_eq!(collect_audio_files(std::slice::from_ref(&root)).len(), 1);
    }

    #[test]
    fn reads_a_real_wav() {
        let root = temp_dir("read");
        let p = root.join("Book/01 Intro.wav");
        touch(&p, &wav(3));
        let f = read_file(&p).expect("wav must be readable");
        assert_eq!(f.path, p);
        assert_eq!(f.duration_secs, 3);
        assert_eq!(
            (f.title.as_str(), f.album.as_str(), f.artist.as_str()),
            ("", "", "")
        );
        assert_eq!((f.track_number, f.disc_number), (None, None));
        assert!(f.chapters.is_empty());
    }

    #[test]
    fn unreadable_files_are_none() {
        let root = temp_dir("junk");
        let junk = root.join("junk.mp3");
        touch(&junk, b"this is not an mp3 at all");
        assert!(read_file(&junk).is_none());
        assert!(read_file(&root.join("missing.mp3")).is_none());
        let empty = root.join("empty.m4b");
        touch(&empty, b"");
        assert!(read_file(&empty).is_none());
    }

    #[test]
    fn scan_roots_reads_and_drops_junk() {
        let root = temp_dir("scan");
        touch(&root.join("B/two.wav"), &wav(2));
        touch(&root.join("A/one.wav"), &wav(1));
        touch(&root.join("A/junk.mp3"), b"nope");
        let scanned = scan_roots(std::slice::from_ref(&root));
        let paths: Vec<PathBuf> = scanned.iter().map(|f| f.path.clone()).collect();
        assert_eq!(rel(&root, &paths), ["A/one.wav", "B/two.wav"]);
        assert_eq!(scanned[0].duration_secs, 1);
        assert_eq!(scanned[1].duration_secs, 2);
    }

    #[test]
    fn cover_priority_and_case() {
        let dir = temp_dir("cover");
        assert_eq!(find_cover(&dir), None);
        touch(&dir.join("Artwork.PNG"), b"x");
        assert_eq!(
            find_cover(&dir).unwrap().file_name().unwrap(),
            "Artwork.PNG"
        );
        touch(&dir.join("folder.jpg"), b"x");
        assert_eq!(find_cover(&dir).unwrap().file_name().unwrap(), "folder.jpg");
        touch(&dir.join("Cover.JPG"), b"x");
        assert_eq!(find_cover(&dir).unwrap().file_name().unwrap(), "Cover.JPG");
    }

    #[test]
    fn cover_must_be_a_file() {
        let dir = temp_dir("cover-dir");
        fs::create_dir_all(dir.join("cover.jpg")).unwrap(); // a DIRECTORY named like a cover
        touch(&dir.join("front.png"), b"x");
        assert_eq!(find_cover(&dir).unwrap().file_name().unwrap(), "front.png");
        touch(&dir.join("cover.gif"), b"x"); // wrong extension
        assert_eq!(find_cover(&dir).unwrap().file_name().unwrap(), "front.png");
        assert_eq!(find_cover(&dir.join("missing")), None);
    }
}
