//! Turns feed text (often HTML) into PLAIN TEXT. The UI renders the result as
//! text only (never as markup), so even a missed tag cannot inject anything;
//! this keeps descriptions readable and bounded.

/// Plain text of `input`, at most `max_chars` characters.
///
/// * A tag starts at `<` followed by an ASCII letter, `/`, `!` or `?` and ends at
///   the next `>` outside quotes; anything else (`1 < 2`) is ordinary text.
///   Tags are removed; comments (`<!-- … -->`) too. The CONTENT of `<script>` and
///   `<style>` elements is removed as well.
/// * `<br>`, `<br/>` and the closing tags `</div> </li> </h1>…</h6> </tr>` become
///   one newline; `</p>` becomes two (a blank line between paragraphs).
/// * Entities are decoded: `&amp; &lt; &gt; &quot; &apos; &nbsp;` (to a space),
///   `&#39;`, `&#x27;`, any valid numeric reference. Unknown entities (`&foo;`),
///   a bare `&` (`AT&T`) and invalid numeric references stay as written. Decoded
///   text is NOT parsed again: `&lt;script&gt;` becomes the literal text `<script>`.
/// * Control characters except `\n` and `\t` are dropped; runs of spaces/tabs
///   collapse to one space; every line is trimmed; more than one blank line in a
///   row collapses to one; the result is trimmed.
/// * Longer than `max_chars` -> cut at a character boundary so the result,
///   including the final `…` (U+2026), has exactly `max_chars` characters.
///   `max_chars == 0` gives an empty string.
///
/// Linear time; never panics.
pub fn plain_text(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let raw = strip_markup(input);
    let body = normalise_whitespace(&raw);
    let chars = body.chars().count();
    if chars <= max_chars {
        return body;
    }
    let mut out: String = body.chars().take(max_chars - 1).collect();
    out.push('\u{2026}');
    out
}

/// Removes tags, comments and `<script>`/`<style>` content; decodes entities.
/// Returns raw text (whitespace and control characters not yet normalised).
fn strip_markup(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b'<' && i + 1 < len {
            let c = bytes[i + 1];
            if c.is_ascii_alphabetic() || c == b'/' || c == b'!' || c == b'?' {
                i = consume_tag(input, i, &mut out);
                continue;
            }
        }
        if b == b'&' {
            match decode_entity(input, i) {
                Some((Entity::Named(text), next)) => {
                    out.push_str(text);
                    i = next;
                }
                Some((Entity::Char(ch), next)) => {
                    out.push(ch);
                    i = next;
                }
                None => {
                    out.push('&');
                    i += 1;
                }
            }
            continue;
        }
        // Copy one UTF-8 char (the branches above only match ASCII lead bytes).
        let ch = input[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Consumes the tag (or comment / script element) starting at `start`;
/// appends the newline it produces, if any, and returns the new index.
fn consume_tag(input: &str, start: usize, out: &mut String) -> usize {
    let rest = &input[start..];
    let bytes = rest.as_bytes();
    // Comment: ends at `-->` (or at the end of the input).
    if rest.starts_with("<!--") {
        return match rest.find("-->") {
            Some(p) => start + p + 3,
            None => input.len(),
        };
    }
    // Tag end: the first `>` outside quotes.
    let mut j = 1usize;
    let mut quote: Option<u8> = None;
    while j < bytes.len() {
        let b = bytes[j];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
            }
        }
        j += 1;
    }
    if j >= bytes.len() {
        return input.len(); // unterminated tag: consume the rest
    }
    let inner = &rest[1..j]; // between `<` and `>`
    let closing = inner.starts_with('/');
    // Tag name: alphanumerics (plus `-`/`_`), lowercased; stops at whitespace,
    // `/` or quotes, so `<a title="x">` yields "a" and `<h1>` yields "h1".
    let name_src = if closing { &inner[1..] } else { inner };
    let mut k = 0usize;
    while k < name_src.len() {
        let c = name_src.as_bytes()[k];
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' {
            k += 1;
        } else {
            break;
        }
    }
    let name = name_src[..k].to_ascii_lowercase();
    if closing {
        match name.as_str() {
            "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => out.push('\n'),
            "p" => out.push_str("\n\n"),
            _ => {}
        }
    } else if name == "script" || name == "style" {
        // Drop the element content up to and including its closing tag.
        let search_from = start + j + 1;
        return match find_close_tag(&input[search_from..], &name) {
            Some(close) => search_from + close,
            None => input.len(),
        };
    } else if name == "br" {
        out.push('\n');
    }
    start + j + 1
}

