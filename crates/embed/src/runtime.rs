//! Where to get the ONNX Runtime, and why it is not in the binary.
//!
//! # The measurement behind this
//!
//! Linking ONNX Runtime statically — which is what `ort` does by default —
//! added **17.6 MB** to a binary: the same example measured 3.8 MB without it
//! and 21.4 MB with. The app itself is 26.7 MB, so it would have grown by two
//! thirds, and the in-app updater downloads the whole archive on every
//! release. Turning off DirectML and every other execution provider changed
//! nothing; that size is the CPU runtime itself.
//!
//! Against that: the model is already a runtime download, because its licence
//! forbids bundling it, and recommendations are opt-in anyway. So the runtime
//! rides along with the model. Someone who never turns the feature on pays
//! nothing, and no build — local or CI — needs to fetch a native library.
//!
//! # Version
//!
//! `ort` 2.0.0-rc.13 targets ONNX Runtime 1.28. Microsoft's official release
//! for that version was verified to load and to produce **byte-identical**
//! vectors to the statically linked build.

/// The ONNX Runtime release these bindings expect.
pub const VERSION: &str = "1.28.0";

/// Asset name for the current platform, or `None` where Microsoft publishes
/// nothing for it.
///
/// The gap worth knowing about is **Intel macOS**: release 1.28.0 ships
/// `osx-arm64` and no x64 build at all, so recommendations cannot run there
/// without sourcing a runtime elsewhere. Better to say so than to hand out a
/// URL that 404s.
pub fn asset_name() -> Option<String> {
    let name = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        format!("onnxruntime-win-x64-{VERSION}.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        format!("onnxruntime-win-arm64-{VERSION}.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        format!("onnxruntime-linux-x64-{VERSION}.tgz")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        format!("onnxruntime-linux-aarch64-{VERSION}.tgz")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        format!("onnxruntime-osx-arm64-{VERSION}.tgz")
    } else {
        return None;
    };
    Some(name)
}

/// Full download URL for the current platform.
pub fn download_url() -> Option<String> {
    asset_name().map(|name| {
        format!("https://github.com/microsoft/onnxruntime/releases/download/v{VERSION}/{name}")
    })
}

/// SHA-256 of the archive [`asset_name`] names, as lowercase hex.
///
/// The archive is unpacked into a native library the app then loads, so it must
/// be checked before extraction. These were computed from the downloaded
/// 1.28.0 release assets and match the digests GitHub publishes for them.
/// Bumping [`VERSION`] means replacing every value here.
pub fn asset_sha256() -> Option<&'static str> {
    let hash = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "abef733dacbe2f571547a7150b479b5cb9cc0df22f96c24983a42cadb1b4f8bc"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "cbe4547463ece092b505c3581376ed5896d22b5429f39d5e645e425ecdd369ad"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "a3e1b79d7bb1bf09696ce675f49e4064e6c81f6202b8225624fff0e93f8d6407"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "e15ff8b5d85afe6c144d97c6fd432254bf76a219daaf17658087d6ecb3e8f0bb"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "1268b359718099bde2cedb55787f182a130067bc4f31e8c88478c445b850d3d8"
    } else {
        return None;
    };
    Some(hash)
}

/// File name of the shared library inside that archive.
pub fn library_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every asset name here was read off the actual release listing, not
    /// guessed from a pattern — `osx-universal2` looked obvious and returns
    /// 404. If this ever drifts, the download fails at the worst moment: when
    /// a listener has just switched the feature on.
    #[test]
    fn the_url_is_built_from_the_verified_asset_names() {
        let Some(url) = download_url() else {
            // Only the platforms Microsoft does not publish for, which the
            // module documents.
            return;
        };
        assert!(
            url.starts_with("https://github.com/microsoft/onnxruntime/releases/download/v1.28.0/")
        );
        assert!(url.ends_with(".zip") || url.ends_with(".tgz"), "{url}");
        assert!(url.contains(VERSION));
    }

    #[test]
    fn every_published_platform_has_a_pinned_hash() {
        assert_eq!(asset_name().is_some(), asset_sha256().is_some());
        if let Some(hash) = asset_sha256() {
            assert_eq!(hash.len(), 64);
            assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }
    }

    #[test]
    fn the_library_name_matches_the_platform() {
        let name = library_name();
        if cfg!(target_os = "windows") {
            assert_eq!(name, "onnxruntime.dll");
        } else {
            assert!(name.starts_with("libonnxruntime."));
        }
    }
}
