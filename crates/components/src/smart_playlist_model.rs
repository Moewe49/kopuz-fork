//! Pure helpers behind the smart-playlist UI: the editable draft, rule-row
//! conversion, ids, and the plumbing that feeds `reader::smart_playlist`.
//!
//! No Dioxus here, so everything is unit-testable. The editor, the host and
//! the detail view only render these types and call these functions.

use std::collections::{HashMap, HashSet};

use config::smart_playlist::{
    MatchMode, NumberField, NumberOp, SmartPlaylist, SmartRule, SmartSort, TextField, TextOp,
};
use config::{AppConfig, MusicService, MusicSource};
use reader::smart_playlist::{SmartInput, evaluate};
use reader::{Album, FavoritesStore, Library, Track};

pub const ID_PREFIX: &str = "smart-";
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// Largest number a rule value or the limit may hold; anything above is
/// treated as a typo (and keeps `u64` arithmetic in the evaluator far from
/// overflow).
const MAX_VALUE: u64 = 10_000_000;

/// True when `id` names a smart playlist (the Playlists page routes on this).
pub fn is_smart_id(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

/// `"smart-<unix millis>"`.
pub fn id_for_millis(millis: u128) -> String {
    format!("{ID_PREFIX}{millis}")
}

pub fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// A fresh id that collides with none of `existing`. Two playlists created
/// within the same millisecond (e.g. duplicate-then-duplicate) still differ.
pub fn unique_id(existing: &[SmartPlaylist], mut millis: u128) -> String {
    while existing.iter().any(|p| p.id == id_for_millis(millis)) {
        millis += 1;
    }
    id_for_millis(millis)
}

/// A copy of `source` under a new id and `name`.
pub fn duplicate_of(
    source: &SmartPlaylist,
    existing: &[SmartPlaylist],
    name: String,
    millis: u128,
) -> SmartPlaylist {
    SmartPlaylist {
        id: unique_id(existing, millis),
        name,
        ..source.clone()
    }
}

// ---------------------------------------------------------------------------
// Rule rows
// ---------------------------------------------------------------------------

/// What a rule row is about. Flattens the field enums so one dropdown picks
/// the whole "kind" of rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Title,
    Artist,
    Album,
    Genre,
    Format,
    Year,
    Duration,
    PlayCount,
    SkipCount,
    PlayedWithin,
    NotPlayedFor,
    Favorite,
}

/// How a rule row edits its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleShape {
    Text,
    Number,
    Days,
    Flag,
}

impl RuleKind {
    pub const ALL: [RuleKind; 12] = [
        RuleKind::Title,
        RuleKind::Artist,
        RuleKind::Album,
        RuleKind::Genre,
        RuleKind::Format,
        RuleKind::Year,
        RuleKind::Duration,
        RuleKind::PlayCount,
        RuleKind::SkipCount,
        RuleKind::PlayedWithin,
        RuleKind::NotPlayedFor,
        RuleKind::Favorite,
    ];

    pub fn shape(self) -> RuleShape {
        match self {
            RuleKind::Title
            | RuleKind::Artist
            | RuleKind::Album
            | RuleKind::Genre
            | RuleKind::Format => RuleShape::Text,
            RuleKind::Year | RuleKind::Duration | RuleKind::PlayCount | RuleKind::SkipCount => {
                RuleShape::Number
            }
            RuleKind::PlayedWithin | RuleKind::NotPlayedFor => RuleShape::Days,
            RuleKind::Favorite => RuleShape::Flag,
        }
    }

    /// Stable id used as the `<option value>`.
    pub fn key(self) -> &'static str {
        match self {
            RuleKind::Title => "title",
            RuleKind::Artist => "artist",
            RuleKind::Album => "album",
            RuleKind::Genre => "genre",
            RuleKind::Format => "format",
            RuleKind::Year => "year",
            RuleKind::Duration => "duration",
            RuleKind::PlayCount => "play_count",
            RuleKind::SkipCount => "skip_count",
            RuleKind::PlayedWithin => "played_within",
            RuleKind::NotPlayedFor => "not_played_for",
            RuleKind::Favorite => "favorite",
        }
    }

    pub fn from_key(key: &str) -> Option<RuleKind> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn i18n_key(self) -> String {
        format!("smart_rule_{}", self.key())
    }
}

