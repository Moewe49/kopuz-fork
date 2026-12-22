//! What genre an artist is, for mixes that are named after one.
//!
//! YouTube Music hands over an artist and a title and nothing else, so the
//! genre has to come from somewhere. Two sources were already in the app and
//! neither will do on its own:
//!
//! * The audio model's 400 styles. They describe sound, and several of them
//!   name an *origin* instead: K-pop, J-pop, Bollywood. Glossy western pop and
//!   glossy Korean pop sound alike to it, so mixes full of indie pop were
//!   titled "K-Pop". See [`reader::styles::is_origin`].
//! * Artist names, which say nothing about genre at all.
//!
//! So the genre is looked up per artist, once, and remembered
//! ([`ArtistGenres`]). This module holds the vocabulary: many spellings of a
//! tag go in, one display label out.

use std::collections::{BTreeMap, HashMap};

use scrobble::artist_tags::{self, ArtistSongs};

use serde::{Deserialize, Serialize};

/// One genre a mix can be named after.
#[derive(Debug, PartialEq, Eq)]
pub struct Genre {
    /// What the listener reads on the tile. Also the identity.
    pub label: &'static str,
    /// The neighbourhood it belongs to. Two genres of one family are related
    /// enough that a track of one is not out of place in a mix of the other.
    pub family: &'static str,
    /// Tag spellings that mean this genre, normalised (see [`normalise`]).
    aliases: &'static [&'static str],
}

macro_rules! genres {
    ($($family:literal: { $($label:literal => [$($alias:literal),* $(,)?]),* $(,)? }),* $(,)?) => {
        &[$($(Genre { label: $label, family: $family, aliases: &[$($alias),*] }),*),*]
    };
}

