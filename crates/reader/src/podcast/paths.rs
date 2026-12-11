//! File names for downloaded episodes. Everything that goes into a file name
//! comes from an untrusted feed, so nothing here may produce a path separator,
//! a reserved Windows name or an over-long name.

use config::podcast::Episode;

/// Longest file name produced, in characters, including the extension.
pub const MAX_FILE_NAME_CHARS: usize = 120;

/// Turns arbitrary text into a safe file-name stem.
///
/// * Characters `\ / : * ? " < > |`, control characters and everything
///   non-printable become `-`; runs of `-`/whitespace collapse into one `-`;
///   leading/trailing `-`, `.` and spaces are trimmed (no trailing dot on Windows).
/// * Unicode letters and digits are kept (`Café`, `日本語` survive).
/// * Windows reserved device names (`CON PRN AUX NUL COM1-9 LPT1-9`, case-insensitive,
///   also with an extension such as `con.txt`) get a `_` prefix.
/// * Cut to `max_chars` characters (not bytes) at a character boundary.
/// * Empty after cleaning -> `"episode"`.
pub fn safe_file_stem(text: &str, max_chars: usize) -> String {
    let _ = (text, max_chars);
    todo!("SP-R9")
}

/// Extension (without dot) for an enclosure: from `enclosure_type` first
/// (`audio/mpeg`->`mp3`, `audio/mp3`->`mp3`, `audio/mp4`/`audio/x-m4a`/`audio/m4a`->`m4a`,
/// `audio/aac`->`aac`, `audio/ogg`->`ogg`, `audio/opus`->`opus`, `audio/flac`->`flac`,
/// `audio/wav`/`audio/x-wav`->`wav`; parameters after `;` ignored, case-insensitive),
/// else from the URL path's extension if it is one of
/// `mp3 m4a m4b aac ogg opus flac wav` (query and fragment ignored), else `mp3`.
pub fn extension_for(enclosure_type: &str, enclosure_url: &str) -> &'static str {
    let _ = (enclosure_type, enclosure_url);
    todo!("SP-R9")
}

/// `<yyyy-mm-dd>-<title stem>-<id first 8 chars>.<ext>`; the date part and its dash
/// are left out when `published` is `None`. The stem is cut so the whole name stays
/// within [`MAX_FILE_NAME_CHARS`]; the id suffix keeps names of same-titled
/// episodes distinct. Never contains a path separator.
pub fn episode_file_name(ep: &Episode) -> String {
    let _ = ep;
    todo!("SP-R9")
}

