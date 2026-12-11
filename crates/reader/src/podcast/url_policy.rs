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
    let _ = input;
    todo!("SP-R4")
}

/// Checks a URL that came from inside a feed (enclosure, chapters, link).
/// Same rules as [`normalize_feed_url`] EXCEPT: no `feed:`/`itpc:`/`pcast:`
/// mapping and no scheme-less fallback — it must start with `http://` or
/// `https://` (case-insensitive scheme). Returns the cleaned URL
/// (trimmed, scheme and host lower-cased, fragment dropped; the path is NOT
/// forced to `/` and the query is kept untouched).
pub fn check_media_url(input: &str) -> Result<String, UrlError> {
    let _ = input;
    todo!("SP-R4")
}

/// [`check_media_url`] for image URLs, `None` instead of an error.
pub fn check_image_url(input: &str) -> Option<String> {
    let _ = input;
    todo!("SP-R4")
}

/// Lower-case host of an http(s) URL without port or brackets handling quirks:
/// `https://Example.com:8080/x` -> `example.com`. Used as fallback title.
pub fn host_of(url: &str) -> Option<String> {
    let _ = url;
    todo!("SP-R4")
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
