//! "For You" ranking: turns listening behaviour into home-screen sections.
//!
//! Pure and on-device: no network, no UI, no clock (the caller passes `now`)
//! and no randomness (the caller passes `seed`). For the same input and seed
//! the output is identical, so the home page does not reshuffle on reopen.
//!
//! ## Sections
//! * `HeavyRotation`: most plays in the last 14 days (from timestamped events
//!   when supplied, otherwise play counts weighted by recency decay).
//! * `Rediscover`: 3+ plays all-time, last heard at least 30 days ago.
//! * `MoreFromArtist` (up to 3): top artists by decayed play weight, showing
//!   what the listener has heard least first (unheard first).
//! * `Genre` (up to 3): top album genres by decayed play weight, albums
//!   favouring unheard/lightly heard, avoiding albums already used by the
//!   artist sections when enough others exist.
//! * `Favorites`: favourite tracks, deterministically shuffled, recently
//!   played ones last.
//!
//! ## Diversity
//! At most [`MAX_ARTISTS_PER_GENRE`] artist sections may share the same
//! dominant genre, and after ranking by score the list is interleaved so two
//! sections of the same kind are never adjacent while another kind remains.
//!
//! ## Decay
//! Weight of a track = `plays * 0.5^(age_days / 10)`. Records without a
//! timestamp (`last_played == 0`) get a fixed mild factor instead of "ancient".
//!
//! ## Skips
//! Optional timestamped skips (`ForYouInput::skips`) devalue what the listener
//! walks away from. A track with at least [`SKIP_MIN_COUNT`] recent skips whose
//! recency-weighted skip ratio (`skips / (plays + skips)`) is at least
//! [`SKIP_EXCLUDE_RATIO`] is left out of every section. The same ratio per
//! artist scales the artist's weight by `1 - 0.7 * ratio`, drops the artist's
//! `MoreFromArtist` section at [`ARTIST_DROP_RATIO`] and sinks its albums and
//! tracks inside `Genre` sections. One skip never changes anything.
//!
//! Cold start: with no history (and no events) the result is empty, so the UI
//! can show a hint.

use std::collections::{HashMap, HashSet};
use std::mem::discriminant;

use config::PlayRecord;

use crate::models::{Album, Track};

/// A section needs at least this many items to be returned.
pub const MIN_SECTION_ITEMS: usize = 4;
/// At most this many `MoreFromArtist` sections share one dominant genre.
pub const MAX_ARTISTS_PER_GENRE: usize = 2;

const MAX_SECTION_TRACKS: usize = 25;
const MAX_SECTION_ALBUMS: usize = 12;
const MAX_ARTIST_SECTIONS: usize = 3;
const MAX_GENRE_SECTIONS: usize = 3;
const DAY: u64 = 24 * 60 * 60;
const HALF_LIFE_DAYS: f64 = 10.0;
const HEAVY_WINDOW_SECS: u64 = 14 * DAY;
const REDISCOVER_AFTER_SECS: u64 = 30 * DAY;
const REDISCOVER_MIN_PLAYS: u64 = 3;
const REDISCOVER_MAX_PER_ARTIST: usize = 2;
const REDISCOVER_POOL: usize = 100;
const UNKNOWN_AGE_FACTOR: f64 = 0.25;
const SCORE_TOP_N: usize = 5;
const REDISCOVER_SCORE_FACTOR: f64 = 0.3;
const GENRE_SCORE_FACTOR: f64 = 0.8;
const FAVORITES_SCORE: f64 = 1.0;
/// Skips older than this are ignored.
const SKIP_WINDOW_SECS: u64 = 60 * DAY;
/// Fewer recent skips than this never exclude a track or penalise an artist.
pub const SKIP_MIN_COUNT: u32 = 2;
/// Track skip ratio from which it is excluded.
pub const SKIP_EXCLUDE_RATIO: f64 = 0.5;
/// How strongly an artist's skip ratio reduces its weight.
const ARTIST_SKIP_PENALTY: f64 = 0.7;
/// Artist skip ratio from which its `MoreFromArtist` section is dropped.
pub const ARTIST_DROP_RATIO: f64 = 0.8;
/// Artist skip ratio from which its genre entries sink.
const ARTIST_SINK_RATIO: f64 = 0.5;

/// Everything the ranking needs. Borrowed, so building it is free.
#[derive(Debug, Clone, Copy)]
pub struct ForYouInput<'a> {
    /// Candidate tracks (local library tracks, or `jellyfin_tracks` for server).
    pub tracks: &'a [Track],
    /// Albums matching `tracks` (genre lives here).
    pub albums: &'a [Album],
    /// `AppConfig.play_history`, keyed by track path string.
    pub history: &'a HashMap<String, PlayRecord>,
    /// `recently_played` / `recently_played_server` keys (bare ids are fine).
    pub recent: &'a [String],
    /// Favourite track keys, in the same key space as the track paths.
    pub favorites: &'a [String],
    /// Optional timestamped play events as `(unix_secs, key)`.
    pub events: Option<&'a [(u64, String)]>,
    /// Optional timestamped skips as `(unix_secs, key)`, keys like `events`.
    pub skips: Option<&'a [(u64, String)]>,
    /// Current unix seconds.
    pub now: u64,
    /// Fixes all shuffling/tie-breaking (e.g. day or week number).
    pub seed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForYouKind {
    HeavyRotation,
    Rediscover,
    MoreFromArtist { artist: String },
    Genre { genre: String },
    Favorites,
}

#[derive(Debug, Clone)]
pub struct ForYouSection {
    pub kind: ForYouKind,
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    /// Relevance; higher first.
    pub score: f64,
}

#[derive(Default, Clone)]
struct Stat {
    plays: u64,
    weight: f64,
    last: u64,
    recent: u32,
    /// Recency-weighted skips and how many fall inside the skip window.
    skip_weight: f64,
    skip_count: u32,
}