pub const TEXT_OPS: [TextOp; 5] = [
    TextOp::Contains,
    TextOp::NotContains,
    TextOp::Is,
    TextOp::IsNot,
    TextOp::StartsWith,
];

pub const NUMBER_OPS: [NumberOp; 4] = [
    NumberOp::AtLeast,
    NumberOp::AtMost,
    NumberOp::Eq,
    NumberOp::NotEq,
];

pub const SORTS: [SmartSort; 10] = [
    SmartSort::Random,
    SmartSort::Title,
    SmartSort::Artist,
    SmartSort::Album,
    SmartSort::YearDesc,
    SmartSort::MostPlayed,
    SmartSort::LeastPlayed,
    SmartSort::RecentlyPlayed,
    SmartSort::LongestUnplayed,
    SmartSort::None,
];

pub fn text_op_key(op: TextOp) -> &'static str {
    match op {
        TextOp::Contains => "contains",
        TextOp::NotContains => "not_contains",
        TextOp::Is => "is",
        TextOp::IsNot => "is_not",
        TextOp::StartsWith => "starts_with",
    }
}

pub fn text_op_from_key(key: &str) -> Option<TextOp> {
    TEXT_OPS.into_iter().find(|o| text_op_key(*o) == key)
}

pub fn number_op_key(op: NumberOp) -> &'static str {
    match op {
        NumberOp::Eq => "eq",
        NumberOp::NotEq => "not_eq",
        NumberOp::AtLeast => "at_least",
        NumberOp::AtMost => "at_most",
    }
}

pub fn number_op_from_key(key: &str) -> Option<NumberOp> {
    NUMBER_OPS.into_iter().find(|o| number_op_key(*o) == key)
}

pub fn sort_key(sort: SmartSort) -> &'static str {
    match sort {
        SmartSort::Random => "random",
        SmartSort::Title => "title",
        SmartSort::Artist => "artist",
        SmartSort::Album => "album",
        SmartSort::YearDesc => "year_desc",
        SmartSort::MostPlayed => "most_played",
        SmartSort::LeastPlayed => "least_played",
        SmartSort::RecentlyPlayed => "recently_played",
        SmartSort::LongestUnplayed => "longest_unplayed",
        SmartSort::None => "none",
    }
}

pub fn sort_from_key(key: &str) -> Option<SmartSort> {
    SORTS.into_iter().find(|s| sort_key(*s) == key)
}

pub fn match_mode_key(mode: MatchMode) -> &'static str {
    match mode {
        MatchMode::All => "all",
        MatchMode::Any => "any",
    }
}

/// One editable rule row. Values stay strings while typing; [`Self::to_rule`]
/// parses them.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleDraft {
    pub kind: RuleKind,
    pub text_op: TextOp,
    pub number_op: NumberOp,
    /// Text, number or day count, depending on `kind.shape()`.
    pub value: String,
    /// For `Favorite`: `true` = only favourites.
    pub flag: bool,
}

impl RuleDraft {
    /// A new row of `kind` with sensible defaults.
    pub fn new(kind: RuleKind) -> Self {
        Self {
            kind,
            text_op: TextOp::Contains,
            number_op: NumberOp::AtLeast,
            value: String::new(),
            flag: true,
        }
    }

    /// Switch the kind, keeping what still makes sense: the value survives a
    /// change inside the same shape (e.g. Title → Artist), otherwise resets.
    pub fn with_kind(&self, kind: RuleKind) -> Self {
        let mut next = Self::new(kind);
        next.text_op = self.text_op;
        next.number_op = self.number_op;
        next.flag = self.flag;
        if kind.shape() == self.kind.shape() {
            next.value = self.value.clone();
        }
        next
    }

    pub fn from_rule(rule: &SmartRule) -> Self {
        match rule {
            SmartRule::Text { field, op, value } => Self {
                text_op: *op,
                value: value.clone(),
                ..Self::new(match field {
                    TextField::Title => RuleKind::Title,
                    TextField::Artist => RuleKind::Artist,
                    TextField::Album => RuleKind::Album,
                    TextField::Genre => RuleKind::Genre,
                    TextField::Format => RuleKind::Format,
                })
            },
            SmartRule::Number { field, op, value } => Self {
                number_op: *op,
                value: match field {
                    NumberField::DurationSecs => format_duration_value(*value),
                    _ => value.to_string(),
                },
                ..Self::new(match field {
                    NumberField::Year => RuleKind::Year,
                    NumberField::DurationSecs => RuleKind::Duration,
                    NumberField::PlayCount => RuleKind::PlayCount,
                    NumberField::SkipCount => RuleKind::SkipCount,
                })
            },
            SmartRule::PlayedWithinDays { days } => Self {
                value: days.to_string(),
                ..Self::new(RuleKind::PlayedWithin)
            },
            SmartRule::NotPlayedForDays { days } => Self {
                value: days.to_string(),
                ..Self::new(RuleKind::NotPlayedFor)
            },
            SmartRule::Favorite { is } => Self {
                flag: *is,
                ..Self::new(RuleKind::Favorite)
            },
        }
    }

