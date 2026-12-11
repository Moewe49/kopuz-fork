//! RSS 2.0 (with iTunes and Podcasting-2.0 tags) and Atom 1.0 feed parsing.
//!
//! Built on `quick-xml` (event reader; no DTD processing, external entities are
//! never fetched). The parser is a tolerant single pass: unknown elements are
//! ignored, a bad item is skipped instead of failing the feed.
//!
//! ## Output contract
//! * `episodes` is sorted newest first (`published` descending, `None` last, ties
//!   keep document order) and cut to `limits.max_episodes` AFTER sorting.
//! * An item/entry becomes an [`Episode`] only if it has an audio enclosure whose
//!   URL passes `url_policy::check_media_url`. Accepted enclosure types: empty,
//!   `audio/*`, `application/octet-stream`. Everything else (no enclosure, `image/*`,
//!   `video/*`, `text/*`, `file:` URL …) counts into `skipped_items`.
//! * `guid` = `<guid>` text (RSS) / `<id>` (Atom), trimmed; if empty: the enclosure
//!   URL; `id = ids::episode_id(&guid)`. A second item with an already seen `id` is
//!   skipped (counted).
//! * Text fields go through `text::plain_text` (`MAX_TITLE_CHARS` for title/author/
//!   language, `MAX_DESCRIPTION_CHARS` for descriptions). RSS description order:
//!   `<description>`, else `<itunes:summary>`, else `<content:encoded>`. Atom:
//!   `<summary>`, else `<content>`.
//! * Dates via `date::parse_feed_date` (RSS `pubDate`; Atom `published`, else
//!   `updated`); an unparseable date gives `published: None`, the item stays.
//!   `itunes:duration` via `date::parse_itunes_duration`.
//! * Image: `itunes:image@href`, else `<image><url>` (RSS channel) / `<logo>`,
//!   `<icon>` (Atom), through `check_image_url`; invalid -> `None`.
//!   Elements nested in `<image>` (its `<title>`, `<link>`) never leak into the
//!   channel fields.
//! * Atom `description` = `<subtitle>`.
//! * RSS: channel `author` = `itunes:author`, else `<author>`/`managingEditor` text;
//!   `link` = channel `<link>` text; `language` = `<language>`. Atom: `author` =
//!   `<author><name>`, `link` = `rel="alternate"` (or no rel) href, `language` =
//!   `xml:lang` of `<feed>`.
//! * Episode extras: `itunes:episode`/`itunes:season` (unsigned integers),
//!   `itunes:explicit` (`yes`/`true`/`explicit` = true, else false),
//!   `<podcast:chapters url=…>` -> `chapters_url` (checked), enclosure `length`
//!   (`None` if empty or not a number). Atom enclosure = `<link rel="enclosure"
//!   href type length>`.
//! * The root must be `rss`, `feed` (Atom) or `rdf:RDF`; anything else (an HTML
//!   page, plain text) is `NotAFeed`. A feed without items is fine.
//! * Input handling: strip a UTF-8 BOM; invalid UTF-8 is converted lossily (never an
//!   error); input longer than `limits.max_bytes` is `TooLarge` before any
//!   parsing; empty / whitespace-only is `Empty`; nesting deeper than
//!   `limits.max_depth` is `Malformed`; a document that ends inside the item list
//!   (truncated download) returns what was parsed so far with `truncated: true`
//!   if the channel title and at least one episode were already read, else
//!   `Malformed`. Entities declared in a DOCTYPE are NOT expanded.

use config::podcast::Episode;

#[derive(Debug, Clone, PartialEq)]
pub struct FeedLimits {
    /// Larger input is rejected unread.
    pub max_bytes: usize,
    /// Episodes kept (newest).
    pub max_episodes: usize,
    /// Element nesting depth that is still parsed.
    pub max_depth: usize,
}