fn fnv1a(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

fn genre_key(g: &str) -> Option<String> {
    let k = norm(g);
    match k.as_str() {
        "" | "unknown" | "unknown genre" | "none" => None,
        _ => Some(k),
    }
}

fn is_generic_artist(n: &str) -> bool {
    matches!(n, "" | "unknown" | "unknown artist" | "various artists" | "various")
}

fn decay_weight(plays: u64, last: u64, now: u64) -> f64 {
    let plays = plays as f64;
    if last == 0 {
        return plays * UNKNOWN_AGE_FACTOR;
    }
    let age_days = now.saturating_sub(last) as f64 / DAY as f64;
    plays * 0.5f64.powf(age_days / HALF_LIFE_DAYS)
}

fn top_sum(values: impl Iterator<Item = f64>) -> f64 {
    values.take(SCORE_TOP_N).sum()
}

/// Id segment of a server track path (`jellyfin:{id}[:{tag}]`, also
/// `subsonic:` / `ytmusic:`). `None` for local paths.
fn server_id(path: &str) -> Option<&str> {
    let mut parts = path.split(':');
    let prefix = parts.next()?;
    let id = parts.next()?;
    (matches!(prefix, "jellyfin" | "subsonic" | "ytmusic") && !id.is_empty()).then_some(id)
}

/// Exact path, a server path whose tag suffix differs, or a bare server id.
fn resolve_key(
    by_path: &HashMap<String, usize>,
    by_id: &HashMap<String, usize>,
    key: &str,
) -> Option<usize> {
    by_path
        .get(key)
        .or_else(|| server_id(key).and_then(|id| by_id.get(id)))
        .or_else(|| by_id.get(key))
        .copied()
}

struct Ctx<'a> {
    input: &'a ForYouInput<'a>,
    stats: Vec<Stat>,
    tie: Vec<u64>,
    by_path: HashMap<String, usize>,
    /// Server id segment of the track path -> index (tag suffix ignored).
    by_id: HashMap<String, usize>,
    album_pos: HashMap<&'a str, usize>,
    album_genre: Vec<Option<String>>,
    album_plays: HashMap<&'a str, u64>,
    tracks_by_album: HashMap<&'a str, Vec<usize>>,
    artist_weight: HashMap<String, f64>,
    /// Normalised artist -> (recency-weighted skips, skips in the window).
    artist_skips: HashMap<String, (f64, u32)>,
    recent: HashSet<usize>,
    has_events: bool,
}

impl<'a> Ctx<'a> {
    fn new(input: &'a ForYouInput<'a>) -> Self {
        let tracks = input.tracks;
        let mut by_path = HashMap::with_capacity(tracks.len());
        let mut by_id: HashMap<String, usize> = HashMap::new();
        let mut by_ta: HashMap<(String, String), usize> = HashMap::new();
        let mut tracks_by_album: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut tie = Vec::with_capacity(tracks.len());
        for (i, t) in tracks.iter().enumerate() {
            let p = t.path.to_string_lossy().into_owned();
            tie.push(splitmix64(input.seed ^ fnv1a(&p)));
            if let Some(id) = server_id(&p) {
                by_id.entry(id.to_string()).or_insert(i);
            }
            by_path.entry(p).or_insert(i);
            by_ta.entry((norm(&t.title), norm(&t.artist))).or_insert(i);
            tracks_by_album.entry(t.album_id.as_str()).or_default().push(i);
        }
        let album_pos = input
            .albums
            .iter()
            .enumerate()
            .map(|(i, a)| (a.id.as_str(), i))
            .collect();
        let album_genre = input.albums.iter().map(|a| genre_key(&a.genre)).collect();

        let mut stats = vec![Stat::default(); tracks.len()];
        let mut artist_weight: HashMap<String, f64> = HashMap::new();
        // Sorted so float accumulation order, and thus ties, never depend on
        // HashMap iteration order.
        let mut hist: Vec<_> = input.history.iter().collect();
        hist.sort_by(|a, b| a.0.cmp(b.0));
        for (key, rec) in hist {
            let idx = by_path
                .get(key.as_str())
                .or_else(|| server_id(key).and_then(|id| by_id.get(id)))
                .or_else(|| by_ta.get(&(norm(&rec.title), norm(&rec.artist))))
                .copied();
            let w = decay_weight(rec.plays, rec.last_played, input.now);
            let mut artist = norm(&rec.artist);
            if let Some(i) = idx {
                let s = &mut stats[i];
                s.plays += rec.plays;
                s.weight += w;
                s.last = s.last.max(rec.last_played);
                if artist.is_empty() {
                    artist = norm(&tracks[i].artist);
                }
            }
            if !artist.is_empty() {
                *artist_weight.entry(artist).or_insert(0.0) += w;
            }
        }
        let has_events = input.events.is_some_and(|e| !e.is_empty());
        for (t, key) in input.events.unwrap_or(&[]) {
            if input.now.saturating_sub(*t) <= HEAVY_WINDOW_SECS
                && let Some(i) = resolve_key(&by_path, &by_id, key)
            {
                stats[i].recent += 1;
            }
        }
        let mut artist_skips: HashMap<String, (f64, u32)> = HashMap::new();
        for (t, key) in input.skips.unwrap_or(&[]) {
            let age = input.now.saturating_sub(*t);
            if age > SKIP_WINDOW_SECS {
                continue;
            }
            let Some(i) = resolve_key(&by_path, &by_id, key) else { continue };
            let w = 0.5f64.powf(age as f64 / DAY as f64 / HALF_LIFE_DAYS);
            stats[i].skip_weight += w;
            stats[i].skip_count += 1;
            let entry = artist_skips.entry(norm(&tracks[i].artist)).or_insert((0.0, 0));
            entry.0 += w;
            entry.1 += 1;
        }

        let mut album_plays: HashMap<&str, u64> = HashMap::new();
        for (t, s) in tracks.iter().zip(&stats) {
            *album_plays.entry(t.album_id.as_str()).or_insert(0) += s.plays;
        }

        let mut ctx = Self {
            input,
            stats,
            tie,
            by_path,
            by_id,
            album_pos,
            album_genre,
            album_plays,
            tracks_by_album,
            artist_weight,
            artist_skips,
            recent: HashSet::new(),
            has_events,
        };
        ctx.recent = input.recent.iter().filter_map(|k| ctx.resolve_loose(k)).collect();
        ctx
    }

