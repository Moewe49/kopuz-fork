//! Cleans track metadata from streaming sources before it is used as a lyrics query.
//!
//! YouTube and SoundCloud titles look like "Artist - Title (Official Video) [4K]" and the artist
//! is often a channel name ("Artist - Topic", "ArtistVEVO"). LRCLIB matches on the real song name,
//! so those decorations have to go.

/// Words that mark a bracketed group as decoration rather than part of the song name.
/// "remix", "live", "acoustic" and the like are deliberately absent: they name another recording.
const NOISE_WORDS: &[&str] = &[
    "official",
    "video",
    "audio",
    "lyric",
    "lyrics",
    "visualizer",
    "visualiser",
    "music video",
    "hd",
    "hq",
    "4k",
    "8k",
    "1080p",
    "720p",
    "explicit",
    "clip officiel",
    "videoclip",
    "full song",
    "full version",
    "mv",
    "m/v",
    "out now",
    "free download",
];

const FEAT_MARKERS: &[&str] = &["feat.", "feat ", "ft.", "ft ", "featuring "];

const CHANNEL_SUFFIXES: &[&str] = &[" - topic", "vevo", " official"];

/// A title and artist ready to be sent to a lyrics provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanedMeta {
    pub artist: String,
    pub title: String,
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn closing_for(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '【' => Some('】'),
        '「' => Some('」'),
        _ => None,
    }
}

fn is_noise_group(content: &str) -> bool {
    let lower = content.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    if FEAT_MARKERS.iter().any(|m| lower.starts_with(m)) {
        return true;
    }
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '/')
        .filter(|w| !w.is_empty())
        .collect();
    NOISE_WORDS.iter().any(|noise| {
        if noise.contains(' ') {
            lower.contains(noise)
        } else {
            words.iter().any(|w| w == noise)
        }
    })
}

