//! Evaluates a [`SmartPlaylist`] against a track list.
//!
//! Pure: no clock (the caller passes `now`), no randomness (the caller passes
//! `seed`), no I/O. Track keys are `Track::path` as a lossy string, the same
//! key space as `AppConfig::play_history` and the favourites list.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use config::PlayRecord;
use config::smart_playlist::{
    MatchMode, NumberField, NumberOp, SmartPlaylist, SmartRule, SmartSort, TextField, TextOp,
};

use crate::models::{Album, Track};

pub const DAY_SECS: u64 = 24 * 60 * 60;

pub struct SmartInput<'a> {
    /// Candidate tracks in library order.
    pub tracks: &'a [Track],
    /// Albums for `tracks` (genre and year live here, joined on `album_id`).
    pub albums: &'a [Album],
    /// `AppConfig::play_history`, keyed by track key.
    pub history: &'a HashMap<String, PlayRecord>,
    /// Favourite track keys.
    pub favorites: &'a [String],
    /// Skip counts per track key (from the play log).
    pub skips: &'a HashMap<String, u64>,
    /// Current unix seconds.
    pub now: u64,
    /// Drives `SmartSort::Random`; the same seed gives the same order.
    pub seed: u64,
}

/// The tracks matching `playlist`, sorted and limited as it says.
pub fn evaluate(playlist: &SmartPlaylist, input: &SmartInput) -> Vec<Track> {
    // Built once: per-track linear scans would make large libraries slow.
    let albums: AlbumIndex = input.albums.iter().map(|a| (a.id.as_str(), a)).collect();
    let favorites: HashSet<&str> = input.favorites.iter().map(String::as_str).collect();
    let mut matched: Vec<Track> = Vec::new();
    for track in input.tracks {
        let key = track_key(track);
        let album = albums.get(track.album_id.as_str()).copied();
        let matches = match playlist.match_mode {
            MatchMode::All => playlist
                .rules
                .iter()
                .all(|rule| rule_matches(rule, track, album, &key, &favorites, input)),
            // An empty rule list matches everything in both modes.
            MatchMode::Any => {
                playlist.rules.is_empty()
                    || playlist
                        .rules
                        .iter()
                        .any(|rule| rule_matches(rule, track, album, &key, &favorites, input))
            }
        };
        if matches {
            matched.push(track.clone());
        }
    }

    sort_tracks(&mut matched, playlist.sort, &albums, input);

    if let Some(limit) = playlist.limit {
        matched.truncate(limit);
    }
    matched
}

fn track_key(track: &Track) -> String {
    track.path.to_string_lossy().into_owned()
}

type AlbumIndex<'a> = HashMap<&'a str, &'a Album>;

fn plays_of(key: &str, history: &HashMap<String, PlayRecord>) -> u64 {
    history.get(key).map_or(0, |r| r.plays)
}

fn last_played_of(key: &str, history: &HashMap<String, PlayRecord>) -> u64 {
    history.get(key).map_or(0, |r| r.last_played)
}

fn year_of(album: Option<&Album>) -> u64 {
    album.map_or(0, |a| u64::from(a.year))
}

fn rule_matches(
    rule: &SmartRule,
    track: &Track,
    album: Option<&Album>,
    key: &str,
    favorites: &HashSet<&str>,
    input: &SmartInput,
) -> bool {
    match rule {
        SmartRule::Text { field, op, value } => text_matches(*field, *op, value, track, album),
        SmartRule::Number { field, op, value } => {
            number_matches(*field, *op, *value, track, album, key, input)
        }
        SmartRule::PlayedWithinDays { days } => played_within(*days, key, input),
        SmartRule::NotPlayedForDays { days } => !played_within(*days, key, input),
        SmartRule::Favorite { is } => favorites.contains(key) == *is,
    }
}

/// The lowercased values a text field can produce for a track.
fn text_values(field: TextField, track: &Track, album: Option<&Album>) -> Vec<String> {
    match field {
        TextField::Title => vec![track.title.to_lowercase()],
        TextField::Artist => {
            let mut values = vec![track.artist.to_lowercase()];
            values.extend(track.artists.iter().map(|a| a.to_lowercase()));
            values
        }
        TextField::Album => vec![track.album.to_lowercase()],
        TextField::Genre => vec![album.map_or_else(String::new, |a| a.genre.to_lowercase())],
        TextField::Format => vec![track.format.to_lowercase()],
    }
}

