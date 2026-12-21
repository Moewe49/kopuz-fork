//! The mixes built around the listener: a daily mix, one mix per genre they
//! actually play, and one of artists they have never heard.
//!
//! [`crate::mixes`] finds *directions* by comparing radios, which is robust but
//! leaves nothing to call the result except two artist names. Somebody who
//! listens to a lot of different genres wants the opposite: a tile that says
//! "Dream Pop", press play, done. So here the genre comes first. Every artist
//! in the history is looked up once (see [`crate::genres`]), the genres with
//! the most listening behind them become mixes, and radios from the listener's
//! own songs of that genre fill them.
//!
//! Everything that decides something is a pure function over plain data. The
//! only async part is [`build`], which fetches and calls them.

use std::collections::{HashMap, HashSet};

use reader::models::Track;
use scrobble::artist_tags::ArtistSongs;

use crate::genres::{self, ArtistGenres};
use crate::mixes::{Mix, MixKind};
use crate::recommend::{track_key, weave};

/// Genre mixes on the shelf.
const MAX_GENRE_MIXES: usize = 8;
/// Radios per genre mix. Two, because one song's radio is still about that
/// song; two different artists of one genre pull it towards the genre.
const SEEDS_PER_GENRE: usize = 2;
/// Different artists needed before a genre counts as something the listener
/// likes rather than as one artist's label.
const MIN_GENRE_ARTISTS: usize = 2;
/// An artist belongs to a genre from this share upwards.
const MIN_SHARE: f32 = 0.2;
/// A known artist stays in a genre mix from this [`genres::fit`] upwards.
const MIN_FIT: f32 = 0.15;
/// Tracks in a genre, daily or new-artist mix.
const GENRE_LEN: usize = 40;
const DAILY_LEN: usize = 50;
const NEW_LEN: usize = 30;
/// Artist directions kept when they are guessed from radios. Next to the genre
/// mixes they are the garnish.
const MAX_RADIO_DIRECTIONS: usize = 3;
/// Fewer than this is not a mix.
const MIN_LEN: usize = 8;
/// Tracks one artist may have in a genre mix, so it stays about the genre.
const GENRE_PER_ARTIST: usize = 2;
/// One in this many tracks of a genre mix is a song the listener knows.
const FAMILIAR_EVERY: usize = 5;
/// Artists looked up per build: from the history, most played first, and from
/// the radios, to weed out the ones that do not belong. Lookups go out in
/// batches, so this is a handful of requests.
const LOOKUPS: usize = 250;
/// Artists from the history nobody has tagged, asked about one by one. Slow, so
/// a few per build; the rest have their turn the next day.
const SLOW_LOOKUPS: usize = 10;
/// Songs named per artist in a lookup.
const TITLES_PER_ARTIST: usize = 4;

/// Something the listener has played or liked.
#[derive(Debug, Clone)]
pub struct Heard {
    pub track: Track,
    /// Plays, faded by age, plus a bonus for a like. See [`heard_weight`].
    pub weight: f32,
}

/// How much a song counts: its plays, halved every 45 days since the last one,
/// and a like worth three plays that does not fade.
pub fn heard_weight(plays: u64, last_played: u64, liked: bool, now: u64) -> f32 {
    // 0 is a record from before the time was stored: old, but not worthless.
    let fade = if last_played == 0 {
        0.4
    } else {
        let days = now.saturating_sub(last_played) as f32 / 86_400.0;
        0.5f32.powf(days / 45.0)
    };
    plays as f32 * fade + if liked { 3.0 } else { 0.0 }
}

/// A genre mix to be made.
#[derive(Debug, Clone, PartialEq)]
pub struct GenrePlan {
    pub label: &'static str,
    /// Video ids whose radios fill it.
    pub seeds: Vec<String>,
}

fn artist_key(artist: &str) -> String {
    scrobble::similar::clean_artist(artist).to_lowercase()
}

/// The artist a track is filed under.
fn lead_artist(t: &Track) -> &str {
    t.artists
        .first()
        .map(String::as_str)
        .filter(|a| !a.trim().is_empty())
        .unwrap_or(&t.artist)
}