impl Default for FeedLimits {
    fn default() -> Self {
        Self {
            max_bytes: 5 * 1024 * 1024,
            max_episodes: 1000,
            max_depth: 64,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedFeed {
    pub title: String,
    pub author: String,
    pub description: String,
    pub image_url: Option<String>,
    pub link: Option<String>,
    pub language: String,
    pub episodes: Vec<Episode>,
    /// Items dropped (no audio, bad URL, duplicate id).
    pub skipped_items: usize,
    /// The document ended early; `episodes` holds what was readable.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    TooLarge,
    Empty,
    NotAFeed,
    Malformed(String),
}

/// Parses `xml` as RSS or Atom. See the module docs for the full contract.
pub fn parse_feed(xml: &[u8], limits: &FeedLimits) -> Result<ParsedFeed, FeedError> {
    let _ = (xml, limits);
    todo!("SP-R5: quick-xml event loop per the module docs; tests below are the spec")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::podcast::{MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS, episode_id};

    const RSS: &[u8] = include_bytes!("fixtures/rss_itunes.xml");
    const ATOM: &[u8] = include_bytes!("fixtures/atom.xml");

    fn parse(xml: &[u8]) -> Result<ParsedFeed, FeedError> {
        parse_feed(xml, &FeedLimits::default())
    }

    fn rss(inner: &str) -> Vec<u8> {
        format!(r#"<?xml version="1.0"?><rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel><title>T</title>{inner}</channel></rss>"#).into_bytes()
    }

    fn item(inner: &str) -> String {
        format!("<item>{inner}</item>")
    }

    // ---- RSS fixture ---------------------------------------------------------

    #[test]
    fn rss_channel_fields() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.title, "The Rust & Radio Show");
        assert_eq!(f.author, "Jane Doe");
        assert_eq!(f.description, "A show about Rust & radio.");
        assert_eq!(f.language, "en-us");
        assert_eq!(f.link.as_deref(), Some("https://example.com/show"));
        assert_eq!(
            f.image_url.as_deref(),
            Some("https://cdn.example.com/show.jpg")
        );
        assert!(!f.truncated);
    }

    #[test]
    fn rss_items_sorted_newest_first_with_all_fields() {
        let f = parse(RSS).unwrap();
        let titles: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Episode 12: Rust & Radio",
                "Episode 11 \u{2014} Caf\u{e9}",
                "Episode 10 (bad date)"
            ]
        );
        let e = &f.episodes[0];
        assert_eq!(e.guid, "ep-12-guid");
        assert_eq!(e.id, episode_id("ep-12-guid"));
        assert_eq!(e.published, Some(1_584_259_200));
        assert_eq!(e.duration_secs, Some(3723));
        assert_eq!(e.enclosure_url, "https://cdn.example.com/ep12.mp3");
        assert_eq!(e.enclosure_type, "audio/mpeg");
        assert_eq!(e.enclosure_len, Some(12_345_678));
        assert_eq!(e.episode_number, Some(12));
        assert_eq!(e.season, Some(2));
        assert!(e.explicit);
        assert_eq!(
            e.image_url.as_deref(),
            Some("https://cdn.example.com/ep12.jpg")
        );
        assert_eq!(
            e.chapters_url.as_deref(),
            Some("https://cdn.example.com/ep12-chapters.json")
        );
        assert!(e.chapters.is_empty());
    }

