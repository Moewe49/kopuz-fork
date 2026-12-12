//! Explicit / clean handling for YouTube Music.
//!
//! YT Music ships every explicit song, album and video with an inline badge
//! (`badges[].musicInlineBadgeRenderer.icon.iconType == "MUSIC_EXPLICIT_BADGE"`,
//! `subtitleBadges[]` on carousel tiles). The clean (censored) release is a
//! *separate* item — its own videoId for songs, its own browseId for albums —
//! so nothing about a video id tells the two apart. Without reading the badge,
//! whichever variant YT happened to rank first got played, which for a lot of
//! rap catalogue is the censored one.
//!
//! This module has three parts:
//! * [`has_explicit_badge`] — the JSON badge parser used by every row parser.
//! * a process-wide set of video ids seen with the badge ([`remember`],
//!   [`is_explicit_id`]). `Track` has no `explicit` field (adding one touches
//!   every struct literal of the model across the workspace), so parsers
//!   record the marker here and consumers ask by video id.
//! * ranking helpers that put the preferred variant first among candidates
//!   that are otherwise the same song / album ([`prefer_tracks`],
//!   [`prefer_albums`], [`collapse_album_variants`]). The preference is the
//!   `prefer_explicit` setting, pushed in through [`set_prefer_explicit`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use reader::models::Track;
use serde_json::Value;

use super::discover::DiscoverItem;

const EXPLICIT_ICON_TYPE: &str = "MUSIC_EXPLICIT_BADGE";
/// Where YT puts the badge list: `badges` on list rows and queue rows,
/// `subtitleBadges` on carousel tiles and top-result cards.
const BADGE_KEYS: [&str; 2] = ["badges", "subtitleBadges"];
/// Two uploads of the same song count as the same recording when their
/// lengths differ by at most this many seconds.
const DURATION_WINDOW_SECS: u64 = 5;
/// Safety cap so a very long session cannot grow the set without bound.
const MAX_REMEMBERED: usize = 200_000;
/// Bracketed qualifiers that only say "which cut" — they are dropped when
/// comparing titles, so "Song (Clean)" and "Song [Explicit]" are one song.
/// Other qualifiers ("Live", "Remix", "Deluxe") stay: those are different
/// recordings or releases.
const CLEAN_MARKERS: [&str; 5] = ["clean", "explicit", "censored", "uncensored", "dirty"];

static PREFER_EXPLICIT: AtomicBool = AtomicBool::new(true);

/// Push the `prefer_explicit` setting in. Cheap; call whenever it changes.
pub fn set_prefer_explicit(prefer: bool) {
    PREFER_EXPLICIT.store(prefer, Ordering::Relaxed);
}

pub fn prefer_explicit() -> bool {
    PREFER_EXPLICIT.load(Ordering::Relaxed)
}

/// True when a renderer (`musicResponsiveListItemRenderer`,
/// `musicTwoRowItemRenderer`, `playlistPanelVideoRenderer`,
/// `musicCardShelfRenderer`) carries the explicit badge. Missing or malformed
/// badge lists read as "not explicit".
pub fn has_explicit_badge(renderer: &Value) -> bool {
    BADGE_KEYS.iter().any(|key| {
        renderer
            .get(*key)
            .and_then(Value::as_array)
            .is_some_and(|badges| {
                badges.iter().any(|b| {
                    b.pointer("/musicInlineBadgeRenderer/icon/iconType")
                        .and_then(Value::as_str)
                        == Some(EXPLICIT_ICON_TYPE)
                })
            })
    })
}

fn registry() -> &'static RwLock<HashSet<String>> {
    static SET: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Record that `video_id` was seen with the explicit badge.
pub fn remember(video_id: &str) {
    if video_id.is_empty() {
        return;
    }
    if let Ok(mut set) = registry().write() {
        if set.len() >= MAX_REMEMBERED {
            set.clear();
        }
        set.insert(video_id.to_string());
    }
}

/// Record `video_id` as explicit when `renderer` carries the badge; returns
/// whether it did. The one call every row parser makes.
pub fn note_row(renderer: &Value, video_id: &str) -> bool {
    let explicit = has_explicit_badge(renderer);
    if explicit {
        remember(video_id);
    }
    explicit
}

pub fn is_explicit_id(video_id: &str) -> bool {
    registry()
        .read()
        .map(|set| set.contains(video_id))
        .unwrap_or(false)
}

