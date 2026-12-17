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
    const FORBIDDEN: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    const TRIM: &[char] = &['-', '.', ' '];

    let mut cleaned = String::with_capacity(text.chars().count());
    for ch in text.chars() {
        if FORBIDDEN.contains(&ch)
            || ch.is_control()
            || ch.is_whitespace()
            || is_invisible_format_char(ch)
        {
            cleaned.push('-');
        } else {
            cleaned.push(ch);
        }
    }

    // Collapse runs of dashes into one.
    let mut collapsed = String::with_capacity(cleaned.chars().count());
    let mut prev_dash = false;
    for ch in cleaned.chars() {
        if ch == '-' {
            if !prev_dash {
                collapsed.push('-');
            }
            prev_dash = true;
        } else {
            collapsed.push(ch);
            prev_dash = false;
        }
    }

    let trimmed = collapsed.trim_matches(|c| TRIM.contains(&c)).to_owned();

    // Cut to max_chars characters (not bytes), then re-trim what the cut exposed.
    let mut stem = trimmed;
    if stem.chars().count() > max_chars {
        stem = stem.chars().take(max_chars).collect();
        stem = stem.trim_matches(|c| TRIM.contains(&c)).to_owned();
    }

    // Windows reserved device names get a `_` prefix (checked on the part before
    // the first dot, case-insensitive).
    let mut dotted = stem.split('.');
    if let Some(base) = dotted.next()
        && is_reserved_device_name(base)
    {
        stem.insert(0, '_');
    }

    if stem.is_empty() {
        "episode".to_owned()
    } else {
        stem
    }
}

/// Zero-width and bidi-control characters: not `is_control`, but invisible, and
/// bidi overrides (U+202E) can make a name display differently from its bytes.
fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn is_reserved_device_name(base: &str) -> bool {
    let upper = base.to_ascii_uppercase();
    const NAMES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    if NAMES.contains(&upper.as_str()) {
        return true;
    }
    ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|rest| {
            rest.chars().count() == 1
                && matches!(rest.chars().next(), Some(c) if ('1'..='9').contains(&c))
        })
    })
}

/// Extension (without dot) for an enclosure: from `enclosure_type` first
/// (`audio/mpeg`->`mp3`, `audio/mp3`->`mp3`, `audio/mp4`/`audio/x-m4a`/`audio/m4a`->`m4a`,
/// `audio/aac`->`aac`, `audio/ogg`->`ogg`, `audio/opus`->`opus`, `audio/flac`->`flac`,
/// `audio/wav`/`audio/x-wav`->`wav`; parameters after `;` ignored, case-insensitive),
/// else from the URL path's extension if it is one of
/// `mp3 m4a m4b aac ogg opus flac wav` (query and fragment ignored), else `mp3`.
pub fn extension_for(enclosure_type: &str, enclosure_url: &str) -> &'static str {
    // Parameters after `;` are ignored; matching is case-insensitive.
    let ty = enclosure_type
        .split(';')
        .next()
        .map(|s| s.trim())
        .unwrap_or_default();
    let ext = match ty.to_ascii_lowercase().as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => "",
    };
    if !ext.is_empty() {
        return ext;
    }

    // Fall back to the URL path's extension: cut query and fragment, then the
    // part after the last `/`, then the part after the last `.`.
    let url = enclosure_url.split(['?', '#']).next().unwrap_or_default();
    let file = url.rsplit('/').next().unwrap_or_default();
    match file.to_ascii_lowercase().rsplit('.').next() {
        Some("mp3") => "mp3",
        Some("m4a") => "m4a",
        Some("m4b") => "m4b",
        Some("aac") => "aac",
        Some("ogg") => "ogg",
        Some("opus") => "opus",
        Some("flac") => "flac",
        Some("wav") => "wav",
        _ => "mp3",
    }
}

/// `<yyyy-mm-dd>-<title stem>-<id first 8 chars>.<ext>`; the date part and its dash
/// are left out when `published` is `None`. The stem is cut so the whole name stays
/// within [`MAX_FILE_NAME_CHARS`]; the id suffix keeps names of same-titled
/// episodes distinct. Never contains a path separator.
pub fn episode_file_name(ep: &Episode) -> String {
    let ext = extension_for(&ep.enclosure_type, &ep.enclosure_url);
    let id_suffix: String = ep.id.chars().take(8).collect();

    // Fixed overhead: `-<id8>.<ext>` plus, when dated, `<yyyy-mm-dd>-`.
    let mut name = String::new();
    if let Some(secs) = ep.published {
        let (y, m, d) = crate::podcast::date::civil_from_unix(secs);
        name.push_str(&format!("{y:04}-{m:02}-{d:02}-"));
    }
    let fixed = name.chars().count() + id_suffix.chars().count() + 1 + ext.len() + 1;
    let stem_budget = MAX_FILE_NAME_CHARS.saturating_sub(fixed);
    let stem = safe_file_stem(&ep.title, stem_budget);
    name.push_str(&stem);
    name.push('-');
    name.push_str(&id_suffix);
    name.push('.');
    name.push_str(ext);
    name
}

/// A plain file name: non-empty, no `/`, `\`, `:`, NUL, not `.` or `..`, no leading
/// dot, at most [`MAX_FILE_NAME_CHARS`] characters. Used to validate
/// `DownloadedFile::file_name` read back from disk before joining it to a path.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.contains('\0')
        && name.chars().count() <= MAX_FILE_NAME_CHARS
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
    fn stem_replaces_invisible_and_bidi_characters() {
        assert_eq!(safe_file_stem("evil\u{202E}3pm.exe", 100), "evil-3pm.exe");
        assert_eq!(safe_file_stem("a\u{200B}b\u{FEFF}c", 100), "a-b-c");
        assert_eq!(safe_file_stem("\u{2066}x\u{2069}", 100), "x");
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