/// The vocabulary. Anything not in here (nationalities, decades, "seen live",
/// moods) is not a genre and is ignored.
pub const GENRES: &[Genre] = genres! {
    "Pop": {
        "Pop" => ["pop", "contemporary pop", "teen pop", "mainstream pop", "power pop",
                  "bubblegum pop", "progressive pop"],
        "Dance Pop" => ["dance pop", "electropop", "europop", "hi nrg", "dance and electronica"],
        "Synth-Pop" => ["synth pop", "synthpop", "electro pop", "new romantic"],
        "Alt-Pop" => ["alt pop", "alternative pop", "art pop", "dark pop", "baroque pop",
                      "experimental pop", "chamber pop", "sophisti pop", "left field pop",
                      "avant garde pop"],
        "Hyperpop" => ["hyperpop", "bubblegum bass", "pc music", "glitch pop", "digicore", "bubblegum bass music"],
        "Singer-Songwriter" => ["singer songwriter", "singer/songwriter", "acoustic pop"],
        "Soft Pop" => ["soft pop", "soft rock", "adult contemporary", "pop ballad", "ballad"],
    },
    "Indie": {
        "Indie" => ["indie", "indietronica", "indie electronic", "indie dance", "alternative dance"],
        "Indie Pop" => ["indie pop", "twee pop", "jangle pop", "noise pop"],
        "Bedroom Pop" => ["bedroom pop", "lo fi pop", "hypnagogic pop"],
        "Dream Pop" => ["dream pop", "ethereal wave", "slowcore", "sadcore", "ambient pop"],
        "Shoegaze" => ["shoegaze", "shoegazing", "nu gaze", "nugaze", "blackgaze"],
        "Indie Rock" => ["indie rock", "garage rock revival", "post punk revival", "slacker rock",
                         "lo fi", "lo fi indie", "alternative/indie rock"],
        "Indie Folk" => ["indie folk", "freak folk", "chamber folk", "folktronica"],
    },
    "Rock": {
        "Rock" => ["rock", "pop rock", "rock and roll", "rock & roll", "rock n roll", "arena rock"],
        "Alternative" => ["alternative", "alternative rock", "alt rock", "britpop", "alternative & indie",
                          "indie & alternative", "alternative/indie", "post britpop",
                          "adult alternative"],
        "Grunge" => ["grunge", "post grunge"],
        "Classic Rock" => ["classic rock", "blues rock", "hard rock", "southern rock", "folk rock",
                           "country rock", "glam rock", "heartland rock", "rockabilly"],
        "Psychedelic" => ["psychedelic", "psychedelic rock", "psychedelic pop", "neo psychedelia",
                          "acid rock", "space rock"],
        "Prog Rock" => ["progressive rock", "prog rock", "art rock", "krautrock", "math rock"],
        "Post-Rock" => ["post rock", "instrumental rock"],
        "Post-Punk & New Wave" => ["post punk", "new wave", "darkwave", "gothic rock", "goth",
                                   "coldwave", "cold wave", "minimal wave", "no wave", "gothic"],
    },
    "Punk": {
        "Punk" => ["punk", "punk rock", "garage punk", "riot grrrl", "garage rock", "hardcore punk",
                   "hardcore", "ska punk", "folk punk", "skate punk"],
        "Pop Punk" => ["pop punk", "easycore", "neon pop"],
        "Emo" => ["emo", "midwest emo", "screamo", "emo pop", "post hardcore", "emo rock"],
    },
    "Metal": {
        "Metal" => ["metal", "heavy metal", "thrash metal", "speed metal", "power metal",
                    "symphonic metal", "progressive metal", "gothic metal", "folk metal"],
        "Modern Metal" => ["nu metal", "metalcore", "alternative metal", "industrial metal", "djent",
                           "rap metal", "funk metal", "rap rock", "melodic metalcore"],
        "Extreme Metal" => ["death metal", "black metal", "doom metal", "deathcore", "grindcore",
                            "melodic death metal", "sludge metal", "stoner metal", "stoner rock"],
    },
    "Hip-Hop": {
        "Hip-Hop" => ["hip hop", "hiphop", "hip hop/rap", "rap", "rap/hip hop", "hip hop rap",
                      "underground hip hop", "alternative hip hop", "conscious hip hop",
                      "jazz rap", "boom bap", "gangsta rap", "west coast hip hop",
                      "east coast hip hop", "southern hip hop", "old school hip hop", "pop rap",
                      "abstract hip hop", "hardcore hip hop", "experimental hip hop"],
        "Trap" => ["trap", "trap (rap)", "drill", "uk drill", "mumble rap", "plugg", "rage"],
        "Cloud & Emo Rap" => ["cloud rap", "emo rap", "phonk", "lo fi hip hop", "soundcloud rap"],
        "German Rap" => ["german hip hop", "deutschrap", "deutscher hip hop", "german rap",
                         "deutsch rap"],
        "Grime" => ["grime", "uk hip hop", "british hip hop"],
    },
    "R&B & Soul": {
        "R&B" => ["r&b", "rnb", "r&b/soul", "rhythm and blues", "rhythm & blues",
                  "contemporary r&b", "new jack swing", "pop soul"],
        "Alt R&B" => ["alternative r&b", "alt r&b", "pbr&b", "indie r&b"],
        "Soul" => ["soul", "neo soul", "motown", "southern soul", "northern soul", "blue eyed soul",
                   "psychedelic soul", "smooth soul"],
        "Funk & Disco" => ["funk", "disco", "nu disco", "post disco", "boogie", "p funk",
                           "neo disco", "funk rock"],
    },
    "Electronic": {
        "Electronic" => ["electronic", "electronica", "electro", "edm", "dance", "idm",
                         "electroclash", "electronic/dance",
                         "future bass", "breakbeat", "big beat", "glitch", "leftfield"],
        "House" => ["house", "deep house", "tech house", "progressive house", "electro house",
                    "french house", "chicago house", "tropical house", "future house",
                    "slap house", "afro house", "bass house", "melodic house"],
        "Techno" => ["techno", "minimal techno", "detroit techno", "acid techno", "hard techno",
                     "industrial techno", "melodic techno", "dub techno", "minimal"],
        "Trance" => ["trance", "psytrance", "goa trance", "progressive trance", "uplifting trance",
                     "vocal trance", "eurodance", "eurotrance"],
        "Drum & Bass" => ["drum and bass", "drum & bass", "drum n bass", "dnb", "jungle",
                          "liquid drum and bass", "drill and bass", "jump up", "liquid funk", "neurofunk", "breakcore", "atmospheric drum and bass"],
        "Dubstep & Garage" => ["dubstep", "deep dubstep", "drumstep", "brostep", "uk garage", "2 step", "future garage",
                               "bass music", "uk bass", "riddim", "post dubstep"],
        "Hard Dance" => ["hardstyle", "gabber", "happy hardcore", "hardcore techno", "hard dance",
                         "frenchcore", "rawstyle"],
        "Synthwave" => ["synthwave", "retrowave", "vaporwave", "outrun", "chillwave", "darksynth"],
        "Industrial" => ["industrial", "ebm", "industrial rock", "aggrotech", "electro industrial",
                         "witch house"],
    },
    "Chill": {
        "Chill" => ["downtempo", "chillout", "chill out", "trip hop", "lounge", "chill", "chillhop"],
        "Ambient" => ["ambient", "dark ambient", "drone", "new age", "space ambient",
                      "ambient electronic"],
    },
    "Jazz & Blues": {
        "Jazz" => ["jazz", "jazz fusion", "smooth jazz", "vocal jazz", "bebop", "cool jazz",
                   "hard bop", "swing", "big band", "nu jazz", "acid jazz", "modal jazz",
                   "free jazz", "spiritual jazz", "contemporary jazz"],
        "Blues" => ["blues", "electric blues", "delta blues", "chicago blues", "country blues"],
    },
    "Classical": {
        "Classical" => ["classical", "western classical", "baroque", "opera", "romantic classical",
                        "orchestral", "choral", "symphony", "chamber music", "composer", "western classical composer"],
        "Modern Classical" => ["modern classical", "neoclassical", "neo classical", "minimalism",
                               "contemporary classical", "post minimalism", "solo piano"],
        "Soundtracks" => ["soundtrack", "film score", "score", "video game", "soundtracks", "film soundtrack",
                          "original score", "film soundtracks", "cinematic classical"],
    },
    "Folk & Country": {
        "Folk" => ["folk", "acoustic", "contemporary folk", "traditional folk", "folk pop",
                   "americana", "bluegrass", "celtic", "irish folk"],
        "Country" => ["country", "alt country", "alternative country", "country pop",
                      "outlaw country", "contemporary country", "honky tonk", "nashville sound", "classic country", "bro country"],
    },
    "Latin": {
        "Latin" => ["latin", "latin pop", "salsa", "bachata", "cumbia", "bolero", "corrido tumbado", "corridos tumbados",
                    "latin rock", "merengue", "musica mexicana", "regional mexicano", "tango",
                    "latin alternative"],
        "Reggaeton" => ["reggaeton", "latin trap", "trap latino", "urbano latino", "dembow", "latin urban"],
        "Brazilian" => ["bossa nova", "samba", "mpb", "funk carioca", "sertanejo", "baile funk"],
        "Flamenco" => ["flamenco", "nuevo flamenco", "flamenco pop"],
    },
    "Reggae": {
        "Reggae" => ["reggae", "roots reggae", "dub", "lovers rock", "ska", "rocksteady",
                     "reggae fusion"],
        "Dancehall" => ["dancehall", "ragga", "soca"],
    },
    "African": {
        "Afrobeats" => ["afrobeats", "afrobeat", "afropop", "amapiano", "afro pop", "highlife",
                        "afro fusion"],
    },
    // Named after a place. An artist is only ever put here because a person
    // tagged them so, never because of how a recording sounds.
    "Asian Pop": {
        "K-Pop" => ["k pop", "kpop", "4th gen k pop", "korean pop", "k r&b", "korean r&b", "k rap"],
        "J-Pop" => ["j pop", "jpop", "japanese pop", "city pop", "anime", "vocaloid", "utaite", "yakousei"],
        "J-Rock" => ["j rock", "jrock", "visual kei", "japanese rock"],
        "C-Pop" => ["c pop", "mandopop", "cantopop", "cpop"],
    },
    "Indian": {
        "Bollywood" => ["bollywood", "filmi", "hindi pop", "indian pop", "desi pop"],
    },
    "German": {
        "Schlager" => ["schlager", "volksmusik", "discofox"],
        "Neue Deutsche Welle" => ["neue deutsche welle", "ndw"],
        "Deutschpop" => ["deutschpop", "german pop", "neue neue deutsche welle"],
    },
};

