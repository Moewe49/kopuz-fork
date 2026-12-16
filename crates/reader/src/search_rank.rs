//! Relevance scoring for free-text track search.
//!
//! A query such as "drugs you should try travis scott" mixes title and artist
//! words, so it is not a substring of any single field. Scoring works per
//! token across title / artist / album and rewards tracks whose title words
//! are all covered by the query.

use crate::models::Track;

fn fold_char(c: char) -> Option<char> {
    let c = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'ñ' | 'ń' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        'ß' => 's',
        c => c,
    };
    if c.is_alphanumeric() { Some(c) } else { None }
}

/// Lowercased, diacritic-folded words of `s`; punctuation separates words.
pub fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        match fold_char(ch) {
            Some(c) => cur.push(c),
            None if !cur.is_empty() => out.push(std::mem::take(&mut cur)),
            None => {}
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// 10 exact word, 7 word prefix, 4 substring; 0 when the token is absent.
fn token_score(token: &str, field_words: &[String]) -> f32 {
    let mut best = 0.0f32;
    for w in field_words {
        let s = if w == token {
            10.0
        } else if w.starts_with(token) {
            7.0
        } else if w.contains(token) {
            4.0
        } else {
            0.0
        };
        best = best.max(s);
    }
    best
}

/// Score of a track for the query words `q`; `None` unless every query word
/// matches the title, artist or album.
pub fn score(q: &[String], title: &str, artist: &str, album: &str) -> Option<f32> {
    if q.is_empty() {
        return None;
    }
    let tw = words(title);
    let aw = words(artist);
    let bw = words(album);
    let mut total = 0.0f32;
    for t in q {
        let s = token_score(t, &tw)
            .max(token_score(t, &aw) * 0.8)
            .max(token_score(t, &bw) * 0.4);
        if s == 0.0 {
            return None;
        }
        total += s;
    }
    // Title fully explained by the query ("drugs you should try it" vs the
    // query "drugs you should try travis scott") is the strongest signal.
    if !tw.is_empty() {
        let covered = tw.iter().filter(|w| q.iter().any(|t| t == *w)).count();
        total += 30.0 * covered as f32 / tw.len() as f32;
        // Penalise title words the query does not mention at all.
        total -= 0.5 * (tw.len() - covered) as f32;
    }
    if !aw.is_empty() && aw.iter().all(|w| q.iter().any(|t| t == w)) {
        total += 10.0;
    }
    Some(total)
}

/// Like [`score`] but never drops a track: non-matching ones score 0, so
/// the provider's own relevance order survives for them (stable sort).
pub fn score_lenient(q: &[String], title: &str, artist: &str, album: &str) -> f32 {
    score(q, title, artist, album).unwrap_or(0.0)
}

/// Stable re-rank of provider results: full matches first, best score first.
pub fn rank_tracks(tracks: &mut [Track], query: &str) {
    let q = words(query);
    if q.is_empty() {
        return;
    }
    let mut keyed: Vec<(f32, Track)> = tracks
        .iter()
        .cloned()
        .map(|t| (score_lenient(&q, &t.title, &t.artist, &t.album), t))
        .collect();
    keyed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (slot, (_, t)) in tracks.iter_mut().zip(keyed) {
        *slot = t;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_title_artist_query_ranks_exact_song_first() {
        let q = words("drugs you should try travis scott");
        let target = score(&q, "Drugs You Should Try It", "Travis Scott", "Birds").unwrap();
        let other = score(&q, "Sicko Mode", "Travis Scott", "Astroworld");
        assert!(other.is_none());
        let partial = score(&q, "Drugs", "Travis Scott Fan", "x").unwrap_or(0.0);
        assert!(target > partial);
    }

    #[test]
    fn diacritics_and_case_fold() {
        assert_eq!(words("Beyoncé – Déjà Vu"), vec!["beyonce", "deja", "vu"]);
    }
}