/// Video id of a `ytmusic:<id>[:urlhex_…]` track path.
fn video_id_of(track: &Track) -> Option<String> {
    let path = track.path.to_string_lossy();
    let id = path.strip_prefix("ytmusic:")?.split(':').next()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Whether a YT track was seen with the explicit badge. Non-YT paths are
/// never explicit.
pub fn is_explicit_track(track: &Track) -> bool {
    video_id_of(track).is_some_and(|id| is_explicit_id(&id))
}

/// Alphanumeric-lowercase form of a title, minus "(Clean)"-style qualifiers.
pub fn normalize_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut group = String::new();
    let mut closer: Option<char> = None;
    for c in title.chars() {
        if let Some(close) = closer {
            if c == close {
                if !is_clean_qualifier(&group) {
                    // A qualifier that matters ("Live", "Deluxe"): keep it.
                    push_alnum(&mut out, &group);
                }
                group.clear();
                closer = None;
            } else {
                group.push(c);
            }
            continue;
        }
        match c {
            '(' => closer = Some(')'),
            '[' => closer = Some(']'),
            _ => push_alnum(&mut out, c.encode_utf8(&mut [0; 4])),
        }
    }
    // Unclosed bracket: treat its content as ordinary text.
    push_alnum(&mut out, &group);
    out
}

/// Whether a bracket group only says which variant this is ("Clean",
/// "Explicit Version", "Dirty Edit"), as opposed to naming a different
/// recording that happens to contain a marker word ("Clean Bandit Remix").
fn is_clean_qualifier(group: &str) -> bool {
    let lowered = group.to_lowercase();
    let words: Vec<&str> = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().any(|w| CLEAN_MARKERS.contains(w))
        && words
            .iter()
            .all(|w| CLEAN_MARKERS.contains(w) || matches!(*w, "version" | "edit"))
}

fn push_alnum(out: &mut String, s: &str) {
    for c in s.chars().filter(|c| c.is_alphanumeric()) {
        out.extend(c.to_lowercase());
    }
}

/// Same recording: equal normalized title and primary artist, and durations
/// within [`DURATION_WINDOW_SECS`] (an unknown duration matches anything).
pub fn same_song(a: &Track, b: &Track) -> bool {
    normalize_title(&a.title) == normalize_title(&b.title)
        && normalize_title(&a.artist) == normalize_title(&b.artist)
        && !normalize_title(&a.title).is_empty()
        && (a.duration == 0
            || b.duration == 0
            || a.duration.abs_diff(b.duration) <= DURATION_WINDOW_SECS)
}

/// For each item that is not of the preferred kind, swap it with the nearest
/// later item that is the same thing *and* of the preferred kind — so the
/// preferred variant takes the better rank and the other drops behind it.
fn promote<T>(items: &mut [T], same: impl Fn(&T, &T) -> bool, is_preferred: impl Fn(&T) -> bool) {
    for i in 0..items.len() {
        if is_preferred(&items[i]) {
            continue;
        }
        let swap_with =
            (i + 1..items.len()).find(|&j| is_preferred(&items[j]) && same(&items[i], &items[j]));
        if let Some(j) = swap_with {
            items.swap(i, j);
        }
    }
}

/// Reorder `tracks` so, among the same song, the preferred variant ranks
/// first. `is_explicit` is injected so the logic is testable.
pub fn prefer_tracks_with(
    tracks: &mut [Track],
    prefer_explicit: bool,
    is_explicit: impl Fn(&Track) -> bool,
) {
    promote(tracks, same_song, |t| is_explicit(t) == prefer_explicit);
}

/// [`prefer_tracks_with`] using the recorded badges and the current setting.
pub fn prefer_tracks(tracks: &mut [Track]) {
    prefer_tracks_with(tracks, prefer_explicit(), is_explicit_track);
}

fn album_parts(item: &DiscoverItem) -> Option<(String, bool)> {
    match item {
        DiscoverItem::Album {
            title, explicit, ..
        } => Some((normalize_title(title), *explicit)),
        _ => None,
    }
}

/// Normalized subtitle ("Album • Eminem • 2002"): tells same-titled albums of
/// different artists apart in mixed search results.
fn album_subtitle(item: &DiscoverItem) -> Option<String> {
    match item {
        DiscoverItem::Album { subtitle, .. } => Some(normalize_title(subtitle)),
        _ => None,
    }
}

/// Reorder album tiles so that, for equal titles, the preferred variant
/// ranks first. Non-album items stay where they are.
pub fn prefer_albums_with(items: &mut [DiscoverItem], prefer_explicit: bool) {
    promote(
        items,
        |a, b| match (album_parts(a), album_parts(b)) {
            (Some((ta, _)), Some((tb, _))) => {
                !ta.is_empty() && ta == tb && album_subtitle(a) == album_subtitle(b)
            }
            _ => false,
        },
        |item| album_parts(item).is_none_or(|(_, explicit)| explicit == prefer_explicit),
    );
}

pub fn prefer_albums(items: &mut [DiscoverItem]) {
    prefer_albums_with(items, prefer_explicit());
}

