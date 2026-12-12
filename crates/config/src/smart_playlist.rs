//! Smart playlists: saved rule sets that are evaluated against the library
//! every time they are opened (see `reader::smart_playlist::evaluate`).
//!
//! Only the definition is stored, never the resulting track list, so a smart
//! playlist follows the library and listening history automatically.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartPlaylist {
    /// Stable id (`"smart-<unix millis>"`), used in routes and as map key.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub match_mode: MatchMode,
    /// An empty list matches every track.
    #[serde(default)]
    pub rules: Vec<SmartRule>,
    #[serde(default)]
    pub sort: SmartSort,
    /// Keep only the first `limit` tracks after sorting; `None` = all.
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchMode {
    /// Every rule must match.
    #[default]
    All,
    /// At least one rule must match.
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SmartRule {
    /// Case-insensitive text comparison.
    Text {
        field: TextField,
        op: TextOp,
        value: String,
    },
    /// Whole-number comparison.
    Number {
        field: NumberField,
        op: NumberOp,
        value: u64,
    },
    /// Played (completed play) within the last `days` days.
    PlayedWithinDays { days: u64 },
    /// Not played within the last `days` days; never-played tracks match.
    NotPlayedForDays { days: u64 },
    /// `true`: only favourites; `false`: only non-favourites.
    Favorite { is: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextField {
    Title,
    /// Matches `Track::artist` or any entry of `Track::artists`.
    Artist,
    Album,
    /// The genre of the track's album (`Album::genre`).
    Genre,
    /// Container/codec label, e.g. "FLAC".
    Format,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOp {
    Contains,
    NotContains,
    Is,
    IsNot,
    StartsWith,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberField {
    /// Album year; 0 = unknown, which never matches.
    Year,
    DurationSecs,
    /// Completed plays from `play_history`.
    PlayCount,
    /// Skips from the play log (`plays.jsonl`).
    SkipCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberOp {
    Eq,
    NotEq,
    AtLeast,
    AtMost,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartSort {
    /// Deterministic shuffle driven by the caller's seed.
    #[default]
    Random,
    Title,
    Artist,
    /// By album, then disc, then track number.
    Album,
    /// Newest first.
    YearDesc,
    MostPlayed,
    LeastPlayed,
    RecentlyPlayed,
    /// Never played first, then oldest `last_played`.
    LongestUnplayed,
    /// Library order as given.
    None,
}

/// Deserializes a list of smart playlists, skipping entries that do not parse
/// (unknown rule kind from a newer build, hand-edited JSON) instead of failing
/// the whole config, which would reset every setting to its default.
pub fn deserialize_lenient<'de, D>(deserializer: D) -> Result<Vec<SmartPlaylist>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(
            |value| match serde_json::from_value::<SmartPlaylist>(value) {
                Ok(playlist) => Some(playlist),
                Err(err) => {
                    eprintln!("[config] skipping unreadable smart playlist: {err}");
                    None
                }
            },
        )
        .collect())
}

#[cfg(test)]
mod lenient_tests {
    use super::*;

    #[derive(Deserialize)]
    struct Holder {
        #[serde(default, deserialize_with = "deserialize_lenient")]
        smart_playlists: Vec<SmartPlaylist>,
    }

    #[test]
    fn unknown_rule_kind_skips_only_that_playlist() {
        let json = r#"{"smart_playlists":[
            {"id":"smart-1","name":"ok"},
            {"id":"smart-2","name":"future","rules":[{"kind":"FromTheFuture"}]},
            {"id":"smart-3","name":"bad sort","sort":"Nope"}
        ]}"#;
        let holder: Holder = serde_json::from_str(json).unwrap();
        let ids: Vec<_> = holder
            .smart_playlists
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["smart-1"]);
    }

    #[test]
    fn missing_field_defaults_to_empty() {
        let holder: Holder = serde_json::from_str("{}").unwrap();
        assert!(holder.smart_playlists.is_empty());
    }
}