    /// Exact path, a server path whose tag suffix differs, or a bare server
    /// id (`abc` for `jellyfin:abc:tag`).
    fn resolve_loose(&self, key: &str) -> Option<usize> {
        resolve_key(&self.by_path, &self.by_id, key)
    }

    /// Skipped often and rarely enough played that it should not be offered.
    fn track_skipped_out(&self, i: usize) -> bool {
        let s = &self.stats[i];
        if s.skip_count < SKIP_MIN_COUNT {
            return false;
        }
        s.skip_weight / (s.skip_weight + s.weight) >= SKIP_EXCLUDE_RATIO
    }

    /// Recency-weighted share of skips among the artist's plays and skips,
    /// 0 without enough recent skips.
    fn artist_skip_ratio(&self, artist: &str) -> f64 {
        let Some(&(sw, n)) = self.artist_skips.get(artist) else { return 0.0 };
        if n < SKIP_MIN_COUNT {
            return 0.0;
        }
        let plays = self.artist_weight.get(artist).copied().unwrap_or(0.0);
        sw / (sw + plays)
    }

    /// Stable partition: entries of heavily skipped artists go last.
    fn sink_skipped_artists(&self, idxs: &mut [usize], artist_of: impl Fn(usize) -> String) {
        if self.artist_skips.is_empty() {
            return;
        }
        idxs.sort_by_key(|&i| self.artist_skip_ratio(&artist_of(i)) >= ARTIST_SINK_RATIO);
    }

    fn track_genre(&self, i: usize) -> Option<&str> {
        let pos = self.album_pos.get(self.input.tracks[i].album_id.as_str())?;
        self.album_genre[*pos].as_deref()
    }

    fn cmp_path(&self, a: usize, b: usize) -> std::cmp::Ordering {
        self.input.tracks[a].path.cmp(&self.input.tracks[b].path)
    }

    fn pick_tracks(&self, idxs: &[usize]) -> Vec<Track> {
        idxs.iter()
            .take(MAX_SECTION_TRACKS)
            .map(|&i| self.input.tracks[i].clone())
            .collect()
    }

    fn album_order(&self, a: usize, b: usize) -> std::cmp::Ordering {
        let (x, y) = (&self.input.albums[a], &self.input.albums[b]);
        let px = self.album_plays.get(x.id.as_str()).copied().unwrap_or(0);
        let py = self.album_plays.get(y.id.as_str()).copied().unwrap_or(0);
        let kx = splitmix64(self.input.seed ^ fnv1a(&x.id));
        let ky = splitmix64(self.input.seed ^ fnv1a(&y.id));
        px.cmp(&py).then(kx.cmp(&ky)).then_with(|| x.id.cmp(&y.id))
    }

    /// Least-heard first, then seeded order.
    fn track_least_heard(&self, a: usize, b: usize) -> std::cmp::Ordering {
        self.stats[a]
            .plays
            .cmp(&self.stats[b].plays)
            .then(self.tie[a].cmp(&self.tie[b]))
            .then_with(|| self.cmp_path(a, b))
    }

