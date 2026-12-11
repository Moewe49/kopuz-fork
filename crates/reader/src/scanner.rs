use super::metadata::read;
use super::models::Library;
use super::spoken::is_in_spoken_root;
use super::utils::is_artist_image_file;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

fn normalize_artist_key(value: &str) -> Option<String> {
    let normalized = value.trim().to_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Key for comparing paths. Windows paths are case-insensitive, so two
/// differently-cased spellings of one file must compare equal; elsewhere the
/// path is used as-is. Only for comparison: stored paths are never altered.
fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Scans `dir` into `library`. Files inside one of `excluded_roots` (the audiobook
/// folders, `config::spoken::SpokenSettings::audiobook_roots`) are skipped: audiobooks
/// never enter the music library.
pub async fn scan_directory(
    dir: PathBuf,
    cover_cache: PathBuf,
    library: &mut Library,
    excluded_roots: &[PathBuf],
    on_progress: Arc<dyn Fn(String) + Send + Sync>,
) -> std::io::Result<()> {
    let dir_key = path_key(&dir);
    library
        .local_artist_images
        .retain(|_, image_path| !path_key(image_path).starts_with(&dir_key));

    let existing_paths: Arc<HashSet<PathBuf>> =
        Arc::new(library.tracks.iter().map(|t| path_key(&t.path)).collect());

    let excluded: Vec<PathBuf> = excluded_roots.iter().map(|r| path_key(r)).collect();
    let (all_audio, artist_image_dirs) =
        collect_audio_files(&dir, &existing_paths, &excluded).await;

    let lib_arc = Arc::new(Mutex::new(std::mem::take(library)));

    let handles: Vec<_> = all_audio
        .chunks(100)
        .map(|chunk| {
            let chunk = chunk.to_vec();
            let cc = cover_cache.clone();
            let pr = on_progress.clone();
            let lb = lib_arc.clone();

            tokio::task::spawn_blocking(move || {
                let mut lib = lb.blocking_lock();
                for path in chunk {
                    if let Some(name) = path.file_name() {
                        pr(name.to_string_lossy().into_owned());
                    }
                    read(&path, &cc, &mut lib);
                }
            })
        })
        .collect();

    for handle in handles {
        if let Err(e) = handle.await {
            tracing::warn!("scan task failed: {e}");
        }
    }

    *library = Arc::try_unwrap(lib_arc)
        .unwrap_or_else(|_| panic!("library Arc should be uniquely owned after scanning"))
        .into_inner();

    for (img_dir, img_path) in artist_image_dirs {
        let img_dir_key = path_key(&img_dir);
        let artists: HashSet<String> = library
            .tracks
            .iter()
            .filter(|t| path_key(&t.path).starts_with(&img_dir_key))
            .filter_map(|t| {
                let mut set = HashSet::new();
                if let Some(a) = normalize_artist_key(&t.artist) {
                    set.insert(a);
                }
                for a in &t.artists {
                    if let Some(a) = normalize_artist_key(a) {
                        set.insert(a);
                    }
                }
                if set.is_empty() { None } else { Some(set) }
            })
            .flatten()
            .collect();

        if artists.len() == 1
            && let Some(artist) = artists.iter().next()
        {
            library
                .local_artist_images
                .entry(artist.clone())
                .or_insert(img_path);
        }
    }

    Ok(())
}

/// `excluded` holds [`path_key`]s of folders that are not walked (see [`scan_directory`]).
async fn collect_audio_files(
    root: &Path,
    existing_paths: &HashSet<PathBuf>,
    excluded: &[PathBuf],
) -> (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>) {
    let mut audio_files = Vec::new();
    let mut artist_image_dirs = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    // Canonical paths already walked: guards against symlink / junction cycles
    // (and directories reachable through several links) looping forever.
    let mut visited: HashSet<PathBuf> = HashSet::new();

    while let Some(dir) = dirs.pop() {
        if let Ok(canonical) = tokio::fs::canonicalize(&dir).await
            && !visited.insert(canonical)
        {
            continue;
        }
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(_) => continue,
        };

        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if is_in_spoken_root(&path_key(&path), excluded) {
                continue;
            }
            let is_dir = tokio::fs::metadata(&path)
                .await
                .map(|t| t.is_dir())
                .unwrap_or(false);
            if is_dir {
                dirs.push(path);
            } else if is_artist_image_file(&path) {
                artist_image_dirs.push((dir.clone(), path));
            } else if is_audio_file(&path) && !existing_paths.contains(&path_key(&path)) {
                audio_files.push(path);
            }
        }
    }

    (audio_files, artist_image_dirs)
}