    /// The finished rule, or `None` while the row is incomplete (empty text,
    /// number that does not parse or is absurdly large).
    pub fn to_rule(&self) -> Option<SmartRule> {
        let value = self.value.trim();
        let number = || value.parse::<u64>().ok().filter(|n| *n <= MAX_VALUE);
        Some(match self.kind {
            RuleKind::Title => text_rule(TextField::Title, self.text_op, value)?,
            RuleKind::Artist => text_rule(TextField::Artist, self.text_op, value)?,
            RuleKind::Album => text_rule(TextField::Album, self.text_op, value)?,
            RuleKind::Genre => text_rule(TextField::Genre, self.text_op, value)?,
            RuleKind::Format => text_rule(TextField::Format, self.text_op, value)?,
            RuleKind::Year => number_rule(NumberField::Year, self.number_op, number()?),
            RuleKind::Duration => number_rule(NumberField::DurationSecs, self.number_op, parse_duration_value(value)?),
            RuleKind::PlayCount => number_rule(NumberField::PlayCount, self.number_op, number()?),
            RuleKind::SkipCount => number_rule(NumberField::SkipCount, self.number_op, number()?),
            RuleKind::PlayedWithin => SmartRule::PlayedWithinDays { days: number()? },
            RuleKind::NotPlayedFor => SmartRule::NotPlayedForDays { days: number()? },
            RuleKind::Favorite => SmartRule::Favorite { is: self.flag },
        })
    }
}

fn text_rule(field: TextField, op: TextOp, value: &str) -> Option<SmartRule> {
    (!value.is_empty()).then(|| SmartRule::Text {
        field,
        op,
        value: value.to_string(),
    })
}

fn number_rule(field: NumberField, op: NumberOp, value: u64) -> SmartRule {
    SmartRule::Number { field, op, value }
}

// ---------------------------------------------------------------------------
// Whole-playlist draft
// ---------------------------------------------------------------------------

/// Why a draft cannot be saved yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftError {
    EmptyName,
    /// This many rule rows are incomplete.
    IncompleteRules(usize),
    BadLimit,
}

/// The editor's working copy of a smart playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    /// `Some` when editing an existing playlist.
    pub id: Option<String>,
    pub name: String,
    pub match_mode: MatchMode,
    pub rules: Vec<RuleDraft>,
    pub sort: SmartSort,
    /// Empty = no limit.
    pub limit: String,
}

impl Draft {
    pub fn blank() -> Self {
        Self {
            id: None,
            name: String::new(),
            match_mode: MatchMode::All,
            rules: Vec::new(),
            sort: SmartSort::Random,
            limit: String::new(),
        }
    }

    pub fn from_playlist(p: &SmartPlaylist) -> Self {
        Self {
            id: Some(p.id.clone()),
            name: p.name.clone(),
            match_mode: p.match_mode,
            rules: p.rules.iter().map(RuleDraft::from_rule).collect(),
            sort: p.sort,
            limit: p.limit.map(|n| n.to_string()).unwrap_or_default(),
        }
    }

    pub fn incomplete_rules(&self) -> usize {
        self.rules.iter().filter(|r| r.to_rule().is_none()).count()
    }

    /// `Ok(None)` = no limit; `Err` = the text is not a usable limit.
    fn parsed_limit(&self) -> Result<Option<usize>, DraftError> {
        let text = self.limit.trim();
        if text.is_empty() {
            return Ok(None);
        }
        match text.parse::<u64>() {
            Ok(n) if (1..=MAX_VALUE).contains(&n) => Ok(Some(n as usize)),
            _ => Err(DraftError::BadLimit),
        }
    }

