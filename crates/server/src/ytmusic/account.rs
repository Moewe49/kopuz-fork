//! The signed-in YouTube account's display name and avatar, for the profile
//! switcher.
//!
//! Two independent steps:
//!
//! 1. [`fetch_account_info`] asks `account/account_menu` (WEB_REMIX + the
//!    profile's cookies) who is signed in. The response is walked tolerantly
//!    ([`parse_account_menu`]): every field is optional, so a changed layout
//!    degrades to "no avatar" (the UI then shows initials) instead of an error.
//! 2. [`download_avatar`] fetches the picture into a profile directory. The
//!    URL comes from a remote response, so it is treated as untrusted: https
//!    only, exact host allowlist (also across redirects), size cap, content-type
//!    plus magic-byte check, and a cache file name derived from a hash — never
//!    from the URL — so nothing can escape the target directory.
//!
//! [`fetch_account`] chains both. Errors are plain `String`s that never
//! contain cookies or request URLs.
//!
//! The avatar request is a bare GET: it carries no cookies and no
//! `Authorization` header.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Url;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::clients::WEB_REMIX;
use super::innertube;
use super::oauth::OAUTH_PREFIX;

/// Hosts Google serves account pictures from. Exact match, no suffix match, so
/// `yt3.ggpht.com.evil.example` and `evilggpht.com` are rejected.
pub const AVATAR_HOSTS: [&str; 3] = [
    "yt3.ggpht.com",
    "lh3.googleusercontent.com",
    "yt3.googleusercontent.com",
];

/// Hard cap on the downloaded picture. A 96px avatar is a few KB.
pub const MAX_AVATAR_BYTES: usize = 512 * 1024;

/// Edge length requested from the CDN (`=s96-c`: square, cropped).
pub const AVATAR_SIZE_PX: u32 = 96;

const AVATAR_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 3;
const AVATAR_FILE_PREFIX: &str = "avatar-";
/// Hex characters of the SHA-256 kept in the cache file name (64 bits).
const HASH_HEX_LEN: usize = 16;

/// What `account/account_menu` says about the signed-in account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountInfo {
    /// Display name (`accountName`).
    pub name: Option<String>,
    /// Channel handle such as `@jane`, if the account has one.
    pub handle: Option<String>,
    /// Largest `accountPhoto` thumbnail, not yet normalised or validated.
    pub avatar_url: Option<String>,
}

impl AccountInfo {
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.handle.is_none() && self.avatar_url.is_none()
    }
}

/// Result of [`fetch_account`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchedAccount {
    pub info: AccountInfo,
    /// Plain file name of the cached avatar inside the target directory
    /// (accepted by `ProfileStore::set_avatar`), if one could be stored.
    pub avatar_file: Option<String>,
    /// Why no avatar was stored although the account has a picture URL.
    pub avatar_error: Option<String>,
}

// --- account_menu -----------------------------------------------------------

/// Ask YouTube Music who is signed in with `cookies`.
///
/// Errors when there is no cookie session (empty, or an `oauth:` token, which
/// `account_menu` does not serve), when the request fails, or when the response
/// holds no account header at all (signed-out session or a changed layout).
pub async fn fetch_account_info(cookies: &str) -> Result<AccountInfo, String> {
    if cookies.trim().is_empty() || cookies.starts_with(OAUTH_PREFIX) {
        return Err("account menu needs a cookie session".to_string());
    }
    let response =
        innertube::post(WEB_REMIX, "account/account_menu", json!({}), Some(cookies)).await?;
    let info = parse_account_menu(&response);
    if info.is_empty() {
        return Err("account menu has no account header (signed out?)".to_string());
    }
    Ok(info)
}

/// Pull name, handle and picture out of an `account_menu` response.
///
/// Looks for `activeAccountHeaderRenderer` anywhere in the document (the
/// documented location is `actions[0].openPopupAction.popup
/// .multiPageMenuRenderer.header`) and falls back to the whole document, then
/// reads `accountName`, `channelHandle` and `accountPhoto.thumbnails` below it.
/// Anything missing stays `None`.
pub fn parse_account_menu(response: &Value) -> AccountInfo {
    let scope = find_key(response, "activeAccountHeaderRenderer").unwrap_or(response);
    AccountInfo {
        name: find_key(scope, "accountName").and_then(text_of),
        handle: find_key(scope, "channelHandle").and_then(text_of),
        avatar_url: find_key(scope, "accountPhoto")
            .and_then(|photo| find_key(photo, "thumbnails"))
            .and_then(largest_thumbnail_url),
    }
}

