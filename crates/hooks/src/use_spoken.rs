//! Store hook for podcasts + audiobooks (SP-H4).
//!
//! [`SpokenStore`] is provided as context by `main.rs` and holds, per active
//! profile: the subscriptions, the episode lists, the listening progress and (shared
//! by all profiles) the audiobook catalogue. UI, the player controller and the
//! background tasks all read and write it through the methods below.
//!
//! * **Layout**: `config::spoken::SpokenPaths` (`<profile>/spoken/…`). Without
//!   profiles (legacy mode) the files live in `<config dir>/spoken/…`.
//! * **Saving**: every write goes to ONE writer thread (ordered, coalescing, atomic
//!   temp + rename via `config::atomic::write_atomic`). Progress is throttled with
//!   `reader::podcast::state::SaveThrottle` (plus a trailing save, so the last position
//!   is never lost); everything else is saved right away.
//! * **Broken files** (`Corrupt` / `TooNew`) are never overwritten: the file is
//!   "blocked", the store starts with the default for it and skips its saves.
//! * **Profile switch**: the hook watches the active profile id, queues the outgoing
//!   profile's pending progress, then loads the incoming profile's files. While loading,
//!   writes are ignored (`loaded == false`).
//! * **Cleanup**: unsubscribing removes the episode list, the progress entries and the
//!   downloaded files of that feed; a profile that disappeared from the profile list
//!   loses its download folder.
//!
//! The IO is desktop/Android only; on the web build the store stays empty.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use config::AppConfig;
use config::podcast::{Episode, EpisodeList, EpisodeProgress, Subscription};
use config::spoken::{
    STORE_VERSION, SpokenPaths, SpokenProgress, SpokenSettings, SubscriptionList,
    is_valid_spoken_id, load_or_default,
};
use dioxus::prelude::*;
use reader::audiobook::{Book, BookLibrary};
use reader::podcast::paths::is_plain_file_name;
use reader::podcast::state::{SaveThrottle, progress_key, record_position};

use config::audiobook::BookProgress;
use config::spoken::PROGRESS_SAVE_INTERVAL_SECS;

// ============================================================================
// Pure helpers (no signals, no threads) — unit tested below
// ============================================================================

/// Everything read from disk for one profile.
#[derive(Debug, Default)]
pub struct SpokenData {
    pub subscriptions: Vec<Subscription>,
    /// Feed id -> episodes (newest first).
    pub episodes: HashMap<String, Vec<Episode>>,
    pub progress: SpokenProgress,
    pub books: BookLibrary,
    /// Files that exist but could not be read (corrupt / written by a newer app).
    /// They are never written to.
    pub blocked: HashSet<PathBuf>,
}

fn load_one<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    blocked: &mut HashSet<PathBuf>,
) -> T {
    match load_or_default::<T>(path) {
        Ok(value) => value,
        Err(e) => {
            tracing::error!(
                "spoken store: {} not loaded, left untouched: {e:?}",
                path.display()
            );
            blocked.insert(path.to_path_buf());
            T::default()
        }
    }
}

/// Reads all spoken files of a profile plus the shared audiobook catalogue.
/// Blocking. Never fails: an unreadable file is reported in `blocked`.
pub fn load_all(paths: &SpokenPaths, books_path: &Path) -> SpokenData {
    let mut blocked = HashSet::new();
    let subs: SubscriptionList = load_one(&paths.subscriptions, &mut blocked);
    let progress: SpokenProgress = load_one(&paths.progress, &mut blocked);
    let books: BookLibrary = load_one(books_path, &mut blocked);

    let mut episodes = HashMap::new();
    for sub in &subs.feeds {
        let Some(file) = paths.episodes_file(&sub.id) else {
            continue;
        };
        let list: EpisodeList = load_one(&file, &mut blocked);
        if !list.episodes.is_empty() {
            episodes.insert(sub.id.clone(), list.episodes);
        }
    }
    SpokenData {
        subscriptions: subs.feeds,
        episodes,
        progress,
        books,
        blocked,
    }
}

/// Root folder of podcast downloads: the setting, else `<download dir>/Podcasts`.
pub fn download_root(settings: &SpokenSettings, config: &AppConfig) -> PathBuf {
    settings
        .podcast_download_dir
        .clone()
        .unwrap_or_else(|| config.resolved_download_dir().join("Podcasts"))
}

/// Where the downloaded file of an episode should be, `None` when nothing is recorded
/// or the recorded name is not a plain file name (the progress file is not trusted).
pub fn downloaded_file_path(
    root: &Path,
    profile_id: &str,
    feed_id: &str,
    progress: &EpisodeProgress,
) -> Option<PathBuf> {
    let download = progress.download.as_ref()?;
    if !is_plain_file_name(&download.file_name) {
        return None;
    }
    Some(SpokenPaths::download_dir(root, profile_id, feed_id)?.join(&download.file_name))
}

/// Ids present in `before` but not in `after`.
pub fn removed_ids(before: &[String], after: &[String]) -> Vec<String> {
    let kept: HashSet<&String> = after.iter().collect();
    before
        .iter()
        .filter(|id| !kept.contains(id))
        .cloned()
        .collect()
}

