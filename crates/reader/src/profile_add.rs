//! Pure parts of "Add account" (plan P8): what a freshly signed-in YouTube
//! account becomes as a profile, how an already known account is recognised, and
//! how the throw-away WebView directories of the sign-in window are named.
//!
//! No cookie is ever formatted into an error or log line here.

use config::profiles::DEFAULT_PROFILE_NAME;
use config::{
    MusicServer, MusicService, MusicSource, ProfileAccounts, ProfileData, ProfileStore, SavedServer,
};
use std::path::Path;

/// Server URL every YouTube Music server entry uses.
pub const YT_MUSIC_URL: &str = "https://music.youtube.com";

/// Prefix of the one-off WebView directories used by the add-account sign-in.
pub const FRESH_LOGIN_DIR_PREFIX: &str = "yt-login-fresh-";

/// Name a profile gets before the account's real name is known.
pub const PLACEHOLDER_NAME: &str = DEFAULT_PROFILE_NAME;

/// Profile data for a new YouTube account: one manual-cookie server, active.
/// The cookies exist only in this value (and later in the new profile's files);
/// the active profile's config is never touched.
pub fn yt_account_data(cookies: &str, user_id: &str) -> ProfileData {
    let mut server = MusicServer::new_with_service(
        "YouTube Music".to_string(),
        YT_MUSIC_URL.to_string(),
        MusicService::YtMusic,
    );
    server.access_token = Some(cookies.to_string());
    server.user_id = Some(user_id.to_string());
    server.yt_manual = true;

    let mut saved = SavedServer::new(
        server.name.clone(),
        server.url.clone(),
        MusicService::YtMusic,
    );
    saved.id = server.id.clone().unwrap_or_default();
    saved.yt_manual = true;
    saved.yt_saved_cookies = Some(cookies.to_string());

    ProfileData {
        accounts: ProfileAccounts {
            server: Some(server),
            servers: vec![saved],
            active_source: MusicSource::Server,
            source_explicitly_set: true,
            ..ProfileAccounts::default()
        },
        ..ProfileData::default()
    }
}

/// Id of the profile that already holds the Google account `user_id`, if any.
///
/// `derive` maps a cookie header to the account id (`derive_user_id`). A
/// profile matches through its stored `user_id` or through any of its YouTube
/// cookie headers. The active profile's live cookies (`active_live`) count as
/// well: they may be fresher than what was last written to its files.
pub fn find_duplicate_account(
    store: &ProfileStore,
    user_id: &str,
    derive: impl Fn(&str) -> Option<String>,
    active_live: Option<&str>,
) -> Option<String> {
    let matches = |cookies: &str| derive(cookies).as_deref() == Some(user_id);
    for profile in store.list() {
        if profile.id == store.active_id()
            && let Some(live) = active_live
            && matches(live)
        {
            return Some(profile.id.clone());
        }
        // A profile whose files cannot be read cannot be compared; skip it.
        let Ok(data) = store.load_data(&profile.id) else {
            continue;
        };
        let accounts = &data.accounts;
        let active_hit = accounts.server.as_ref().is_some_and(|s| {
            s.service == MusicService::YtMusic
                && (s.user_id.as_deref() == Some(user_id)
                    || s.access_token.as_deref().is_some_and(matches))
        });
        let saved_hit = accounts.servers.iter().any(|s| {
            s.service == MusicService::YtMusic && s.yt_saved_cookies.as_deref().is_some_and(matches)
        });
        if active_hit || saved_hit {
            return Some(profile.id.clone());
        }
    }
    None
}

/// Directory name of a one-off sign-in WebView profile. `nonce` is reduced to
/// `[A-Za-z0-9_-]`, so the result is always a single plain path component.
pub fn fresh_login_dir_name(nonce: &str) -> String {
    let safe: String = nonce
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    let safe = if safe.is_empty() {
        "x".to_string()
    } else {
        safe
    };
    format!("{FRESH_LOGIN_DIR_PREFIX}{safe}")
}

/// Whether `name` is a directory [`fresh_login_dir_name`] could have made.
pub fn is_fresh_login_dir_name(name: &str) -> bool {
    name.strip_prefix(FRESH_LOGIN_DIR_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && rest != "." && !rest.contains(['/', '\\']))
}