/// Artist-page album lists: when a title exists both as an explicit and as a
/// clean album, keep only the preferred one (at the first one's position).
/// Albums that exist in a single variant, and same-titled albums that are all
/// the same kind, are left alone.
pub fn collapse_album_variants_with(
    items: Vec<DiscoverItem>,
    prefer_explicit: bool,
) -> Vec<DiscoverItem> {
    // title -> (has explicit, has clean)
    let mut kinds: HashMap<String, (bool, bool)> = HashMap::new();
    for item in &items {
        if let Some((title, explicit)) = album_parts(item) {
            let entry = kinds.entry(title).or_default();
            if explicit {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
        }
    }
    items
        .into_iter()
        .filter(|item| match album_parts(item) {
            Some((title, explicit)) => {
                let mixed = kinds.get(&title).is_some_and(|&(e, c)| e && c);
                !mixed || explicit == prefer_explicit
            }
            None => true,
        })
        .collect()
}

pub fn collapse_album_variants(items: Vec<DiscoverItem>) -> Vec<DiscoverItem> {
    collapse_album_variants_with(items, prefer_explicit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn badge(icon: &str) -> Value {
        json!({"musicInlineBadgeRenderer": {"icon": {"iconType": icon}}})
    }

    #[test]
    fn badge_present_on_list_row() {
        let row = json!({"badges": [badge("MUSIC_EXPLICIT_BADGE")]});
        assert!(has_explicit_badge(&row));
    }

    #[test]
    fn badge_present_on_tile_subtitle() {
        let tile = json!({"subtitleBadges": [badge("MUSIC_EXPLICIT_BADGE")]});
        assert!(has_explicit_badge(&tile));
    }

    #[test]
    fn badge_found_among_other_badges() {
        let row = json!({"badges": [badge("MUSIC_VERIFIED"), badge("MUSIC_EXPLICIT_BADGE")]});
        assert!(has_explicit_badge(&row));
    }

    #[test]
    fn other_badge_is_not_explicit() {
        let row = json!({"badges": [badge("MUSIC_VERIFIED")]});
        assert!(!has_explicit_badge(&row));
    }

    #[test]
    fn missing_or_malformed_badges_are_not_explicit() {
        assert!(!has_explicit_badge(&json!({})));
        assert!(!has_explicit_badge(&json!({"badges": []})));
        assert!(!has_explicit_badge(
            &json!({"badges": "MUSIC_EXPLICIT_BADGE"})
        ));
        assert!(!has_explicit_badge(&json!({"badges": [{"other": 1}]})));
        assert!(!has_explicit_badge(&Value::Null));
    }

    #[test]
    fn note_row_records_only_explicit_ids() {
        let loud = json!({"badges": [badge("MUSIC_EXPLICIT_BADGE")]});
        let quiet = json!({});
        assert!(note_row(&loud, "note_row_loud_id"));
        assert!(!note_row(&quiet, "note_row_quiet_id"));
        assert!(is_explicit_id("note_row_loud_id"));
        assert!(!is_explicit_id("note_row_quiet_id"));
    }

    #[test]
    fn titles_ignore_clean_markers_but_keep_other_qualifiers() {
        assert_eq!(
            normalize_title("Lose Yourself (Clean)"),
            normalize_title("Lose Yourself")
        );
        assert_eq!(normalize_title("Lose Yourself [Explicit]"), "loseyourself");
        assert_eq!(normalize_title("Song (Radio Edit)"), "songradioedit");
        assert_ne!(normalize_title("Song (Live)"), normalize_title("Song"));
        assert_eq!(normalize_title("Song (unclosed"), "songunclosed");
    }

    fn track(id: &str, title: &str, artist: &str, duration: u64) -> Track {
        Track {
            path: format!("ytmusic:{id}").into(),
            album_id: String::new(),
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration,
            khz: 0,
            bitrate: 0,
            bit_depth: 0,
            replay_gain: Default::default(),
            format: String::new(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: vec![artist.into()],
        }
    }

    fn ids(tracks: &[Track]) -> Vec<String> {
        tracks.iter().filter_map(video_id_of).collect()
    }

    fn explicit_set(ids: &'static [&'static str]) -> impl Fn(&Track) -> bool {
        move |t| video_id_of(t).is_some_and(|id| ids.contains(&id.as_str()))
    }

    #[test]
    fn explicit_version_moves_ahead_of_clean_one() {
        let mut t = vec![
            track("clean", "Without Me", "Eminem", 290),
            track("other", "Stan", "Eminem", 404),
            track("loud", "Without Me", "Eminem", 290),
        ];
        prefer_tracks_with(&mut t, true, explicit_set(&["loud"]));
        assert_eq!(ids(&t), ["loud", "other", "clean"]);
    }

    #[test]
    fn clean_preferred_when_setting_off() {
        let mut t = vec![
            track("loud", "Without Me", "Eminem", 290),
            track("clean", "Without Me (Clean)", "Eminem", 289),
        ];
        prefer_tracks_with(&mut t, false, explicit_set(&["loud"]));
        assert_eq!(ids(&t), ["clean", "loud"]);
    }

    #[test]
    fn already_preferred_first_is_untouched() {
        let mut t = vec![
            track("loud", "Without Me", "Eminem", 290),
            track("clean", "Without Me", "Eminem", 290),
        ];
        prefer_tracks_with(&mut t, true, explicit_set(&["loud"]));
        assert_eq!(ids(&t), ["loud", "clean"]);
    }

    #[test]
    fn different_duration_or_artist_is_not_the_same_song() {
        let mut far = vec![
            track("clean", "Without Me", "Eminem", 290),
            track("loud", "Without Me", "Eminem", 300),
        ];
        prefer_tracks_with(&mut far, true, explicit_set(&["loud"]));
        assert_eq!(ids(&far), ["clean", "loud"]);

        let mut cover = vec![
            track("clean", "Without Me", "Eminem", 290),
            track("loud", "Without Me", "Some Cover Band", 290),
        ];
        prefer_tracks_with(&mut cover, true, explicit_set(&["loud"]));
        assert_eq!(ids(&cover), ["clean", "loud"]);
    }

    #[test]
    fn duration_window_is_five_seconds_inclusive() {
        let a = track("a", "T", "A", 200);
        assert!(same_song(&a, &track("b", "T", "A", 205)));
        assert!(!same_song(&a, &track("b", "T", "A", 206)));
        // Unknown duration (top-result cards) matches.
        assert!(same_song(&a, &track("b", "T", "A", 0)));
    }

    fn album(id: &str, title: &str, explicit: bool) -> DiscoverItem {
        album_by(id, title, "Album", explicit)
    }

    fn album_by(id: &str, title: &str, subtitle: &str, explicit: bool) -> DiscoverItem {
        DiscoverItem::Album {
            browse_id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            thumbnail: None,
            explicit,
        }
    }

    fn album_ids(items: &[DiscoverItem]) -> Vec<&str> {
        items
            .iter()
            .filter_map(|i| match i {
                DiscoverItem::Album { browse_id, .. } => Some(browse_id.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn collapse_keeps_explicit_album_when_both_exist() {
        let items = vec![
            album("clean", "The Eminem Show", false),
            album("other", "Recovery", false),
            album("loud", "The Eminem Show", true),
        ];
        let out = collapse_album_variants_with(items, true);
        assert_eq!(album_ids(&out), ["other", "loud"]);
    }

    #[test]
    fn collapse_keeps_clean_album_when_setting_off() {
        let items = vec![
            album("loud", "The Eminem Show", true),
            album("clean", "The Eminem Show (Clean)", false),
        ];
        let out = collapse_album_variants_with(items, false);
        assert_eq!(album_ids(&out), ["clean"]);
    }

    #[test]
    fn collapse_leaves_single_variants_and_same_kind_duplicates() {
        let items = vec![
            album("only_clean", "Kamikaze", false),
            album("a", "Relapse", true),
            album("b", "Relapse", true),
            album("deluxe", "Relapse (Deluxe)", false),
        ];
        let out = collapse_album_variants_with(items, true);
        assert_eq!(album_ids(&out), ["only_clean", "a", "b", "deluxe"]);
    }

    #[test]
    fn prefer_albums_ranks_preferred_variant_first_without_dropping() {
        let mut items = vec![
            album("clean", "The Eminem Show", false),
            album("loud", "The Eminem Show", true),
        ];
        prefer_albums_with(&mut items, true);
        assert_eq!(album_ids(&items), ["loud", "clean"]);
    }

    #[test]
    fn prefer_albums_does_not_swap_albums_of_different_artists() {
        let mut items = vec![
            album_by("abba", "Gold", "Album • ABBA • 1992", false),
            album_by("other", "Gold", "Album • Someone • 2020", true),
        ];
        prefer_albums_with(&mut items, true);
        assert_eq!(album_ids(&items), ["abba", "other"]);
    }

    #[test]
    fn marker_words_inside_other_qualifiers_are_kept() {
        assert_eq!(normalize_title("Song (Clean)"), normalize_title("Song"));
        assert_eq!(
            normalize_title("Song [Explicit Version]"),
            normalize_title("Song")
        );
        assert_eq!(
            normalize_title("Song (Dirty Edit)"),
            normalize_title("Song")
        );
        assert_ne!(
            normalize_title("Song (Clean Bandit Remix)"),
            normalize_title("Song")
        );
        assert_ne!(
            normalize_title("Song (Dirty Dancing Edit)"),
            normalize_title("Song")
        );
    }
}