/// Fold the spellings of a tag together: case, hyphens, underscores, spacing.
pub fn normalise(tag: &str) -> String {
    let lower = tag.to_lowercase().replace(['-', '_', '‐', '–'], " ");
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn alias_index() -> &'static HashMap<&'static str, &'static Genre> {
    static INDEX: std::sync::OnceLock<HashMap<&'static str, &'static Genre>> =
        std::sync::OnceLock::new();
    INDEX.get_or_init(|| {
        GENRES
            .iter()
            .flat_map(|g| g.aliases.iter().map(move |a| (*a, g)))
            .collect()
    })
}

/// Tags nobody could list in full, by their last word: there is no end to the
/// kinds of metal. Country names in front do no harm here, since the last word
/// still says what it is.
const BY_ENDING: &[(&str, &str)] = &[
    (" metal", "Metal"),
    (" hip hop", "Hip-Hop"),
    (" rap", "Hip-Hop"),
    (" house", "House"),
    (" techno", "Techno"),
    (" trance", "Trance"),
    (" drum and bass", "Drum & Bass"),
    (" jungle", "Drum & Bass"),
    (" dubstep", "Dubstep & Garage"),
    (" garage", "Dubstep & Garage"),
    (" jazz", "Jazz"),
    (" blues", "Blues"),
    (" soul", "Soul"),
    (" punk", "Punk"),
    (" folk", "Folk"),
    (" country", "Country"),
    (" reggae", "Reggae"),
    (" ambient", "Ambient"),
    (" rock", "Rock"),
];