/// Removes bracketed groups that only decorate the title.
fn strip_noise_groups(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(close) = closing_for(c)
            && let Some(rel) = chars[i + 1..].iter().position(|&x| x == close)
        {
            let end = i + 1 + rel;
            let content: String = chars[i + 1..end].iter().collect();
            if is_noise_group(&content) {
                i = end + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Cuts a trailing "ft. X" / "feat. X" that is not in brackets.
fn strip_feat_tail(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut cut: Option<usize> = None;
    for marker in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(pos) = lower.find(marker)
            && lower.is_char_boundary(pos)
            && s.is_char_boundary(pos)
        {
            cut = Some(cut.map_or(pos, |c| c.min(pos)));
        }
    }
    match cut {
        // lowercasing can change byte offsets for exotic scripts; fall back to the input then
        Some(pos) if lower.len() == s.len() => s[..pos].to_string(),
        _ => s.to_string(),
    }
}

/// Trims decoration around a dash-separated title ("Song - Official Video", "Song | Lyrics").
fn strip_noise_suffix(s: &str) -> String {
    let mut current = s.to_string();
    for sep in [" - ", " | ", " – ", " — "] {
        if let Some(pos) = current.rfind(sep) {
            let tail = &current[pos + sep.len()..];
            if is_noise_group(tail) && !tail.trim().is_empty() {
                current.truncate(pos);
            }
        }
    }
    current
}

/// Cleans a song title: decoration, trailing features, stray separators.
pub fn clean_title(title: &str) -> String {
    let stripped = strip_noise_groups(title);
    let stripped = strip_noise_suffix(&stripped);
    let stripped = strip_feat_tail(&stripped);
    let cleaned = collapse_spaces(&stripped);
    let cleaned = cleaned
        .trim_matches(|c: char| c == '-' || c == '|' || c.is_whitespace())
        .to_string();
    // never return nothing: a title that is all decoration is better left as it was
    if cleaned.is_empty() {
        collapse_spaces(title)
    } else {
        cleaned
    }
}

/// Returns the artist without channel decoration and whether anything was removed.
fn clean_artist(artist: &str) -> (String, bool) {
    let mut current = collapse_spaces(&strip_noise_groups(artist));
    let mut changed = current != collapse_spaces(artist);
    loop {
        let lower = current.to_lowercase();
        let mut stripped = false;
        for suffix in CHANNEL_SUFFIXES {
            if lower.ends_with(suffix) && lower.len() == current.len() {
                let keep = current.len() - suffix.len();
                // "Vevo" alone, or a name that is nothing but the suffix, is not an artist
                if keep > 0 && current.is_char_boundary(keep) {
                    current = current[..keep].trim().to_string();
                    changed = true;
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            break;
        }
    }
    let current = strip_feat_tail(&current);
    (current.trim().to_string(), changed)
}

/// Splits "Artist - Title" at the first dash separator.
fn split_artist_title(title: &str) -> Option<(&str, &str)> {
    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = title.split_once(sep) {
            let (left, right) = (left.trim(), right.trim());
            if !left.is_empty() && !right.is_empty() {
                return Some((left, right));
            }
        }
    }
    None
}

fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// Cleans artist and title as they come from a streaming source.
///
/// "Artist - Title" is split out of the title when the artist field is empty, looks like a
/// channel name, or already matches the part before the dash.
pub fn clean_metadata(artist: &str, title: &str) -> CleanedMeta {
    let (clean_artist_name, channel_like) = clean_artist(artist);
    let title_no_noise = clean_title(title);

    if let Some((left, right)) = split_artist_title(&title_no_noise)
        && (clean_artist_name.is_empty() || channel_like || same_name(left, &clean_artist_name))
    {
        let artist_out = if clean_artist_name.is_empty() || channel_like {
            clean_artist(left).0
        } else {
            clean_artist_name.clone()
        };
        return CleanedMeta {
            artist: artist_out,
            title: clean_title(right),
        };
    }

    CleanedMeta {
        artist: clean_artist_name,
        title: title_no_noise,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(artist: &str, title: &str) -> (String, String) {
        let m = clean_metadata(artist, title);
        (m.artist, m.title)
    }

    #[test]
    fn strips_official_video_and_resolution_tags() {
        assert_eq!(
            clean(
                "Rick Astley",
                "Never Gonna Give You Up (Official Video) [4K]"
            ),
            ("Rick Astley".into(), "Never Gonna Give You Up".into())
        );
        assert_eq!(clean_title("Song [Lyrics]"), "Song");
        assert_eq!(clean_title("Song (Audio)"), "Song");
        assert_eq!(clean_title("Song (Official Music Video)"), "Song");
    }

    #[test]
    fn keeps_meaningful_brackets() {
        assert_eq!(
            clean_title("Song (Live at Wembley)"),
            "Song (Live at Wembley)"
        );
        assert_eq!(clean_title("Song (Radio Edit)"), "Song (Radio Edit)");
        assert_eq!(clean_title("Song (Remix)"), "Song (Remix)");
    }

    #[test]
    fn removes_featured_artists() {
        assert_eq!(clean_title("Song (feat. Someone)"), "Song");
        assert_eq!(clean_title("Song [ft. Someone]"), "Song");
        assert_eq!(clean_title("Song ft. Someone Else"), "Song");
        assert_eq!(clean_title("Song feat. Someone"), "Song");
    }

    #[test]
    fn strips_topic_and_vevo_from_artist() {
        assert_eq!(clean("Daft Punk - Topic", "One More Time").0, "Daft Punk");
        assert_eq!(clean("ArtistVEVO", "Song").0, "Artist");
        assert_eq!(clean("Adele Vevo", "Hello").0, "Adele");
    }

    #[test]
    fn splits_artist_and_title_for_channel_uploads() {
        assert_eq!(
            clean("SomeChannelVEVO", "Artist - Title (Official Video)"),
            ("Artist".into(), "Title".into())
        );
        assert_eq!(
            clean("Artist - Topic", "Artist - Title"),
            ("Artist".into(), "Title".into())
        );
        assert_eq!(
            clean("", "Artist - Title [Lyrics]"),
            ("Artist".into(), "Title".into())
        );
    }

    #[test]
    fn splits_when_artist_matches_prefix() {
        assert_eq!(
            clean(
                "Queen",
                "Queen - Bohemian Rhapsody (Official Video Remastered)"
            ),
            ("Queen".into(), "Bohemian Rhapsody".into())
        );
    }

    #[test]
    fn leaves_real_dashes_alone() {
        assert_eq!(
            clean("Some Band", "Part 1 - Intro"),
            ("Some Band".into(), "Part 1 - Intro".into())
        );
    }

    #[test]
    fn strips_trailing_noise_after_dash() {
        assert_eq!(clean_title("Song - Official Audio"), "Song");
        assert_eq!(clean_title("Song | Lyrics"), "Song");
    }

    #[test]
    fn all_decoration_title_is_kept() {
        assert_eq!(clean_title("(Official Video)"), "(Official Video)");
    }

    #[test]
    fn handles_non_ascii_without_panicking() {
        assert_eq!(clean_title("Über den Wolken【MV】"), "Über den Wolken");
        assert_eq!(clean("Sigur Rós", "Hoppípolla").1, "Hoppípolla");
    }
}
