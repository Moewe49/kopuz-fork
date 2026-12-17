//! Which URLs a feed may make the app contact. Feeds are untrusted: every URL
//! that came out of one (enclosure, image, chapters, link) goes through here
//! before it is stored or requested. Only `http` and `https` are ever used.
//!
//! Private/loopback addresses are deliberately NOT blocked: self-hosted
//! podcast servers on the local network (Audiobookshelf, Navidrome, a NAS) are
//! a normal use. The fetcher therefore must not send credentials or cookies
//! anywhere (`server::podcast`), and URLs containing credentials are rejected.

/// Longest accepted URL, bytes.
pub const MAX_URL_LEN: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    TooLong,
    /// Scheme other than http/https (after the `feed:`/`itpc:`/`pcast:` mapping).
    BadScheme,
    /// `user:password@host`.
    HasCredentials,
    NoHost,
    /// Whitespace or control characters inside the URL.
    InvalidChars,
}

fn trim_and_check(input: &str) -> Result<&str, UrlError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(UrlError::Empty);
    }
    if s.len() > MAX_URL_LEN {
        return Err(UrlError::TooLong);
    }
    if s.chars().any(|c| c.is_ascii_whitespace() || c.is_control()) {
        return Err(UrlError::InvalidChars);
    }
    Ok(s)
}