/// The genre a tag means, or `None` when it is not one.
pub fn from_tag(tag: &str) -> Option<&'static Genre> {
    let mut tag = normalise(tag);
    if let Some(short) = tag.strip_suffix(" music") {
        tag = short.to_string();
    }
    alias_index().get(tag.as_str()).copied().or_else(|| {
        BY_ENDING
            .iter()
            .find(|(ending, _)| tag.ends_with(ending))
            .and_then(|(_, label)| by_label(label))
    })
}

/// The genre with this display label.
pub fn by_label(label: &str) -> Option<&'static Genre> {
    GENRES.iter().find(|g| g.label == label)
}

/// Families that belong to a place or a language. YouTube fills its home feed
/// with the charts of all of them, whoever is looking.
const REGIONAL: [&str; 5] = ["Asian Pop", "Indian", "Latin", "African", "German"];

/// Whether a title such as "K-Pop Hits 2026" announces a regional genre that
/// is not among the listener's `families`.
///
/// Regional ones only: suggesting jazz to somebody who plays none is what a
/// home feed is for, and "rock" or "house" in a title often means a rock or a
/// house.
pub fn announces_unplayed_region(
    title: &str,
    families: &std::collections::HashSet<&'static str>,
) -> bool {
    let cleaned: String = normalise(title)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let padded = format!(" {} ", cleaned.split_whitespace().collect::<Vec<_>>().join(" "));
    GENRES
        .iter()
        .filter(|g| REGIONAL.contains(&g.family) && !families.contains(g.family))
        .flat_map(|g| g.aliases)
        .any(|a| padded.contains(&format!(" {a} ")))
}

/// An artist's genres with their shares, strongest first. Shares sum to 1.
pub type Shares = Vec<(String, f32)>;

/// Genres kept per artist. A MusicBrainz page can carry a dozen stray tags;
/// past the first few they say more about the taggers than about the artist.
const MAX_GENRES: usize = 4;

/// Turn weighted tags into genre shares.
///
/// Umbrella words ("pop", "rock", "electronic") are discounted when the artist
/// also has something more precise: "indie pop, dream pop, pop" describes a
/// dream-pop act, and "Pop Mix" would tell the listener nothing.
pub fn shares_from_tags<'a>(tags: impl IntoIterator<Item = (&'a str, f32)>) -> Shares {
    let mut sum: BTreeMap<&'static str, f32> = BTreeMap::new();
    for (tag, weight) in tags {
        // Counts are votes; at zero and below the voters turned the tag down.
        if weight <= 0.0 {
            continue;
        }
        if let Some(genre) = from_tag(tag) {
            *sum.entry(genre.label).or_insert(0.0) += weight + 0.5;
        }
    }
    if sum.keys().any(|l| !is_umbrella(l)) {
        for (label, weight) in sum.iter_mut() {
            if is_umbrella(label) {
                *weight *= 0.4;
            }
        }
    }
    let mut out: Shares = sum.into_iter().map(|(l, w)| (l.to_string(), w)).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(MAX_GENRES);
    let total: f32 = out.iter().map(|(_, w)| w).sum();
    if total > 0.0 {
        out.iter_mut().for_each(|(_, w)| *w /= total);
    }
    out
}

