//! Rows for the account switcher, built from the profile index.
//!
//! The switcher component ([`crate::profile_switcher`]) is presentational; this
//! module turns a [`config::ProfileStore`] into its `ProfileOption`s, including
//! the cached avatar as a `data:` URI (the UI never touches the file system).
//!
//! Avatars are untrusted input (a file in the config directory): they are
//! size-capped and only accepted when the bytes really are JPEG/PNG/WebP, so a
//! stray or hand-edited file can neither bloat the DOM nor smuggle another type
//! into a `data:` URI.

use crate::profile_switcher::ProfileOption;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use config::{Profile, ProfileStore};
use std::path::Path;

/// Largest avatar file turned into a data URI; the downloader caps at the same size.
const MAX_AVATAR_FILE_BYTES: u64 = server::ytmusic::account::MAX_AVATAR_BYTES as u64;

/// One option per profile, avatars included. Reads the (small) avatar files:
/// call from a blocking context or a resource, not on every render.
pub fn profile_options(store: &ProfileStore) -> Vec<ProfileOption> {
    options(store, true)
}

/// Same rows without reading any avatar file (initials circles); cheap enough
/// for a render, used until [`profile_options`] has finished.
pub fn profile_options_without_avatars(store: &ProfileStore) -> Vec<ProfileOption> {
    options(store, false)
}

fn options(store: &ProfileStore, with_avatars: bool) -> Vec<ProfileOption> {
    store
        .list()
        .iter()
        .map(|profile| ProfileOption {
            id: profile.id.clone(),
            name: profile.name.clone(),
            avatar_src: if with_avatars {
                avatar_data_uri(store, profile)
            } else {
                None
            },
            has_account: profile.yt_server_id.is_some(),
            subtitle: None,
        })
        .collect()
}

fn avatar_data_uri(store: &ProfileStore, profile: &Profile) -> Option<String> {
    let file = profile.avatar_file.as_deref()?;
    let path = store.paths(&profile.id)?.avatar(file)?;
    read_avatar_data_uri(&path)
}

/// `data:` URI for the image at `path`, or `None` when it is missing, too
/// large, or not a JPEG/PNG/WebP.
pub fn read_avatar_data_uri(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_AVATAR_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    // Re-check: the file may have grown between `metadata` and `read`.
    if bytes.len() as u64 > MAX_AVATAR_FILE_BYTES {
        return None;
    }
    let mime = sniff_mime(&bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::{DEFAULT_PROFILE_ID, ProfileData};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kopuz-profile-options-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

    /// A migrated store (profile `default`) plus a second local profile.
    fn two_profile_store(dir: &Path) -> (ProfileStore, String) {
        let mut store = ProfileStore::open(dir).unwrap();
        store
            .migrate_legacy(&config::AppConfig::default(), 1)
            .unwrap();
        let second = store.create("Sister", &ProfileData::default(), 2).unwrap();
        (store, second.id)
    }

    #[test]
    fn lists_every_profile_in_index_order() {
        let tmp = TempDir::new();
        let (store, second) = two_profile_store(&tmp.0);
        let rows = profile_options(&store);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, DEFAULT_PROFILE_ID);
        assert_eq!(rows[1].id, second);
        assert_eq!(rows[1].name, "Sister");
        assert!(rows.iter().all(|r| r.avatar_src.is_none()));
    }

    #[test]
    fn local_profiles_have_no_account_and_youtube_profiles_do() {
        let tmp = TempDir::new();
        let (mut store, second) = two_profile_store(&tmp.0);
        store
            .set_yt_server_id(&second, Some("yt-sister".into()))
            .unwrap();
        let rows = profile_options(&store);
        assert!(!rows[0].has_account);
        assert!(rows[1].has_account);
    }

    #[test]
    fn cached_avatar_becomes_a_data_uri() {
        let tmp = TempDir::new();
        let (mut store, second) = two_profile_store(&tmp.0);
        let paths = store.paths(&second).unwrap();
        std::fs::write(paths.dir.join("avatar-0123456789abcdef.png"), PNG).unwrap();
        store
            .set_avatar(
                &second,
                Some("https://yt3.ggpht.com/x".into()),
                Some("avatar-0123456789abcdef.png".into()),
            )
            .unwrap();

        let rows = profile_options(&store);
        let uri = rows[1].avatar_src.as_deref().expect("avatar loaded");
        assert!(uri.starts_with("data:image/png;base64,"), "{uri}");
        assert_eq!(
            STANDARD
                .decode(uri.trim_start_matches("data:image/png;base64,"))
                .unwrap(),
            PNG
        );
        assert!(rows[0].avatar_src.is_none());
    }

    #[test]
    fn without_avatars_never_reads_files() {
        let tmp = TempDir::new();
        let (mut store, second) = two_profile_store(&tmp.0);
        let paths = store.paths(&second).unwrap();
        std::fs::write(paths.dir.join("avatar-0123456789abcdef.png"), PNG).unwrap();
        store
            .set_avatar(&second, None, Some("avatar-0123456789abcdef.png".into()))
            .unwrap();
        assert!(
            profile_options_without_avatars(&store)
                .iter()
                .all(|r| r.avatar_src.is_none())
        );
    }

    #[test]
    fn missing_avatar_file_falls_back_to_initials() {
        let tmp = TempDir::new();
        let (mut store, second) = two_profile_store(&tmp.0);
        store
            .set_avatar(&second, None, Some("avatar-0123456789abcdef.png".into()))
            .unwrap();
        assert!(profile_options(&store)[1].avatar_src.is_none());
    }

    #[test]
    fn oversized_avatar_is_ignored() {
        let tmp = TempDir::new();
        let path = tmp.0.join("big.png");
        let mut bytes = PNG.to_vec();
        bytes.resize(MAX_AVATAR_FILE_BYTES as usize + 1, 0);
        std::fs::write(&path, bytes).unwrap();
        assert!(read_avatar_data_uri(&path).is_none());
    }

    #[test]
    fn avatar_at_the_limit_is_accepted() {
        let tmp = TempDir::new();
        let path = tmp.0.join("limit.png");
        let mut bytes = PNG.to_vec();
        bytes.resize(MAX_AVATAR_FILE_BYTES as usize, 0);
        std::fs::write(&path, bytes).unwrap();
        assert!(read_avatar_data_uri(&path).is_some());
    }

    #[test]
    fn non_image_bytes_are_rejected_whatever_the_name() {
        let tmp = TempDir::new();
        let path = tmp.0.join("evil.png");
        std::fs::write(&path, b"<svg onload=alert(1)></svg>").unwrap();
        assert!(read_avatar_data_uri(&path).is_none());
        let empty = tmp.0.join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(read_avatar_data_uri(&empty).is_none());
    }

    #[test]
    fn mime_follows_the_bytes_not_the_extension() {
        let tmp = TempDir::new();
        let jpeg = tmp.0.join("a.png");
        std::fs::write(&jpeg, [0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap();
        assert!(
            read_avatar_data_uri(&jpeg)
                .unwrap()
                .starts_with("data:image/jpeg;base64,")
        );
        let webp = tmp.0.join("b.jpg");
        std::fs::write(&webp, b"RIFF\0\0\0\0WEBPVP8 ").unwrap();
        assert!(
            read_avatar_data_uri(&webp)
                .unwrap()
                .starts_with("data:image/webp;base64,")
        );
    }

    #[test]
    fn directory_in_place_of_a_file_is_ignored() {
        let tmp = TempDir::new();
        assert!(read_avatar_data_uri(&tmp.0).is_none());
    }
}