/// A plain file name: non-empty, no `/`, `\`, `:`, NUL, not `.` or `..`, no leading
/// dot, at most [`MAX_FILE_NAME_CHARS`] characters. Used to validate
/// `DownloadedFile::file_name` read back from disk before joining it to a path.
pub fn is_plain_file_name(name: &str) -> bool {
    let _ = name;
    todo!("SP-R9")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(title: &str, published: Option<i64>, ty: &str, url: &str) -> Episode {
        Episode {
            id: "0123456789abcdef".into(),
            title: title.into(),
            published,
            enclosure_type: ty.into(),
            enclosure_url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn stem_replaces_forbidden_characters() {
        assert_eq!(
            safe_file_stem("a/b\\c:d*e?f\"g<h>i|j", 100),
            "a-b-c-d-e-f-g-h-i-j"
        );
        assert_eq!(safe_file_stem("a\u{0}b\nc\td", 100), "a-b-c-d");
    }

    #[test]
    fn stem_collapses_and_trims() {
        assert_eq!(safe_file_stem("  Hello   World  ", 100), "Hello-World");
        assert_eq!(safe_file_stem("--a--", 100), "a");
        assert_eq!(safe_file_stem("name...", 100), "name");
        assert_eq!(safe_file_stem(".hidden", 100), "hidden");
        assert_eq!(safe_file_stem("a - b", 100), "a-b");
    }

    #[test]
    fn stem_keeps_unicode_letters() {
        assert_eq!(
            safe_file_stem("Caf\u{e9} \u{65e5}\u{672c}\u{8a9e}", 100),
            "Caf\u{e9}-\u{65e5}\u{672c}\u{8a9e}"
        );
    }

    #[test]
    fn stem_prefixes_reserved_windows_names() {
        for (inp, out) in [
            ("CON", "_CON"),
            ("nul", "_nul"),
            ("Com1", "_Com1"),
            ("LPT9", "_LPT9"),
            ("con.txt", "_con.txt"),
            ("AUX", "_AUX"),
        ] {
            assert_eq!(safe_file_stem(inp, 100), out, "{inp}");
        }
        assert_eq!(safe_file_stem("CONSOLE", 100), "CONSOLE");
        assert_eq!(safe_file_stem("COM10", 100), "COM10");
    }

    #[test]
    fn stem_traversal_attempts_are_neutral() {
        let s = safe_file_stem("../../etc/passwd", 100);
        assert!(
            !s.contains('/') && !s.contains('\\') && !s.starts_with('.'),
            "{s}"
        );
        assert_eq!(s, "etc-passwd");
        assert_eq!(safe_file_stem("..", 100), "episode");
        assert_eq!(safe_file_stem("", 100), "episode");
        assert_eq!(safe_file_stem("***", 100), "episode");
    }

    #[test]
    fn stem_is_cut_by_characters_not_bytes() {
        assert_eq!(
            safe_file_stem("\u{e4}\u{e4}\u{e4}\u{e4}\u{e4}", 3),
            "\u{e4}\u{e4}\u{e4}"
        );
        assert_eq!(safe_file_stem("abcdef-", 3), "abc");
        assert_eq!(safe_file_stem("ab-cd", 3), "ab"); // trailing dash trimmed after cutting
    }

    #[test]
    fn extension_from_type_then_url_then_default() {
        assert_eq!(extension_for("audio/mpeg", "https://a/x"), "mp3");
        assert_eq!(extension_for("AUDIO/MPEG; charset=x", "https://a/x"), "mp3");
        assert_eq!(extension_for("audio/x-m4a", "https://a/x"), "m4a");
        assert_eq!(extension_for("audio/mp4", "https://a/x"), "m4a");
        assert_eq!(extension_for("audio/ogg", "https://a/x"), "ogg");
        assert_eq!(extension_for("audio/opus", "https://a/x"), "opus");
        assert_eq!(extension_for("audio/flac", "https://a/x"), "flac");
        assert_eq!(extension_for("audio/x-wav", "https://a/x"), "wav");
        assert_eq!(extension_for("", "https://a/dir/ep.M4A?token=1#t"), "m4a");
        assert_eq!(
            extension_for("application/octet-stream", "https://a/ep.opus"),
            "opus"
        );
        assert_eq!(extension_for("", "https://a/ep.exe"), "mp3");
        assert_eq!(extension_for("", "https://a/ep"), "mp3");
        assert_eq!(extension_for("audio/mpeg", "https://a/ep.ogg"), "mp3"); // type wins
    }

    #[test]
    fn file_name_layout() {
        let e = ep(
            "Episode 12: Rust & Radio",
            Some(1_584_259_200),
            "audio/mpeg",
            "https://a/x",
        );
        assert_eq!(
            episode_file_name(&e),
            "2020-03-15-Episode-12-Rust-&-Radio-01234567.mp3"
        );
        let undated = ep("Hello", None, "audio/x-m4a", "https://a/x");
        assert_eq!(episode_file_name(&undated), "Hello-01234567.m4a");
    }

    #[test]
    fn file_name_is_bounded_and_safe() {
        let long = "x".repeat(1000);
        let name = episode_file_name(&ep(&long, Some(0), "audio/mpeg", "https://a/x"));
        assert!(
            name.chars().count() <= MAX_FILE_NAME_CHARS,
            "{}",
            name.chars().count()
        );
        assert!(name.ends_with("-01234567.mp3"));
        assert!(name.starts_with("1970-01-01-"));
        let evil = episode_file_name(&ep("../../CON", None, "", "https://a/x"));
        assert!(is_plain_file_name(&evil), "{evil}");
        assert!(!evil.contains('/') && !evil.contains('\\'));
    }

    #[test]
    fn same_title_different_id_gives_different_names() {
        let mut a = ep("Same", Some(0), "audio/mpeg", "https://a/x");
        let mut b = a.clone();
        a.id = "aaaaaaaa11111111".into();
        b.id = "bbbbbbbb22222222".into();
        assert_ne!(episode_file_name(&a), episode_file_name(&b));
    }

    #[test]
    fn plain_file_name_checks() {
        assert!(is_plain_file_name("2020-03-15-ep-01234567.mp3"));
        assert!(is_plain_file_name("Caf\u{e9}.mp3"));
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b.mp3",
            "a\\b.mp3",
            "C:evil.mp3",
            "a\u{0}b",
        ] {
            assert!(!is_plain_file_name(bad), "{bad:?}");
        }
        assert!(!is_plain_file_name(&"a".repeat(MAX_FILE_NAME_CHARS + 1)));
        assert!(is_plain_file_name(&"a".repeat(MAX_FILE_NAME_CHARS)));
    }
}