/// Deterministic draw: a number for this item today, in (0, 1).
fn draw(id: &str, day: u64) -> f32 {
    let h = crate::mixes::day_hash(id, day);
    ((h >> 40) as f32 + 1.0) / ((1u64 << 24) as f32 + 2.0)
}

/// Weighted sampling without replacement (Efraimidis-Spirakis), stable for one
/// day: heavier items tend to come first, but the order changes every day.
fn todays_order(heard: &[Heard], day: u64) -> Vec<&Heard> {
    let mut keyed: Vec<(f32, &Heard)> = heard
        .iter()
        .filter(|h| h.weight > 0.0)
        .map(|h| {
            let u = draw(&track_key(&h.track.path), day);
            (-u.ln() / h.weight, h)
        })
        .collect();
    keyed.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.track.path.cmp(&b.1.track.path))
    });
    keyed.into_iter().map(|(_, h)| h).collect()
}

/// Listening weight per artist, strongest first. The square root keeps one
/// obsession from deciding every genre on the shelf.
fn artist_weights(heard: &[Heard]) -> Vec<(String, f32)> {
    let mut sum: HashMap<String, (String, f32)> = HashMap::new();
    for h in heard {
        let name = lead_artist(&h.track);
        let key = artist_key(name);
        if key.is_empty() {
            continue;
        }
        sum.entry(key).or_insert_with(|| (name.to_string(), 0.0)).1 += h.weight;
    }
    let mut out: Vec<(String, f32)> = sum
        .into_values()
        .map(|(name, w)| (name, w.max(0.0).sqrt()))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// The artists of `tracks` with a few of their songs, in order of appearance.
fn artist_songs<'a>(tracks: impl Iterator<Item = &'a Track>) -> Vec<ArtistSongs> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<ArtistSongs> = Vec::new();
    for t in tracks {
        let artist = lead_artist(t);
        let i = *at.entry(artist_key(artist)).or_insert_with(|| {
            out.push(ArtistSongs {
                artist: artist.to_string(),
                titles: Vec::new(),
            });
            out.len() - 1
        });
        if out[i].titles.len() < TITLES_PER_ARTIST && !out[i].titles.contains(&t.title) {
            out[i].titles.push(t.title.clone());
        }
    }
    out
}

fn share_of(shares: &genres::Shares, label: &str) -> f32 {
    shares
        .iter()
        .find(|(l, _)| l == label)
        .map_or(0.0, |(_, w)| *w)
}

/// Pick the genres that deserve a mix, and the songs to start each from.
///
/// Greedy, with diminishing returns: an artist who already carried one genre
/// counts for little in the next, and so does a second genre of the same
/// family. Without that, somebody with forty indie artists gets "Indie",
/// "Indie Pop" and "Indie Rock" side by side and never sees their techno.
pub fn plan(heard: &[Heard], genres: &ArtistGenres, day: u64) -> Vec<GenrePlan> {
    let artists: Vec<(String, f32, &genres::Shares)> = artist_weights(heard)
        .into_iter()
        .filter_map(|(name, w)| genres.get(&name).map(|g| (artist_key(&name), w, g)))
        .collect();
    let order = todays_order(heard, day);

    let mut used: HashMap<&str, i32> = HashMap::new();
    let mut families: HashMap<&str, i32> = HashMap::new();
    let mut taken: HashSet<&str> = HashSet::new();
    let mut spent: HashSet<String> = HashSet::new();
    let mut out: Vec<GenrePlan> = Vec::new();

    while out.len() < MAX_GENRE_MIXES {
        let mut best: Option<(f32, &'static genres::Genre)> = None;
        for genre in genres::GENRES.iter().filter(|g| !taken.contains(g.label)) {
            let mut members = 0usize;
            let mut score = 0.0f32;
            for (key, weight, shares) in &artists {
                let share = share_of(shares, genre.label);
                if share < MIN_SHARE {
                    continue;
                }
                members += 1;
                let reused = used.get(key.as_str()).copied().unwrap_or(0);
                score += weight * share * 0.35f32.powi(reused);
            }
            if members < MIN_GENRE_ARTISTS {
                continue;
            }
            score *= 0.7f32.powi(families.get(genre.family).copied().unwrap_or(0));
            // "Pop" is a worse answer than "Dream Pop" at equal weight.
            if genres::is_umbrella(genre.label) {
                score *= 0.7;
            }
            // Strictly greater: ties go to the earlier genre, so an unchanged
            // history gives an unchanged shelf.
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, genre));
            }
        }
        let Some((_, genre)) = best else { break };
        taken.insert(genre.label);

        // Seeds: today's draw among this genre's songs, one per artist.
        let mut seeds: Vec<String> = Vec::new();
        let mut seed_artists: HashSet<String> = HashSet::new();
        for h in &order {
            if seeds.len() >= SEEDS_PER_GENRE {
                break;
            }
            let artist = lead_artist(&h.track);
            let fits = genres
                .get(artist)
                .is_some_and(|g| share_of(g, genre.label) >= MIN_SHARE);
            let id = track_key(&h.track.path);
            if fits && !spent.contains(&id) && seed_artists.insert(artist_key(artist)) {
                spent.insert(id.clone());
                seeds.push(id);
            }
        }
        if seeds.is_empty() {
            continue;
        }
        for (key, _, shares) in &artists {
            if share_of(shares, genre.label) >= MIN_SHARE {
                *used.entry(key.as_str()).or_insert(0) += 1;
            }
        }
        *families.entry(genre.family).or_insert(0) += 1;
        out.push(GenrePlan {
            label: genre.label,
            seeds,
        });
    }
    out
}

