//! Deterministic "Song Radio" — given a seed track and a library, produce
//! a ranked list of similar tracks, shuffling with a reproducible seed.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::models::{Album, Track};

/// Build a "Song Radio" list starting with `seed`.
///
/// * `result[0]` is always `seed`.
/// * Up to `len - 1` additional tracks are drawn from `tracks`, never
///   duplicating the seed's path and never including the seed itself.
///
/// ## Scoring (per candidate)
/// * Same artist (case-insensitive, `Track.artist` or any entry in
///   `Track.artists`) … **+3**
/// * Same album genre (looked up via `Track.album_id` → `Album.genre`,
///   case-insensitive, ignored when genre is `"Unknown"` or empty) … **+2**
/// * `ln(1 + play_counts[path])` … floating-point bonus
///
/// Candidates with a total score of `0` are excluded.
///
/// ## Diversity limits
/// * At most **3 tracks** from the seed's own album.
/// * At most **40 %** of the result may come from the seed's artist.
///
/// ## Deterministic shuffle
/// Each candidate gets a small jitter from splitmix64 seeded with
/// `rng_seed`. Tracks are sorted by score + jitter and then greedily
/// selected, avoiding two consecutive tracks by the same artist when
/// possible.
pub fn build(
    seed: &Track,
    tracks: &[Track],
    albums: &[Album],
    play_counts: &HashMap<String, u64>,
    rng_seed: u64,
    len: usize,
) -> Vec<Track> {
    if len == 0 {
        return Vec::new();
    }
    let mut result: Vec<Track> = vec![seed.clone()];
    if len == 1 {
        return result;
    }

    let genres: HashMap<&str, String> = albums
        .iter()
        .filter_map(|a| normalized_genre(&a.genre).map(|g| (a.id.as_str(), g)))
        .collect();
    let seed_artist = seed.artist.to_lowercase();
    let seed_genre = genres.get(seed.album_id.as_str());

    let mut seen: HashSet<&Path> = HashSet::new();
    seen.insert(seed.path.as_path());

    let mut candidates: Vec<Candidate> = Vec::new();
    for t in tracks {
        if !seen.insert(t.path.as_path()) {
            continue;
        }
        let artist_key = t.artist.to_lowercase();
        let is_seed_artist = artist_key == seed_artist
            || t.artists.iter().any(|a| a.to_lowercase() == seed_artist);
        let mut score = 0.0;
        if is_seed_artist {
            score += 3.0;
        }
        if let (Some(sg), Some(tg)) = (seed_genre, genres.get(t.album_id.as_str()))
            && sg == tg
        {
            score += 2.0;
        }
        let plays = play_counts
            .get(t.path.to_string_lossy().as_ref())
            .copied()
            .unwrap_or(0);
        score += (1.0 + plays as f64).ln();
        if score <= 0.0 {
            continue;
        }
        let jitter = (splitmix64(rng_seed ^ fnv1a(&t.path.to_string_lossy())) % 100) as f64
            / 1000.0;
        candidates.push(Candidate {
            track: t,
            score: score + jitter,
            artist_key,
            is_seed_artist,
            is_seed_album: t.album_id == seed.album_id,
        });
    }

    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.track.path.cmp(&b.track.path))
    });

    let max_seed_artist = (len as f64 * MAX_SEED_ARTIST_SHARE).ceil() as usize;
    let mut used = vec![false; candidates.len()];
    let mut prev_artist = seed_artist;
    let (mut from_artist, mut from_album) = (0usize, 0usize);

    while result.len() < len {
        let mut first_ok: Option<usize> = None;
        let mut pick: Option<usize> = None;
        for (i, c) in candidates.iter().enumerate() {
            if used[i]
                || (c.is_seed_artist && from_artist >= max_seed_artist)
                || (c.is_seed_album && from_album >= MAX_SEED_ALBUM_TRACKS)
            {
                continue;
            }
            first_ok.get_or_insert(i);
            if c.artist_key != prev_artist {
                pick = Some(i);
                break;
            }
        }
        // Fall back to a consecutive same-artist track only if nothing else is left.
        let Some(i) = pick.or(first_ok) else { break };
        used[i] = true;
        let c = &candidates[i];
        from_artist += usize::from(c.is_seed_artist);
        from_album += usize::from(c.is_seed_album);
        prev_artist = c.artist_key.clone();
        result.push(c.track.clone());
    }

    result
}