/// Labels too broad to say much when something narrower is known.
pub fn is_umbrella(label: &str) -> bool {
    matches!(
        label,
        "Pop" | "Rock" | "Electronic" | "Alternative" | "Indie" | "Singer-Songwriter"
    )
}

/// How well an artist with these genres fits a mix of `label`, 0 to 1: the
/// share of that very genre, plus a part of its family's.
pub fn fit(shares: &Shares, label: &str) -> f32 {
    let family = by_label(label).map(|g| g.family);
    shares
        .iter()
        .map(|(l, w)| {
            if l == label {
                *w
            } else if family.is_some() && by_label(l).map(|g| g.family) == family {
                *w * 0.5
            } else {
                0.0
            }
        })
        .sum()
}

/// Remembered lookups, keyed by lowercased artist name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArtistGenres {
    #[serde(default)]
    artists: HashMap<String, Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// Empty when the lookup worked and nobody has tagged this artist.
    g: Shares,
    /// Unix seconds of the lookup.
    t: u64,
    /// Only ListenBrainz was asked, so the empty answer is worth one day.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    soon: bool,
}

/// An artist's genre does not change; the entry expires so that a wrong or
/// sparse answer gets corrected eventually.
const FOUND_TTL: u64 = 180 * 86_400;
/// New artists get tagged within weeks, so "nothing known" is worth less.
const UNKNOWN_TTL: u64 = 21 * 86_400;
/// An artist ListenBrainz has no tags for and iTunes was not asked about yet.
/// Asked again tomorrow, not on every rebuild of the same evening.
const RETRY_TTL: u64 = 86_400;
/// Entries kept. About 60 bytes each, so this is a file of a few hundred KB at
/// the very most.
const MAX_ENTRIES: usize = 4000;

impl ArtistGenres {
    fn key(artist: &str) -> String {
        scrobble::similar::clean_artist(artist).to_lowercase()
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Written through a temporary file, so a crash cannot leave half of it.
    pub fn save(&self, path: &std::path::Path) {
        let Ok(text) = serde_json::to_string(self) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, path))
            .is_err()
        {
            let _ = std::fs::remove_file(&tmp);
            tracing::warn!("could not record the artist genres");
        }
    }

    /// The artist's genres, or `None` when unknown or never looked up.
    pub fn get(&self, artist: &str) -> Option<&Shares> {
        self.artists
            .get(&Self::key(artist))
            .map(|e| &e.g)
            .filter(|g| !g.is_empty())
    }

    /// Whether this artist is worth a request now.
    pub fn needs_lookup(&self, artist: &str, now: u64) -> bool {
        let key = Self::key(artist);
        if key.is_empty() {
            return false;
        }
        self.artists.get(&key).is_none_or(|e| {
            let ttl = match (e.g.is_empty(), e.soon) {
                (false, _) => FOUND_TTL,
                (true, true) => RETRY_TTL,
                (true, false) => UNKNOWN_TTL,
            };
            now.saturating_sub(e.t) > ttl
        })
    }

    pub fn insert(&mut self, artist: &str, genres: Shares, now: u64) {
        self.put(artist, genres, now, false);
    }

    /// Remembers that ListenBrainz knows no tags, for a day.
    fn insert_retry(&mut self, artist: &str, now: u64) {
        self.put(artist, Shares::new(), now, true);
    }

    fn put(&mut self, artist: &str, genres: Shares, now: u64, soon: bool) {
        let key = Self::key(artist);
        if key.is_empty() {
            return;
        }
        if self.artists.len() >= MAX_ENTRIES
            && !self.artists.contains_key(&key)
            && let Some(oldest) = self
                .artists
                .iter()
                .min_by_key(|(k, e)| (e.t, k.as_str()))
                .map(|(k, _)| k.clone())
        {
            self.artists.remove(&oldest);
        }
        self.artists.insert(
            key,
            Entry {
                g: genres,
                t: now,
                soon,
            },
        );
    }

    pub fn len(&self) -> usize {
        self.artists.len()
    }

    pub fn is_empty(&self) -> bool {
        self.artists.is_empty()
    }
}