/// Finds `</name` (case-insensitive) in `hay`; returns the index just past
/// the tag's `>` (or the end of `hay` if that closing tag is unterminated).
fn find_close_tag(hay: &str, name: &str) -> Option<usize> {
    let lower = hay.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(p) = lower[from..].find("</") {
        let at = from + p;
        let after = &lower[at + 2..];
        if after.starts_with(name) {
            let end = after[name.len()..]
                .find('>')
                .map_or(hay.len(), |q| at + 2 + name.len() + q + 1);
            return Some(end);
        }
        from = at + 2;
    }
    None
}

enum Entity {
    Named(&'static str),
    Char(char),
}

const NAMED_ENTITIES: [(&str, &str); 6] = [
    ("amp;", "&"),
    ("lt;", "<"),
    ("gt;", ">"),
    ("quot;", "\""),
    ("apos;", "'"),
    ("nbsp;", " "),
];

/// Decodes the entity at `start` (`&…`) and returns it plus the index just
/// past it. `None` means "keep the `&` as written" (unknown name, bare `&`,
/// invalid numeric reference). Decoded text is never parsed again, so
/// `&lt;script&gt;` stays literal.
fn decode_entity(input: &str, start: usize) -> Option<(Entity, usize)> {
    let rest = input.get(start + 1..)?;
    if let Some(r) = rest.strip_prefix('#') {
        let (hex, digits) = match r.as_bytes().first() {
            Some(b'x') | Some(b'X') => (true, &r[1..]),
            _ => (false, r),
        };
        let mut value: u32 = 0;
        let mut n = 0usize;
        while n < digits.len() {
            let b = digits.as_bytes()[n];
            let d = if hex {
                (b as char).to_digit(16)
            } else if b.is_ascii_digit() {
                Some((b - b'0') as u32)
            } else {
                None
            };
            let Some(d) = d else { break }; // first non-digit ends the digits
            value = value
                .checked_mul(if hex { 16 } else { 10 })?
                .checked_add(d)?;
            n += 1;
        }
        // Needs digits and a closing `;`; 0 and surrogates are invalid.
        if n == 0 || digits.as_bytes().get(n) != Some(&b';') || value == 0 {
            return None;
        }
        let ch = char::from_u32(value)?;
        let next = start + 2 + usize::from(hex) + n + 1;
        return Some((Entity::Char(ch), next));
    }
    for (name, text) in NAMED_ENTITIES {
        if rest.starts_with(name) {
            return Some((Entity::Named(text), start + 1 + name.len()));
        }
    }
    None
}

/// Drops control characters (except `\n`), collapses space/tab runs to one
/// space, trims every line, collapses runs of blank lines to one and trims
/// the whole result.
fn normalise_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut nl_pending = 0usize; // newlines seen, capped at 2 (one blank line)
    let mut space_pending = false;
    let mut at_line_start = true;
    for ch in raw.chars() {
        if ch == '\n' {
            nl_pending = (nl_pending + 1).min(2);
            space_pending = false;
            at_line_start = true;
            continue;
        }
        if ch == ' ' || ch == '\t' {
            if !at_line_start {
                space_pending = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if nl_pending > 0 && !out.is_empty() {
            for _ in 0..nl_pending {
                out.push('\n');
            }
        }
        nl_pending = 0;
        at_line_start = false;
        if space_pending {
            out.push(' ');
            space_pending = false;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(s: &str) -> String {
        plain_text(s, 10_000)
    }

    #[test]
    fn strips_tags_and_decodes_entities() {
        assert_eq!(pt("<p>Hello &amp; welcome</p>"), "Hello & welcome");
        assert_eq!(
            pt("a &lt; b &gt; c &quot;d&quot; &apos;e&apos;"),
            "a < b > c \"d\" 'e'"
        );
    }

    #[test]
    fn block_tags_become_newlines() {
        assert_eq!(
            pt("one<br>two<br/>three<BR />four"),
            "one\ntwo\nthree\nfour"
        );
        assert_eq!(pt("<p>A</p><p>B</p>"), "A\n\nB");
        assert_eq!(pt("<ul><li>x</li><li>y</li></ul>"), "x\ny");
        assert_eq!(
            pt("<p>Hello &amp; welcome</p><br/>Second line"),
            "Hello & welcome\n\nSecond line"
        );
    }

    #[test]
    fn blank_lines_collapse_to_one() {
        assert_eq!(pt("a<br><br><br><br>b"), "a\n\nb");
        assert_eq!(pt("a\n\n\n\n\nb"), "a\n\nb");
    }

    #[test]
    fn script_and_style_content_is_removed() {
        assert_eq!(pt("a<script>alert(1)</script>b"), "ab");
        assert_eq!(pt("a<STYLE type=\"text/css\">p{color:red}</STYLE>b"), "ab");
        assert_eq!(pt("x<script>never closed"), "x");
    }

    #[test]
    fn comments_and_processing_instructions_are_removed() {
        assert_eq!(pt("a<!-- hidden <b>x</b> -->b"), "ab");
        assert_eq!(pt("a<?php echo 1 ?>b"), "ab");
    }

    #[test]
    fn stray_angle_brackets_are_text() {
        assert_eq!(pt("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
        assert_eq!(pt("a<3 b"), "a<3 b");
        assert_eq!(pt("trailing <"), "trailing <");
    }

    #[test]
    fn quoted_gt_does_not_end_a_tag() {
        assert_eq!(pt(r#"<a title="x>y">t</a>"#), "t");
        assert_eq!(pt(r#"<a href='javascript:alert(">")'>link</a>"#), "link");
    }

    #[test]
    fn numeric_entities() {
        assert_eq!(pt("it&#39;s"), "it's");
        assert_eq!(pt("it&#x27;s"), "it's");
        assert_eq!(pt("a&#8212;b"), "a\u{2014}b");
        assert_eq!(pt("a&nbsp;b"), "a b");
    }

    #[test]
    fn unknown_and_broken_entities_stay() {
        assert_eq!(pt("AT&T rocks"), "AT&T rocks");
        assert_eq!(pt("&foo; &amp"), "&foo; &amp");
        assert_eq!(pt("&#99999999999;"), "&#99999999999;");
        assert_eq!(pt("&#xD800;"), "&#xD800;"); // surrogate is not a char
        assert_eq!(pt("&#0;"), "&#0;");
    }

    #[test]
    fn escaped_markup_stays_literal_text() {
        assert_eq!(
            pt("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "<script>alert(1)</script>"
        );
        assert_eq!(pt("&amp;lt;b&amp;gt;"), "&lt;b&gt;"); // decoded once, not twice
    }

    #[test]
    fn whitespace_is_normalised() {
        assert_eq!(pt("a   b\t\tc"), "a b c");
        assert_eq!(pt("  line one  \n   line two   "), "line one\nline two");
        assert_eq!(pt("\n\n  x  \n\n"), "x");
        assert_eq!(pt("a\r\nb"), "a\nb");
    }

    #[test]
    fn control_characters_are_dropped() {
        assert_eq!(pt("a\u{0}b\u{7}c\u{1b}d"), "abcd");
        assert_eq!(pt("a\tb"), "a b");
    }

    #[test]
    fn truncation_adds_ellipsis_within_limit() {
        assert_eq!(plain_text("abcdefghijklmnop", 10), "abcdefghi\u{2026}");
        assert_eq!(plain_text("abcdefghij", 10), "abcdefghij");
        assert_eq!(plain_text("abc", 10), "abc");
        assert_eq!(
            plain_text("\u{e4}\u{e4}\u{e4}\u{e4}\u{e4}\u{e4}", 3),
            "\u{e4}\u{e4}\u{2026}"
        );
        assert_eq!(plain_text("abc", 1), "\u{2026}");
        assert_eq!(plain_text("abc", 0), "");
    }

    #[test]
    fn empty_and_tag_only_input() {
        assert_eq!(pt(""), "");
        assert_eq!(pt("<p></p><br>"), "");
    }

    #[test]
    fn large_input_is_linear() {
        let big = "word <b>bold</b> &amp; ".repeat(100_000);
        let out = plain_text(&big, 4000);
        assert_eq!(out.chars().count(), 4000);
        let many_lt = "<".repeat(200_000);
        let _ = plain_text(&many_lt, 100);
        let many_open = "<a ".repeat(100_000);
        let _ = plain_text(&many_open, 100);
    }
}