    fn heavy_rotation(&self) -> Option<ForYouSection> {
        let now = self.input.now;
        let mut c: Vec<(usize, f64)> = self
            .stats
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                if self.track_skipped_out(i) {
                    None
                } else if self.has_events {
                    (s.recent > 0).then_some((i, f64::from(s.recent)))
                } else if s.last > 0 && now.saturating_sub(s.last) <= HEAVY_WINDOW_SECS {
                    Some((i, s.weight))
                } else {
                    None
                }
            })
            .collect();
        c.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| self.stats[b.0].weight.total_cmp(&self.stats[a.0].weight))
                .then_with(|| self.cmp_path(a.0, b.0))
        });
        if c.len() < MIN_SECTION_ITEMS {
            return None;
        }
        let idxs: Vec<usize> = c.iter().map(|x| x.0).collect();
        Some(ForYouSection {
            kind: ForYouKind::HeavyRotation,
            tracks: self.pick_tracks(&idxs),
            albums: Vec::new(),
            score: top_sum(c.iter().map(|x| x.1)),
        })
    }

    fn rediscover(&self) -> Option<ForYouSection> {
        let now = self.input.now;
        let mut c: Vec<usize> = (0..self.stats.len())
            .filter(|&i| {
                let s = &self.stats[i];
                s.plays >= REDISCOVER_MIN_PLAYS
                    && s.last > 0
                    && now.saturating_sub(s.last) >= REDISCOVER_AFTER_SECS
                    && !self.recent.contains(&i)
                    && !self.track_skipped_out(i)
            })
            .collect();
        c.sort_by(|&a, &b| {
            self.stats[b].plays.cmp(&self.stats[a].plays).then_with(|| self.cmp_path(a, b))
        });
        c.truncate(REDISCOVER_POOL);
        let score = REDISCOVER_SCORE_FACTOR
            * top_sum(c.iter().map(|&i| self.stats[i].plays as f64));
        c.sort_by(|&a, &b| self.tie[a].cmp(&self.tie[b]).then_with(|| self.cmp_path(a, b)));
        let mut per_artist: HashMap<String, usize> = HashMap::new();
        let mut picked = Vec::new();
        for i in c {
            let n = per_artist.entry(norm(&self.input.tracks[i].artist)).or_insert(0);
            if *n >= REDISCOVER_MAX_PER_ARTIST {
                continue;
            }
            *n += 1;
            picked.push(i);
        }
        if picked.len() < MIN_SECTION_ITEMS {
            return None;
        }
        Some(ForYouSection {
            kind: ForYouKind::Rediscover,
            tracks: self.pick_tracks(&picked),
            albums: Vec::new(),
            score,
        })
    }

    fn dominant_genre(&self, idxs: &[usize]) -> Option<String> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for &i in idxs {
            if let Some(g) = self.track_genre(i) {
                *counts.entry(g).or_insert(0) += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(g, _)| g.to_string())
    }

    fn artist_sections(&self) -> (Vec<ForYouSection>, HashSet<String>) {
        let (tracks, albums) = (self.input.tracks, self.input.albums);
        let mut by_artist: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, t) in tracks.iter().enumerate() {
            by_artist.entry(norm(&t.artist)).or_default().push(i);
        }
        let mut albums_by_artist: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, a) in albums.iter().enumerate() {
            albums_by_artist.entry(norm(&a.artist)).or_default().push(i);
        }
        let mut ranked: Vec<(&String, f64)> = self
            .artist_weight
            .iter()
            .map(|(k, v)| (k, *v * (1.0 - ARTIST_SKIP_PENALTY * self.artist_skip_ratio(k))))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        let mut out = Vec::new();
        let mut used_albums = HashSet::new();
        let mut genre_count: HashMap<String, usize> = HashMap::new();
        for (name, weight) in ranked {
            if out.len() >= MAX_ARTIST_SECTIONS {
                break;
            }
            if is_generic_artist(name) {
                continue;
            }
            if self.artist_skip_ratio(name) >= ARTIST_DROP_RATIO {
                continue;
            }
            let Some(all_idxs) = by_artist.get(name) else { continue };
            let idxs: Vec<usize> =
                all_idxs.iter().copied().filter(|&i| !self.track_skipped_out(i)).collect();
            if idxs.len() < MIN_SECTION_ITEMS {
                continue;
            }
            let genre = self.dominant_genre(&idxs);
            if let Some(g) = &genre {
                if genre_count.get(g).copied().unwrap_or(0) >= MAX_ARTISTS_PER_GENRE {
                    continue;
                }
                *genre_count.entry(g.clone()).or_insert(0) += 1;
            }
            let mut sorted = idxs.clone();
            sorted.sort_by(|&a, &b| self.track_least_heard(a, b));
            let picked = self.pick_tracks(&sorted);
            let mut album_idx = albums_by_artist.get(name).cloned().unwrap_or_default();
            album_idx.sort_by(|&a, &b| self.album_order(a, b));
            album_idx.truncate(MAX_SECTION_ALBUMS);
            used_albums.extend(album_idx.iter().map(|&a| albums[a].id.clone()));
            used_albums.extend(picked.iter().map(|t| t.album_id.clone()));
            out.push(ForYouSection {
                kind: ForYouKind::MoreFromArtist { artist: tracks[idxs[0]].artist.trim().into() },
                tracks: picked,
                albums: album_idx.iter().map(|&a| albums[a].clone()).collect(),
                score: weight,
            });
        }
        (out, used_albums)
    }

    fn genre_sections(&self, used_albums: &HashSet<String>) -> Vec<ForYouSection> {
        let albums = self.input.albums;
        let mut by_genre: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, g) in self.album_genre.iter().enumerate() {
            if let Some(g) = g {
                by_genre.entry(g.as_str()).or_default().push(i);
            }
        }
        let mut weight: HashMap<&str, f64> = HashMap::new();
        for (i, s) in self.stats.iter().enumerate() {
            if s.weight > 0.0
                && let Some(g) = self.track_genre(i)
            {
                *weight.entry(g).or_insert(0.0) += s.weight;
            }
        }
        let mut ranked: Vec<(&str, f64)> = weight.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        let mut out = Vec::new();
        for (g, w) in ranked {
            if out.len() >= MAX_GENRE_SECTIONS {
                break;
            }
            let Some(all) = by_genre.get(g) else { continue };
            let fresh: Vec<usize> = all
                .iter()
                .copied()
                .filter(|&a| !used_albums.contains(&albums[a].id))
                .collect();
            let mut chosen = if fresh.len() >= MIN_SECTION_ITEMS { fresh } else { all.clone() };
            if chosen.len() < MIN_SECTION_ITEMS {
                continue;
            }
            chosen.sort_by(|&a, &b| self.album_order(a, b));
            self.sink_skipped_artists(&mut chosen, |a| norm(&albums[a].artist));
            chosen.truncate(MAX_SECTION_ALBUMS);
            let mut tr: Vec<usize> = chosen
                .iter()
                .flat_map(|&a| {
                    self.tracks_by_album.get(albums[a].id.as_str()).into_iter().flatten().copied()
                })
                .collect();
            tr.retain(|&i| !self.track_skipped_out(i));
            tr.sort_by(|&a, &b| self.track_least_heard(a, b));
            self.sink_skipped_artists(&mut tr, |i| norm(&self.input.tracks[i].artist));
            out.push(ForYouSection {
                kind: ForYouKind::Genre { genre: albums[chosen[0]].genre.trim().into() },
                tracks: self.pick_tracks(&tr),
                albums: chosen.iter().map(|&a| albums[a].clone()).collect(),
                score: w * GENRE_SCORE_FACTOR,
            });
        }
        out
    }

    fn favorites(&self) -> Option<ForYouSection> {
        let mut seen = HashSet::new();
        let (mut fresh, mut recent): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        for k in self.input.favorites {
            let Some(i) = self.resolve_loose(k) else { continue };
            if self.track_skipped_out(i) || !seen.insert(i) {
                continue;
            }
            if self.recent.contains(&i) {
                recent.push(i);
            } else {
                fresh.push(i);
            }
        }
        let order = |a: &usize, b: &usize| {
            self.tie[*a].cmp(&self.tie[*b]).then_with(|| self.cmp_path(*a, *b))
        };
        fresh.sort_by(order);
        recent.sort_by(order);
        fresh.extend(recent);
        if fresh.len() < MIN_SECTION_ITEMS {
            return None;
        }
        Some(ForYouSection {
            kind: ForYouKind::Favorites,
            tracks: self.pick_tracks(&fresh),
            albums: Vec::new(),
            score: FAVORITES_SCORE,
        })
    }
}

fn kind_rank(k: &ForYouKind) -> u8 {
    match k {
        ForYouKind::HeavyRotation => 0,
        ForYouKind::Rediscover => 1,
        ForYouKind::MoreFromArtist { .. } => 2,
        ForYouKind::Genre { .. } => 3,
        ForYouKind::Favorites => 4,
    }
}