const MAX_SEED_ARTIST_SHARE: f64 = 0.4;
const MAX_SEED_ALBUM_TRACKS: usize = 3;

struct Candidate<'a> {
    track: &'a Track,
    score: f64,
    artist_key: String,
    is_seed_artist: bool,
    is_seed_album: bool,
}

fn normalized_genre(genre: &str) -> Option<String> {
    let g = genre.trim().to_lowercase();
    (!g.is_empty() && g != "unknown").then_some(g)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &str, album_id: &str, artist: &str, title: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: album_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            album: String::new(),
            duration: 0,
            khz: 0,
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

    fn album(id: &str, genre: &str) -> Album {
        Album {
            id: id.to_string(),
            title: format!("Album {}", id),
            artist: String::new(),
            genre: genre.to_string(),
            year: 2000,
            cover_path: None,
            manual_cover: false,
        }
    }

    #[test]
    fn seed_is_always_first() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks = vec![
            track("/s/1.flac", "a2", "Bob", "Song 1"),
            track("/s/2.flac", "a3", "Carol", "Song 2"),
        ];
        let albums = vec![album("a1", "Rock"), album("a2", "Jazz"), album("a3", "Pop")];
        let result = build(&seed, &tracks, &albums, &HashMap::new(), 42, 3);
        assert_eq!(result[0].path.to_string_lossy(), "/s/0.flac");
    }

    #[test]
    fn no_duplicate_paths() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks = vec![
            track("/s/1.flac", "a1", "Alice", "Song 1"),
            track("/s/2.flac", "a1", "Alice", "Song 2"),
            track("/s/3.flac", "a1", "Alice", "Song 3"),
        ];
        let albums = vec![album("a1", "Rock")];
        let result = build(&seed, &tracks, &albums, &HashMap::new(), 42, 10);
        let paths: Vec<_> = result.iter().map(|t| t.path.to_string_lossy()).collect();
        assert_eq!(paths.len(), paths.iter().collect::<std::collections::HashSet<_>>().len());
    }

    #[test]
    fn len_is_respected() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks: Vec<Track> = (1..=20)
            .map(|i| track(&format!("/s/{}.flac", i), "a1", "Alice", &format!("Song {}", i)))
            .collect();
        let albums = vec![album("a1", "Rock")];
        let result = build(&seed, &tracks, &albums, &HashMap::new(), 42, 5);
        assert!(result.len() <= 5);
    }

    #[test]
    fn genre_and_artist_matching() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks = vec![
            track("/s/1.flac", "a2", "Alice", "Song 1"),    // +3 same artist
            track("/s/2.flac", "a1", "Bob", "Song 2"),       // +2 same genre
            track("/s/3.flac", "a3", "Bob", "Song 3"),       // +0 excluded
            track("/s/4.flac", "a3", "Carol", "Song 4"),     // +0 excluded
        ];
        let albums = vec![
            album("a1", "Rock"),
            album("a2", "Rock"),
            album("a3", "Pop"),
        ];
        let result = build(&seed, &tracks, &albums, &HashMap::new(), 42, 10);
        // Song 0 is seed (first), Song 1 should rank higher (+3) than Song 2 (+2).
        assert_eq!(result[0].path.to_string_lossy(), "/s/0.flac");
        let paths: Vec<String> = result.iter().map(|t| t.path.to_string_lossy().into_owned()).collect();
        // Zero-score tracks are excluded; the two related ones remain.
        // Song 1 (same artist) cannot directly follow the Alice seed.
        assert_eq!(paths, vec!["/s/0.flac", "/s/2.flac", "/s/1.flac"]);
    }

    #[test]
    fn empty_library_returns_only_seed() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks: Vec<Track> = vec![];
        let albums: Vec<Album> = vec![];
        let result = build(&seed, &tracks, &albums, &HashMap::new(), 42, 5);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path.to_string_lossy(), "/s/0.flac");
    }

    use std::path::PathBuf;

    /// Related library: `n` tracks per artist, each on its own "Rock" album.
    fn library(artists: &[&str], n: usize) -> (Vec<Track>, Vec<Album>) {
        let mut tracks = Vec::new();
        let mut albums = Vec::new();
        for a in artists {
            for i in 0..n {
                let id = format!("al-{a}-{i}");
                tracks.push(track(&format!("/{a}/{i}.flac"), &id, a, "t"));
                albums.push(album(&id, "Rock"));
            }
        }
        albums.push(album("seed", "Rock"));
        (tracks, albums)
    }

    fn count_artist(r: &[Track], a: &str) -> usize {
        r.iter().filter(|t| t.artist == a).count()
    }

    #[test]
    fn fills_requested_length_from_related_library() {
        let seed = track("/seed.flac", "seed", "Alice", "s");
        let (tracks, albums) = library(&["Bob", "Carol", "Dave"], 10);
        let r = build(&seed, &tracks, &albums, &HashMap::new(), 7, 20);
        assert!(r.len() > 1);
        assert_eq!(r.len(), 20);
        let uniq: HashSet<_> = r.iter().map(|t| t.path.clone()).collect();
        assert_eq!(uniq.len(), r.len());
    }

    #[test]
    fn avoids_consecutive_same_artist() {
        let seed = track("/seed.flac", "seed", "Alice", "s");
        let (tracks, albums) = library(&["Alice", "Bob", "Carol"], 10);
        let r = build(&seed, &tracks, &albums, &HashMap::new(), 3, 15);
        assert_eq!(r.len(), 15);
        for w in r.windows(2) {
            assert_ne!(w[0].artist, w[1].artist);
        }
    }

    #[test]
    fn caps_seed_artist_at_forty_percent() {
        let seed = track("/seed.flac", "seed", "Alice", "s");
        let (tracks, albums) = library(&["Alice", "Bob"], 30);
        let r = build(&seed, &tracks, &albums, &HashMap::new(), 1, 20);
        assert_eq!(r.len(), 20);
        assert!(count_artist(&r[1..], "Alice") <= 8);
    }

    #[test]
    fn caps_seed_album_at_three() {
        let seed = track("/seed.flac", "seed", "Alice", "s");
        let (mut tracks, albums) = library(&["Carol"], 15);
        for i in 0..10 {
            tracks.push(track(&format!("/Bob/{i}.flac"), "seed", "Bob", "t"));
        }
        let r = build(&seed, &tracks, &albums, &HashMap::new(), 5, 12);
        assert!(r[1..].iter().filter(|t| t.album_id == "seed").count() <= 3);
        assert_eq!(r.len(), 12);
    }

    #[test]
    fn play_counts_are_per_candidate() {
        let seed = track("/seed.flac", "seed", "Alice", "s");
        let tracks = vec![
            track("/a.flac", "seed", "Bob", "a"),
            track("/b.flac", "seed", "Bob", "b"),
        ];
        let albums = vec![album("seed", "Rock")];
        let mut plays = HashMap::new();
        plays.insert("/b.flac".to_string(), 1000u64);
        plays.insert(seed.path.to_string_lossy().into_owned(), 99999u64);
        let r = build(&seed, &tracks, &albums, &plays, 0, 3);
        assert_eq!(r[1].path, PathBuf::from("/b.flac"));
    }

    #[test]
    fn same_rng_seed_produces_identical_result() {
        let seed = track("/s/0.flac", "a1", "Alice", "Song 0");
        let tracks: Vec<Track> = (1..=10)
            .map(|i| track(&format!("/s/{}.flac", i), "a1", "Alice", &format!("Song {}", i)))
            .collect();
        let albums = vec![album("a1", "Rock")];
        let result1 = build(&seed, &tracks, &albums, &HashMap::new(), 42, 10);
        let result2 = build(&seed, &tracks, &albums, &HashMap::new(), 42, 10);
        assert_eq!(result1.len(), result2.len());
        for (a, b) in result1.iter().zip(result2.iter()) {
            assert_eq!(a.path, b.path);
        }
    }
}