/// Remove leftover one-off sign-in directories directly under `base` (a
/// previous run may have been killed before cleaning up). Only names accepted
/// by [`is_fresh_login_dir_name`] are touched. Returns how many were removed.
pub fn sweep_fresh_login_dirs(base: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(base) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name().to_str().is_some_and(is_fresh_login_dir_name)
                && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .filter(|e| std::fs::remove_dir_all(e.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kopuz-add-{}-{}",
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

    /// Test stand-in for `derive_user_id`: the SAPISID value is the account.
    fn derive(cookies: &str) -> Option<String> {
        cookies
            .split(';')
            .find_map(|p| p.trim().strip_prefix("SAPISID=").map(|v| format!("yt-{v}")))
    }

    fn store_with(dir: &Path, cookies: &[&str]) -> (ProfileStore, Vec<String>) {
        let mut store = ProfileStore::open(dir).unwrap();
        let mut ids = Vec::new();
        for c in cookies {
            let user = derive(c).unwrap();
            let p = store.create("P", &yt_account_data(c, &user), 1).unwrap();
            ids.push(p.id);
        }
        (store, ids)
    }

    #[test]
    fn account_data_is_a_manual_active_youtube_server() {
        let data = yt_account_data("SAPISID=a; SID=b", "yt-a");
        let server = data.accounts.server.as_ref().unwrap();
        assert_eq!(server.service, MusicService::YtMusic);
        assert!(server.yt_manual);
        assert_eq!(server.user_id.as_deref(), Some("yt-a"));
        assert_eq!(server.access_token.as_deref(), Some("SAPISID=a; SID=b"));
        let saved = &data.accounts.servers[0];
        assert_eq!(Some(saved.id.clone()), server.id);
        assert_eq!(saved.yt_saved_cookies.as_deref(), Some("SAPISID=a; SID=b"));
        assert_eq!(data.accounts.active_source, MusicSource::Server);
    }

    #[test]
    fn same_account_is_found_even_with_rotated_other_cookies() {
        let tmp = TempDir::new();
        let (store, ids) = store_with(&tmp.0, &["SAPISID=one; SID=1", "SAPISID=two; SID=2"]);
        let found = find_duplicate_account(&store, "yt-two", derive, None);
        assert_eq!(found.as_deref(), Some(ids[1].as_str()));
        assert_eq!(
            find_duplicate_account(&store, "yt-three", derive, None),
            None
        );
    }

    #[test]
    fn local_only_profiles_never_match() {
        let tmp = TempDir::new();
        let mut store = ProfileStore::open(tmp.0.as_path()).unwrap();
        store.create("Local", &ProfileData::default(), 1).unwrap();
        assert_eq!(find_duplicate_account(&store, "yt-one", derive, None), None);
    }

    #[test]
    fn live_cookies_of_the_active_profile_count() {
        let tmp = TempDir::new();
        let (store, ids) = store_with(&tmp.0, &["SAPISID=one; SID=1"]);
        // The first created profile is the active one; its stored cookies are
        // stale, the live ones belong to another account.
        assert_eq!(store.active_id(), ids[0]);
        let found = find_duplicate_account(&store, "yt-live", derive, Some("SAPISID=live"));
        assert_eq!(found.as_deref(), Some(ids[0].as_str()));
    }

    #[test]
    fn fresh_dir_names_are_plain_and_recognised() {
        let name = fresh_login_dir_name("12ab-CD_9");
        assert_eq!(name, "yt-login-fresh-12ab-CD_9");
        assert!(is_fresh_login_dir_name(&name));
        // Separators and dots cannot escape the parent directory.
        let hostile = fresh_login_dir_name("../../etc");
        assert!(!hostile.contains(['/', '\\', '.']));
        assert!(is_fresh_login_dir_name(&hostile));
        assert_eq!(fresh_login_dir_name(""), "yt-login-fresh-x");
        assert!(!is_fresh_login_dir_name("yt-login"));
        assert!(!is_fresh_login_dir_name("yt-login-fresh-"));
        assert!(!is_fresh_login_dir_name("other-yt-login-fresh-1"));
    }

    #[test]
    fn sweep_removes_only_fresh_dirs() {
        let tmp = TempDir::new();
        for d in ["yt-login", "yt-login-fresh-1", "yt-login-fresh-2", "keep"] {
            fs::create_dir_all(tmp.0.join(d).join("sub")).unwrap();
        }
        fs::write(tmp.0.join("yt-login-fresh-file"), b"x").unwrap();
        assert_eq!(sweep_fresh_login_dirs(&tmp.0), 2);
        assert!(tmp.0.join("yt-login").is_dir());
        assert!(tmp.0.join("keep").is_dir());
        assert!(tmp.0.join("yt-login-fresh-file").is_file());
        assert!(!tmp.0.join("yt-login-fresh-1").exists());
        assert_eq!(sweep_fresh_login_dirs(&tmp.0.join("missing")), 0);
    }
}
