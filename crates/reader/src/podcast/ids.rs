//! Stable ids. FNV-1a 64 is enough here: ids only need to be stable, short and
//! path-safe, not collision-proof against an attacker (a feed can only collide
//! with itself).

/// 64-bit FNV-1a of `bytes` (offset basis 0xcbf29ce484222325, prime 0x100000001b3).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let _ = bytes;
    todo!("SP-R1")
}

/// 16 lower-case hex digits of `fnv1a64(url)`. `url` must already be normalised
/// (`url_policy::normalize_feed_url`).
pub fn feed_id(normalized_feed_url: &str) -> String {
    let _ = normalized_feed_url;
    todo!("SP-R1")
}

/// 16 lower-case hex digits of `fnv1a64(guid.trim())`.
pub fn episode_id(guid: &str) -> String {
    let _ = guid;
    todo!("SP-R1")
}

/// Id of an audiobook from its grouping key (see `audiobook::group_books`).
pub fn book_id(key: &str) -> String {
    let _ = key;
    todo!("SP-R1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::spoken::is_valid_spoken_id;

    #[test]
    fn fnv_reference_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn feed_id_is_16_hex_and_stable() {
        let id = feed_id("https://example.com/feed.xml");
        assert_eq!(id, "2e86815cbc504197");
        assert!(is_valid_spoken_id(&id));
        assert_eq!(id, feed_id("https://example.com/feed.xml"));
        assert_ne!(id, feed_id("https://example.com/other.xml"));
    }

    #[test]
    fn episode_id_trims_and_differs() {
        assert_eq!(episode_id("  abc \n"), episode_id("abc"));
        assert_ne!(episode_id("abc"), episode_id("abd"));
        let id = episode_id("tag:example.com,2021:1");
        assert_eq!(id.len(), 16);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn book_id_is_valid_and_stable() {
        let a = book_id("dune|frank herbert");
        assert!(is_valid_spoken_id(&a));
        assert_eq!(a, book_id("dune|frank herbert"));
        assert_ne!(a, book_id("dune|someone else"));
    }
}