/// Depth-first search for the first object member called `key`.
fn find_key<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|child| find_key(child, key))),
        Value::Array(items) => items.iter().find_map(|child| find_key(child, key)),
        _ => None,
    }
}

/// Text of a YouTube text node: `{"simpleText": ..}`, `{"runs": [{"text": ..}]}`
/// or a bare string. Trimmed; blank is `None`.
fn text_of(node: &Value) -> Option<String> {
    let raw = match node {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get("simpleText") {
                s.clone()
            } else if let Some(Value::Array(runs)) = map.get("runs") {
                runs.iter()
                    .filter_map(|run| run.get("text").and_then(Value::as_str))
                    .collect()
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// URL of the widest thumbnail; on a tie (or without widths) the last one.
fn largest_thumbnail_url(thumbnails: &Value) -> Option<String> {
    let mut best: Option<(u64, &str)> = None;
    for thumb in thumbnails.as_array()? {
        let Some(url) = thumb.get("url").and_then(Value::as_str) else {
            continue;
        };
        let width = thumb.get("width").and_then(Value::as_u64).unwrap_or(0);
        if best.is_none_or(|(w, _)| width >= w) {
            best = Some((width, url));
        }
    }
    let url = best?.1.trim();
    if url.is_empty() {
        return None;
    }
    // The web client sometimes sends scheme-relative URLs.
    Some(match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    })
}

// --- avatar URL handling ----------------------------------------------------

/// Accept only `https://<allowlisted host>/...` without credentials or a
/// non-default port.
pub fn validate_avatar_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "avatar URL is not a valid URL".to_string())?;
    if url.scheme() != "https" {
        return Err("avatar URL is not https".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("avatar URL carries credentials".to_string());
    }
    if url.port().is_some() {
        return Err("avatar URL uses a custom port".to_string());
    }
    match url.host_str() {
        Some(host) if AVATAR_HOSTS.contains(&host.to_ascii_lowercase().as_str()) => Ok(url),
        _ => Err("avatar host is not allowed".to_string()),
    }
}

/// Rewrite the size options after the last `=` of a Google CDN URL
/// (`...=s88-c-k-c0x00ffffff-no-rj`) to `=s{size}-c`. URLs without such a
/// suffix are returned unchanged.
pub fn normalize_avatar_url(raw: &str, size: u32) -> String {
    let (head, query) = match raw.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (raw, None),
    };
    let last_segment_start = head.rfind('/').map_or(0, |i| i + 1);
    let normalised = match head[last_segment_start..].rfind('=') {
        Some(rel) => {
            let eq = last_segment_start + rel;
            let options = &head[eq + 1..];
            let looks_like_size_options = options.starts_with(['s', 'w', 'h'])
                && options
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if looks_like_size_options {
                format!("{}=s{size}-c", &head[..eq])
            } else {
                head.to_string()
            }
        }
        None => head.to_string(),
    };
    match query {
        Some(q) => format!("{normalised}?{q}"),
        None => normalised,
    }
}

/// Cache file stem: a hash of the (normalised) URL, never the URL itself.
fn avatar_stem(url: &str) -> String {
    let digest = Sha256::digest(url.as_bytes());
    format!(
        "{AVATAR_FILE_PREFIX}{}",
        &hex::encode(digest)[..HASH_HEX_LEN]
    )
}

const KNOWN_EXTENSIONS: [&str; 3] = ["jpg", "png", "webp"];

/// Image type by magic bytes: file extension and MIME type.
fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpg", "image/jpeg"))
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("png", "image/png"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

// --- download + cache -------------------------------------------------------

/// HTTP client for avatar downloads: no cookies, short timeout, and redirects
/// are followed only while they stay on an allowlisted https host.
fn avatar_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(AVATAR_TIMEOUT)
            .timeout(AVATAR_TIMEOUT)
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS
                    || validate_avatar_url(attempt.url().as_str()).is_err()
                {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .unwrap_or_default()
    })
}