/// Look up the `artists` that are not known yet, at most `limit` of them.
///
/// The first `fallbacks` that ListenBrainz has no usable tags for are tried on
/// iTunes, one slow request each. An artist is only remembered as "genre
/// unknown" once both have been asked: the batch lookup is so cheap that asking
/// it again tomorrow costs less than being wrong for three weeks.
pub async fn resolve(
    artists: &[ArtistSongs],
    limit: usize,
    fallbacks: usize,
    cache: &mut ArtistGenres,
    now: u64,
) {
    let unknown: Vec<ArtistSongs> = artists
        .iter()
        .filter(|a| cache.needs_lookup(&a.artist, now))
        .take(limit)
        .cloned()
        .collect();
    if unknown.is_empty() {
        return;
    }
    let http = crate::ytmusic::innertube::http_client().clone();
    let tags = artist_tags::from_listenbrainz(&http, &unknown).await;
    let mut fallbacks = fallbacks;
    for (artist, tags) in unknown.iter().zip(tags) {
        if !record_listenbrainz(cache, &artist.artist, tags, fallbacks > 0, now) {
            continue;
        }
        fallbacks -= 1;
        // An error is a service that did not answer, not an answer.
        if let Ok(genre) = artist_tags::from_itunes(&http, artist).await {
            let shares = shares_from_tags(genre.as_deref().map(|g| (g, 1.0)));
            cache.insert(&artist.artist, shares, now);
        }
    }
}