/// Download folders (direct children of `root`) of profiles that vanished from the list.
/// An empty current list is never read as "all profiles deleted" (profiles unavailable
/// or not loaded yet), the default profile and invalid ids are never touched.
pub fn profile_dirs_to_remove(root: &Path, before: &[String], after: &[String]) -> Vec<PathBuf> {
    if after.is_empty() {
        return Vec::new();
    }
    removed_ids(before, after)
        .into_iter()
        .filter(|id| is_valid_spoken_id(id) && id != config::profiles::DEFAULT_PROFILE_ID)
        .map(|id| root.join(id))
        .collect()
}

/// Folders excluded from the music scan: audiobook folders and the podcast download
/// root (the default download dir lies inside the music directory).
pub fn scan_excluded_roots(audiobook_roots: &[PathBuf], download_root: &Path) -> Vec<PathBuf> {
    let mut roots = audiobook_roots.to_vec();
    if !download_root.as_os_str().is_empty() && !roots.iter().any(|r| r == download_root) {
        roots.push(download_root.to_path_buf());
    }
    roots
}

/// `progress` without the episode entries of `feed_id`.
pub fn without_feed_progress(progress: &SpokenProgress, feed_id: &str) -> SpokenProgress {
    let prefix = format!("spoken:podcast:{feed_id}:");
    let mut next = progress.clone();
    next.episodes.retain(|key, _| !key.starts_with(&prefix));
    next
}

/// The catalogue after a scan: `scanned` books in scan order. A book that was already
/// known (same id) keeps its `added_at`; new ones get `now`; books that are not in
/// `scanned` any more are dropped. Listening progress lives in `SpokenProgress::books`
/// (keyed by book id) and is deliberately not touched, so a book that comes back
/// (drive plugged in again) continues where it was.
pub fn merge_scan(previous: &BookLibrary, scanned: Vec<Book>, now: u64) -> BookLibrary {
    let known: HashMap<&str, u64> = previous
        .books
        .iter()
        .map(|b| (b.id.as_str(), b.added_at))
        .collect();
    let books = scanned
        .into_iter()
        .map(|mut book| {
            book.added_at = known
                .get(book.id.as_str())
                .copied()
                .filter(|t| *t > 0)
                .unwrap_or(now);
            book
        })
        .collect();
    BookLibrary {
        version: STORE_VERSION,
        books,
    }
}

/// Folder art of a book: the first cover found in the folders of its files (in play order).
#[cfg(not(target_arch = "wasm32"))]
fn find_book_cover(book: &Book, cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    let mut tried: Vec<&Path> = Vec::new();
    for file in &book.files {
        let Some(dir) = file.path.parent() else {
            continue;
        };
        if tried.contains(&dir) {
            continue;
        }
        tried.push(dir);
        let found = cache
            .entry(dir.to_path_buf())
            .or_insert_with(|| reader::audiobook::scan::find_cover(dir))
            .clone();
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Scans the audiobook `roots` and merges the result into `previous`. Blocking (reads
/// every file's tags); call it off the UI thread.
#[cfg(not(target_arch = "wasm32"))]
pub fn scan_audiobooks(roots: &[PathBuf], previous: &BookLibrary, now: u64) -> BookLibrary {
    let files = reader::audiobook::scan::scan_roots(roots);
    let mut books = reader::audiobook::group_books(&files);
    let mut covers = HashMap::new();
    for book in &mut books {
        book.cover_path = find_book_cover(book, &mut covers);
    }
    merge_scan(previous, books, now)
}

/// One queued disk operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Atomic write (parent folders are created).
    Write {
        path: PathBuf,
        data: Vec<u8>,
    },
    RemoveFile(PathBuf),
    RemoveDir(PathBuf),
}

impl Job {
    fn path(&self) -> &Path {
        match self {
            Job::Write { path, .. } | Job::RemoveFile(path) | Job::RemoveDir(path) => path,
        }
    }
}

/// Keeps only the last job per path (snapshots supersede older ones); the order of the
/// survivors is the order of their last occurrence.
pub fn coalesce(jobs: Vec<Job>) -> Vec<Job> {
    let mut seen = HashSet::new();
    let mut kept: Vec<Job> = jobs
        .into_iter()
        .rev()
        .filter(|job| seen.insert(job.path().to_path_buf()))
        .collect();
    kept.reverse();
    kept
}

fn run_job(job: Job) {
    match job {
        Job::Write { path, data } => {
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                tracing::error!("spoken store: cannot create {}: {e}", parent.display());
                return;
            }
            if let Err(e) = config::atomic::write_atomic(&path, data) {
                tracing::error!("spoken store: cannot write {}: {e}", path.display());
            }
        }
        Job::RemoveFile(path) => match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("spoken store: cannot remove {}: {e}", path.display()),
        },
        Job::RemoveDir(path) => match std::fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("spoken store: cannot remove {}: {e}", path.display()),
        },
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn submit(job: Job) {
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};

    static WRITER: OnceLock<Option<Sender<Job>>> = OnceLock::new();
    let sender = WRITER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let spawned = std::thread::Builder::new()
            .name("spoken-store-writer".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    while let Ok(next) = rx.try_recv() {
                        batch.push(next);
                    }
                    for job in coalesce(batch) {
                        run_job(job);
                    }
                }
            });
        match spawned {
            Ok(_) => Some(tx),
            Err(e) => {
                tracing::error!("spoken store: writer thread failed to start: {e}");
                None
            }
        }
    });
    match sender {
        Some(tx) => {
            if tx.send(job).is_err() {
                tracing::error!("spoken store: writer thread is gone, write dropped");
            }
        }
        None => run_job(job),
    }
}

