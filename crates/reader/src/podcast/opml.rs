//! OPML import and export of podcast subscriptions.

use std::collections::HashSet;

use config::podcast::Subscription;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::url_policy::{check_media_url, host_of, normalize_feed_url};

/// Larger files are rejected unread (4 MiB).
pub const MAX_OPML_BYTES: usize = 4 * 1024 * 1024;
/// More feeds than this in one file are ignored (first ones win).
pub const MAX_OPML_FEEDS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpmlFeed {
    pub title: String,
    /// Normalised feed URL (`url_policy::normalize_feed_url`).
    pub xml_url: String,
    pub html_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpmlError {
    TooLarge,
    /// Empty input, or the root element is not `opml`.
    NotOpml,
    Malformed(String),
}

/// OPML titles are plain attribute text (not HTML, "<show>" is part of the name):
/// drop control characters, trim, and bound the length like feed titles.
fn clean_title(title: &str) -> String {
    let cleaned: String = title.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim();
    let max = super::MAX_TITLE_CHARS;
    if cleaned.chars().count() <= max {
        return cleaned.to_string();
    }
    let mut out: String = cleaned.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Feeds listed in an OPML document, in document order.
///
/// * Feeds are `<outline>` elements with an `xmlUrl` attribute (attribute names
///   case-insensitive: `xmlurl` is common), at any nesting depth. Outlines without
///   `xmlUrl` are folders: their children are visited, they are not feeds.
/// * `title` = the `title` attribute if non-empty, else `text`, else the URL host
///   (`url_policy::host_of`), else the URL.
/// * `xml_url` goes through `normalize_feed_url`; entries that fail (non-http
///   scheme, credentials, …) are skipped, as are duplicates after normalisation
///   (first wins). `html_url` (`htmlUrl`) is kept only if `check_media_url` accepts it.
/// * Attribute values are XML-unescaped (`&amp;` in a URL becomes `&`).
/// * At most [`MAX_OPML_FEEDS`] feeds are returned.
pub fn parse_opml(xml: &[u8]) -> Result<Vec<OpmlFeed>, OpmlError> {
    if xml.len() > MAX_OPML_BYTES {
        return Err(OpmlError::TooLarge);
    }
    let text = std::str::from_utf8(xml)
        .map_err(|e| OpmlError::Malformed(format!("invalid UTF-8: {e}")))?;
    let mut reader = Reader::from_str(text);
    let mut feeds: Vec<OpmlFeed> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut root_seen = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let local = e.local_name();
                let name: &[u8] = local.as_ref();
                if !root_seen {
                    root_seen = true;
                    if name != b"opml" {
                        return Err(OpmlError::NotOpml);
                    }
                    continue;
                }
                if name != b"outline" || feeds.len() >= MAX_OPML_FEEDS {
                    continue;
                }
                let attrs = outline_attrs(&e);
                // Outlines without `xmlUrl` are folders, not feeds.
                let Some(xml_url) = attrs.xml_url else {
                    continue;
                };
                let Ok(xml_url) = normalize_feed_url(&xml_url) else {
                    continue;
                };
                if !seen.insert(xml_url.clone()) {
                    continue; // duplicate after normalisation: first wins
                }
                let title = [attrs.title, attrs.text]
                    .into_iter()
                    .flatten()
                    .map(|t| clean_title(&t))
                    .find(|t| !t.is_empty())
                    .or_else(|| host_of(&xml_url))
                    .unwrap_or_else(|| xml_url.clone());
                let html_url = attrs.html_url.and_then(|h| check_media_url(&h).ok());
                feeds.push(OpmlFeed {
                    title,
                    xml_url,
                    html_url,
                });
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(OpmlError::Malformed(e.to_string())),
            _ => {}
        }
    }
    if !root_seen {
        return Err(OpmlError::NotOpml);
    }
    Ok(feeds)
}

/// Relevant attributes of an `<outline>` element, XML-unescaped. An attribute
/// that fails to unescape counts as absent.
struct OutlineAttrs {
    xml_url: Option<String>,
    title: Option<String>,
    text: Option<String>,
    html_url: Option<String>,
}