    /// The playlist for the live preview: incomplete rows are skipped and an
    /// unusable limit is ignored, so the count is always shown.
    pub fn preview(&self) -> SmartPlaylist {
        SmartPlaylist {
            id: self.id.clone().unwrap_or_default(),
            name: self.name.trim().to_string(),
            match_mode: self.match_mode,
            rules: self.rules.iter().filter_map(RuleDraft::to_rule).collect(),
            sort: self.sort,
            limit: self.parsed_limit().ok().flatten(),
        }
    }

    /// The finished playlist. `new_id` is used when the draft has no id yet.
    pub fn build(&self, new_id: impl FnOnce() -> String) -> Result<SmartPlaylist, DraftError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(DraftError::EmptyName);
        }
        let incomplete = self.incomplete_rules();
        if incomplete > 0 {
            return Err(DraftError::IncompleteRules(incomplete));
        }
        let limit = self.parsed_limit()?;
        Ok(SmartPlaylist {
            id: self.id.clone().unwrap_or_else(new_id),
            name: name.to_string(),
            match_mode: self.match_mode,
            rules: self.rules.iter().filter_map(RuleDraft::to_rule).collect(),
            sort: self.sort,
            limit,
        })
    }
}

// ---------------------------------------------------------------------------
// Evaluation plumbing
// ---------------------------------------------------------------------------

/// Which library a smart playlist runs against in the current mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibrarySource {
    Local,
    /// Jellyfin / Subsonic library list.
    Server,
    /// YouTube Music has no complete library list to filter.
    Unsupported,
}

pub fn library_source(conf: &AppConfig) -> LibrarySource {
    match conf.active_source {
        MusicSource::Local => LibrarySource::Local,
        MusicSource::Server => match conf.server.as_ref().map(|s| s.service) {
            Some(MusicService::YtMusic) => LibrarySource::Unsupported,
            _ => LibrarySource::Server,
        },
    }
}

/// The track and album lists of the active source.
pub fn source_lists(lib: &Library, source: LibrarySource) -> (&[Track], &[Album]) {
    match source {
        LibrarySource::Local => (&lib.tracks, &lib.albums),
        LibrarySource::Server => (&lib.jellyfin_tracks, &lib.jellyfin_albums),
        LibrarySource::Unsupported => (&[], &[]),
    }
}

/// Server id inside a `jellyfin:<id>` / `subsonic:<id>` / `ytmusic:<id>` path.
fn server_track_id(path: &str) -> Option<&str> {
    let mut parts = path.split(':');
    let prefix = parts.next()?;
    let id = parts.next()?;
    matches!(prefix, "jellyfin" | "subsonic" | "ytmusic").then_some(id)
}

/// Favourite keys in the evaluator's key space (`Track::path` as a string).
/// Local favourites are stored as paths already; server favourites are bare
/// ids, so they are mapped to the paths of the library tracks that carry them.
pub fn favorite_keys(
    source: LibrarySource,
    tracks: &[Track],
    favs: &FavoritesStore,
) -> Vec<String> {
    match source {
        LibrarySource::Local => favs
            .local_favorites
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect(),
        LibrarySource::Server => {
            let ids: HashSet<&str> = favs.jellyfin_favorites.iter().map(String::as_str).collect();
            tracks
                .iter()
                .filter_map(|t| {
                    let path = t.path.to_string_lossy();
                    server_track_id(&path)
                        .is_some_and(|id| ids.contains(id))
                        .then(|| path.to_string())
                })
                .collect()
        }
        LibrarySource::Unsupported => Vec::new(),
    }
}

/// Skips per track key from the play log's skip entries.
pub fn skip_counts<'a>(ids: impl IntoIterator<Item = &'a str>) -> HashMap<String, u64> {
    let mut counts = HashMap::new();
    for id in ids {
        *counts.entry(id.to_string()).or_insert(0) += 1;
    }
    counts
}

/// Load the skip counts from `plays.jsonl`. Blocking; call off the UI thread.
pub fn load_skip_counts() -> HashMap<String, u64> {
    let Some(path) = config::plays::log_path() else {
        return HashMap::new();
    };
    let log = config::plays::load_log(&path);
    skip_counts(log.skips.iter().map(|s| s.id.as_str()))
}

/// Seed for `SmartSort::Random`: the day number, so the order is stable
/// within a day and rotates between days (like "For You").
pub fn day_seed(now: u64) -> u64 {
    now / SECONDS_PER_DAY
}

