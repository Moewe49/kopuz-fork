use reader::Track;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn default_queue_state_version() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistedQueueState {
    #[serde(default = "default_queue_state_version")]
    pub version: u8,
    #[serde(default)]
    pub queue: Vec<Track>,
    #[serde(default)]
    pub current_queue_index: usize,
    #[serde(default)]
    pub progress_secs: u64,
    #[serde(default)]
    pub shuffle_order: Vec<usize>,
    #[serde(default)]
    pub shuffle_enabled: bool,
}

impl Default for PersistedQueueState {
    fn default() -> Self {
        Self {
            version: default_queue_state_version(),
            queue: Vec::new(),
            current_queue_index: 0,
            progress_secs: 0,
            shuffle_order: Vec::new(),
            shuffle_enabled: false,
        }
    }
}

/// Where playback stands in the saved queue. Written on its own, next to the queue file,
/// because it changes every few seconds while the queue (easily hundreds of tracks) does
/// not: rewriting everything for it cost a clone, a serialisation and up to hundreds of
/// KB of disk writes every five seconds of playback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueuePosition {
    pub current_queue_index: usize,
    pub progress_secs: u64,
    /// The track at that index. A position that does not match the queue file (written
    /// for another queue) is ignored.
    pub path: PathBuf,
}

impl QueuePosition {
    fn file(queue_path: &Path) -> PathBuf {
        with_suffix(queue_path, ".pos")
    }

    pub fn save(&self, queue_path: &Path) -> std::io::Result<()> {
        write_json(&Self::file(queue_path), self)
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes beside the target and renames over it, so a crash or a full disk mid-write
/// leaves the previous state instead of a truncated file.
fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let data = serde_json::to_string(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let tmp = with_suffix(path, ".tmp");
    if let Err(e) = fs::write(&tmp, data).and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl PersistedQueueState {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(path)?;
        let mut state: Self = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        // Only the resume position is lost when this one is missing or broken.
        if let Some(pos) = fs::read_to_string(QueuePosition::file(path))
            .ok()
            .and_then(|s| serde_json::from_str::<QueuePosition>(&s).ok())
            && state
                .queue
                .get(pos.current_queue_index)
                .is_some_and(|t| t.path == pos.path)
        {
            state.current_queue_index = pos.current_queue_index;
            state.progress_secs = pos.progress_secs;
        }
        state.drop_radio_stations();
        Ok(state)
    }

    /// Internet radio is gone, but a queue saved by an older version can still hold a
    /// station (`radio:<station>:<stream>`), which nothing can play any more.
    fn drop_radio_stations(&mut self) {
        let is_station = |t: &Track| t.path.to_string_lossy().starts_with("radio:");
        if !self.queue.iter().any(is_station) {
            return;
        }
        let kept_before = self
            .queue
            .iter()
            .take(self.current_queue_index)
            .filter(|t| !is_station(t))
            .count();
        if self
            .queue
            .get(self.current_queue_index)
            .is_none_or(is_station)
        {
            self.progress_secs = 0;
        }
        self.queue.retain(|t| !is_station(t));
        self.current_queue_index = kept_before.min(self.queue.len().saturating_sub(1));
        // The order indexes the old queue; restoring builds a fresh one.
        self.shuffle_order.clear();
    }

    /// The position part of this state (`None` for an empty queue).
    pub fn position(&self) -> Option<QueuePosition> {
        self.queue
            .get(self.current_queue_index)
            .map(|track| QueuePosition {
                current_queue_index: self.current_queue_index,
                progress_secs: self.progress_secs,
                path: track.path.clone(),
            })
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // First, so an older position can never be applied to this newer state.
        remove_if_present(&QueuePosition::file(path))?;
        write_json(path, self)
    }

    /// Forget the saved queue (it is empty now).
    pub fn remove(path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        remove_if_present(&QueuePosition::file(path))?;
        remove_if_present(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("kopuz-queue-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn queue_file(&self) -> PathBuf {
            self.0.join("queue_state.json")
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn state(paths: &[&str], index: usize, progress: u64) -> PersistedQueueState {
        PersistedQueueState {
            queue: paths
                .iter()
                .map(|p| {
                    serde_json::from_value(serde_json::json!({
                        "path": p, "album_id": "", "title": p, "artist": "", "album": "",
                        "duration": 200, "khz": 44,
                    }))
                    .unwrap()
                })
                .collect(),
            current_queue_index: index,
            progress_secs: progress,
            ..Default::default()
        }
    }

    #[test]
    fn position_is_applied_without_touching_the_queue_file() {
        let tmp = TempDir::new();
        let file = tmp.queue_file();
        let mut s = state(&["a", "b"], 0, 5);
        s.save(&file).unwrap();
        let queue_bytes = fs::read(&file).unwrap();

        s.current_queue_index = 1;
        s.progress_secs = 40;
        s.position().unwrap().save(&file).unwrap();

        assert_eq!(fs::read(&file).unwrap(), queue_bytes);
        assert_eq!(PersistedQueueState::load(&file).unwrap(), s);
    }

    #[test]
    fn position_of_another_queue_is_ignored() {
        let tmp = TempDir::new();
        let file = tmp.queue_file();
        let saved = state(&["x", "y"], 0, 7);
        saved.save(&file).unwrap();
        state(&["a", "b"], 1, 99)
            .position()
            .unwrap()
            .save(&file)
            .unwrap();
        assert_eq!(PersistedQueueState::load(&file).unwrap(), saved);
    }

    #[test]
    fn a_full_save_replaces_the_older_position() {
        let tmp = TempDir::new();
        let file = tmp.queue_file();
        let mut s = state(&["a"], 0, 100);
        s.position().unwrap().save(&file).unwrap();
        s.progress_secs = 3;
        s.save(&file).unwrap();
        assert_eq!(PersistedQueueState::load(&file).unwrap().progress_secs, 3);
    }

    #[test]
    fn remove_clears_both_files_and_a_broken_position_is_harmless() {
        let tmp = TempDir::new();
        let file = tmp.queue_file();
        let s = state(&["a"], 0, 3);
        s.save(&file).unwrap();
        fs::write(QueuePosition::file(&file), "{nope").unwrap();
        assert_eq!(PersistedQueueState::load(&file).unwrap(), s);
        PersistedQueueState::remove(&file).unwrap();
        PersistedQueueState::remove(&file).unwrap();
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 0);
    }

    #[test]
    fn an_empty_queue_has_no_position() {
        assert_eq!(PersistedQueueState::default().position(), None);
    }

    #[test]
    fn saved_radio_stations_are_dropped_and_the_position_follows() {
        let dir = TempDir::new();
        let file = dir.queue_file();
        state(&["a.mp3", "radio:j1:hits", "b.mp3"], 2, 42).save(&file).unwrap();
        let loaded = PersistedQueueState::load(&file).unwrap();
        assert_eq!(loaded.queue.len(), 2);
        assert_eq!(loaded.current_queue_index, 1);
        assert_eq!(loaded.progress_secs, 42);

        state(&["radio:j1:hits"], 0, 42).save(&file).unwrap();
        let loaded = PersistedQueueState::load(&file).unwrap();
        assert!(loaded.queue.is_empty());
        assert_eq!((loaded.current_queue_index, loaded.progress_secs), (0, 0));
    }
}