/// Sort by score, then greedily avoid two adjacent sections of the same kind.
fn interleave(mut rest: Vec<ForYouSection>) -> Vec<ForYouSection> {
    rest.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| kind_rank(&a.kind).cmp(&kind_rank(&b.kind)))
    });
    let mut out: Vec<ForYouSection> = Vec::with_capacity(rest.len());
    while !rest.is_empty() {
        let pos = out
            .last()
            .and_then(|prev| {
                rest.iter().position(|s| discriminant(&s.kind) != discriminant(&prev.kind))
            })
            .unwrap_or(0);
        out.push(rest.remove(pos));
    }
    out
}

/// Build the "For You" sections, most relevant first. Empty on cold start.
pub fn build(input: &ForYouInput) -> Vec<ForYouSection> {
    let has_events = input.events.is_some_and(|e| !e.is_empty());
    if (input.history.is_empty() && !has_events) || input.tracks.is_empty() {
        return Vec::new();
    }
    let ctx = Ctx::new(input);
    let (artists, used_albums) = ctx.artist_sections();
    let mut all: Vec<ForYouSection> = Vec::new();
    all.extend(ctx.heavy_rotation());
    all.extend(ctx.rediscover());
    all.extend(artists);
    all.extend(ctx.genre_sections(&used_albums));
    all.extend(ctx.favorites());
    interleave(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const UNKNOWN: u64 = u64::MAX;

    fn track(path: String, album_id: String, title: String, artist: &str) -> Track {
        Track {
            path: path.into(),
            album_id,
            title,
            artist: artist.to_string(),
            album: String::new(),
            duration: 200,
            khz: 44100,
            bitrate: 0,
            bit_depth: 0,
            format: String::new(),
            track_number: None,
            disc_number: None,
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: Vec::new(),
            replay_gain: Default::default(),
        }
    }

    fn tp(i: usize, j: usize) -> String {
        format!("/m/{i}/{j}.flac")
    }

    /// One album per entry `(artist, genre, track_count)`.
    fn lib(entries: &[(&str, &str, usize)]) -> (Vec<Track>, Vec<Album>) {
        let mut tracks = Vec::new();
        let mut albums = Vec::new();
        for (i, (artist, genre, n)) in entries.iter().enumerate() {
            albums.push(Album {
                id: format!("alb{i}"),
                title: format!("Album {i}"),
                artist: artist.to_string(),
                genre: genre.to_string(),
                year: 2000,
                cover_path: None,
                manual_cover: false,
            });
            for j in 0..*n {
                tracks.push(track(tp(i, j), format!("alb{i}"), format!("T{i}_{j}"), artist));
            }
        }
        (tracks, albums)
    }

    fn hist(tracks: &[Track], items: &[(String, u64, u64)]) -> HashMap<String, PlayRecord> {
        items
            .iter()
            .map(|(p, plays, days)| {
                let t = tracks.iter().find(|t| t.path.to_string_lossy() == *p).unwrap();
                let last = if *days == UNKNOWN { 0 } else { NOW - days * DAY };
                (
                    p.clone(),
                    PlayRecord {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        plays: *plays,
                        last_played: last,
                    },
                )
            })
            .collect()
    }

    fn input<'a>(
        tracks: &'a [Track],
        albums: &'a [Album],
        history: &'a HashMap<String, PlayRecord>,
    ) -> ForYouInput<'a> {
        ForYouInput {
            tracks,
            albums,
            history,
            recent: &[],
            favorites: &[],
            events: None,
            skips: None,
            now: NOW,
            seed: 7,
        }
    }

    fn paths(s: &ForYouSection) -> Vec<String> {
        s.tracks.iter().map(|t| t.path.to_string_lossy().into_owned()).collect()
    }

    fn find(secs: &[ForYouSection], f: impl Fn(&ForYouKind) -> bool) -> Option<&ForYouSection> {
        secs.iter().find(|s| f(&s.kind))
    }

    fn summary(secs: &[ForYouSection]) -> Vec<(ForYouKind, Vec<String>)> {
        secs.iter().map(|s| (s.kind.clone(), paths(s))).collect()
    }

    #[test]
    fn cold_start_returns_nothing() {
        let (t, a) = lib(&[("A", "Rock", 10)]);
        let h = HashMap::new();
        let mut inp = input(&t, &a, &h);
        let fav: Vec<String> = (0..8).map(|j| tp(0, j)).collect();
        inp.favorites = &fav;
        assert!(build(&inp).is_empty());
    }

    #[test]
    fn heavy_rotation_orders_by_recent_event_count() {
        let (t, a) = lib(&[("A", "Rock", 6)]);
        let items: Vec<_> = (0..6).map(|j| (tp(0, j), 5, 2)).collect();
        let h = hist(&t, &items);
        let mut ev: Vec<(u64, String)> = Vec::new();
        for (j, n) in [(1, 5), (2, 3), (3, 2), (4, 1), (5, 1)] {
            for _ in 0..n {
                ev.push((NOW - DAY, tp(0, j)));
            }
        }
        ev.push((NOW - 20 * DAY, tp(0, 0)));
        let mut inp = input(&t, &a, &h);
        inp.events = Some(&ev);
        let secs = build(&inp);
        let heavy = find(&secs, |k| *k == ForYouKind::HeavyRotation).unwrap();
        let p = paths(heavy);
        assert_eq!(&p[..3], &[tp(0, 1), tp(0, 2), tp(0, 3)]);
        assert!(!p.contains(&tp(0, 0)), "event outside the window is ignored");
    }

    #[test]
    fn heavy_rotation_without_events_uses_recency_decay() {
        let (t, a) = lib(&[("A", "Rock", 5)]);
        let h = hist(
            &t,
            &[
                (tp(0, 0), 10, 12), // 10 * 0.5^1.2 = 4.35
                (tp(0, 1), 5, 1),   // 4.67
                (tp(0, 2), 1, 1),
                (tp(0, 3), 1, 2),
                (tp(0, 4), 50, 40), // outside the window
            ],
        );
        let secs = build(&input(&t, &a, &h));
        let heavy = find(&secs, |k| *k == ForYouKind::HeavyRotation).unwrap();
        assert_eq!(paths(heavy), vec![tp(0, 1), tp(0, 0), tp(0, 2), tp(0, 3)]);
    }

    #[test]
    fn rediscover_needs_plays_age_and_not_recent() {
        let names: Vec<String> = (0..8).map(|i| format!("Artist{i}")).collect();
        let entries: Vec<(&str, &str, usize)> =
            names.iter().map(|n| (n.as_str(), "Rock", 1)).collect();
        let (t, a) = lib(&entries);
        let h = hist(
            &t,
            &[
                (tp(0, 0), 5, 29),
                (tp(1, 0), 5, 31),
                (tp(2, 0), 9, UNKNOWN), // no timestamp is not "ancient"
                (tp(3, 0), 9, 90),
                (tp(4, 0), 4, 40),
                (tp(5, 0), 3, 35),
                (tp(6, 0), 4, 60),
                (tp(7, 0), 3, 100),
            ],
        );
        let recent = vec![tp(6, 0)];
        let mut inp = input(&t, &a, &h);
        inp.recent = &recent;
        let secs = build(&inp);
        let re = find(&secs, |k| *k == ForYouKind::Rediscover).unwrap();
        let mut p = paths(re);
        p.sort();
        assert_eq!(p, vec![tp(1, 0), tp(3, 0), tp(4, 0), tp(5, 0), tp(7, 0)]);
    }

    #[test]
    fn artists_group_case_insensitively() {
        let (t, a) = lib(&[("The Band", "Rock", 3), ("the band ", "Rock", 3)]);
        let h = hist(&t, &[(tp(0, 0), 4, 1), (tp(1, 0), 4, 1)]);
        let secs = build(&input(&t, &a, &h));
        let artists: Vec<_> = secs
            .iter()
            .filter(|s| matches!(s.kind, ForYouKind::MoreFromArtist { .. }))
            .collect();
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].tracks.len(), 6);
    }

    #[test]
    fn more_from_artist_lists_least_heard_first() {
        let (t, a) = lib(&[("A", "Rock", 6)]);
        let h = hist(&t, &[(tp(0, 0), 9, 1), (tp(0, 1), 3, 1)]);
        let secs = build(&input(&t, &a, &h));
        let s = find(&secs, |k| matches!(k, ForYouKind::MoreFromArtist { .. })).unwrap();
        let p = paths(s);
        assert_eq!(p.len(), 6);
        assert_eq!(p[4], tp(0, 1));
        assert_eq!(p[5], tp(0, 0));
    }

    #[test]
    fn unknown_genre_is_ignored() {
        let names: Vec<String> = (0..10).map(|i| format!("Art{i}")).collect();
        let entries: Vec<(&str, &str, usize)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), if i < 5 { "Unknown" } else { "Jazz" }, 1))
            .collect();
        let (t, a) = lib(&entries);
        let items: Vec<_> = (0..10).map(|i| (tp(i, 0), 3, 1)).collect();
        let h = hist(&t, &items);
        let secs = build(&input(&t, &a, &h));
        let genres: Vec<String> = secs
            .iter()
            .filter_map(|s| match &s.kind {
                ForYouKind::Genre { genre } => Some(genre.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(genres, vec!["Jazz".to_string()]);
    }

    #[test]
    fn at_most_two_artist_sections_share_a_genre() {
        let (t, a) = lib(&[
            ("R1", "Rock", 5),
            ("R2", "Rock", 5),
            ("R3", "Rock", 5),
            ("J1", "Jazz", 5),
        ]);
        let items: Vec<_> = (0..4).map(|i| (tp(i, 0), 10 - i as u64, 1)).collect();
        let h = hist(&t, &items);
        let secs = build(&input(&t, &a, &h));
        let names: Vec<String> = secs
            .iter()
            .filter_map(|s| match &s.kind {
                ForYouKind::MoreFromArtist { artist } => Some(artist.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(names.len(), 3);
        assert!(names.contains(&"J1".to_string()));
        assert!(!names.contains(&"R3".to_string()));
    }

    #[test]
    fn interleave_separates_same_kinds() {
        let mk = |kind, score| ForYouSection {
            kind,
            tracks: Vec::new(),
            albums: Vec::new(),
            score,
        };
        let art = |n: &str| ForYouKind::MoreFromArtist { artist: n.into() };
        let out = interleave(vec![
            mk(art("a"), 10.0),
            mk(art("b"), 9.0),
            mk(art("c"), 8.0),
            mk(ForYouKind::HeavyRotation, 1.0),
            mk(ForYouKind::Favorites, 0.5),
        ]);
        let ranks: Vec<u8> = out.iter().map(|s| kind_rank(&s.kind)).collect();
        assert_eq!(ranks, vec![2, 0, 2, 4, 2]);
    }

    #[test]
    fn genre_avoids_albums_used_by_artist_sections() {
        let (t, a) = lib(&[
            ("Star", "Rock", 5),
            ("B", "Rock", 1),
            ("C", "Rock", 1),
            ("D", "Rock", 1),
            ("E", "Rock", 1),
        ]);
        let mut items = vec![(tp(0, 0), 20, 1)];
        items.extend((1..5).map(|i| (tp(i, 0), 1, 1)));
        let h = hist(&t, &items);
        let secs = build(&input(&t, &a, &h));
        let g = find(&secs, |k| matches!(k, ForYouKind::Genre { .. })).unwrap();
        assert_eq!(g.albums.len(), 4);
        assert!(g.albums.iter().all(|al| al.id != "alb0"));
    }

    #[test]
    fn server_keys_fall_back_to_title_and_artist() {
        let tracks: Vec<Track> = (1..=5)
            .map(|i| track(format!("jellyfin:{i}"), "s".into(), format!("Song {i}"), "Foo"))
            .collect();
        let h: HashMap<String, PlayRecord> = (1..=4)
            .map(|i| {
                (
                    format!("ytmusic:zz{i}:u"),
                    PlayRecord {
                        title: format!("song {i}"),
                        artist: "FOO".into(),
                        plays: 3,
                        last_played: NOW - DAY,
                    },
                )
            })
            .collect();
        let fav = vec!["1".to_string(), "2".to_string(), "3".to_string(), "4".to_string()];
        let mut inp = input(&tracks, &[], &h);
        inp.favorites = &fav;
        let secs = build(&inp);
        let heavy = find(&secs, |k| *k == ForYouKind::HeavyRotation).unwrap();
        assert_eq!(heavy.tracks.len(), 4);
        assert!(heavy.tracks.iter().all(|t| t.path.to_string_lossy().starts_with("jellyfin:")));
        // Bare server ids resolve for favourites too.
        assert!(find(&secs, |k| *k == ForYouKind::Favorites).is_some());
    }

    #[test]
    fn same_seed_same_output_other_seed_differs() {
        let (t, a) = lib(&[("A", "Rock", 30)]);
        let h = hist(&t, &[(tp(0, 0), 3, 1)]);
        let fav: Vec<String> = (0..30).map(|j| tp(0, j)).collect();
        let mut inp = input(&t, &a, &h);
        inp.favorites = &fav;
        let one = summary(&build(&inp));
        assert_eq!(one, summary(&build(&inp)));
        inp.seed = 99;
        assert_ne!(one, summary(&build(&inp)));
    }

    #[test]
    fn too_small_sections_are_dropped() {
        let (t, a) = lib(&[("A", "Rock", 3), ("B", "Rock", 2)]);
        let items: Vec<_> = (0..3).map(|j| (tp(0, j), 5, 1)).collect();
        let h = hist(&t, &items);
        let fav = vec![tp(0, 0), tp(0, 1), tp(0, 2)];
        let mut inp = input(&t, &a, &h);
        inp.favorites = &fav;
        assert!(build(&inp).is_empty());
    }

    #[test]
    fn favorites_deprioritise_recently_played() {
        let (t, a) = lib(&[("A", "Rock", 10)]);
        let h = hist(&t, &[(tp(0, 0), 1, 1)]);
        let fav: Vec<String> = (0..8).map(|j| tp(0, j)).collect();
        let recent = vec![tp(0, 0), tp(0, 1), tp(0, 2)];
        let mut inp = input(&t, &a, &h);
        inp.favorites = &fav;
        inp.recent = &recent;
        let secs = build(&inp);
        let f = find(&secs, |k| *k == ForYouKind::Favorites).unwrap();
        let p = paths(f);
        assert_eq!(p.len(), 8);
        let tail: HashSet<_> = p[5..].iter().cloned().collect();
        assert_eq!(tail, recent.into_iter().collect::<HashSet<_>>());
    }

    fn tagged_lib() -> Vec<Track> {
        (1..=6)
            .map(|i| track(format!("jellyfin:id{i}:tag{i}"), "s".into(), format!("S{i}"), "Foo"))
            .collect()
    }

    fn rec(plays: u64, days: u64) -> PlayRecord {
        PlayRecord {
            title: "unmatched".into(),
            artist: String::new(),
            plays,
            last_played: NOW - days * DAY,
        }
    }

    #[test]
    fn bare_ids_resolve_tagged_server_paths_for_favorites() {
        let tracks = tagged_lib();
        let h: HashMap<String, PlayRecord> =
            [("x".to_string(), rec(1, 1))].into_iter().collect();
        let fav: Vec<String> = (1..=5).map(|i| format!("id{i}")).collect();
        let mut inp = input(&tracks, &[], &h);
        inp.favorites = &fav;
        let secs = build(&inp);
        let f = find(&secs, |k| *k == ForYouKind::Favorites).unwrap();
        assert_eq!(f.tracks.len(), 5);
    }

    #[test]
    fn bare_recent_ids_demote_tagged_favorites() {
        let tracks = tagged_lib();
        let h: HashMap<String, PlayRecord> =
            [("x".to_string(), rec(1, 1))].into_iter().collect();
        let fav: Vec<String> = (1..=6).map(|i| format!("id{i}")).collect();
        let recent = vec!["id1".to_string(), "id2".to_string()];
        let mut inp = input(&tracks, &[], &h);
        inp.favorites = &fav;
        inp.recent = &recent;
        let secs = build(&inp);
        let f = find(&secs, |k| *k == ForYouKind::Favorites).unwrap();
        let tail: HashSet<_> = paths(f)[4..].iter().cloned().collect();
        let want: HashSet<_> =
            ["jellyfin:id1:tag1", "jellyfin:id2:tag2"].map(String::from).into_iter().collect();
        assert_eq!(tail, want);
    }

    #[test]
    fn history_with_other_tag_resolves_by_id_segment() {
        let tracks = tagged_lib();
        let h: HashMap<String, PlayRecord> = (1..=5)
            .map(|i| (format!("jellyfin:id{i}:othertag"), rec(3, 1)))
            .collect();
        let secs = build(&input(&tracks, &[], &h));
        let heavy = find(&secs, |k| *k == ForYouKind::HeavyRotation).unwrap();
        assert_eq!(heavy.tracks.len(), 5);
    }

    fn skips_of(items: &[(&str, u64, usize)]) -> Vec<(u64, String)> {
        items
            .iter()
            .flat_map(|(k, days, n)| (0..*n).map(move |_| (NOW - days * DAY, k.to_string())))
            .collect()
    }

    fn heavy_paths(secs: &[ForYouSection]) -> Vec<String> {
        find(secs, |k| *k == ForYouKind::HeavyRotation).map(paths).unwrap_or_default()
    }

    fn artist_scores(secs: &[ForYouSection]) -> Vec<(String, f64)> {
        let mut v: Vec<_> = secs
            .iter()
            .filter_map(|s| match &s.kind {
                ForYouKind::MoreFromArtist { artist } => Some((artist.clone(), s.score)),
                _ => None,
            })
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }

    #[test]
    fn skipped_track_is_excluded_everywhere() {
        let (t, a) = lib(&[("A", "Rock", 6)]);
        let items: Vec<_> = (0..6).map(|j| (tp(0, j), 1, 1)).collect();
        let h = hist(&t, &items);
        let fav: Vec<String> = (0..6).map(|j| tp(0, j)).collect();
        let sk = skips_of(&[(&tp(0, 0), 1, 3)]);
        let mut inp = input(&t, &a, &h);
        inp.favorites = &fav;
        assert!(heavy_paths(&build(&inp)).contains(&tp(0, 0)));
        inp.skips = Some(&sk);
        let secs = build(&inp);
        for s in &secs {
            assert!(!paths(s).contains(&tp(0, 0)), "{:?} still has it", s.kind);
        }
        assert_eq!(heavy_paths(&secs).len(), 5);
    }

    #[test]
    fn single_skip_or_heavy_play_count_does_not_exclude() {
        let (t, a) = lib(&[("A", "Rock", 6)]);
        let mut items: Vec<_> = (1..6).map(|j| (tp(0, j), 1, 1)).collect();
        items.push((tp(0, 0), 30, 1));
        let h = hist(&t, &items);
        let one = skips_of(&[(&tp(0, 0), 1, 1)]);
        let two = skips_of(&[(&tp(0, 0), 1, 2)]);
        let mut inp = input(&t, &a, &h);
        inp.skips = Some(&one);
        assert!(heavy_paths(&build(&inp)).contains(&tp(0, 0)));
        inp.skips = Some(&two);
        assert!(heavy_paths(&build(&inp)).contains(&tp(0, 0)));
        // A lone skip of a barely played track also stays.
        let lone = skips_of(&[(&tp(0, 1), 1, 1)]);
        inp.skips = Some(&lone);
        assert!(heavy_paths(&build(&inp)).contains(&tp(0, 1)));
    }

    #[test]
    fn server_key_skips_resolve_like_history() {
        let tracks = tagged_lib();
        let h: HashMap<String, PlayRecord> = (1..=6)
            .map(|i| (format!("jellyfin:id{i}:othertag"), rec(1, 1)))
            .collect();
        let mut inp = input(&tracks, &[], &h);
        assert_eq!(heavy_paths(&build(&inp)).len(), 6);
        // Differently tagged path and bare id both hit jellyfin:id1:tag1.
        let sk = skips_of(&[("jellyfin:id1:zzz", 1, 1), ("id1", 1, 1)]);
        inp.skips = Some(&sk);
        let heavy = heavy_paths(&build(&inp));
        assert_eq!(heavy.len(), 5);
        assert!(!heavy.contains(&"jellyfin:id1:tag1".to_string()));
    }

    #[test]
    fn frequently_skipped_artist_loses_rank_then_section() {
        let (t, a) = lib(&[("A", "Rock", 5), ("B", "Jazz", 5)]);
        let h = hist(&t, &[(tp(0, 0), 4, 1), (tp(1, 0), 4, 3)]);
        let base = artist_scores(&build(&input(&t, &a, &h)));
        assert_eq!(base[0].0, "A");

        // Two skips of an unplayed A track: A's weight shrinks, B overtakes.
        let some = skips_of(&[(&tp(0, 4), 1, 2)]);
        let mut inp = input(&t, &a, &h);
        inp.skips = Some(&some);
        let secs = build(&inp);
        let ranked = artist_scores(&secs);
        assert_eq!(ranked[0].0, "B");
        assert!(ranked.iter().any(|(n, _)| n == "A"));
        let a_section = find(&secs, |k| matches!(k, ForYouKind::MoreFromArtist { artist } if artist == "A")).unwrap();
        assert!(!paths(a_section).contains(&tp(0, 4)), "skipped track is not offered");

        // Skipping nearly everything: the section goes away, B stays.
        let many = skips_of(&[
            (&tp(0, 0), 1, 8),
            (&tp(0, 1), 1, 8),
            (&tp(0, 2), 1, 8),
            (&tp(0, 3), 1, 8),
        ]);
        inp.skips = Some(&many);
        let ranked = artist_scores(&build(&inp));
        assert_eq!(ranked.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), vec!["B"]);
    }

    #[test]
    fn genre_sinks_albums_of_skipped_artists() {
        let (t, a) = lib(&[
            ("Star", "Rock", 5),
            ("B", "Rock", 1),
            ("C", "Rock", 1),
            ("D", "Rock", 1),
            ("E", "Rock", 1),
            ("F", "Rock", 1),
        ]);
        let mut items = vec![(tp(0, 0), 20, 1)];
        items.extend((1..6).map(|i| (tp(i, 0), 1, 1)));
        let h = hist(&t, &items);
        let sk = skips_of(&[(&tp(1, 0), 1, 2)]);
        let mut inp = input(&t, &a, &h);
        inp.skips = Some(&sk);
        let secs = build(&inp);
        let g = find(&secs, |k| matches!(k, ForYouKind::Genre { .. })).unwrap();
        assert_eq!(g.albums.len(), 5);
        assert_eq!(g.albums.last().unwrap().artist, "B");
        assert!(!paths(g).contains(&tp(1, 0)));
    }

    #[test]
    fn no_relevant_skips_means_identical_output() {
        let (t, a) = lib(&[("A", "Rock", 6), ("B", "Jazz", 5)]);
        let items: Vec<_> = (0..4).map(|j| (tp(0, j), 3, 2)).collect();
        let h = hist(&t, &items);
        let fav: Vec<String> = (0..6).map(|j| tp(0, j)).collect();
        let mut inp = input(&t, &a, &h);
        inp.favorites = &fav;
        let base = summary(&build(&inp));
        let empty: Vec<(u64, String)> = Vec::new();
        let stale = skips_of(&[(&tp(0, 0), 90, 5), ("/not/in/library.flac", 1, 5)]);
        for sk in [&empty, &stale] {
            inp.skips = Some(sk);
            assert_eq!(summary(&build(&inp)), base);
        }
    }
}