/// Download `avatar_url` into `dir` and return the plain file name of the cache
/// file (`avatar-<16 hex>.<jpg|png|webp>`).
///
/// The URL is validated against [`AVATAR_HOSTS`] and normalised to
/// [`AVATAR_SIZE_PX`]. The name is a hash of that normalised URL, so a repeated
/// call for the same picture returns the existing file without a request. Older
/// `avatar-*` files in `dir` are removed after a new one is stored.
pub async fn download_avatar(avatar_url: &str, dir: &Path) -> Result<String, String> {
    let normalised = normalize_avatar_url(avatar_url, AVATAR_SIZE_PX);
    let url = validate_avatar_url(&normalised)?;
    let stem = avatar_stem(url.as_str());

    if let Some(existing) = find_cached(dir, &stem) {
        return Ok(existing);
    }

    let response = avatar_client()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("avatar HTTP: {}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("avatar HTTP {}", response.status()));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if response
        .content_length()
        .is_some_and(|len| len > MAX_AVATAR_BYTES as u64)
    {
        return Err("avatar too large".to_string());
    }

    let mut response = response;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("avatar read: {}", e.without_url()))?
    {
        if bytes.len() + chunk.len() > MAX_AVATAR_BYTES {
            return Err("avatar too large".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }

    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || store_avatar(&dir, &stem, &content_type, &bytes))
        .await
        .map_err(|e| format!("avatar store task: {e}"))?
}

/// An already cached file for `stem`, if any.
fn find_cached(dir: &Path, stem: &str) -> Option<String> {
    KNOWN_EXTENSIONS
        .iter()
        .map(|ext| format!("{stem}.{ext}"))
        .find(|name| dir.join(name).is_file())
}

/// Check `bytes` (declared `content_type`, magic bytes) and write them to
/// `<dir>/<stem>.<ext>` atomically (temp file + rename). Returns the file name.
fn store_avatar(
    dir: &Path,
    stem: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<String, String> {
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return Err("avatar has an invalid size".to_string());
    }
    let (ext, mime) =
        sniff_image(bytes).ok_or_else(|| "avatar is not a JPEG/PNG/WebP image".to_string())?;
    if content_type != mime {
        return Err(format!(
            "avatar content type {content_type:?} is not {mime}"
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("avatar dir: {e}"))?;

    let name = format!("{stem}.{ext}");
    let target = dir.join(&name);
    let tmp = dir.join(format!("{stem}.{ext}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("avatar write: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("avatar rename: {e}"));
    }
    remove_stale_avatars(dir, &name);
    Ok(name)
}

/// Delete our own earlier `avatar-<hex>.<ext>` files except `keep`.
fn remove_stale_avatars(dir: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name != keep && is_own_avatar_name(name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `avatar-<16 hex>.<jpg|png|webp>` — the only names this module creates.
fn is_own_avatar_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(AVATAR_FILE_PREFIX) else {
        return false;
    };
    let Some((hash, ext)) = rest.split_once('.') else {
        return false;
    };
    hash.len() == HASH_HEX_LEN
        && hash.chars().all(|c| c.is_ascii_hexdigit())
        && KNOWN_EXTENSIONS.contains(&ext)
}

// --- combined ---------------------------------------------------------------

/// [`fetch_account_info`] plus [`download_avatar`] into `profile_dir`.
///
/// A failed avatar download does not fail the call: the name is still useful,
/// and the reason is reported in [`FetchedAccount::avatar_error`].
pub async fn fetch_account(cookies: &str, profile_dir: &Path) -> Result<FetchedAccount, String> {
    let info = fetch_account_info(cookies).await?;
    let (avatar_file, avatar_error) = match info.avatar_url.as_deref() {
        Some(url) => match download_avatar(url, profile_dir).await {
            Ok(file) => (Some(file), None),
            Err(e) => (None, Some(e)),
        },
        None => (None, None),
    };
    Ok(FetchedAccount {
        info,
        avatar_file,
        avatar_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("fixtures/account_menu.json");
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).expect("fixture is valid JSON")
    }

    /// Unique scratch directory, removed on drop.
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("kopuz-account-test-{}", uuid::Uuid::new_v4()));
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_name_handle_and_largest_photo_from_fixture() {
        let info = parse_account_menu(&fixture());
        assert_eq!(info.name.as_deref(), Some("Jane Example"));
        assert_eq!(info.handle.as_deref(), Some("@jane-example"));
        let url = info.avatar_url.expect("avatar url");
        assert!(url.contains("=s88-c"), "picked the 88px thumbnail: {url}");
    }

    #[test]
    fn missing_pieces_stay_none() {
        let no_photo = json!({"header": {"activeAccountHeaderRenderer": {
            "accountName": {"simpleText": "  Only Name "}
        }}});
        let info = parse_account_menu(&no_photo);
        assert_eq!(info.name.as_deref(), Some("Only Name"));
        assert_eq!(info.handle, None);
        assert_eq!(info.avatar_url, None);

        assert!(parse_account_menu(&json!({})).is_empty());
        assert!(parse_account_menu(&json!(null)).is_empty());
        assert!(parse_account_menu(&json!({"actions": []})).is_empty());
    }

    #[test]
    fn tolerates_moved_header_and_odd_values() {
        let moved = json!({"x": [{"y": {"accountName": {"runs": [{"text": "A"}, {"text": "B"}]},
        "accountPhoto": {"thumbnails": [
            {"url": "//yt3.ggpht.com/a=s48-c"},
            {"width": "oops", "url": 5},
            {"width": 120, "url": "https://yt3.ggpht.com/b=s120-c"}
        ]}}}]});
        let info = parse_account_menu(&moved);
        assert_eq!(info.name.as_deref(), Some("AB"));
        assert_eq!(
            info.avatar_url.as_deref(),
            Some("https://yt3.ggpht.com/b=s120-c")
        );

        let blank =
            json!({"accountName": {"runs": [{"text": "  "}]}, "accountPhoto": {"thumbnails": []}});
        assert!(parse_account_menu(&blank).is_empty());

        let relative =
            json!({"accountPhoto": {"thumbnails": [{"url": "//yt3.ggpht.com/c=s48-c"}]}});
        assert_eq!(
            parse_account_menu(&relative).avatar_url.as_deref(),
            Some("https://yt3.ggpht.com/c=s48-c")
        );
    }

    #[test]
    fn prefers_the_active_header_over_other_account_names() {
        let doc = json!({
            "other": {"accountName": {"simpleText": "Someone Else"}},
            "header": {"activeAccountHeaderRenderer": {"accountName": {"simpleText": "Me"}}}
        });
        assert_eq!(parse_account_menu(&doc).name.as_deref(), Some("Me"));
    }

    #[test]
    fn allowlist_accepts_only_exact_https_hosts() {
        for ok in [
            "https://yt3.ggpht.com/a=s96-c",
            "https://lh3.googleusercontent.com/a/x=s96-c",
            "https://yt3.googleusercontent.com/ytc/x",
            "https://YT3.GGPHT.COM/a",
        ] {
            assert!(validate_avatar_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://yt3.ggpht.com/a",
            "https://evil.example/a",
            "https://yt3.ggpht.com.evil.example/a",
            "https://evilggpht.com/a",
            "https://sub.yt3.ggpht.com/a",
            "https://yt3.ggpht.com@evil.example/a",
            "https://user:pw@yt3.ggpht.com/a",
            "https://yt3.ggpht.com:8443/a",
            "file:///etc/passwd",
            "ftp://yt3.ggpht.com/a",
            "//yt3.ggpht.com/a",
            "not a url",
            "",
        ] {
            assert!(validate_avatar_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn normalises_size_options() {
        assert_eq!(
            normalize_avatar_url(
                "https://yt3.ggpht.com/ytc/AId=s88-c-k-c0x00ffffff-no-rj",
                96
            ),
            "https://yt3.ggpht.com/ytc/AId=s96-c"
        );
        assert_eq!(
            normalize_avatar_url("https://lh3.googleusercontent.com/a/b=w48-h48-c", 96),
            "https://lh3.googleusercontent.com/a/b=s96-c"
        );
        // No size suffix, or an `=` that is not a size option: untouched.
        assert_eq!(
            normalize_avatar_url("https://yt3.ggpht.com/ytc/AId", 96),
            "https://yt3.ggpht.com/ytc/AId"
        );
        assert_eq!(
            normalize_avatar_url("https://yt3.ggpht.com/ytc/AId=/..", 96),
            "https://yt3.ggpht.com/ytc/AId=/.."
        );
        assert_eq!(
            normalize_avatar_url("https://yt3.ggpht.com/a=s48-c?x=1", 96),
            "https://yt3.ggpht.com/a=s96-c?x=1"
        );
    }

    #[test]
    fn cache_name_is_a_stable_hash_not_the_url() {
        let a = avatar_stem("https://yt3.ggpht.com/../../evil=s96-c");
        assert_eq!(a, avatar_stem("https://yt3.ggpht.com/../../evil=s96-c"));
        assert_ne!(a, avatar_stem("https://yt3.ggpht.com/other=s96-c"));
        assert!(a.starts_with("avatar-"));
        assert_eq!(a.len(), AVATAR_FILE_PREFIX.len() + HASH_HEX_LEN);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        assert!(!a.contains('.') && !a.contains('/') && !a.contains('\\'));
    }

    #[test]
    fn sniffs_image_types() {
        assert_eq!(
            sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]).map(|t| t.0),
            Some("jpg")
        );
        assert_eq!(sniff_image(PNG).map(|t| t.0), Some("png"));
        assert_eq!(
            sniff_image(b"RIFF\x00\x00\x00\x00WEBPVP8 ").map(|t| t.0),
            Some("webp")
        );
        assert_eq!(sniff_image(b"<html>"), None);
        assert_eq!(sniff_image(b"GIF89a"), None);
        assert_eq!(sniff_image(b""), None);
    }

    #[test]
    fn stores_a_valid_image_and_reuses_it() {
        let tmp = TempDir::new();
        let stem = avatar_stem("https://yt3.ggpht.com/a=s96-c");
        let name = store_avatar(&tmp.0, &stem, "image/png", PNG).unwrap();
        assert_eq!(name, format!("{stem}.png"));
        assert_eq!(std::fs::read(tmp.0.join(&name)).unwrap(), PNG);
        assert_eq!(find_cached(&tmp.0, &stem), Some(name.clone()));
        // Must satisfy `Profile::avatar_file`'s plain-file-name rule.
        assert!(name.len() <= 128 && !name.starts_with('.'));
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        );
    }

    #[test]
    fn rejects_bad_content() {
        let tmp = TempDir::new();
        let stem = avatar_stem("u");
        // HTML served as an image.
        assert!(store_avatar(&tmp.0, &stem, "image/png", b"<html>boom</html>").is_err());
        // Content type disagrees with the bytes.
        assert!(store_avatar(&tmp.0, &stem, "image/jpeg", PNG).is_err());
        assert!(store_avatar(&tmp.0, &stem, "text/html", PNG).is_err());
        assert!(store_avatar(&tmp.0, &stem, "", PNG).is_err());
        // Empty and oversized.
        assert!(store_avatar(&tmp.0, &stem, "image/png", &[]).is_err());
        let mut big = PNG.to_vec();
        big.resize(MAX_AVATAR_BYTES + 1, 0);
        assert!(store_avatar(&tmp.0, &stem, "image/png", &big).is_err());
        // Nothing was written.
        assert!(find_cached(&tmp.0, &stem).is_none());
    }

    #[test]
    fn replaces_stale_avatars_but_keeps_foreign_files() {
        let tmp = TempDir::new();
        std::fs::create_dir_all(&tmp.0).unwrap();
        let old = format!("{}.jpg", avatar_stem("old"));
        std::fs::write(tmp.0.join(&old), b"old").unwrap();
        std::fs::write(tmp.0.join("account.json"), b"{}").unwrap();
        std::fs::write(tmp.0.join("avatar-notes.txt"), b"mine").unwrap();

        let name = store_avatar(&tmp.0, &avatar_stem("new"), "image/png", PNG).unwrap();
        assert!(tmp.0.join(&name).is_file());
        assert!(!tmp.0.join(&old).exists());
        assert!(tmp.0.join("account.json").is_file());
        assert!(tmp.0.join("avatar-notes.txt").is_file());
        assert!(!tmp.0.join(format!("{}.tmp", name)).exists());
    }

    #[test]
    fn own_name_pattern_is_strict() {
        assert!(is_own_avatar_name("avatar-0123456789abcdef.png"));
        assert!(!is_own_avatar_name("avatar-0123456789abcdef.gif"));
        assert!(!is_own_avatar_name("avatar-0123456789abcde.png"));
        assert!(!is_own_avatar_name("avatar-0123456789abcdeg.png"));
        assert!(!is_own_avatar_name("avatar.png"));
    }

    #[tokio::test]
    async fn download_rejects_disallowed_urls_without_network() {
        let tmp = TempDir::new();
        for bad in [
            "http://yt3.ggpht.com/a",
            "https://evil.example/a",
            "garbage",
        ] {
            assert!(download_avatar(bad, &tmp.0).await.is_err(), "{bad}");
        }
        assert!(!tmp.0.exists(), "nothing is created for a rejected URL");
    }

    #[tokio::test]
    async fn download_uses_the_cache_without_network() {
        let tmp = TempDir::new();
        let url = "https://yt3.ggpht.com/ytc/x=s88-c-k-c0x00ffffff-no-rj";
        let normalised = normalize_avatar_url(url, AVATAR_SIZE_PX);
        let stem = avatar_stem(Url::parse(&normalised).unwrap().as_str());
        let name = store_avatar(&tmp.0, &stem, "image/png", PNG).unwrap();
        // A different size suffix maps to the same cache entry.
        let again = download_avatar("https://yt3.ggpht.com/ytc/x=s48-c", &tmp.0).await;
        assert_eq!(again, Ok(name));
    }

    #[tokio::test]
    async fn fetch_info_needs_a_cookie_session() {
        assert!(fetch_account_info("").await.is_err());
        assert!(fetch_account_info("  ").await.is_err());
        assert!(fetch_account_info("oauth:abc").await.is_err());
    }
}