/// Records one ListenBrainz answer. Returns whether iTunes should be asked.
///
/// No answer leaves the artist as it was, so neither an empty genre nor a
/// coarse iTunes one gets remembered for weeks because of an outage.
fn record_listenbrainz(
    cache: &mut ArtistGenres,
    artist: &str,
    answer: Result<Option<artist_tags::Tags>, ()>,
    may_fall_back: bool,
    now: u64,
) -> bool {
    let Ok(tags) = answer else {
        return false;
    };
    let tags = tags.unwrap_or_default();
    let shares = shares_from_tags(tags.iter().map(|(t, n)| (t.as_str(), *n)));
    if !shares.is_empty() {
        cache.insert(artist, shares, now);
        return false;
    }
    if !may_fall_back {
        cache.insert_retry(artist, now);
    }
    may_fall_back
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000_000;

    #[test]
    fn an_outage_is_not_remembered_and_does_not_ask_itunes() {
        let mut c = ArtistGenres::default();
        assert!(!record_listenbrainz(&mut c, "Band", Err(()), true, NOW));
        assert!(c.is_empty());
        assert!(c.needs_lookup("Band", NOW));
    }

    #[test]
    fn usable_tags_are_kept_for_months() {
        let mut c = ArtistGenres::default();
        let tags = Some(vec![("shoegaze".to_string(), 4.0)]);
        assert!(!record_listenbrainz(&mut c, "Band", Ok(tags), true, NOW));
        assert!(c.get("Band").is_some());
        assert!(!c.needs_lookup("Band", NOW + 30 * 86_400));
    }

    #[test]
    fn no_tags_asks_itunes_while_the_budget_lasts() {
        let mut c = ArtistGenres::default();
        // Tags that map to no genre count as none.
        let useless = Some(vec![("seen live".to_string(), 9.0)]);
        assert!(record_listenbrainz(&mut c, "Band", Ok(useless), true, NOW));
        assert!(c.is_empty(), "iTunes decides what is remembered");
    }

    #[test]
    fn no_tags_and_no_budget_waits_a_day_not_three_weeks() {
        let mut c = ArtistGenres::default();
        assert!(!record_listenbrainz(&mut c, "Band", Ok(None), false, NOW));
        assert!(!c.needs_lookup("Band", NOW + 3600), "asked again the same day");
        assert!(c.needs_lookup("Band", NOW + RETRY_TTL + 1));
    }

    #[test]
    fn an_old_file_without_the_retry_flag_still_loads() {
        let c: ArtistGenres =
            serde_json::from_str(r#"{"artists":{"band":{"g":[],"t":1000000000}}}"#).unwrap();
        assert!(!c.needs_lookup("Band", NOW + 2 * 86_400));
        assert!(c.needs_lookup("Band", NOW + UNKNOWN_TTL + 1));
    }

    #[test]
    fn every_alias_is_normalised_and_belongs_to_one_genre() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        let mut labels = std::collections::HashSet::new();
        for g in GENRES {
            assert!(labels.insert(g.label), "duplicate label {}", g.label);
            for a in g.aliases {
                assert_eq!(&normalise(a), a, "{a} is not in normalised form");
                if let Some(other) = seen.insert(a, g.label) {
                    panic!("{a} is claimed by both {other} and {}", g.label);
                }
            }
        }
    }

    #[test]
    fn spellings_of_one_genre_fold_together() {
        for tag in ["K-Pop", "kpop", "k pop", "K_POP"] {
            assert_eq!(from_tag(tag).map(|g| g.label), Some("K-Pop"), "{tag}");
        }
        assert_eq!(from_tag("Hip-Hop/Rap").map(|g| g.label), Some("Hip-Hop"));
        assert_eq!(from_tag("k-pop music").map(|g| g.label), Some("K-Pop"));
        assert_eq!(from_tag("Technical Groove Metal").map(|g| g.label), Some("Metal"));
        assert_eq!(from_tag("new jack swing").map(|g| g.label), Some("R&B"));
        assert_eq!(from_tag("baroque pop").map(|g| g.label), Some("Alt-Pop"));
        assert_eq!(from_tag("british"), None);
        assert_eq!(from_tag("seen live"), None);
        assert_eq!(from_tag("2010s"), None);
    }

    #[test]
    fn regional_charts_are_recognised_unless_the_listener_plays_them() {
        let indie = std::collections::HashSet::from(["Indie"]);
        let asian = std::collections::HashSet::from(["Indie", "Asian Pop"]);
        for title in ["K-Pop Hits 2026", "Best of KPop!", "KPop Demon Hunters"] {
            assert!(announces_unplayed_region(title, &indie), "{title}");
            assert!(!announces_unplayed_region(title, &asian), "{title}");
        }
        for title in ["Indie Pop Hits", "Jazz for Sleep", "Popcorn", "Animeals"] {
            assert!(!announces_unplayed_region(title, &indie), "{title}");
        }
    }

    #[test]
    fn a_precise_genre_beats_the_umbrella_above_it() {
        let g = shares_from_tags([("pop", 3.0), ("dream pop", 3.0), ("american", 9.0)]);
        assert_eq!(g[0].0, "Dream Pop");
        assert!((g.iter().map(|(_, w)| w).sum::<f32>() - 1.0).abs() < 1e-5);
        // With nothing narrower, the umbrella is the answer.
        assert_eq!(shares_from_tags([("pop", 3.0)])[0].0, "Pop");
        // A tag voted down is not a genre of this artist.
        assert!(shares_from_tags([("k-pop", -1.0)]).is_empty());
    }

    #[test]
    fn a_related_genre_fits_better_than_a_foreign_one() {
        let dreamy = shares_from_tags([("dream pop", 5.0)]);
        assert_eq!(fit(&dreamy, "Dream Pop"), 1.0);
        assert!(fit(&dreamy, "Shoegaze") > 0.0);
        assert_eq!(fit(&dreamy, "Metal"), 0.0);
        assert_eq!(fit(&dreamy, "K-Pop"), 0.0);
    }

    #[test]
    fn unknown_artists_are_retried_sooner_than_known_ones() {
        let mut c = ArtistGenres::default();
        assert!(c.needs_lookup("Clairo", 0));
        c.insert("Clairo - Topic", vec![("Bedroom Pop".into(), 1.0)], 1_000);
        c.insert("Nobody", Vec::new(), 1_000);
        // The channel suffix is not part of the name.
        assert!(c.get("clairo").is_some());
        assert!(c.get("Nobody").is_none());
        let month = 1_000 + 30 * 86_400;
        assert!(!c.needs_lookup("Clairo", month));
        assert!(c.needs_lookup("Nobody", month));
        assert!(!c.needs_lookup("  ", month));
    }
}