/// True when `s` carries a `:` before any `/`, i.e. something that parses as
/// a (non-`://`) scheme rather than a bare host with a port.
fn has_scheme_colon(s: &str) -> bool {
    match (s.find(':'), s.find('/')) {
        (Some(c), Some(sl)) => c < sl,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Case-insensitive `starts_with` for ASCII.
fn starts_ignore(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Applies the podcast-scheme mapping (`feed://`, `itpc://`, `pcast://` →
/// `https://…`; `feed:http(s)://…` → the inner URL) and, for scheme-less
/// input that could start a host, prepends `https://`. Other strings pass
/// through unchanged and fail later with `BadScheme`.
fn prepare(s: &str) -> Result<String, UrlError> {
    let mut out = String::with_capacity(s.len() + 8);
    if starts_ignore(s, "feed://") || starts_ignore(s, "itpc://") || starts_ignore(s, "pcast://") {
        out.push_str("https://");
        let rest = if starts_ignore(s, "pcast://") {
            &s[8..]
        } else {
            &s[7..]
        };
        out.push_str(rest);
    } else if starts_ignore(s, "feed:") {
        let inner = &s[5..];
        let inner_is_http = inner.len() >= 7 && inner[..7].eq_ignore_ascii_case("http://");
        let inner_is_https = inner.len() >= 8 && inner[..8].eq_ignore_ascii_case("https://");
        if inner_is_http || inner_is_https {
            out.push_str(inner);
        } else {
            return Err(UrlError::BadScheme);
        }
    } else {
        out.push_str(s);
    }
    if !has_scheme_colon(&out)
        && out
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        out.insert_str(0, "https://");
    }
    Ok(out)
}

/// If `s` starts with `http://` or `https://` (any case), returns the
/// lower-cased scheme and the rest after `://`.
fn scheme_start(s: &str) -> Option<(&str, &str)> {
    if s.len() >= 8 && s[..8].eq_ignore_ascii_case("https://") {
        Some(("https", &s[8..]))
    } else if s.len() >= 7 && s[..7].eq_ignore_ascii_case("http://") {
        Some(("http", &s[7..]))
    } else {
        None
    }
}

/// Splits the part after `scheme://` into an authority (host lower-cased,
/// port kept, brackets kept) plus path and query. Fragment is dropped.
fn split_rest(rest: &str) -> Result<(String, &str, Option<&str>), UrlError> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let after = &rest[end..];
    if authority.is_empty() {
        return Err(UrlError::NoHost);
    }
    if authority.contains('@') {
        return Err(UrlError::HasCredentials);
    }
    let (host, port) = split_port(authority);
    if host.is_empty() {
        return Err(UrlError::NoHost);
    }
    let mut out = String::with_capacity(authority.len());
    out.push_str(&host.to_ascii_lowercase());
    out.push_str(port);
    let (path, query) = split_path_query(after);
    Ok((out, path, query))
}

/// Splits `host:port`, respecting IPv6 brackets.
fn split_port(authority: &str) -> (&str, &str) {
    if let Some(rest) = authority.strip_prefix('[') {
        return match rest.find(']') {
            Some(i) => {
                let tail = &rest[i + 1..];
                match tail.find(':') {
                    Some(j) => (&authority[..i + 2], &tail[j..]),
                    None => (authority, ""),
                }
            }
            None => (authority, ""),
        };
    }
    match authority.find(':') {
        Some(i) => (&authority[..i], &authority[i..]),
        None => (authority, ""),
    }
}

/// Splits `path?query#fragment` (the part after the authority); fragment is
/// dropped, query returned without its `?`.
fn split_path_query(after: &str) -> (&str, Option<&str>) {
    if after.is_empty() || after.starts_with('#') {
        return ("", None);
    }
    let mut end = after.len();
    if let Some(i) = after.find('#') {
        end = i; // fragment (and anything after it) is dropped
    }
    let query = match after.find('?') {
        Some(i) if i < end => {
            let path = &after[..i];
            (path, Some(&after[i + 1..end]))
        }
        _ => (&after[..end], None),
    };
    query
}

/// Host of an already-split authority: lower-cased, without port and without
/// IPv6 brackets.
fn host_from_authority(authority: &str) -> Option<String> {
    let (host, _port) = split_port(authority);
    if host.is_empty() || host.contains('@') {
        return None;
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Rebuilds `scheme://authority path ?query`.
fn rebuild(scheme: &str, authority: &str, path: &str, query: Option<&str>) -> String {
    let mut out = String::with_capacity(scheme.len() + authority.len() + path.len() + 8);
    out.push_str(scheme);
    out.push_str("://");
    out.push_str(authority);
    out.push_str(path);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// Normalises a feed URL typed or pasted by the user (or found in an OPML file):
///
/// * trims whitespace; maps `feed://x`, `itpc://x`, `pcast://x` (any case) to
///   `https://x` and `feed:https://x` / `feed:http://x` to the inner URL;
/// * a string without scheme whose first segment looks like a host
///   (`example.com/feed.xml`) gets `https://`; anything else with a `:` that is not
///   `scheme://` (`javascript:…`, `localhost:8080/x`) is `BadScheme`;
/// * lower-cases scheme and host, keeps path/query case, drops the `#fragment`,
///   keeps an explicit port and IPv6 brackets;
/// * an empty path becomes `/`, so `https://example.com` and `https://example.com/`
///   give the same `feed_id`.
///
/// Idempotent: `normalize(normalize(x)) == normalize(x)`.
pub fn normalize_feed_url(input: &str) -> Result<String, UrlError> {
    let trimmed = trim_and_check(input)?;
    let s = prepare(trimmed)?;
    let (scheme, rest) = scheme_start(&s).ok_or(UrlError::BadScheme)?;
    let (authority, path, query) = split_rest(rest)?;
    let path = if path.is_empty() { "/" } else { path };
    Ok(rebuild(scheme, &authority, path, query))
}

/// Checks a URL that came from inside a feed (enclosure, chapters, link).
/// Same rules as [`normalize_feed_url`] EXCEPT: no `feed:`/`itpc:`/`pcast:`
/// mapping and no scheme-less fallback — it must start with `http://` or
/// `https://` (case-insensitive scheme). Returns the cleaned URL
/// (trimmed, scheme and host lower-cased, fragment dropped; the path is NOT
/// forced to `/` and the query is kept untouched).
pub fn check_media_url(input: &str) -> Result<String, UrlError> {
    let s = trim_and_check(input)?;
    let (scheme, rest) = scheme_start(s).ok_or(UrlError::BadScheme)?;
    let (authority, path, query) = split_rest(rest)?;
    Ok(rebuild(scheme, &authority, path, query))
}

/// [`check_media_url`] for image URLs, `None` instead of an error.
pub fn check_image_url(input: &str) -> Option<String> {
    check_media_url(input).ok()
}

/// Lower-case host of an http(s) URL without port or brackets handling quirks:
/// `https://Example.com:8080/x` -> `example.com`. Used as fallback title.
pub fn host_of(url: &str) -> Option<String> {
    let s = url.trim();
    let (_, rest) = scheme_start(s)?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    host_from_authority(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_lowercases_scheme_and_host_keeps_path_case() {
        assert_eq!(
            normalize_feed_url("HTTPS://Example.COM/Feed.XML?Token=AbC#frag").as_deref(),
            Ok("https://example.com/Feed.XML?Token=AbC")
        );
    }

    #[test]
    fn normalize_trims_and_adds_root_path() {
        assert_eq!(
            normalize_feed_url("  https://example.com \n").as_deref(),
            Ok("https://example.com/")
        );
        assert_eq!(
            normalize_feed_url("https://example.com/").as_deref(),
            Ok("https://example.com/")
        );
        assert_eq!(
            normalize_feed_url("https://example.com?x=1").as_deref(),
            Ok("https://example.com/?x=1")
        );
    }

    #[test]
    fn normalize_maps_podcast_schemes() {
        for (inp, out) in [
            ("feed://example.com/rss", "https://example.com/rss"),
            ("FEED://example.com/rss", "https://example.com/rss"),
            ("itpc://example.com/rss", "https://example.com/rss"),
            ("pcast://example.com/rss", "https://example.com/rss"),
            ("feed:https://example.com/rss", "https://example.com/rss"),
            ("feed:http://example.com/rss", "http://example.com/rss"),
        ] {
            assert_eq!(normalize_feed_url(inp).as_deref(), Ok(out), "{inp}");
        }
    }

    #[test]
    fn normalize_adds_https_to_bare_hosts() {
        assert_eq!(
            normalize_feed_url("example.com/feed.xml").as_deref(),
            Ok("https://example.com/feed.xml")
        );
        assert_eq!(
            normalize_feed_url("Example.com").as_deref(),
            Ok("https://example.com/")
        );
    }

    #[test]
    fn normalize_keeps_port_and_ipv6() {
        assert_eq!(
            normalize_feed_url("http://127.0.0.1:8080/feed").as_deref(),
            Ok("http://127.0.0.1:8080/feed")
        );
        assert_eq!(
            normalize_feed_url("http://[::1]:8080/x").as_deref(),
            Ok("http://[::1]:8080/x")
        );
        assert_eq!(
            normalize_feed_url("http://NAS.local:13378/feed/x").as_deref(),
            Ok("http://nas.local:13378/feed/x")
        );
    }

    #[test]
    fn normalize_is_idempotent() {
        for s in [
            "HTTPS://Example.COM/Feed.XML?Token=AbC#frag",
            "example.com",
            "feed://x.org/a",
            "http://[::1]:80/",
        ] {
            let once = normalize_feed_url(s).unwrap();
            assert_eq!(
                normalize_feed_url(&once).as_deref(),
                Ok(once.as_str()),
                "{s}"
            );
        }
    }

    #[test]
    fn rejects_bad_schemes() {
        for bad in [
            "ftp://example.com/feed",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "ws://example.com/",
            "localhost:8080/feed",
            "mailto:a@b.c",
        ] {
            assert_eq!(normalize_feed_url(bad), Err(UrlError::BadScheme), "{bad}");
        }
    }

    #[test]
    fn rejects_credentials_missing_host_and_bad_chars() {
        assert_eq!(
            normalize_feed_url("http://user:pw@example.com/x"),
            Err(UrlError::HasCredentials)
        );
        assert_eq!(
            normalize_feed_url("http://user@example.com/x"),
            Err(UrlError::HasCredentials)
        );
        assert_eq!(normalize_feed_url("https://"), Err(UrlError::NoHost));
        assert_eq!(normalize_feed_url("http:///path"), Err(UrlError::NoHost));
        assert_eq!(
            normalize_feed_url("http://exa mple.com/"),
            Err(UrlError::InvalidChars)
        );
        assert_eq!(
            normalize_feed_url("http://example.com/a\nb"),
            Err(UrlError::InvalidChars)
        );
        assert_eq!(
            normalize_feed_url("http://example.com/\u{0}"),
            Err(UrlError::InvalidChars)
        );
        assert_eq!(normalize_feed_url(""), Err(UrlError::Empty));
        assert_eq!(normalize_feed_url("   "), Err(UrlError::Empty));
    }

    #[test]
    fn at_sign_outside_the_authority_is_not_credentials() {
        assert_eq!(
            normalize_feed_url("https://a.example/x?mail=a@b.c").as_deref(),
            Ok("https://a.example/x?mail=a@b.c")
        );
        assert_eq!(
            normalize_feed_url("https://a.example/@user/feed").as_deref(),
            Ok("https://a.example/@user/feed")
        );
    }

    #[test]
    fn rejects_overlong_urls() {
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(normalize_feed_url(&long), Err(UrlError::TooLong));
        let ok = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN - 21));
        assert!(normalize_feed_url(&ok).is_ok());
    }

    #[test]
    fn media_url_accepts_http_and_https_only() {
        assert_eq!(
            check_media_url("https://cdn.example.com/ep.mp3?x=1#t=30").as_deref(),
            Ok("https://cdn.example.com/ep.mp3?x=1")
        );
        assert_eq!(
            check_media_url("HTTP://CDN.Example.com/Ep.mp3").as_deref(),
            Ok("http://cdn.example.com/Ep.mp3")
        );
        assert_eq!(
            check_media_url(" https://a.example/x \n").as_deref(),
            Ok("https://a.example/x")
        );
        assert_eq!(
            check_media_url("https://a.example").as_deref(),
            Ok("https://a.example")
        );
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "feed://a.example/x",
            "example.com/ep.mp3",
            "//a.example/x",
            "ftp://a.example/x",
            "data:audio/mp3;base64,AAAA",
            "",
        ] {
            assert!(check_media_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            check_media_url("https://u:p@a.example/x"),
            Err(UrlError::HasCredentials)
        );
    }

    #[test]
    fn image_url_is_option() {
        assert_eq!(
            check_image_url("https://a.example/i.jpg").as_deref(),
            Some("https://a.example/i.jpg")
        );
        assert_eq!(check_image_url("data:image/png;base64,AAAA"), None);
        assert_eq!(check_image_url("javascript:alert(1)"), None);
        assert_eq!(check_image_url(""), None);
    }

    #[test]
    fn host_of_works() {
        assert_eq!(
            host_of("https://Example.com:8080/x").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            host_of("http://127.0.0.1:8080/x").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(host_of("https://a.example").as_deref(), Some("a.example"));
        assert_eq!(host_of("nonsense"), None);
        assert_eq!(host_of("ftp://a.example/"), None);
    }
}