/// Genre families the listener has any real history in.
pub fn known_families(heard: &[Heard], genres: &ArtistGenres) -> HashSet<&'static str> {
    heard
        .iter()
        .filter_map(|h| genres.get(lead_artist(&h.track)))
        .flatten()
        .filter(|(_, w)| *w >= MIN_SHARE)
        .filter_map(|(l, _)| genres::by_label(l).map(|g| g.family))
        .collect()
}

/// Everything the composition needs.
pub struct Ingredients<'a> {
    pub heard: &'a [Heard],
    pub genres: &'a ArtistGenres,
    pub plan: &'a [GenrePlan],
    /// Radio per seed id: those of the plan and those of the direction anchors.
    pub radios: &'a HashMap<String, Vec<Track>>,
    /// Anchors for artist directions, best first.
    pub anchors: &'a [String],
    /// Directions measured from audio, when the library has been analysed.
    /// They replace the ones guessed from radios.
    pub measured: Option<Vec<Mix>>,
    /// Track keys not to offer as something new (likes, recent plays).
    pub exclude: &'a HashSet<String>,
    pub day: u64,
}

/// Collects tracks for one mix, keeping songs and artists from piling up.
struct Picker<'a> {
    shown: &'a mut HashSet<String>,
    songs: HashSet<String>,
    per_artist: HashMap<String, usize>,
    cap: usize,
}

impl<'a> Picker<'a> {
    fn new(shown: &'a mut HashSet<String>, cap: usize) -> Self {
        Self {
            shown,
            songs: HashSet::new(),
            per_artist: HashMap::new(),
            cap,
        }
    }

    /// Whether this track may be added; if so it counts as used.
    fn take(&mut self, t: &Track) -> bool {
        let key = track_key(&t.path);
        let artist = artist_key(lead_artist(t));
        // One song under two uploads carries two ids and the same name.
        let song = crate::mixes::song_key(lead_artist(t), &t.title);
        let count = self.per_artist.get(&artist).copied().unwrap_or(0);
        if self.shown.contains(&key) || self.songs.contains(&song) || count >= self.cap {
            return false;
        }
        self.shown.insert(key);
        self.songs.insert(song);
        self.per_artist.insert(artist, count + 1);
        true
    }
}

