//! Podcasting-2.0 chapters JSON (`<podcast:chapters url=… type="application/json+chapters"/>`).
//! The JSON is fetched by `server::podcast` (size-capped); this only turns it
//! into [`Chapter`]s.

use config::podcast::Chapter;

/// At most this many chapters are kept.
pub const MAX_CHAPTERS: usize = 500;

/// Parses
/// `{"version":"1.2.0","chapters":[{"startTime":0,"title":"Intro","img":"https://…","url":"https://…","toc":false}]}`.
///
/// * `startTime` is seconds as an integer or a fractional number (`83.5` -> 83500 ms);
///   chapters with a missing, negative, non-finite or non-numeric `startTime` are skipped.
/// * `title` through `text::plain_text` (max `MAX_TITLE_CHARS`), missing -> empty.
/// * `img` / `url` kept only if `check_image_url` / `check_media_url` accept them.
/// * `"toc": false` chapters (not meant for the chapter list) are skipped.
/// * Sorted by `start_ms`; equal starts keep document order; at most [`MAX_CHAPTERS`].
/// * Invalid JSON, a non-object root, or a missing/non-array `chapters` -> empty `Vec`.
pub fn parse_chapters_json(json: &[u8]) -> Vec<Chapter> {
    let root: serde_json::Value = match serde_json::from_slice(json) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let chapters = match root.get("chapters").and_then(serde_json::Value::as_array) {
        Some(a) => a,
        None => return Vec::new(),
    };

    let mut result = Vec::new();
    for entry in chapters {
        let obj = match entry.as_object() {
            Some(o) => o,
            None => continue,
        };

        // `"toc": false` chapters are not meant for the chapter list.
        if obj.get("toc").and_then(serde_json::Value::as_bool) == Some(false) {
            continue;
        }

        let secs = match obj.get("startTime").and_then(serde_json::Value::as_f64) {
            Some(s) if s.is_finite() && s >= 0.0 => s,
            _ => continue,
        };
        let start_ms = (secs * 1000.0).round() as u64;

        let title = obj
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(|t| crate::podcast::text::plain_text(t, crate::podcast::MAX_TITLE_CHARS))
            .unwrap_or_default();

        let image_url = obj
            .get("img")
            .and_then(serde_json::Value::as_str)
            .and_then(crate::podcast::url_policy::check_image_url);

        let url = obj
            .get("url")
            .and_then(serde_json::Value::as_str)
            .and_then(|s| crate::podcast::url_policy::check_media_url(s).ok());

        result.push(Chapter {
            start_ms,
            title,
            url,
            image_url,
        });
    }

    result.sort_by_key(|c| c.start_ms);
    result.truncate(MAX_CHAPTERS);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typical_file() {
        let json = br#"{"version":"1.2.0","chapters":[
            {"startTime":0,"title":"Intro"},
            {"startTime":83.5,"title":"Main &amp; story","img":"https://a.example/c.jpg","url":"https://a.example/notes"},
            {"startTime":3600,"title":"Outro"}
        ]}"#;
        let c = parse_chapters_json(json);
        assert_eq!(c.len(), 3);
        assert_eq!(
            c[0],
            Chapter {
                start_ms: 0,
                title: "Intro".into(),
                url: None,
                image_url: None
            }
        );
        assert_eq!(c[1].start_ms, 83_500);
        assert_eq!(c[1].title, "Main & story");
        assert_eq!(c[1].image_url.as_deref(), Some("https://a.example/c.jpg"));
        assert_eq!(c[1].url.as_deref(), Some("https://a.example/notes"));
        assert_eq!(c[2].start_ms, 3_600_000);
    }

    #[test]
    fn sorts_and_keeps_document_order_for_equal_starts() {
        let json = br#"{"chapters":[
            {"startTime":30,"title":"b"},{"startTime":0,"title":"a"},{"startTime":30,"title":"c"}]}"#;
        let titles: Vec<String> = parse_chapters_json(json)
            .into_iter()
            .map(|c| c.title)
            .collect();
        assert_eq!(titles, ["a", "b", "c"]);
    }

    #[test]
    fn skips_bad_entries() {
        let json = br#"{"chapters":[
            {"title":"no start"},
            {"startTime":-5,"title":"negative"},
            {"startTime":"12","title":"string start"},
            {"startTime":null,"title":"null"},
            {"startTime":10,"title":"hidden","toc":false},
            {"startTime":20,"title":"ok","toc":true},
            "not an object"
        ]}"#;
        let c = parse_chapters_json(json);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].title, "ok");
    }

    #[test]
    fn rejects_unsafe_urls_but_keeps_the_chapter() {
        let json = br#"{"chapters":[{"startTime":1,"title":"x","img":"javascript:alert(1)","url":"file:///etc/passwd"}]}"#;
        let c = parse_chapters_json(json);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].image_url, None);
        assert_eq!(c[0].url, None);
    }

    #[test]
    fn titles_are_plain_text() {
        let json =
            br#"{"chapters":[{"startTime":1,"title":"<b>Bold</b><script>x()</script> end"}]}"#;
        assert_eq!(parse_chapters_json(json)[0].title, "Bold end");
    }

    #[test]
    fn invalid_input_gives_empty() {
        for bad in [
            &b""[..],
            b"not json",
            b"[]",
            b"{}",
            br#"{"chapters":"x"}"#,
            br#"{"chapters":{}}"#,
            b"null",
        ] {
            assert!(
                parse_chapters_json(bad).is_empty(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn caps_the_chapter_count() {
        let mut json = String::from(r#"{"chapters":["#);
        for i in 0..(MAX_CHAPTERS + 100) {
            if i > 0 {
                json.push(',');
            }
            json += &format!(r#"{{"startTime":{i},"title":"c{i}"}}"#);
        }
        json += "]}";
        let c = parse_chapters_json(json.as_bytes());
        assert_eq!(c.len(), MAX_CHAPTERS);
        assert_eq!(c[0].title, "c0");
    }
}