/// Evaluate `playlist` against the active source's library.
pub fn evaluate_playlist(
    playlist: &SmartPlaylist,
    lib: &Library,
    conf: &AppConfig,
    favs: &FavoritesStore,
    skips: &HashMap<String, u64>,
) -> Vec<Track> {
    let source = library_source(conf);
    let (tracks, albums) = source_lists(lib, source);
    if tracks.is_empty() {
        return Vec::new();
    }
    let favorites = favorite_keys(source, tracks, favs);
    let now = config::plays::now_secs();
    evaluate(
        playlist,
        &SmartInput {
            tracks,
            albums,
            history: &conf.play_history,
            favorites: &favorites,
            skips,
            now,
            seed: day_seed(now),
        },
    )
}

/// Duration rule value as shown in the editor: `m:ss` (e.g. `3:05`).
pub fn format_duration_value(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Parses the editor's duration field: `m:ss` (seconds 00–59) or a bare
/// number meaning whole minutes. Surrounding spaces are ignored. Returns
/// seconds, or `None` for anything else (empty, negative, `1:60`, `1:5x`,
/// `:30`, `2:`), and for results above `MAX_VALUE`.
pub fn parse_duration_value(text: &str) -> Option<u64> {
    let text = text.trim();
    let (mins, secs_part) = match text.split_once(':') {
        Some((mins, secs)) => (mins, Some(secs)),
        None => (text, None),
    };
    let secs = match secs_part {
        Some(secs) => {
            if secs.len() != 2 || !secs.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let secs: u64 = secs.parse().ok()?;
            if secs > 59 {
                return None;
            }
            secs
        }
        None => 0,
    };
    let total = mins
        .parse::<u64>()
        .ok()?
        .checked_mul(60)?
        .checked_add(secs)?;
    (total <= MAX_VALUE).then_some(total)
}

#[cfg(test)]
mod duration_value_tests {
    use super::*;

    #[test]
    fn formats_minutes_and_padded_seconds() {
        assert_eq!(format_duration_value(0), "0:00");
        assert_eq!(format_duration_value(7), "0:07");
        assert_eq!(format_duration_value(185), "3:05");
        assert_eq!(format_duration_value(3_600), "60:00");
    }

    #[test]
    fn parses_m_ss_and_bare_minutes() {
        assert_eq!(parse_duration_value("3:05"), Some(185));
        assert_eq!(parse_duration_value(" 0:07 "), Some(7));
        assert_eq!(parse_duration_value("4"), Some(240));
        assert_eq!(parse_duration_value("0"), Some(0));
        assert_eq!(parse_duration_value("10:00"), Some(600));
    }

    #[test]
    fn rejects_malformed() {
        for bad in ["", " ", "-1", "1:60", "1:5x", ":30", "2:", "1:2:3", "abc", "1.5"] {
            assert_eq!(parse_duration_value(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn rejects_huge() {
        assert_eq!(parse_duration_value("99999999"), None);
    }

    #[test]
    fn round_trips() {
        for secs in [0, 7, 59, 60, 185, 7_200] {
            assert_eq!(parse_duration_value(&format_duration_value(secs)), Some(secs));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample() -> SmartPlaylist {
        SmartPlaylist {
            id: "smart-1".into(),
            name: "Forgotten favourites".into(),
            match_mode: MatchMode::All,
            rules: vec![
                SmartRule::NotPlayedForDays { days: 30 },
                SmartRule::Number {
                    field: NumberField::PlayCount,
                    op: NumberOp::AtLeast,
                    value: 3,
                },
                SmartRule::Text {
                    field: TextField::Artist,
                    op: TextOp::StartsWith,
                    value: "The".into(),
                },
                SmartRule::PlayedWithinDays { days: 7 },
                SmartRule::Favorite { is: false },
            ],
            sort: SmartSort::LongestUnplayed,
            limit: Some(50),
        }
    }

    fn track(path: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: "a".into(),
            title: "t".into(),
            artist: "x".into(),
            album: "A".into(),
            duration: 1,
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

    #[test]
    fn every_rule_round_trips_through_its_draft_row() {
        for rule in sample().rules {
            assert_eq!(RuleDraft::from_rule(&rule).to_rule(), Some(rule));
        }
    }

    #[test]
    fn every_text_and_number_field_round_trips() {
        for field in [
            TextField::Title,
            TextField::Artist,
            TextField::Album,
            TextField::Genre,
            TextField::Format,
        ] {
            for op in TEXT_OPS {
                let rule = SmartRule::Text {
                    field,
                    op,
                    value: "x".into(),
                };
                assert_eq!(RuleDraft::from_rule(&rule).to_rule(), Some(rule));
            }
        }
        for field in [
            NumberField::Year,
            NumberField::DurationSecs,
            NumberField::PlayCount,
            NumberField::SkipCount,
        ] {
            for op in NUMBER_OPS {
                let rule = SmartRule::Number {
                    field,
                    op,
                    value: 7,
                };
                assert_eq!(RuleDraft::from_rule(&rule).to_rule(), Some(rule));
            }
        }
    }

    #[test]
    fn empty_text_and_bad_numbers_are_incomplete() {
        assert_eq!(RuleDraft::new(RuleKind::Title).to_rule(), None);
        let mut r = RuleDraft::new(RuleKind::Title);
        r.value = "   ".into();
        assert_eq!(r.to_rule(), None);
        for bad in ["", "abc", "-3", "1.5", "99999999999"] {
            let mut r = RuleDraft::new(RuleKind::PlayCount);
            r.value = bad.into();
            assert_eq!(r.to_rule(), None, "{bad:?}");
        }
        // A favourite rule needs no value.
        assert!(RuleDraft::new(RuleKind::Favorite).to_rule().is_some());
    }

    #[test]
    fn text_values_are_trimmed() {
        let mut r = RuleDraft::new(RuleKind::Genre);
        r.value = "  Jazz ".into();
        assert_eq!(
            r.to_rule(),
            Some(SmartRule::Text {
                field: TextField::Genre,
                op: TextOp::Contains,
                value: "Jazz".into()
            })
        );
    }

    #[test]
    fn changing_kind_keeps_the_value_only_within_a_shape() {
        let mut r = RuleDraft::new(RuleKind::Title);
        r.value = "abc".into();
        assert_eq!(r.with_kind(RuleKind::Artist).value, "abc");
        assert_eq!(r.with_kind(RuleKind::Year).value, "");
        let mut n = RuleDraft::new(RuleKind::Year);
        n.value = "2000".into();
        assert_eq!(n.with_kind(RuleKind::PlayCount).value, "2000");
    }

    #[test]
    fn keys_round_trip() {
        for k in RuleKind::ALL {
            assert_eq!(RuleKind::from_key(k.key()), Some(k));
        }
        for o in TEXT_OPS {
            assert_eq!(text_op_from_key(text_op_key(o)), Some(o));
        }
        for o in NUMBER_OPS {
            assert_eq!(number_op_from_key(number_op_key(o)), Some(o));
        }
        for s in SORTS {
            assert_eq!(sort_from_key(sort_key(s)), Some(s));
        }
        assert_eq!(RuleKind::from_key("nope"), None);
    }

    #[test]
    fn draft_round_trips_a_playlist() {
        let p = sample();
        let back = Draft::from_playlist(&p).build(|| unreachable!()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn draft_validation() {
        let mut d = Draft::blank();
        assert_eq!(d.build(|| "smart-9".into()), Err(DraftError::EmptyName));
        d.name = "  Mix ".into();
        d.rules.push(RuleDraft::new(RuleKind::Title));
        assert_eq!(
            d.build(|| "smart-9".into()),
            Err(DraftError::IncompleteRules(1))
        );
        d.rules.clear();
        d.limit = "0".into();
        assert_eq!(d.build(|| "smart-9".into()), Err(DraftError::BadLimit));
        d.limit = "abc".into();
        assert_eq!(d.build(|| "smart-9".into()), Err(DraftError::BadLimit));
        d.limit = " 25 ".into();
        let p = d.build(|| "smart-9".into()).unwrap();
        assert_eq!(p.id, "smart-9");
        assert_eq!(p.name, "Mix");
        assert_eq!(p.limit, Some(25));
        assert!(p.rules.is_empty());
    }

    #[test]
    fn editing_keeps_the_id_and_preview_skips_incomplete_rows() {
        let mut d = Draft::from_playlist(&sample());
        d.rules.push(RuleDraft::new(RuleKind::Album));
        d.limit = "nope".into();
        let preview = d.preview();
        assert_eq!(preview.id, "smart-1");
        assert_eq!(preview.rules.len(), 5, "incomplete row left out");
        assert_eq!(preview.limit, None, "bad limit ignored in the preview");
        d.rules.pop();
        d.limit = "10".into();
        assert_eq!(d.build(|| "other".into()).unwrap().id, "smart-1");
    }

    #[test]
    fn ids_are_prefixed_and_unique() {
        assert_eq!(id_for_millis(1700), "smart-1700");
        assert!(is_smart_id("smart-1700"));
        assert!(!is_smart_id("c1d2e3"));
        let existing = vec![
            SmartPlaylist {
                id: "smart-5".into(),
                ..sample()
            },
            SmartPlaylist {
                id: "smart-6".into(),
                ..sample()
            },
        ];
        assert_eq!(unique_id(&existing, 4), "smart-4");
        assert_eq!(unique_id(&existing, 5), "smart-7");
    }

    #[test]
    fn duplicate_gets_new_id_and_name_but_same_rules() {
        let src = sample();
        let copy = duplicate_of(&src, std::slice::from_ref(&src), "Copy".into(), 1);
        assert_ne!(copy.id, src.id);
        assert_eq!(copy.name, "Copy");
        assert_eq!(copy.rules, src.rules);
        assert_eq!(copy.sort, src.sort);
        assert_eq!(copy.limit, src.limit);
    }

    #[test]
    fn local_favorites_are_paths_server_favorites_map_ids_to_paths() {
        let favs = FavoritesStore {
            local_favorites: vec![PathBuf::from("/m/a.flac")],
            jellyfin_favorites: vec!["abc".into(), "zzz".into()],
        };
        let tracks = vec![
            track("jellyfin:abc:item"),
            track("subsonic:other:item"),
            track("/m/a.flac"),
        ];
        assert_eq!(
            favorite_keys(LibrarySource::Local, &tracks, &favs),
            vec!["/m/a.flac".to_string()]
        );
        assert_eq!(
            favorite_keys(LibrarySource::Server, &tracks, &favs),
            vec!["jellyfin:abc:item".to_string()]
        );
        assert!(favorite_keys(LibrarySource::Unsupported, &tracks, &favs).is_empty());
    }

    #[test]
    fn skip_counts_count_per_key() {
        let c = skip_counts(["a", "b", "a", "a"]);
        assert_eq!(c.get("a"), Some(&3));
        assert_eq!(c.get("b"), Some(&1));
        assert_eq!(c.get("c"), None);
    }

    #[test]
    fn seed_is_the_day_number() {
        assert_eq!(day_seed(0), 0);
        assert_eq!(day_seed(86_399), 0);
        assert_eq!(day_seed(86_400), 1);
    }

    #[test]
    fn source_lists_pick_the_right_library() {
        let mut lib = Library::default();
        lib.tracks.push(track("/m/a.flac"));
        lib.jellyfin_tracks.push(track("jellyfin:1:x"));
        lib.jellyfin_tracks.push(track("jellyfin:2:x"));
        assert_eq!(source_lists(&lib, LibrarySource::Local).0.len(), 1);
        assert_eq!(source_lists(&lib, LibrarySource::Server).0.len(), 2);
        assert!(source_lists(&lib, LibrarySource::Unsupported).0.is_empty());
    }

    /// Every key the dropdowns build dynamically must exist in the shipped
    /// locales (en is the fallback for the rest, de is maintained by hand).
    #[test]
    fn dynamic_i18n_keys_exist_in_en_and_de() {
        let mut keys: Vec<String> = RuleKind::ALL.iter().map(|k| k.i18n_key()).collect();
        keys.extend(
            TEXT_OPS
                .iter()
                .map(|o| format!("smart_op_{}", text_op_key(*o))),
        );
        keys.extend(
            NUMBER_OPS
                .iter()
                .map(|o| format!("smart_op_{}", number_op_key(*o))),
        );
        keys.extend(SORTS.iter().map(|s| format!("smart_sort_{}", sort_key(*s))));
        for (name, text) in [
            ("en", include_str!("../../../locales/en.ftl")),
            ("de", include_str!("../../../locales/de.ftl")),
        ] {
            for key in &keys {
                let defined = text
                    .lines()
                    .any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
                assert!(defined, "{name}.ftl lacks {key}");
            }
        }
    }
}