fn text_matches(
    field: TextField,
    op: TextOp,
    value: &str,
    track: &Track,
    album: Option<&Album>,
) -> bool {
    let value = value.to_lowercase();
    let values = text_values(field, track, album);
    let one = |v: &str| match op {
        TextOp::Contains => v.contains(&value),
        TextOp::NotContains => !v.contains(&value),
        TextOp::Is => v == value,
        TextOp::IsNot => v != value,
        TextOp::StartsWith => v.starts_with(&value),
    };
    match op {
        // Positive ops: any of the (artist) values may match.
        TextOp::Contains | TextOp::Is | TextOp::StartsWith => values.iter().any(|v| one(v)),
        // Negative ops: every value must satisfy the condition.
        TextOp::NotContains | TextOp::IsNot => values.iter().all(|v| one(v)),
    }
}

fn number_matches(
    field: NumberField,
    op: NumberOp,
    value: u64,
    track: &Track,
    album: Option<&Album>,
    key: &str,
    input: &SmartInput,
) -> bool {
    let n = match field {
        NumberField::Year => {
            let year = year_of(album);
            if year == 0 {
                // Unknown year never matches any comparison.
                return false;
            }
            year
        }
        NumberField::DurationSecs => track.duration,
        NumberField::PlayCount => plays_of(key, input.history),
        NumberField::SkipCount => input.skips.get(key).copied().unwrap_or(0),
    };
    match op {
        NumberOp::Eq => n == value,
        NumberOp::NotEq => n != value,
        NumberOp::AtLeast => n >= value,
        NumberOp::AtMost => n <= value,
    }
}