#[cfg(target_arch = "wasm32")]
fn submit(_job: Job) {}

fn to_write<T: serde::Serialize>(path: &Path, value: &T) -> Option<Job> {
    match serde_json::to_vec_pretty(value) {
        Ok(data) => Some(Job::Write {
            path: path.to_path_buf(),
            data,
        }),
        Err(e) => {
            tracing::error!("spoken store: cannot serialise {}: {e}", path.display());
            None
        }
    }
}

// ============================================================================
// The store
// ============================================================================

/// Non-reactive bookkeeping (always `peek`ed).
#[derive(Debug, Default)]
struct StoreCtx {
    profile_id: String,
    paths: Option<SpokenPaths>,
    books_path: Option<PathBuf>,
    blocked: HashSet<PathBuf>,
    throttle: SaveThrottle,
    progress_dirty: bool,
    trailing_pending: bool,
    /// Bumped on every profile activation; late results of older loads are dropped.
    generation: u64,
    /// Last requested activation (profile id, base dir); stops the watcher from restarting a load.
    target: Option<(String, PathBuf)>,
    /// Profile ids seen last time (to notice deleted profiles).
    known_profiles: Vec<String>,
    /// Audiobook roots of the last started scan (`None` = never scanned this run).
    scanned_roots: Option<Vec<PathBuf>>,
}

#[derive(Clone, Copy)]
pub struct SpokenStore {
    pub subscriptions: Signal<Vec<Subscription>>,
    /// Feed id -> episodes, newest first.
    pub episodes: Signal<HashMap<String, Vec<Episode>>>,
    pub progress: Signal<SpokenProgress>,
    pub books: Signal<BookLibrary>,
    /// `false` until the active profile's files are loaded (also while switching).
    pub loaded: Signal<bool>,
    /// An audiobook scan is running.
    pub scanning: Signal<bool>,
    config: Signal<AppConfig>,
    ctx: Signal<StoreCtx>,
}

impl SpokenStore {
    // ---- reads -------------------------------------------------------------

    pub fn settings(&self) -> SpokenSettings {
        self.config.peek().spoken.clone()
    }

    pub fn profile_id(&self) -> String {
        self.ctx.peek().profile_id.clone()
    }

    pub fn download_root(&self) -> PathBuf {
        download_root(&self.config.peek().spoken, &self.config.peek())
    }

    pub fn subscription(&self, feed_id: &str) -> Option<Subscription> {
        self.subscriptions
            .peek()
            .iter()
            .find(|s| s.id == feed_id)
            .cloned()
    }

    pub fn episode(&self, feed_id: &str, episode_id: &str) -> Option<Episode> {
        self.episodes
            .peek()
            .get(feed_id)?
            .iter()
            .find(|e| e.id == episode_id)
            .cloned()
    }

    pub fn episode_progress(&self, feed_id: &str, episode_id: &str) -> Option<EpisodeProgress> {
        self.progress
            .peek()
            .episodes
            .get(&progress_key(feed_id, episode_id))
            .cloned()
    }

    pub fn book(&self, book_id: &str) -> Option<Book> {
        self.books
            .peek()
            .books
            .iter()
            .find(|b| b.id == book_id)
            .cloned()
    }

    pub fn book_progress(&self, book_id: &str) -> Option<BookProgress> {
        self.progress.peek().books.get(book_id).cloned()
    }

    /// The downloaded file of an episode if it is recorded AND exists on disk.
    pub fn downloaded_file(&self, feed_id: &str, episode_id: &str) -> Option<PathBuf> {
        let progress = self.episode_progress(feed_id, episode_id)?;
        let path = downloaded_file_path(
            &self.download_root(),
            &self.ctx.peek().profile_id,
            feed_id,
            &progress,
        )?;
        path.is_file().then_some(path)
    }

    // ---- writes ------------------------------------------------------------

    fn writable(&self) -> bool {
        *self.loaded.peek() && self.ctx.peek().paths.is_some()
    }

    fn is_blocked(&self, path: &Path) -> bool {
        self.ctx.peek().blocked.contains(path)
    }

    fn save_json_job<T: serde::Serialize>(&self, path: &Path, value: &T) {
        if self.is_blocked(path) {
            return;
        }
        if let Some(job) = to_write(path, value) {
            submit(job);
        }
    }

    fn save_subscriptions(&self) {
        let Some(paths) = self.ctx.peek().paths.clone() else {
            return;
        };
        let list = SubscriptionList {
            version: STORE_VERSION,
            feeds: self.subscriptions.peek().clone(),
        };
        self.save_json_job(&paths.subscriptions, &list);
    }

    fn save_episodes(&self, feed_id: &str) {
        let Some(file) = self
            .ctx
            .peek()
            .paths
            .as_ref()
            .and_then(|p| p.episodes_file(feed_id))
        else {
            return;
        };
        let list = EpisodeList {
            version: STORE_VERSION,
            episodes: self
                .episodes
                .peek()
                .get(feed_id)
                .cloned()
                .unwrap_or_default(),
        };
        self.save_json_job(&file, &list);
    }

