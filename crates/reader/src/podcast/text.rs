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
    let _ = (input, max_chars);
    todo!("SP-R3")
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
