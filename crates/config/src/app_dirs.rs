//! Where the app keeps its files (config, data, cache, WebView profile).
//!
//! Every path goes through [`app_dirs`], so one environment variable moves the
//! whole installation: `KOPUZ_DATA_DIR=<absolute dir>` puts everything under
//! `<dir>/{config,data,data-local,cache}`. That is what makes it possible to run
//! a test or measurement copy without touching the real profile — on Windows the
//! `directories` crate asks the shell for the known folders and ignores
//! `%APPDATA%`. Android never uses it (it has its own app-internal files dir).

use std::path::{Path, PathBuf};

/// Environment variable that relocates all of the app's own files.
pub const DATA_DIR_ENV: &str = "KOPUZ_DATA_DIR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    config: PathBuf,
    data: PathBuf,
    data_local: PathBuf,
    cache: PathBuf,
}

impl AppDirs {
    pub fn config_dir(&self) -> &Path {
        &self.config
    }
    pub fn data_dir(&self) -> &Path {
        &self.data
    }
    pub fn data_local_dir(&self) -> &Path {
        &self.data_local
    }
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    fn under(root: &Path) -> Self {
        Self {
            config: root.join("config"),
            data: root.join("data"),
            data_local: root.join("data-local"),
            cache: root.join("cache"),
        }
    }
}

/// The relocated root, if `KOPUZ_DATA_DIR` holds an absolute path. A relative one
/// is ignored: it would follow the working directory around.
pub fn data_dir_override() -> Option<PathBuf> {
    parse_override(std::env::var_os(DATA_DIR_ENV))
}

fn parse_override(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The app's directories (`None` when the OS reports no home directory).
pub fn app_dirs() -> Option<AppDirs> {
    if let Some(root) = data_dir_override() {
        return Some(AppDirs::under(&root));
    }
    let dirs = directories::ProjectDirs::from("com", "temidaradev", "kopuz")?;
    Some(AppDirs {
        config: dirs.config_dir().to_path_buf(),
        data: dirs.data_dir().to_path_buf(),
        data_local: dirs.data_local_dir().to_path_buf(),
        cache: dirs.cache_dir().to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_puts_every_directory_under_the_root() {
        let root = std::env::temp_dir().join("kopuz-app-dirs");
        let dirs = AppDirs::under(&root);
        for dir in [
            dirs.config_dir(),
            dirs.data_dir(),
            dirs.data_local_dir(),
            dirs.cache_dir(),
        ] {
            assert!(dir.starts_with(&root) && dir != root, "{dir:?}");
        }
    }

    #[test]
    fn only_an_absolute_path_relocates() {
        let abs = std::env::temp_dir();
        assert_eq!(parse_override(Some(abs.clone().into())), Some(abs));
        assert_eq!(parse_override(Some("relative/dir".into())), None);
        assert_eq!(parse_override(Some("".into())), None);
        assert_eq!(parse_override(None), None);
    }
}