    /// Writes `progress.json` now and restarts the throttle.
    fn write_progress_now(&self) {
        let mut ctx = self.ctx;
        let Some(paths) = ctx.peek().paths.clone() else {
            return;
        };
        let mut data = self.progress.peek().clone();
        data.version = STORE_VERSION;
        {
            let mut c = ctx.write();
            c.progress_dirty = false;
            c.throttle.force(config::plays::now_secs());
        }
        self.save_json_job(&paths.progress, &data);
    }

    /// Saves `progress.json` if due; otherwise makes sure a trailing save happens.
    /// `force` = pause / seek / track change / exit.
    pub fn save_progress(&self, force: bool) {
        if !self.writable() {
            return;
        }
        let mut ctx = self.ctx;
        ctx.write().progress_dirty = true;
        let due = force || ctx.write().throttle.due(config::plays::now_secs());
        if due {
            self.write_progress_now();
            return;
        }
        if ctx.peek().trailing_pending {
            return;
        }
        ctx.write().trailing_pending = true;
        let store = *self;
        let generation = ctx.peek().generation;
        dioxus::core::spawn_forever(async move {
            utils::sleep(std::time::Duration::from_secs(PROGRESS_SAVE_INTERVAL_SECS)).await;
            let mut ctx = store.ctx;
            let (dirty, current) = {
                let c = ctx.peek();
                (c.progress_dirty, c.generation == generation)
            };
            ctx.write().trailing_pending = false;
            if dirty && current {
                store.write_progress_now();
            }
        });
    }

    /// Saves pending progress immediately (call before the app or a profile goes away).
    pub fn flush(&self) {
        if self.ctx.peek().progress_dirty {
            self.save_progress(true);
        }
    }

    /// Edits the progress map and saves (throttled unless `force`).
    pub fn update_progress(&self, force: bool, edit: impl FnOnce(&mut SpokenProgress)) {
        if !self.writable() {
            return;
        }
        let mut progress = self.progress;
        edit(&mut progress.write());
        self.save_progress(force);
    }

    /// Records a podcast position (`reader::podcast::state::record_position`).
    pub fn record_episode_position(
        &self,
        feed_id: &str,
        episode_id: &str,
        position_secs: u32,
        duration_secs: Option<u32>,
        force: bool,
    ) {
        let key = progress_key(feed_id, episode_id);
        let now = config::plays::now_secs();
        self.update_progress(force, |p| {
            let next = record_position(p.episodes.get(&key), position_secs, duration_secs, now);
            p.episodes.insert(key, next);
        });
    }

    /// Replaces the stored progress of one episode (mark played, download recorded, …).
    pub fn set_episode_progress(&self, feed_id: &str, episode_id: &str, next: EpisodeProgress) {
        let key = progress_key(feed_id, episode_id);
        self.update_progress(true, |p| {
            p.episodes.insert(key, next);
        });
    }

    pub fn set_book_progress(&self, book_id: &str, next: BookProgress, force: bool) {
        let id = book_id.to_string();
        self.update_progress(force, |p| {
            p.books.insert(id, next);
        });
    }

    /// Edits the subscription list and saves it. Feeds that disappear are cleaned up
    /// (episode list, progress, downloaded files).
    pub fn update_subscriptions(&self, edit: impl FnOnce(&mut Vec<Subscription>)) {
        if !self.writable() {
            return;
        }
        let before: Vec<String> = self
            .subscriptions
            .peek()
            .iter()
            .map(|s| s.id.clone())
            .collect();
        let mut subs = self.subscriptions;
        edit(&mut subs.write());
        let after: Vec<String> = self
            .subscriptions
            .peek()
            .iter()
            .map(|s| s.id.clone())
            .collect();
        self.save_subscriptions();
        for feed_id in removed_ids(&before, &after) {
            self.cleanup_feed(&feed_id);
        }
    }

    pub fn unsubscribe(&self, feed_id: &str) {
        self.update_subscriptions(|subs| subs.retain(|s| s.id != feed_id));
    }

    fn cleanup_feed(&self, feed_id: &str) {
        let (paths, profile_id) = {
            let c = self.ctx.peek();
            (c.paths.clone(), c.profile_id.clone())
        };
        let mut episodes = self.episodes;
        episodes.write().remove(feed_id);
        if let Some(file) = paths.as_ref().and_then(|p| p.episodes_file(feed_id))
            && !self.is_blocked(&file)
        {
            submit(Job::RemoveFile(file));
        }
        let mut progress = self.progress;
        let pruned = without_feed_progress(&progress.peek(), feed_id);
        if pruned != *progress.peek() {
            progress.set(pruned);
            self.save_progress(true);
        }
        if let Some(dir) = SpokenPaths::download_dir(&self.download_root(), &profile_id, feed_id) {
            submit(Job::RemoveDir(dir));
        }
    }

    /// Replaces the episode list of one feed and saves it.
    pub fn set_episodes(&self, feed_id: &str, list: Vec<Episode>) {
        if !self.writable() || !is_valid_spoken_id(feed_id) {
            return;
        }
        let mut episodes = self.episodes;
        episodes.write().insert(feed_id.to_string(), list);
        self.save_episodes(feed_id);
    }