fn played_within(days: u64, key: &str, input: &SmartInput) -> bool {
    input.history.get(key).is_some_and(|r| {
        r.last_played != 0 && input.now.saturating_sub(r.last_played) <= days * DAY_SECS
    })
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn sort_tracks(tracks: &mut [Track], sort: SmartSort, albums: &AlbumIndex, input: &SmartInput) {
    match sort {
        SmartSort::None => {}
        SmartSort::Title => tracks.sort_by_cached_key(|t| t.title.to_lowercase()),
        SmartSort::Artist => tracks.sort_by_cached_key(|t| t.artist.to_lowercase()),
        SmartSort::Album => tracks.sort_by(|a, b| {
            a.album
                .to_lowercase()
                .cmp(&b.album.to_lowercase())
                .then_with(|| a.disc_number.unwrap_or(0).cmp(&b.disc_number.unwrap_or(0)))
                .then_with(|| {
                    a.track_number
                        .unwrap_or(0)
                        .cmp(&b.track_number.unwrap_or(0))
                })
        }),
        SmartSort::YearDesc => tracks.sort_by(|a, b| {
            let ya = year_of(albums.get(a.album_id.as_str()).copied());
            let yb = year_of(albums.get(b.album_id.as_str()).copied());
            match (ya == 0, yb == 0) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => yb.cmp(&ya),
            }
        }),
        SmartSort::MostPlayed => tracks.sort_by(|a, b| {
            let pa = plays_of(&track_key(a), input.history);
            let pb = plays_of(&track_key(b), input.history);
            pb.cmp(&pa)
        }),
        SmartSort::LeastPlayed => tracks.sort_by(|a, b| {
            let pa = plays_of(&track_key(a), input.history);
            let pb = plays_of(&track_key(b), input.history);
            pa.cmp(&pb)
        }),
        SmartSort::RecentlyPlayed => tracks.sort_by(|a, b| {
            let la = last_played_of(&track_key(a), input.history);
            let lb = last_played_of(&track_key(b), input.history);
            lb.cmp(&la)
        }),
        SmartSort::LongestUnplayed => tracks.sort_by(|a, b| {
            let in_a = input.history.contains_key(&track_key(a));
            let in_b = input.history.contains_key(&track_key(b));
            // Tracks without a history entry come first, then oldest last_played.
            in_a.cmp(&in_b).then_with(|| {
                last_played_of(&track_key(a), input.history)
                    .cmp(&last_played_of(&track_key(b), input.history))
            })
        }),
        SmartSort::Random => tracks.sort_by_key(|t| {
            let mut bytes = input.seed.to_le_bytes().to_vec();
            bytes.extend_from_slice(track_key(t).as_bytes());
            fnv1a64(&bytes)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const NOW: u64 = 1_800_000_000;

    fn track(path: &str, title: &str, artist: &str, album_id: &str, dur: u64) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: album_id.into(),
            title: title.into(),
            artist: artist.into(),
            album: format!("Album {album_id}"),
            duration: dur,
            khz: 44_100,
            bitrate: 0,
            bit_depth: 0,
            format: "FLAC".into(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: vec![],
            replay_gain: Default::default(),
        }
    }

    fn album(id: &str, genre: &str, year: u16) -> Album {
        Album {
            id: id.into(),
            title: format!("Album {id}"),
            artist: String::new(),
            genre: genre.into(),
            year,
            cover_path: None,
            manual_cover: false,
        }
    }

    fn rec(plays: u64, days_ago: Option<u64>) -> PlayRecord {
        PlayRecord {
            title: String::new(),
            artist: String::new(),
            plays,
            last_played: days_ago.map_or(0, |d| NOW - d * DAY_SECS),
        }
    }

    fn pl(match_mode: MatchMode, rules: Vec<SmartRule>, sort: SmartSort) -> SmartPlaylist {
        SmartPlaylist {
            id: "smart-1".into(),
            name: "t".into(),
            match_mode,
            rules,
            sort,
            limit: None,
        }
    }

    struct Fixture {
        tracks: Vec<Track>,
        albums: Vec<Album>,
        history: HashMap<String, PlayRecord>,
        favorites: Vec<String>,
        skips: HashMap<String, u64>,
    }

    impl Fixture {
        fn new() -> Self {
            let mut t3 = track("/m/c.flac", "Gamma Ray", "Cee", "a2", 300);
            t3.artists = vec!["Cee".into(), "Dee Feat".into()];
            t3.format = "MP3".into();
            let tracks = vec![
                track("/m/a.flac", "Alpha", "Ann", "a1", 120),
                track("/m/b.flac", "beta blues", "Bob", "a1", 200),
                t3,
                track("/m/d.flac", "Delta", "ann", "a3", 60),
            ];
            let albums = vec![
                album("a1", "Jazz", 1965),
                album("a2", "Rock; Blues", 2001),
                album("a3", "", 0),
            ];
            let history = HashMap::from([
                ("/m/a.flac".to_string(), rec(10, Some(2))),
                ("/m/b.flac".to_string(), rec(3, Some(100))),
                ("/m/c.flac".to_string(), rec(1, None)),
            ]);
            let favorites = vec!["/m/b.flac".to_string()];
            let skips = HashMap::from([("/m/d.flac".to_string(), 4)]);
            Self {
                tracks,
                albums,
                history,
                favorites,
                skips,
            }
        }

        fn run(&self, playlist: &SmartPlaylist, seed: u64) -> Vec<String> {
            let input = SmartInput {
                tracks: &self.tracks,
                albums: &self.albums,
                history: &self.history,
                favorites: &self.favorites,
                skips: &self.skips,
                now: NOW,
                seed,
            };
            evaluate(playlist, &input)
                .into_iter()
                .map(|t| t.path.to_string_lossy().into_owned())
                .collect()
        }
    }

    fn text(field: TextField, op: TextOp, value: &str) -> SmartRule {
        SmartRule::Text {
            field,
            op,
            value: value.into(),
        }
    }

    fn num(field: NumberField, op: NumberOp, value: u64) -> SmartRule {
        SmartRule::Number { field, op, value }
    }

    const A: &str = "/m/a.flac";
    const B: &str = "/m/b.flac";
    const C: &str = "/m/c.flac";
    const D: &str = "/m/d.flac";

    #[test]
    fn no_rules_matches_everything_in_library_order() {
        let f = Fixture::new();
        assert_eq!(
            f.run(&pl(MatchMode::All, vec![], SmartSort::None), 0),
            [A, B, C, D]
        );
    }

    #[test]
    fn text_is_case_insensitive() {
        let f = Fixture::new();
        let r = vec![text(TextField::Artist, TextOp::Is, "ANN")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, D]);
        let r = vec![text(TextField::Title, TextOp::Contains, "BLUE")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [B]);
        let r = vec![text(TextField::Title, TextOp::StartsWith, "g")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [C]);
    }

    #[test]
    fn negative_text_ops() {
        let f = Fixture::new();
        let r = vec![text(TextField::Artist, TextOp::IsNot, "ann")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [B, C]);
        let r = vec![text(TextField::Title, TextOp::NotContains, "a")];
        // "beta blues" and "Gamma Ray" and "Alpha"/"Delta" all contain 'a'.
        assert!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0).is_empty());
    }

    #[test]
    fn artist_also_matches_secondary_artists() {
        let f = Fixture::new();
        let r = vec![text(TextField::Artist, TextOp::Is, "dee feat")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [C]);
        // IsNot must hold for the primary and every secondary artist.
        let r = vec![text(TextField::Artist, TextOp::IsNot, "dee feat")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, B, D]);
    }

    #[test]
    fn genre_and_format_come_from_album_and_track() {
        let f = Fixture::new();
        let r = vec![text(TextField::Genre, TextOp::Contains, "blues")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [C]);
        let r = vec![text(TextField::Genre, TextOp::Is, "jazz")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, B]);
        let r = vec![text(TextField::Format, TextOp::Is, "mp3")];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [C]);
    }

    #[test]
    fn number_rules() {
        let f = Fixture::new();
        let r = vec![num(NumberField::PlayCount, NumberOp::AtLeast, 3)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, B]);
        let r = vec![num(NumberField::PlayCount, NumberOp::Eq, 0)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [D]);
        let r = vec![num(NumberField::DurationSecs, NumberOp::AtMost, 120)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, D]);
        let r = vec![num(NumberField::SkipCount, NumberOp::AtLeast, 1)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [D]);
        let r = vec![num(NumberField::DurationSecs, NumberOp::NotEq, 200)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, C, D]);
    }

    #[test]
    fn unknown_year_never_matches() {
        let f = Fixture::new();
        let r = vec![num(NumberField::Year, NumberOp::AtMost, 2000)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, B]);
        let r = vec![num(NumberField::Year, NumberOp::NotEq, 1965)];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [C]);
    }

    #[test]
    fn played_within_and_not_played_for() {
        let f = Fixture::new();
        let r = vec![SmartRule::PlayedWithinDays { days: 30 }];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A]);
        // C has plays but no timestamp: treated as "not recently", D never played.
        let r = vec![SmartRule::NotPlayedForDays { days: 30 }];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [B, C, D]);
    }

    #[test]
    fn favorite_rule() {
        let f = Fixture::new();
        let r = vec![SmartRule::Favorite { is: true }];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [B]);
        let r = vec![SmartRule::Favorite { is: false }];
        assert_eq!(f.run(&pl(MatchMode::All, r, SmartSort::None), 0), [A, C, D]);
    }

    #[test]
    fn all_versus_any() {
        let f = Fixture::new();
        let rules = vec![
            text(TextField::Artist, TextOp::Is, "ann"),
            num(NumberField::PlayCount, NumberOp::AtLeast, 3),
        ];
        assert_eq!(
            f.run(&pl(MatchMode::All, rules.clone(), SmartSort::None), 0),
            [A]
        );
        assert_eq!(
            f.run(&pl(MatchMode::Any, rules, SmartSort::None), 0),
            [A, B, D]
        );
    }

    #[test]
    fn any_with_no_rules_still_matches_everything() {
        let f = Fixture::new();
        assert_eq!(
            f.run(&pl(MatchMode::Any, vec![], SmartSort::None), 0).len(),
            4
        );
    }

    #[test]
    fn sorts() {
        let f = Fixture::new();
        let run = |s| f.run(&pl(MatchMode::All, vec![], s), 0);
        assert_eq!(run(SmartSort::Title), [A, B, D, C]); // case-insensitive
        assert_eq!(run(SmartSort::MostPlayed), [A, B, C, D]);
        assert_eq!(run(SmartSort::LeastPlayed), [D, C, B, A]);
        assert_eq!(run(SmartSort::RecentlyPlayed), [A, B, C, D]);
        assert_eq!(run(SmartSort::LongestUnplayed), [D, C, B, A]);
        assert_eq!(run(SmartSort::YearDesc), [C, A, B, D]); // unknown year last, stable
    }

    #[test]
    fn album_sort_uses_disc_and_track_numbers() {
        let mut f = Fixture::new();
        f.tracks[0].disc_number = Some(2);
        f.tracks[0].track_number = Some(1);
        f.tracks[1].disc_number = Some(1);
        f.tracks[1].track_number = Some(5);
        let got = f.run(&pl(MatchMode::All, vec![], SmartSort::Album), 0);
        assert_eq!(got, [B, A, C, D]);
    }

    #[test]
    fn random_is_deterministic_per_seed_and_a_permutation() {
        let f = Fixture::new();
        let p = pl(MatchMode::All, vec![], SmartSort::Random);
        let a = f.run(&p, 7);
        assert_eq!(a, f.run(&p, 7));
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, [A, B, C, D]);
        let differs = (0..20).any(|s| f.run(&p, s) != a);
        assert!(differs, "different seeds should give different orders");
    }

    #[test]
    fn limit_applies_after_sort() {
        let f = Fixture::new();
        let mut p = pl(MatchMode::All, vec![], SmartSort::MostPlayed);
        p.limit = Some(2);
        assert_eq!(f.run(&p, 0), [A, B]);
        p.limit = Some(0);
        assert!(f.run(&p, 0).is_empty());
    }
}