/// Put the shelf together. Order: daily mix, genres, new artists, directions.
/// No song appears in two of them (measured directions aside: they are made of
/// the listener's own library, which the daily mix also draws from).
pub fn compose(i: &Ingredients) -> Vec<Mix> {
    let mut shown: HashSet<String> = HashSet::new();
    let order = todays_order(i.heard, i.day);
    let families = known_families(i.heard, i.genres);
    let heard_artists: HashSet<String> = i
        .heard
        .iter()
        .map(|h| artist_key(lead_artist(&h.track)))
        .collect();
    // An artist known to be from a corner this listener never visits. Radios
    // drift, and one stray hit in a mix is what gets remembered about it.
    let foreign = |t: &Track| {
        !families.is_empty()
            && i.genres.get(lead_artist(t)).is_some_and(|shares| {
                !shares
                    .iter()
                    .any(|(l, _)| genres::by_label(l).is_some_and(|g| families.contains(g.family)))
            })
    };

    // Half of the daily mix is songs the listener knows. Chosen first, so the
    // genre mixes cannot use up the favourites.
    let mut familiar_daily: Vec<Track> = Vec::new();
    {
        let mut pick = Picker::new(&mut shown, 2);
        for h in &order {
            if familiar_daily.len() >= DAILY_LEN / 2 {
                break;
            }
            if pick.take(&h.track) {
                familiar_daily.push(h.track.clone());
            }
        }
    }

    let mut genre_mixes: Vec<Mix> = Vec::new();
    for p in i.plan {
        let lists: Vec<Vec<Track>> = p
            .seeds
            .iter()
            .filter_map(|s| i.radios.get(s).cloned())
            .collect();
        let mut pick = Picker::new(&mut shown, GENRE_PER_ARTIST);
        let mut known = order.iter().filter(|h| {
            i.genres
                .get(lead_artist(&h.track))
                .is_some_and(|g| share_of(g, p.label) >= MIN_SHARE)
        });
        let mut unverified = 0usize;
        let mut tracks: Vec<Track> = Vec::new();
        for t in weave(&lists, i.exclude) {
            if tracks.len() >= GENRE_LEN {
                break;
            }
            let verified = match i.genres.get(lead_artist(&t)) {
                Some(g) if genres::fit(g, p.label) < MIN_FIT => continue,
                Some(_) => true,
                // Nobody has tagged this artist. The radio vouches for them,
                // but not for more than half of a mix named after a genre.
                None if unverified >= GENRE_LEN / 2 => continue,
                None => false,
            };
            if !pick.take(&t) {
                continue;
            }
            unverified += usize::from(!verified);
            tracks.push(t);
            if tracks.len() % FAMILIAR_EVERY == FAMILIAR_EVERY - 1
                && let Some(h) = known.by_ref().find(|h| pick.take(&h.track))
            {
                tracks.push(h.track.clone());
            }
        }
        if tracks.len() < MIN_LEN {
            // Give the songs back: this mix will not be shown.
            for t in &tracks {
                shown.remove(&track_key(&t.path));
            }
            continue;
        }
        genre_mixes.push(Mix {
            id: format!("mix:genre:{}", p.label),
            name: p.label.to_string(),
            kind: MixKind::Genre,
            tracks,
        });
    }

    // What the radios have left, one of each in turn, so every corner of the
    // listener's taste gets into the daily mix.
    let mut lists: Vec<Vec<Track>> = Vec::new();
    let mut listed: HashSet<&String> = HashSet::new();
    let seeds = i.plan.iter().flat_map(|p| p.seeds.iter());
    for id in seeds.chain(i.anchors.iter()) {
        if listed.insert(id)
            && let Some(radio) = i.radios.get(id)
        {
            lists.push(radio.clone());
        }
    }
    let leftovers: Vec<Track> = weave(&lists, i.exclude)
        .into_iter()
        .filter(|t| !foreign(t))
        .collect();

    let mut fresh: Vec<Track> = Vec::new();
    {
        let mut pick = Picker::new(&mut shown, 1);
        for t in &leftovers {
            if fresh.len() >= DAILY_LEN - familiar_daily.len() {
                break;
            }
            if pick.take(t) {
                fresh.push(t.clone());
            }
        }
    }
    let daily = weave(&[familiar_daily, fresh], &HashSet::new());

    let directions = i.measured.clone().unwrap_or_else(|| {
        let candidates: Vec<(String, Vec<Track>)> = i
            .anchors
            .iter()
            .filter_map(|a| {
                let radio = i.radios.get(a)?;
                let tracks = radio.iter().filter(|t| !foreign(t)).cloned().collect();
                Some((a.clone(), tracks))
            })
            .collect();
        let taken: HashSet<String> = i.exclude.union(&shown).cloned().collect();
        let mut found = crate::mixes::distinct_mixes_excluding(&candidates, &taken);
        found.truncate(MAX_RADIO_DIRECTIONS);
        found
    });
    shown.extend(
        directions
            .iter()
            .flat_map(|m| m.tracks.iter().map(|t| track_key(&t.path))),
    );

    let mut new_artists: Vec<Track> = Vec::new();
    {
        let mut pick = Picker::new(&mut shown, 1);
        for t in &leftovers {
            if new_artists.len() >= NEW_LEN {
                break;
            }
            if !heard_artists.contains(&artist_key(lead_artist(t))) && pick.take(t) {
                new_artists.push(t.clone());
            }
        }
    }

    let mut out: Vec<Mix> = Vec::new();
    if daily.len() >= MIN_LEN {
        out.push(Mix {
            id: "mix:daily".into(),
            name: "Daily Mix".into(),
            kind: MixKind::Daily,
            tracks: daily,
        });
    }
    out.extend(genre_mixes);
    if new_artists.len() >= MIN_LEN {
        out.push(Mix {
            id: "mix:new".into(),
            name: "New for You".into(),
            kind: MixKind::NewArtists,
            tracks: new_artists,
        });
    }
    out.extend(directions);
    out
}