    #[test]
    fn rss_description_is_plain_text_and_prefers_description_tag() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes[0].description, "Hello & welcome\n\nSecond line");
        assert!(!f.episodes[0].description.contains("alert"));
        assert!(!f.episodes[0].description.contains('<'));
        assert_eq!(f.episodes[1].description, "Only a summary here.");
    }

    #[test]
    fn rss_missing_guid_falls_back_to_enclosure_url() {
        let f = parse(RSS).unwrap();
        let e = &f.episodes[1];
        assert_eq!(e.guid, "https://cdn.example.com/ep11.mp3");
        assert_eq!(e.id, episode_id("https://cdn.example.com/ep11.mp3"));
        assert_eq!(e.published, Some(1_583_654_400));
        assert_eq!(e.duration_secs, Some(1830));
        assert!(!e.explicit);
        assert_eq!(e.episode_number, None);
    }

    #[test]
    fn rss_bad_date_and_empty_length_keep_the_item() {
        let f = parse(RSS).unwrap();
        let e = &f.episodes[2];
        assert_eq!(e.published, None);
        assert_eq!(e.enclosure_len, None);
        assert_eq!(e.enclosure_type, "audio/x-m4a");
        assert_eq!(e.duration_secs, None);
    }

    #[test]
    fn rss_skips_non_audio_bad_scheme_and_duplicates() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes.len(), 3);
        assert_eq!(f.skipped_items, 4); // blog post, image enclosure, file: URL, duplicate guid
        assert!(
            f.episodes
                .iter()
                .all(|e| e.enclosure_url.starts_with("https://"))
        );
        assert!(!f.episodes.iter().any(|e| e.title.contains("duplicate")));
    }

    #[test]
    fn rss_item_image_must_be_http() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes[1].image_url, None); // data: URI rejected
    }

    #[test]
    fn rss_image_title_does_not_become_show_title() {
        let f = parse(RSS).unwrap();
        assert!(!f.title.contains("Image title"));
    }

    // ---- Atom ----------------------------------------------------------------

    #[test]
    fn atom_feed_fields() {
        let f = parse(ATOM).unwrap();
        assert_eq!(f.title, "Atom Cast");
        assert_eq!(f.author, "Alex");
        assert_eq!(f.link.as_deref(), Some("https://a.example.com/"));
        assert_eq!(
            f.image_url.as_deref(),
            Some("https://a.example.com/logo.png")
        );
        assert_eq!(f.language, "en");
    }

    #[test]
    fn atom_entries() {
        let f = parse(ATOM).unwrap();
        assert_eq!(f.episodes.len(), 2);
        assert_eq!(f.skipped_items, 1);
        let a = &f.episodes[0];
        assert_eq!(a.title, "Entry One");
        assert_eq!(a.guid, "tag:example.com,2021:1");
        assert_eq!(a.published, Some(1_625_142_600)); // published beats updated
        assert_eq!(a.enclosure_url, "https://a.example.com/1.mp3");
        assert_eq!(a.enclosure_type, "audio/mpeg");
        assert_eq!(a.enclosure_len, Some(999));
        assert_eq!(a.description, "Hi & bye");
        let b = &f.episodes[1];
        assert_eq!(b.published, Some(1_625_056_200)); // falls back to updated
        assert_eq!(b.enclosure_len, None);
        assert_eq!(b.description, "Plain content");
    }

    // ---- small inline cases --------------------------------------------------

    #[test]
    fn explicit_values() {
        for (v, want) in [
            ("yes", true),
            ("true", true),
            ("explicit", true),
            ("no", false),
            ("false", false),
            ("clean", false),
            ("", false),
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="https://a.example/x.mp3" type="audio/mpeg"/><itunes:explicit>{v}</itunes:explicit>"#
            )));
            assert_eq!(parse(&xml).unwrap().episodes[0].explicit, want, "{v:?}");
        }
    }

    #[test]
    fn accepted_and_rejected_enclosure_types() {
        for (ty, ok) in [
            ("audio/mpeg", true),
            ("audio/x-m4a", true),
            ("", true),
            ("application/octet-stream", true),
            ("video/mp4", false),
            ("image/png", false),
            ("text/html", false),
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="https://a.example/x" type="{ty}"/>"#
            )));
            assert_eq!(
                parse(&xml).unwrap().episodes.len(),
                usize::from(ok),
                "{ty:?}"
            );
        }
    }

    #[test]
    fn javascript_and_data_enclosures_are_dropped() {
        for url in [
            "javascript:alert(1)",
            "data:audio/mpeg;base64,AAAA",
            "ftp://a.example/x.mp3",
            "//a.example/x.mp3",
            "x.mp3",
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="{url}" type="audio/mpeg"/>"#
            )));
            let f = parse(&xml).unwrap();
            assert!(f.episodes.is_empty(), "{url}");
            assert_eq!(f.skipped_items, 1, "{url}");
        }
    }

    #[test]
    fn cdata_title_and_entities_in_attributes() {
        let xml = rss(&item(
            r#"<title><![CDATA[A & B <3]]></title><guid>g</guid><enclosure url="https://a.example/x.mp3?a=1&amp;b=2" type="audio/mpeg"/>"#,
        ));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title, "A & B <3");
        assert_eq!(e.enclosure_url, "https://a.example/x.mp3?a=1&b=2");
    }

    #[test]
    fn missing_title_gives_empty_title_not_a_failure() {
        let xml = rss(&item(
            r#"<guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#,
        ));
        assert_eq!(parse(&xml).unwrap().episodes[0].title, "");
    }

    #[test]
    fn titles_and_descriptions_are_capped() {
        let long = "x".repeat(10_000);
        let xml = rss(&item(&format!(
            r#"<title>{long}</title><description>{long}</description><guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#
        )));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(e.description.chars().count(), MAX_DESCRIPTION_CHARS);
    }

    #[test]
    fn feed_without_items_is_ok() {
        let f = parse(&rss("")).unwrap();
        assert_eq!(f.title, "T");
        assert!(f.episodes.is_empty());
    }

    #[test]
    fn undated_items_sort_last_and_keep_document_order() {
        let mut inner = String::new();
        for (i, d) in [
            ("a", ""),
            ("b", "<pubDate>Mon, 02 Jan 2006 15:04:05 +0000</pubDate>"),
            ("c", ""),
            ("d", "<pubDate>Tue, 03 Jan 2006 15:04:05 +0000</pubDate>"),
        ] {
            inner += &item(&format!(
                r#"<title>{i}</title><guid>{i}</guid>{d}<enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let f = parse(&rss(&inner)).unwrap();
        let order: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(order, ["d", "b", "a", "c"]);
    }

    #[test]
    fn max_episodes_keeps_the_newest_even_if_feed_is_oldest_first() {
        let mut inner = String::new();
        for i in 1..=10u32 {
            inner += &item(&format!(
                r#"<title>e{i}</title><guid>g{i}</guid><pubDate>Mon, {i:02} Jan 2006 00:00:00 +0000</pubDate><enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let limits = FeedLimits {
            max_episodes: 3,
            ..FeedLimits::default()
        };
        let f = parse_feed(&rss(&inner), &limits).unwrap();
        let order: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(order, ["e10", "e9", "e8"]);
    }

    // ---- hostile / broken input ----------------------------------------------

    #[test]
    fn empty_and_whitespace_input() {
        assert_eq!(parse(b""), Err(FeedError::Empty));
        assert_eq!(parse(b"  \n\t "), Err(FeedError::Empty));
    }

    #[test]
    fn html_page_is_not_a_feed() {
        assert_eq!(parse(b"<!DOCTYPE html><html><head><title>Not found</title></head><body>404</body></html>"), Err(FeedError::NotAFeed));
        assert_eq!(parse(b"just some text"), Err(FeedError::NotAFeed));
        assert_eq!(parse(br#"{"json": true}"#), Err(FeedError::NotAFeed));
    }

    #[test]
    fn too_large_is_rejected_before_parsing() {
        let limits = FeedLimits {
            max_bytes: 100,
            ..FeedLimits::default()
        };
        assert_eq!(parse_feed(RSS, &limits), Err(FeedError::TooLarge));
        let exact = FeedLimits {
            max_bytes: RSS.len(),
            ..FeedLimits::default()
        };
        assert!(parse_feed(RSS, &exact).is_ok());
    }

    #[test]
    fn truncated_feed_returns_partial_result() {
        let cut = RSS.len() - 400; // inside the last items
        let f = parse(&RSS[..cut]).unwrap();
        assert!(f.truncated);
        assert_eq!(f.title, "The Rust & Radio Show");
        assert!(!f.episodes.is_empty());
    }

    #[test]
    fn truncated_before_any_item_is_malformed() {
        let xml =
            b"<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>T</title><item><title>x";
        assert!(matches!(parse(xml), Err(FeedError::Malformed(_))));
    }

    #[test]
    fn mismatched_tags_do_not_panic() {
        let r = parse(b"<rss><channel><title>T</channel></rss>");
        assert!(matches!(r, Ok(_) | Err(FeedError::Malformed(_))));
    }

    #[test]
    fn utf8_bom_is_ignored() {
        let mut xml = vec![0xEF, 0xBB, 0xBF];
        xml.extend_from_slice(&rss(""));
        assert_eq!(parse(&xml).unwrap().title, "T");
    }

    #[test]
    fn invalid_utf8_is_lossy_not_an_error() {
        let mut bytes = b"<?xml version=\"1.0\"?><rss><channel><title>Caf".to_vec();
        bytes.push(0xE9); // latin-1 e-acute, invalid UTF-8
        bytes.extend_from_slice(b"</title></channel></rss>");
        let f = parse(&bytes).unwrap();
        assert!(f.title.starts_with("Caf"));
    }

    #[test]
    fn doctype_entities_are_not_expanded() {
        let xml = br#"<?xml version="1.0"?>
<!DOCTYPE rss [
  <!ENTITY lol "LOLLOLLOLLOL">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
  <!ENTITY xxe SYSTEM "file:///etc/passwd">
]>
<rss version="2.0"><channel><title>Safe &lol2; &xxe;</title></channel></rss>"#;
        match parse(xml) {
            Ok(f) => {
                assert!(
                    !f.title.contains("LOLLOL"),
                    "entity was expanded: {}",
                    f.title
                );
                assert!(!f.title.contains("root:"), "external entity was read");
            }
            Err(_) => {}
        }
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let mut xml = String::from("<rss><channel><title>T</title>");
        xml.push_str(&"<a>".repeat(20_000));
        xml.push_str(&"</a>".repeat(20_000));
        xml.push_str("</channel></rss>");
        let r = parse(xml.as_bytes());
        assert!(matches!(r, Err(FeedError::Malformed(_))), "{r:?}");
        let ok_limits = FeedLimits {
            max_depth: 30_000,
            ..FeedLimits::default()
        };
        let _ = parse_feed(xml.as_bytes(), &ok_limits); // must not overflow the stack
    }

    #[test]
    fn thousands_of_items_stay_within_the_cap() {
        let mut inner = String::new();
        for i in 0..5_000u32 {
            inner += &item(&format!(
                r#"<guid>g{i}</guid><enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let f = parse(&rss(&inner)).unwrap();
        assert_eq!(f.episodes.len(), 1000);
    }

    #[test]
    fn markup_in_titles_is_stripped_not_kept() {
        let xml = rss(&item(
            r#"<title>&lt;script&gt;alert(1)&lt;/script&gt;&lt;b&gt;Hi&lt;/b&gt;</title><guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#,
        ));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title, "Hi"); // same pipeline as descriptions: plain_text
    }
}