    /// Stores chapters fetched for an episode (`podcast:chapters` JSON) and saves the list.
    pub fn set_episode_chapters(
        &self,
        feed_id: &str,
        episode_id: &str,
        chapters: Vec<config::podcast::Chapter>,
    ) {
        if !self.writable() || chapters.is_empty() {
            return;
        }
        let mut episodes = self.episodes;
        let changed = {
            let mut map = episodes.write();
            match map
                .get_mut(feed_id)
                .and_then(|list| list.iter_mut().find(|e| e.id == episode_id))
            {
                Some(ep) => {
                    ep.chapters = chapters;
                    true
                }
                None => false,
            }
        };
        if changed {
            self.save_episodes(feed_id);
        }
    }

    /// Replaces the audiobook catalogue (after a scan) and saves it.
    pub fn set_books(&self, library: BookLibrary) {
        if !self.writable() {
            return;
        }
        let mut books = self.books;
        books.set(library);
        let Some(path) = self.ctx.peek().books_path.clone() else {
            return;
        };
        let mut data = self.books.peek().clone();
        data.version = STORE_VERSION;
        self.save_json_job(&path, &data);
    }

    // ---- audiobook scan ----------------------------------------------------

    /// Scans the configured audiobook folders on a background thread and replaces the
    /// catalogue (see [`merge_scan`]). Does nothing while a scan runs or the store is
    /// not loaded yet; if the folders change meanwhile, it scans again afterwards.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn rescan_audiobooks(&self) {
        if *self.scanning.peek() || !self.writable() {
            return;
        }
        let roots = self.settings().audiobook_roots;
        let mut ctx = self.ctx;
        ctx.write().scanned_roots = Some(roots.clone());
        let mut scanning = self.scanning;
        scanning.set(true);
        let store = *self;
        let previous = self.books.peek().clone();
        dioxus::core::spawn_forever(async move {
            let scan_roots = roots.clone();
            let scanned = tokio::task::spawn_blocking(move || {
                scan_audiobooks(&scan_roots, &previous, config::plays::now_secs())
            })
            .await;
            let mut scanning = store.scanning;
            scanning.set(false);
            match scanned {
                // Another scan input (profile switch) may have unloaded the store: set_books checks.
                Ok(library) => store.set_books(library),
                Err(e) => tracing::error!("audiobook scan task failed: {e}"),
            }
            if store.settings().audiobook_roots != roots {
                store.rescan_audiobooks();
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    pub fn rescan_audiobooks(&self) {}

    /// Scans when the store is loaded and the audiobook folders differ from the last scan
    /// (first call after start, or the folders setting changed).
    #[cfg(not(target_arch = "wasm32"))]
    fn scan_if_roots_changed(&self, roots: &[PathBuf]) {
        if !*self.loaded.peek() || self.ctx.peek().scanned_roots.as_deref() == Some(roots) {
            return;
        }
        self.rescan_audiobooks();
    }

    // ---- profile activation ------------------------------------------------

    /// Switches the store to another profile: queue the outgoing progress, load the
    /// incoming files off the UI thread, then publish them.
    #[cfg(not(target_arch = "wasm32"))]
    fn activate(&self, profile_id: String, base_dir: PathBuf, config_dir: PathBuf) {
        let mut ctx = self.ctx;
        if *self.loaded.peek() {
            self.flush();
        }
        let generation = {
            let mut c = ctx.write();
            c.generation += 1;
            c.trailing_pending = false;
            c.generation
        };
        let mut loaded = self.loaded;
        loaded.set(false);
        let paths = SpokenPaths::new(&base_dir);
        let books_path = SpokenPaths::audiobook_library(&config_dir);
        let store = *self;
        dioxus::core::spawn_forever(async move {
            let (load_paths, load_books) = (paths.clone(), books_path.clone());
            let data = tokio::task::spawn_blocking(move || load_all(&load_paths, &load_books))
                .await
                .unwrap_or_else(|e| {
                    tracing::error!("spoken store: load task failed: {e}");
                    let mut data = SpokenData::default();
                    // Unknown state: do not write over whatever is there.
                    data.blocked.insert(paths.subscriptions.clone());
                    data.blocked.insert(paths.progress.clone());
                    data.blocked.insert(books_path.clone());
                    data
                });
            let mut ctx = store.ctx;
            if ctx.peek().generation != generation {
                return; // another switch started meanwhile
            }
            {
                let mut c = ctx.write();
                c.profile_id = profile_id;
                c.paths = Some(SpokenPaths::new(&base_dir));
                c.books_path = Some(SpokenPaths::audiobook_library(&config_dir));
                c.blocked = data.blocked;
                c.progress_dirty = false;
                c.throttle = SaveThrottle::new();
            }
            let (mut subs, mut eps, mut prog, mut books, mut loaded) = (
                store.subscriptions,
                store.episodes,
                store.progress,
                store.books,
                store.loaded,
            );
            subs.set(data.subscriptions);
            eps.set(data.episodes);
            prog.set(data.progress);
            books.set(data.books);
            loaded.set(true);
        });
    }

    /// Removes the download folders of profiles that no longer exist.
    fn forget_profiles(&self, current: &[String]) {
        let mut ctx = self.ctx;
        let root = self.download_root();
        let dirs = {
            let c = ctx.peek();
            profile_dirs_to_remove(&root, &c.known_profiles, current)
        };
        // An empty list (profiles unavailable) keeps the previous knowledge.
        if !current.is_empty() {
            ctx.write().known_profiles = current.to_vec();
        }
        for dir in dirs {
            submit(Job::RemoveDir(dir));
        }
    }
}

/// Creates the store and keeps it in step with the active profile. Call once in the
/// root component, before the player controller, and provide the result as context.
#[cfg(not(target_arch = "wasm32"))]
pub fn use_spoken(
    profile_store: Signal<config::profiles::ProfileStore>,
    config_dir: Memo<PathBuf>,
    config: Signal<AppConfig>,
) -> SpokenStore {
    let store = SpokenStore {
        subscriptions: use_signal(Vec::new),
        episodes: use_signal(HashMap::new),
        progress: use_signal(SpokenProgress::default),
        books: use_signal(BookLibrary::default),
        loaded: use_signal(|| false),
        scanning: use_signal(|| false),
        config,
        ctx: use_signal(StoreCtx::default),
    };

    use_effect(move || {
        let (profile_id, base_dir, profile_ids) = {
            let ps = profile_store.read();
            let cfg_dir = config_dir.read();
            let ids: Vec<String> = ps.list().iter().map(|p| p.id.clone()).collect();
            match ps.active_paths() {
                Some(paths) => (ps.active_id().to_string(), paths.dir, ids),
                // Profiles unavailable: legacy single-user layout.
                None => (
                    config::profiles::DEFAULT_PROFILE_ID.to_string(),
                    cfg_dir.clone(),
                    ids,
                ),
            }
        };
        let cfg_dir = config_dir.read().clone();
        let wanted = (profile_id.clone(), base_dir.clone());
        if store.ctx.peek().target.as_ref() != Some(&wanted) {
            let mut ctx = store.ctx;
            ctx.write().target = Some(wanted);
            store.activate(profile_id, base_dir, cfg_dir);
        }
        store.forget_profiles(&profile_ids);
    });

    // Audiobook scan: after the first load and whenever the folders setting changes.
    use_effect(move || {
        let loaded = *store.loaded.read();
        let roots = config.read().spoken.audiobook_roots.clone();
        if loaded {
            store.scan_if_roots_changed(&roots);
        }
    });

    store
}

/// Web build: an empty store without any IO.
#[cfg(target_arch = "wasm32")]
pub fn use_spoken_web(config: Signal<AppConfig>) -> SpokenStore {
    SpokenStore {
        subscriptions: use_signal(Vec::new),
        episodes: use_signal(HashMap::new),
        progress: use_signal(SpokenProgress::default),
        books: use_signal(BookLibrary::default),
        loaded: use_signal(|| false),
        scanning: use_signal(|| false),
        config,
        ctx: use_signal(StoreCtx::default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::podcast::DownloadedFile;
    use config::spoken::save_json;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "kopuz-use-spoken-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn sub(id: &str) -> Subscription {
        Subscription {
            id: id.into(),
            feed_url: format!("https://example.com/{id}.xml"),
            ..Default::default()
        }
    }

    fn episode(id: &str) -> Episode {
        Episode {
            id: id.into(),
            guid: id.into(),
            title: id.into(),
            enclosure_url: "https://example.com/a.mp3".into(),
            ..Default::default()
        }
    }

    fn downloaded(name: &str) -> EpisodeProgress {
        EpisodeProgress {
            download: Some(DownloadedFile {
                file_name: name.into(),
                bytes: 1,
                downloaded_at: 1,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn load_all_on_empty_dir_gives_defaults() {
        let dir = temp_dir("empty");
        let paths = SpokenPaths::new(&dir);
        let data = load_all(&paths, &dir.join("audiobooks.json"));
        assert!(data.subscriptions.is_empty());
        assert!(data.episodes.is_empty());
        assert!(data.progress.episodes.is_empty());
        assert!(data.books.books.is_empty());
        assert!(data.blocked.is_empty());
    }

    #[test]
    fn load_all_reads_what_was_saved() {
        let dir = temp_dir("roundtrip");
        let paths = SpokenPaths::new(&dir);
        save_json(
            &paths.subscriptions,
            &SubscriptionList {
                version: STORE_VERSION,
                feeds: vec![sub("feed1")],
            },
        )
        .unwrap();
        save_json(
            &paths.episodes_file("feed1").unwrap(),
            &EpisodeList {
                version: STORE_VERSION,
                episodes: vec![episode("e1"), episode("e2")],
            },
        )
        .unwrap();
        let mut progress = SpokenProgress::default();
        progress
            .episodes
            .insert(progress_key("feed1", "e1"), EpisodeProgress::default());
        save_json(&paths.progress, &progress).unwrap();

        let data = load_all(&paths, &dir.join("audiobooks.json"));
        assert_eq!(data.subscriptions.len(), 1);
        assert_eq!(data.episodes["feed1"].len(), 2);
        assert_eq!(data.progress.episodes.len(), 1);
        assert!(data.blocked.is_empty());
    }

    #[test]
    fn corrupt_file_is_blocked_not_replaced() {
        let dir = temp_dir("corrupt");
        let paths = SpokenPaths::new(&dir);
        std::fs::create_dir_all(&paths.dir).unwrap();
        std::fs::write(&paths.progress, "{ not json").unwrap();
        save_json(
            &paths.subscriptions,
            &SubscriptionList {
                version: STORE_VERSION,
                feeds: vec![sub("feed1")],
            },
        )
        .unwrap();

        let data = load_all(&paths, &dir.join("audiobooks.json"));
        assert!(data.blocked.contains(&paths.progress));
        assert!(!data.blocked.contains(&paths.subscriptions));
        assert_eq!(data.subscriptions.len(), 1, "other files still load");
        assert_eq!(
            std::fs::read_to_string(&paths.progress).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn newer_version_is_blocked() {
        let dir = temp_dir("newer");
        let paths = SpokenPaths::new(&dir);
        std::fs::create_dir_all(&paths.dir).unwrap();
        std::fs::write(&paths.subscriptions, r#"{"version": 99, "feeds": []}"#).unwrap();
        let data = load_all(&paths, &dir.join("audiobooks.json"));
        assert!(data.blocked.contains(&paths.subscriptions));
    }

    #[test]
    fn episode_file_of_unknown_feed_is_ignored() {
        let dir = temp_dir("orphan");
        let paths = SpokenPaths::new(&dir);
        save_json(
            &paths.episodes_file("gone").unwrap(),
            &EpisodeList {
                version: STORE_VERSION,
                episodes: vec![episode("e1")],
            },
        )
        .unwrap();
        let data = load_all(&paths, &dir.join("audiobooks.json"));
        assert!(data.episodes.is_empty());
    }

    #[test]
    fn download_root_prefers_setting() {
        let config = AppConfig::default();
        let custom = SpokenSettings {
            podcast_download_dir: Some(PathBuf::from("/x/pods")),
            ..Default::default()
        };
        assert_eq!(download_root(&custom, &config), PathBuf::from("/x/pods"));
        let default = download_root(&SpokenSettings::default(), &config);
        assert!(default.ends_with("Podcasts"));
    }

    #[test]
    fn downloaded_path_joins_profile_feed_and_name() {
        let root = Path::new("/r");
        let p = downloaded_file_path(root, "default", "feed1", &downloaded("a.mp3")).unwrap();
        assert_eq!(p, root.join("default").join("feed1").join("a.mp3"));
    }

    #[test]
    fn downloaded_path_rejects_untrusted_names_and_ids() {
        let root = Path::new("/r");
        for bad in ["../x.mp3", "a/b.mp3", "", "..", "C:\\x.mp3"] {
            assert_eq!(
                downloaded_file_path(root, "default", "feed1", &downloaded(bad)),
                None,
                "{bad:?}"
            );
        }
        assert_eq!(
            downloaded_file_path(root, "..", "feed1", &downloaded("a.mp3")),
            None
        );
        assert_eq!(
            downloaded_file_path(root, "default", "a/b", &downloaded("a.mp3")),
            None
        );
        assert_eq!(
            downloaded_file_path(root, "default", "feed1", &EpisodeProgress::default()),
            None
        );
    }

    #[test]
    fn empty_current_list_removes_nothing() {
        let root = PathBuf::from("/dl");
        let before = vec!["a".to_string(), "b".to_string()];
        assert!(profile_dirs_to_remove(&root, &before, &[]).is_empty());
    }

    #[test]
    fn only_vanished_valid_profiles_are_removed_inside_root() {
        let root = PathBuf::from("/dl");
        let before: Vec<String> = ["default", "a", "b", "../x"].map(String::from).to_vec();
        let after = vec!["b".to_string()];
        assert_eq!(
            profile_dirs_to_remove(&root, &before, &after),
            vec![root.join("a")]
        );
    }

    #[test]
    fn scan_excludes_download_root_once() {
        let books = vec![PathBuf::from("/m/books")];
        let dl = PathBuf::from("/m/Kopuz/Podcasts");
        let roots = scan_excluded_roots(&books, &dl);
        assert_eq!(roots, vec![books[0].clone(), dl.clone()]);
        assert_eq!(scan_excluded_roots(&roots, &dl), roots);
    }

    #[test]
    fn removed_ids_lists_only_missing() {
        let a = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let b = vec!["b".to_string(), "d".to_string()];
        assert_eq!(removed_ids(&a, &b), vec!["a".to_string(), "c".to_string()]);
        assert!(removed_ids(&b, &a).len() == 1);
        assert!(removed_ids(&[], &a).is_empty());
    }

    #[test]
    fn without_feed_progress_only_touches_that_feed() {
        let mut progress = SpokenProgress::default();
        progress
            .episodes
            .insert(progress_key("feed1", "e1"), EpisodeProgress::default());
        progress
            .episodes
            .insert(progress_key("feed10", "e1"), EpisodeProgress::default());
        progress
            .episodes
            .insert(progress_key("feed2", "e1"), EpisodeProgress::default());
        progress
            .books
            .insert("book1".into(), BookProgress::default());
        let next = without_feed_progress(&progress, "feed1");
        assert!(!next.episodes.contains_key(&progress_key("feed1", "e1")));
        assert!(next.episodes.contains_key(&progress_key("feed10", "e1")));
        assert!(next.episodes.contains_key(&progress_key("feed2", "e1")));
        assert!(next.books.contains_key("book1"));
    }

    fn book(id: &str, added_at: u64) -> Book {
        Book {
            id: id.into(),
            title: id.into(),
            added_at,
            ..Default::default()
        }
    }

    #[test]
    fn merge_scan_keeps_added_at_of_known_books_and_stamps_new_ones() {
        let previous = BookLibrary {
            version: STORE_VERSION,
            books: vec![book("a", 100), book("zero", 0)],
        };
        let merged = merge_scan(
            &previous,
            vec![book("a", 0), book("zero", 0), book("new", 0)],
            500,
        );
        let stamps: Vec<(String, u64)> = merged
            .books
            .iter()
            .map(|b| (b.id.clone(), b.added_at))
            .collect();
        // known with a timestamp keeps it; known without one and new ones get `now`
        assert_eq!(
            stamps,
            [("a".into(), 100), ("zero".into(), 500), ("new".into(), 500)]
        );
        assert_eq!(merged.version, STORE_VERSION);
    }

    #[test]
    fn merge_scan_drops_books_that_disappeared_in_scan_order() {
        let previous = BookLibrary {
            version: STORE_VERSION,
            books: vec![book("a", 1), book("b", 2), book("c", 3)],
        };
        let merged = merge_scan(&previous, vec![book("c", 0), book("a", 0)], 9);
        let ids: Vec<&str> = merged.books.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["c", "a"]);
        assert!(merge_scan(&previous, Vec::new(), 9).books.is_empty());
    }

    /// A valid PCM WAV: 8 kHz, mono, 8 bit, `secs` seconds of silence, no tags.
    #[cfg(not(target_arch = "wasm32"))]
    fn wav(secs: u32) -> Vec<u8> {
        let data_len = 8000 * secs;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&8u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.extend(std::iter::repeat_n(0x80u8, data_len as usize));
        v
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn scan_audiobooks_groups_folder_attaches_cover_and_follows_changes() {
        let dir = temp_dir("scan");
        let book_dir = dir.join("My Book");
        std::fs::create_dir_all(&book_dir).unwrap();
        std::fs::write(book_dir.join("01.wav"), wav(2)).unwrap();
        std::fs::write(book_dir.join("02.wav"), wav(3)).unwrap();
        std::fs::write(book_dir.join("cover.jpg"), b"x").unwrap();
        let roots = vec![dir.clone()];

        let first = scan_audiobooks(&roots, &BookLibrary::default(), 1000);
        assert_eq!(first.books.len(), 1);
        let one = &first.books[0];
        assert_eq!(one.files.len(), 2);
        assert_eq!(one.total_secs, 5);
        assert_eq!(one.added_at, 1000);
        assert_eq!(
            one.cover_path.as_deref(),
            Some(book_dir.join("cover.jpg").as_path())
        );

        // Second scan: same id, `added_at` kept; progress (separate map) is not touched.
        let mut progress = SpokenProgress::default();
        progress.books.insert(
            one.id.clone(),
            BookProgress {
                file_index: 1,
                offset_secs: 2,
                ..Default::default()
            },
        );
        let second = scan_audiobooks(&roots, &first, 2000);
        assert_eq!(second.books.len(), 1);
        assert_eq!(second.books[0].id, one.id);
        assert_eq!(second.books[0].added_at, 1000);
        assert_eq!(progress.books[&one.id].offset_secs, 2);

        // Folder removed: the book disappears, its progress entry survives for later.
        std::fs::remove_dir_all(&book_dir).unwrap();
        let third = scan_audiobooks(&roots, &second, 3000);
        assert!(third.books.is_empty());
        assert!(progress.books.contains_key(&one.id));
        // No roots at all: nothing to scan.
        assert!(scan_audiobooks(&[], &second, 3000).books.is_empty());
    }

    #[test]
    fn coalesce_keeps_last_job_per_path_in_order() {
        let w = |p: &str, d: &str| Job::Write {
            path: PathBuf::from(p),
            data: d.as_bytes().to_vec(),
        };
        let jobs = vec![
            w("a", "1"),
            w("b", "1"),
            w("a", "2"),
            Job::RemoveFile("b".into()),
        ];
        assert_eq!(
            coalesce(jobs),
            vec![w("a", "2"), Job::RemoveFile("b".into())]
        );
        assert!(coalesce(Vec::new()).is_empty());
    }

    #[test]
    fn run_job_writes_atomically_and_removes() {
        let dir = temp_dir("jobs");
        let file = dir.join("sub").join("x.json");
        run_job(Job::Write {
            path: file.clone(),
            data: b"one".to_vec(),
        });
        run_job(Job::Write {
            path: file.clone(),
            data: b"two".to_vec(),
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        assert!(!dir.join("sub").join("x.json.tmp").exists());
        run_job(Job::RemoveFile(file.clone()));
        assert!(!file.exists());
        run_job(Job::RemoveFile(file)); // already gone: no panic
        run_job(Job::RemoveDir(dir.join("sub")));
        assert!(!dir.join("sub").exists());
        run_job(Job::RemoveDir(dir.join("sub"))); // already gone: no panic
    }
}