/// What a build starts from.
pub struct Input {
    pub heard: Vec<Heard>,
    pub anchors: Vec<String>,
    pub measured: Option<Vec<Mix>>,
    pub exclude: HashSet<String>,
    pub cookies: String,
    pub now: u64,
    /// Decides today's draw; the same seed gives the same shelf.
    pub seed: u64,
}

impl Input {
    fn compose(&self, cache: &ArtistGenres, radios: &HashMap<String, Vec<Track>>) -> Vec<Mix> {
        let day = self.seed;
        compose(&Ingredients {
            heard: &self.heard,
            genres: cache,
            plan: &plan(&self.heard, cache, day),
            radios,
            anchors: &self.anchors,
            measured: self.measured.clone(),
            exclude: &self.exclude,
            day,
        })
    }
}

/// Fetch what is missing and compose the shelf.
///
/// `progress` receives a usable shelf after each stage, and says whether to go
/// on; it returns `false` when the profile was switched meanwhile. A daily mix
/// after a few seconds is better than an empty shelf for the half minute the
/// very first build can take.
///
/// `cache` is updated in place. The caller stores it.
pub async fn build(
    input: Input,
    cache: &mut ArtistGenres,
    mut progress: impl FnMut(Vec<Mix>, &ArtistGenres) -> bool,
) -> Option<Vec<Mix>> {
    let mut radios: HashMap<String, Vec<Track>> = HashMap::new();

    // 1. The radios of the strongest songs: enough for a daily mix.
    crate::mixes::fetch_radios(&input.anchors, &input.cookies, &mut radios).await;
    if radios.is_empty() && input.measured.is_none() {
        // Offline or turned away. What could be made now is a list of songs the
        // listener already has; the caller keeps yesterday's shelf instead.
        return Some(Vec::new());
    }
    if !progress(input.compose(cache, &radios), cache) {
        return None;
    }

    // 2. What the listener's artists are, then radios for those genres.
    let mut by_weight: Vec<&Heard> = input.heard.iter().collect();
    by_weight.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    let history = artist_songs(by_weight.into_iter().map(|h| &h.track));
    genres::resolve(&history, LOOKUPS, SLOW_LOOKUPS, cache, input.now).await;
    let wanted: Vec<String> = plan(&input.heard, cache, input.seed)
        .into_iter()
        .flat_map(|p| p.seeds)
        .collect();
    crate::mixes::fetch_radios(&wanted, &input.cookies, &mut radios).await;
    let shelf = input.compose(cache, &radios);
    if !progress(shelf.clone(), cache) {
        return None;
    }

    // 3. Check the artists the radios brought in, those on the shelf first and
    //    then the ones that would take their place, and compose again without
    //    the misfits. Seeds in order, because a map has none.
    let shown = shelf.iter().flat_map(|m| m.tracks.iter());
    let rest = wanted
        .iter()
        .chain(&input.anchors)
        .filter_map(|id| radios.get(id))
        .flatten();
    let suspects = artist_songs(shown.chain(rest));
    genres::resolve(&suspects, LOOKUPS, 0, cache, input.now).await;
    Some(input.compose(cache, &radios))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, artist: &str) -> Track {
        crate::mixes::track_from(id, artist, &format!("song {id}"), "")
    }

    fn heard(id: &str, artist: &str, weight: f32) -> Heard {
        Heard {
            track: track(id, artist),
            weight,
        }
    }

    fn cache(entries: &[(&str, &str)]) -> ArtistGenres {
        let mut c = ArtistGenres::default();
        for (artist, tag) in entries {
            c.insert(artist, genres::shares_from_tags([(*tag, 5.0)]), 1);
        }
        c
    }

    /// Forty tracks by twenty artists called `<prefix> artist <n>`.
    fn radio(prefix: &str) -> Vec<Track> {
        (0..40)
            .map(|n| {
                track(
                    &format!("{prefix}-{n}"),
                    &format!("{prefix} artist {}", n % 20),
                )
            })
            .collect()
    }

    /// Three dream-pop artists, two techno artists, one metal artist.
    fn listener() -> (Vec<Heard>, ArtistGenres) {
        (
            vec![
                heard("d1", "Dreamer A", 9.0),
                heard("d2", "Dreamer B", 6.0),
                heard("d3", "Dreamer C", 4.0),
                heard("t1", "Techno A", 3.0),
                heard("t2", "Techno B", 2.0),
                heard("m1", "Metal A", 5.0),
            ],
            cache(&[
                ("Dreamer A", "dream pop"),
                ("Dreamer B", "dream pop"),
                ("Dreamer C", "dream pop"),
                ("Techno A", "techno"),
                ("Techno B", "techno"),
                ("Metal A", "metal"),
            ]),
        )
    }

    #[test]
    fn every_genre_with_two_artists_gets_a_mix_and_a_single_artist_does_not() {
        let (h, c) = listener();
        let labels: Vec<&str> = plan(&h, &c, 1).iter().map(|p| p.label).collect();
        assert_eq!(labels, ["Dream Pop", "Techno"]);
    }

    #[test]
    fn seeds_are_the_listeners_own_songs_of_that_genre_by_different_artists() {
        let (h, c) = listener();
        for day in 0..20 {
            let p = plan(&h, &c, day);
            assert_eq!(p[0].seeds.len(), 2);
            assert!(p[0].seeds.iter().all(|s| s.starts_with('d')), "{p:?}");
            assert!(p[1].seeds.iter().all(|s| s.starts_with('t')), "{p:?}");
        }
        // The same day gives the same shelf.
        assert_eq!(plan(&h, &c, 3), plan(&h, &c, 3));
    }

    /// Many artists in one corner must not crowd the rest off the shelf.
    #[test]
    fn a_large_indie_history_still_leaves_room_for_techno() {
        let mut h = Vec::new();
        let mut c = ArtistGenres::default();
        for n in 0..40 {
            let name = format!("Indie {n}");
            h.push(heard(&format!("i{n}"), &name, 5.0));
            let tags = [
                ("indie pop", 4.0),
                ("indie rock", 4.0),
                ("bedroom pop", 3.0),
            ];
            c.insert(&name, genres::shares_from_tags(tags), 1);
        }
        for n in 0..3 {
            let name = format!("Techno {n}");
            h.push(heard(&format!("t{n}"), &name, 1.0));
            c.insert(&name, genres::shares_from_tags([("techno", 5.0)]), 1);
        }
        let labels: Vec<&str> = plan(&h, &c, 1).iter().map(|p| p.label).collect();
        assert!(labels.contains(&"Techno"), "{labels:?}");
    }

    fn is_kpop_guest(t: &Track) -> bool {
        (14..20).any(|n| t.artist == format!("dream artist {n}"))
    }

    fn full_shelf(day: u64) -> Vec<Mix> {
        let (h, mut c) = listener();
        // The dream-pop radio drifts: some of it is K-pop and some is metal.
        let mut dream = radio("dream");
        for n in 0..20 {
            let tag = if n < 14 { "shoegaze" } else { "k-pop" };
            c.insert(
                &format!("dream artist {n}"),
                genres::shares_from_tags([(tag, 5.0)]),
                1,
            );
        }
        dream.extend((0..5).map(|n| track(&format!("x{n}"), "Metal A")));
        let p = plan(&h, &c, day);
        let mut radios = HashMap::new();
        for (i, s) in p[0].seeds.iter().enumerate() {
            let r = if i == 0 { dream.clone() } else { radio("haze") };
            radios.insert(s.clone(), r);
        }
        for (i, s) in p[1].seeds.iter().enumerate() {
            radios.insert(s.clone(), radio(&format!("tek{i}")));
        }
        compose(&Ingredients {
            heard: &h,
            genres: &c,
            plan: &p,
            radios: &radios,
            anchors: &[],
            measured: None,
            exclude: &HashSet::new(),
            day,
        })
    }

    #[test]
    fn the_shelf_opens_with_the_daily_mix_followed_by_genres() {
        let kinds: Vec<MixKind> = full_shelf(1).iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            [
                MixKind::Daily,
                MixKind::Genre,
                MixKind::Genre,
                MixKind::NewArtists
            ]
        );
    }

    /// The complaint this module exists for: a mix has to be what it says.
    #[test]
    fn artists_of_another_genre_never_enter_a_genre_mix() {
        let shelf = full_shelf(1);
        let dream = shelf.iter().find(|m| m.name == "Dream Pop").unwrap();
        assert!(dream.tracks.iter().all(|t| t.artist != "Metal A"));
        // K-pop reaches no mix at all of a listener who plays none.
        for m in &shelf {
            assert!(!m.tracks.iter().any(is_kpop_guest), "K-pop in {}", m.name);
        }
    }

    #[test]
    fn no_song_is_in_two_mixes_and_no_artist_fills_one() {
        let shelf = full_shelf(1);
        let mut seen = HashSet::new();
        for m in &shelf {
            let mut per_artist: HashMap<&str, usize> = HashMap::new();
            for t in &m.tracks {
                assert!(seen.insert(t.path.clone()), "{:?} twice", t.path);
                *per_artist.entry(&t.artist).or_insert(0) += 1;
            }
            assert!(per_artist.values().all(|n| *n <= 3), "{}", m.name);
        }
    }

    #[test]
    fn the_daily_mix_blends_known_songs_with_new_ones_and_changes_daily() {
        let (h, _) = listener();
        let known: HashSet<_> = h.iter().map(|h| h.track.path.clone()).collect();
        let daily = |day| full_shelf(day)[0].tracks.clone();
        let today = daily(1);
        let familiar = today.iter().filter(|t| known.contains(&t.path)).count();
        assert_eq!(familiar, h.len());
        assert!(today.len() > 20);
        // Alternating from the start, not all the new songs at the end.
        assert!(known.contains(&today[0].path) && !known.contains(&today[1].path));
        assert_eq!(today, daily(1));
        assert!((2..6).any(|d| daily(d) != today));
    }

    #[test]
    fn a_first_launch_without_genres_still_gets_a_daily_mix() {
        let (h, _) = listener();
        let shelf = compose(&Ingredients {
            heard: &h,
            genres: &ArtistGenres::default(),
            plan: &[],
            radios: &HashMap::from([("d1".to_string(), radio("r"))]),
            anchors: &["d1".to_string()],
            measured: None,
            exclude: &HashSet::new(),
            day: 1,
        });
        assert_eq!(shelf[0].kind, MixKind::Daily);
    }

    #[test]
    fn nothing_to_go_on_gives_nothing() {
        let shelf = compose(&Ingredients {
            heard: &[],
            genres: &ArtistGenres::default(),
            plan: &[],
            radios: &HashMap::new(),
            anchors: &[],
            measured: None,
            exclude: &HashSet::new(),
            day: 1,
        });
        assert!(shelf.is_empty());
    }

    #[test]
    fn old_plays_fade_and_likes_do_not() {
        let now = 400 * 86_400;
        let old = heard_weight(4, now - 90 * 86_400, false, now);
        assert!(heard_weight(4, now, false, now) > old);
        assert!(heard_weight(0, 0, true, now) >= 3.0);
    }
}
