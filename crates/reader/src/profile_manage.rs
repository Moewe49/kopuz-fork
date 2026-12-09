//! Renaming and deleting profiles from the settings page (plan P12).
//!
//! The store guards the invariants (non-empty names, never the active or the
//! last profile); this module adds what lives *outside* the profile directory:
//! the isolated browser profile of each of the profile's YouTube servers. The
//! deletion of that browser profile is injected so the order of events can be
//! tested without a browser.

use config::{MusicService, ProfileStore};

/// Ids of the YouTube servers a profile owns (its saved servers, its active
/// server and the `yt_server_id` link). Duplicates removed, order stable.
fn yt_server_ids(store: &ProfileStore, id: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut push = |server_id: &str| {
        if !server_id.is_empty() && !ids.iter().any(|known| known == server_id) {
            ids.push(server_id.to_string());
        }
    };
    if let Ok(data) = store.load_data(id) {
        let accounts = &data.accounts;
        for server in accounts
            .servers
            .iter()
            .filter(|s| s.service == MusicService::YtMusic)
        {
            push(&server.id);
        }
        if let Some(server) = accounts
            .server
            .as_ref()
            .filter(|s| s.service == MusicService::YtMusic)
            && let Some(server_id) = server.id.as_deref()
        {
            push(server_id);
        }
    }
    if let Some(server_id) = store.get(id).and_then(|p| p.yt_server_id.as_deref()) {
        push(server_id);
    }
    ids
}

/// Delete profile `id` (directory included) and then call `delete_browser_profile`
/// once per YouTube server it owned. The store refuses the active and the last
/// profile; in that case nothing is touched and `delete_browser_profile` is not
/// called. Returns the removed profile's name.
pub fn remove_profile(
    store: &mut ProfileStore,
    id: &str,
    mut delete_browser_profile: impl FnMut(&str),
) -> Result<String, config::ProfileError> {
    // Read first: the files are gone once the profile is removed.
    let server_ids = yt_server_ids(store, id);
    let removed = store.remove(id)?;
    for server_id in &server_ids {
        delete_browser_profile(server_id);
    }
    Ok(removed.name)
}

/// Rename profile `id`; the store trims, truncates and rejects empty names.
pub fn rename_profile(
    store: &mut ProfileStore,
    id: &str,
    name: &str,
) -> Result<(), config::ProfileError> {
    store.rename(id, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::{
        AppConfig, DEFAULT_PROFILE_ID, ProfileAccounts, ProfileData, ProfileError, SavedServer,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kopuz-manage-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn migrated(dir: &std::path::Path) -> ProfileStore {
        let mut store = ProfileStore::open(dir).unwrap();
        store.migrate_legacy(&AppConfig::default(), 1).unwrap();
        store
    }

    fn saved(id: &str, service: MusicService) -> SavedServer {
        let mut server = SavedServer::new("s".into(), "https://example.invalid".into(), service);
        server.id = id.into();
        server
    }

    #[test]
    fn rename_rejects_empty_and_whitespace_names_and_keeps_the_old_one() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        let p = store.create("Anna", &ProfileData::default(), 2).unwrap();
        for bad in ["", " ", "\t \n"] {
            assert!(matches!(
                rename_profile(&mut store, &p.id, bad),
                Err(ProfileError::EmptyName)
            ));
        }
        assert_eq!(store.get(&p.id).unwrap().name, "Anna");
        rename_profile(&mut store, &p.id, "  Berta  ").unwrap();
        assert_eq!(store.get(&p.id).unwrap().name, "Berta");
        assert!(matches!(
            rename_profile(&mut store, "no-such-profile", "X"),
            Err(ProfileError::UnknownProfile(_))
        ));
    }

    #[test]
    fn rename_persists_across_reopen() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        rename_profile(&mut store, DEFAULT_PROFILE_ID, "Me").unwrap();
        let reopened = ProfileStore::open(&tmp.0).unwrap();
        assert_eq!(reopened.get(DEFAULT_PROFILE_ID).unwrap().name, "Me");
    }

    #[test]
    fn deleting_the_active_or_last_profile_is_refused_and_cleans_nothing() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        let mut cleaned = Vec::new();
        assert!(matches!(
            remove_profile(&mut store, DEFAULT_PROFILE_ID, |s| cleaned
                .push(s.to_string())),
            Err(ProfileError::LastProfile)
        ));
        store.create("Other", &ProfileData::default(), 2).unwrap();
        assert!(matches!(
            remove_profile(&mut store, DEFAULT_PROFILE_ID, |s| cleaned
                .push(s.to_string())),
            Err(ProfileError::ActiveProfile)
        ));
        assert!(cleaned.is_empty());
        assert_eq!(store.list().len(), 2);
        assert!(store.paths(DEFAULT_PROFILE_ID).unwrap().dir.is_dir());
    }

    #[test]
    fn deleting_removes_the_files_and_cleans_up_each_youtube_server_once() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        let data = ProfileData {
            accounts: ProfileAccounts {
                servers: vec![
                    saved("yt-1", MusicService::YtMusic),
                    saved("jelly", MusicService::Jellyfin),
                    saved("yt-2", MusicService::YtMusic),
                ],
                ..ProfileAccounts::default()
            },
            ..ProfileData::default()
        };
        let p = store.create("Sister", &data, 2).unwrap();
        let dir = store.paths(&p.id).unwrap().dir;
        fs::write(dir.join("avatar-x.png"), b"x").unwrap();
        assert!(dir.is_dir());

        let mut cleaned = Vec::new();
        let name = remove_profile(&mut store, &p.id, |s| cleaned.push(s.to_string())).unwrap();
        assert_eq!(name, "Sister");
        assert_eq!(cleaned, ["yt-1", "yt-2"]);
        assert!(!dir.exists());
        assert!(store.get(&p.id).is_none());
        // Gone for good, also after a restart.
        assert!(ProfileStore::open(&tmp.0).unwrap().get(&p.id).is_none());
        // The other profile is untouched.
        assert!(store.paths(DEFAULT_PROFILE_ID).unwrap().dir.is_dir());
    }

    #[test]
    fn deleting_a_local_profile_has_no_browser_cleanup() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        let p = store.create("Local", &ProfileData::default(), 2).unwrap();
        let mut cleaned = Vec::new();
        remove_profile(&mut store, &p.id, |s| cleaned.push(s.to_string())).unwrap();
        assert!(cleaned.is_empty());
    }

    #[test]
    fn deleting_an_unknown_profile_fails_without_cleanup() {
        let tmp = TempDir::new();
        let mut store = migrated(&tmp.0);
        let mut cleaned = Vec::new();
        assert!(matches!(
            remove_profile(&mut store, "nope", |s| cleaned.push(s.to_string())),
            Err(ProfileError::UnknownProfile(_))
        ));
        assert!(cleaned.is_empty());
    }
}