fn outline_attrs(e: &BytesStart<'_>) -> OutlineAttrs {
    let mut attrs = OutlineAttrs {
        xml_url: None,
        title: None,
        text: None,
        html_url: None,
    };
    for attr in e.attributes() {
        let Ok(attr) = attr else { continue };
        // Attribute names are matched case-insensitively on their local part.
        let local = attr.key.local_name();
        let key: &[u8] = local.as_ref();
        let Ok(value) = attr.unescape_value() else {
            continue;
        };
        if key.eq_ignore_ascii_case(b"xmlurl") {
            attrs.xml_url = Some(value.into_owned());
        } else if key.eq_ignore_ascii_case(b"title") {
            attrs.title = Some(value.into_owned());
        } else if key.eq_ignore_ascii_case(b"text") {
            attrs.text = Some(value.into_owned());
        } else if key.eq_ignore_ascii_case(b"htmlurl") {
            attrs.html_url = Some(value.into_owned());
        }
    }
    attrs
}

/// OPML 2.0 document for `feeds`: XML declaration, `<opml version="2.0">`,
/// `<head><title>{title}</title></head>`, `<body>` with one
/// `<outline type="rss" text=".." title=".." xmlUrl=".." htmlUrl=".."/>` per feed
/// (`htmlUrl` omitted when `None`). All attribute values and the title are
/// XML-escaped (`& < > " '`). Output is deterministic (no timestamps), indented
/// with two spaces per level, ends with a newline.
pub fn write_opml(title: &str, feeds: &[OpmlFeed]) -> String {
    let mut out = String::with_capacity(128 + feeds.len() * 160);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n");
    out.push_str("  <head>\n    <title>");
    push_escaped(&mut out, title);
    out.push_str("</title>\n  </head>\n  <body>\n");
    for feed in feeds {
        out.push_str("    <outline type=\"rss\" text=\"");
        push_escaped(&mut out, &feed.title);
        out.push_str("\" title=\"");
        push_escaped(&mut out, &feed.title);
        out.push_str("\" xmlUrl=\"");
        push_escaped(&mut out, &feed.xml_url);
        out.push('"');
        if let Some(html) = &feed.html_url {
            out.push_str(" htmlUrl=\"");
            push_escaped(&mut out, html);
            out.push('"');
        }
        out.push_str("/>\n");
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

/// Appends `s` with the five predefined XML entities escaped (`& < > " '`).
/// Any other character (including non-ASCII) is written as-is.
fn push_escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
}

/// Export helper: the feed as OPML sees it.
pub fn opml_feed_of(sub: &Subscription) -> OpmlFeed {
    OpmlFeed {
        title: sub.title.clone(),
        xml_url: sub.feed_url.clone(),
        html_url: sub.link.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NESTED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head><title>My podcasts</title></head>
  <body>
    <outline text="Tech" title="Tech">
      <outline type="rss" text="Rust Show" title="The Rust Show" xmlUrl="https://example.com/rust.xml" htmlUrl="https://example.com/"/>
      <outline text="Deep">
        <outline type="rss" text="Only Text" xmlurl="HTTP://Other.example/feed?a=1&amp;b=2"/>
      </outline>
    </outline>
    <outline type="rss" text="" xmlUrl="https://nas.local:13378/feed/x"/>
    <outline type="rss" text="No URL"/>
    <outline type="rss" text="Local file" xmlUrl="file:///etc/passwd"/>
    <outline type="rss" text="Dup" xmlUrl="https://EXAMPLE.com/rust.xml#again"/>
    <outline type="rss" text="Creds" xmlUrl="http://u:p@example.com/x"/>
  </body>
</opml>"#;

    #[test]
    fn parses_nested_outlines_and_skips_bad_entries() {
        let feeds = parse_opml(NESTED.as_bytes()).unwrap();
        let got: Vec<(&str, &str)> = feeds
            .iter()
            .map(|f| (f.title.as_str(), f.xml_url.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("The Rust Show", "https://example.com/rust.xml"),
                ("Only Text", "http://other.example/feed?a=1&b=2"),
                ("nas.local", "https://nas.local:13378/feed/x"),
            ]
        );
        assert_eq!(feeds[0].html_url.as_deref(), Some("https://example.com/"));
        assert_eq!(feeds[1].html_url, None);
    }

    #[test]
    fn title_precedence_title_then_text_then_host() {
        let xml = r#"<opml><body>
          <outline text="T" title="Title" xmlUrl="https://a.example/1"/>
          <outline text="Text" title="" xmlUrl="https://a.example/2"/>
          <outline xmlUrl="https://a.example/3"/>
        </body></opml>"#;
        let titles: Vec<String> = parse_opml(xml.as_bytes())
            .unwrap()
            .into_iter()
            .map(|f| f.title)
            .collect();
        assert_eq!(titles, ["Title", "Text", "a.example"]);
    }

    #[test]
    fn rejects_non_opml() {
        assert_eq!(parse_opml(b""), Err(OpmlError::NotOpml));
        assert_eq!(parse_opml(b"  "), Err(OpmlError::NotOpml));
        assert_eq!(
            parse_opml(b"<rss><channel/></rss>"),
            Err(OpmlError::NotOpml)
        );
        assert_eq!(parse_opml(b"<html><body/></html>"), Err(OpmlError::NotOpml));
    }

    #[test]
    fn empty_opml_is_ok() {
        assert_eq!(
            parse_opml(b"<opml version=\"2.0\"><body/></opml>"),
            Ok(vec![])
        );
    }

    #[test]
    fn too_large_is_rejected() {
        let big = vec![b' '; MAX_OPML_BYTES + 1];
        assert_eq!(parse_opml(&big), Err(OpmlError::TooLarge));
    }

    #[test]
    fn caps_the_number_of_feeds() {
        let mut xml = String::from("<opml><body>");
        for i in 0..(MAX_OPML_FEEDS + 50) {
            xml += &format!(r#"<outline xmlUrl="https://a.example/{i}"/>"#);
        }
        xml += "</body></opml>";
        let feeds = parse_opml(xml.as_bytes()).unwrap();
        assert_eq!(feeds.len(), MAX_OPML_FEEDS);
        assert_eq!(feeds[0].xml_url, "https://a.example/0");
    }

    #[test]
    fn broken_xml_is_an_error_or_partial_but_never_a_panic() {
        let r = parse_opml(b"<opml><body><outline xmlUrl=\"https://a.example/1\"/><outline");
        assert!(matches!(r, Ok(_) | Err(OpmlError::Malformed(_))));
    }

    #[test]
    fn write_produces_escaped_deterministic_xml() {
        let feeds = vec![
            OpmlFeed {
                title: "A & B <\"quoted\"> 'x'".into(),
                xml_url: "https://example.com/feed?a=1&b=2".into(),
                html_url: Some("https://example.com/".into()),
            },
            OpmlFeed {
                title: "Second".into(),
                xml_url: "https://example.com/2".into(),
                html_url: None,
            },
        ];
        let out = write_opml("Kopuz <export>", &feeds);
        assert!(
            out.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">")
        );
        assert!(out.contains("<title>Kopuz &lt;export&gt;</title>"));
        assert!(out.contains("xmlUrl=\"https://example.com/feed?a=1&amp;b=2\""));
        assert!(out.contains("text=\"A &amp; B &lt;&quot;quoted&quot;&gt; &apos;x&apos;\""));
        assert!(out.contains("type=\"rss\""));
        assert_eq!(out.matches("htmlUrl=").count(), 1);
        assert!(out.ends_with("</opml>\n"));
        assert_eq!(out, write_opml("Kopuz <export>", &feeds));
    }

    #[test]
    fn write_then_parse_round_trips() {
        let feeds = vec![
            OpmlFeed {
                title: "A & B <\"q\"> 'x' \u{e4}\u{4e2d}".into(),
                xml_url: "https://example.com/feed?a=1&b=2".into(),
                html_url: Some("https://example.com/?x=1&y=2".into()),
            },
            OpmlFeed {
                title: "Second".into(),
                xml_url: "http://nas.local:8080/f".into(),
                html_url: None,
            },
        ];
        let xml = write_opml("Export", &feeds);
        assert_eq!(parse_opml(xml.as_bytes()), Ok(feeds));
    }

    #[test]
    fn write_empty_list_is_valid_opml() {
        let xml = write_opml("Empty", &[]);
        assert_eq!(parse_opml(xml.as_bytes()), Ok(vec![]));
    }

    #[test]
    fn opml_feed_of_maps_subscription() {
        let sub = Subscription {
            id: "i".into(),
            feed_url: "https://example.com/f".into(),
            title: "T".into(),
            link: Some("https://example.com/".into()),
            ..Default::default()
        };
        let f = opml_feed_of(&sub);
        assert_eq!(
            (f.title.as_str(), f.xml_url.as_str()),
            ("T", "https://example.com/f")
        );
        assert_eq!(f.html_url.as_deref(), Some("https://example.com/"));
    }

    #[test]
    fn opml_titles_are_bounded() {
        let long = "A".repeat(100_000);
        let xml = format!(
            r#"<opml version="2.0"><body><outline type="rss" title="Evil {long}" xmlUrl="https://example.com/feed.xml"/></body></opml>"#
        );
        let feeds = parse_opml(xml.as_bytes()).unwrap();
        assert_eq!(feeds.len(), 1);
        let title = &feeds[0].title;
        assert!(title.chars().count() <= super::super::MAX_TITLE_CHARS);
        assert!(title.starts_with("Evil"));
    }
}