/// Build a local [`Playlist`](crate::models::Playlist) for each immediate
/// sub-folder of `downloads_dir` (`<Kopuz>/<Playlist Name>/`), so playlists
/// downloaded from a server show up under Local → Playlists. The folder name
/// is the playlist name; tracks are the audio files directly inside it. The
/// id is stable (`dl:<folder>`) so repeated scans update in place rather than
/// duplicating.
pub fn playlists_from_download_dir(downloads_dir: &Path) -> Vec<crate::models::Playlist> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(downloads_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let mut tracks: Vec<PathBuf> = Vec::new();
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let fp = f.path();
                if is_audio_file(&fp) {
                    tracks.push(fp);
                }
            }
        }
        if tracks.is_empty() {
            continue;
        }
        tracks.sort();
        out.push(crate::models::Playlist {
            id: format!("dl:{name}"),
            name: name.to_string(),
            tracks,
            cover_path: None,
        });
    }
    out.sort_by_cached_key(|a| a.name.to_lowercase());
    out
}

pub fn is_audio_file(path: &Path) -> bool {
    // `webm` matters: yt-dlp / native YT downloads land as opus-in-webm, and
    // omitting it meant every downloaded track was invisible to the library.
    let extensions = ["mp3", "flac", "m4a", "wav", "ogg", "opus", "mp4", "mka", "webm"];
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| extensions.iter().any(|e| s.eq_ignore_ascii_case(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "kopuz-music-scan-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, b"x").expect("file");
    }

    fn names(files: &[PathBuf], root: &Path) -> Vec<String> {
        let mut out: Vec<String> = files
            .iter()
            .filter_map(|p| p.strip_prefix(root).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        out.sort();
        out
    }

    #[tokio::test]
    async fn audiobook_roots_are_not_collected() {
        let root = temp_dir("excl");
        touch(&root.join("music/a.mp3"));
        touch(&root.join("books/b.mp3"));
        touch(&root.join("books/deep/c.m4b"));
        touch(&root.join("books2/d.mp3"));
        let excluded = vec![path_key(&root.join("books"))];

        let (files, _) = collect_audio_files(&root, &HashSet::new(), &excluded).await;
        // `books2` only shares a name prefix with the excluded folder.
        assert_eq!(names(&files, &root), ["books2/d.mp3", "music/a.mp3"]);
    }

    #[tokio::test]
    async fn nested_excluded_root_inside_music_root_is_skipped() {
        let root = temp_dir("nested");
        touch(&root.join("a.mp3"));
        touch(&root.join("sub/books/x.mp3"));
        let excluded = vec![path_key(&root.join("sub").join("books"))];
        let (files, _) = collect_audio_files(&root, &HashSet::new(), &excluded).await;
        assert_eq!(names(&files, &root), ["a.mp3"]);
    }

    #[tokio::test]
    async fn no_excluded_roots_collects_everything() {
        let root = temp_dir("none");
        touch(&root.join("a.mp3"));
        touch(&root.join("books/b.mp3"));
        let (files, _) = collect_audio_files(&root, &HashSet::new(), &[]).await;
        assert_eq!(names(&files, &root), ["a.mp3", "books/b.mp3"]);
        // An empty root entry must not exclude everything.
        let (files, _) =
            collect_audio_files(&root, &HashSet::new(), &[PathBuf::new()]).await;
        assert_eq!(files.len(), 2);
    }
}
