//! Build the real mix shelf for a made-up listener and print it.
//!
//! The listener is this list, not whoever runs it: nothing is read from the
//! app's own data. Everything goes through the code the app uses, anonymously.
//!
//! `cargo run -p server --example mix_probe [day]`

use std::collections::HashSet;

use server::genres::ArtistGenres;
use server::taste_mixes::{self, Heard, Input};

/// Someone with several unrelated tastes, and some names that are easily
/// mistaken for another artist (bôa, Ashe, Dean).
const SONGS: &[(&str, &str, f32)] = &[
    ("Beach House", "Space Song", 6.0),
    ("Cocteau Twins", "Heaven or Las Vegas", 4.0),
    ("Slowdive", "When the Sun Hits", 5.0),
    ("my bloody valentine", "When You Sleep", 3.0),
    ("Clairo", "Bags", 5.0),
    ("beabadoobee", "Glue Song", 4.0),
    ("bôa", "Duvet", 4.0),
    ("Ashe", "Moral of the Story", 2.0),
    ("Metallica", "Master of Puppets", 3.0),
    ("Gojira", "Silvera", 3.0),
    ("Kendrick Lamar", "Money Trees", 4.0),
    ("MF DOOM", "Doomsday", 3.0),
    ("Daft Punk", "Around the World", 2.0),
    ("Fred again..", "Delilah (pull me out of this)", 3.0),
    ("Miles Davis", "So What", 2.0),
    ("Bill Evans", "Peace Piece", 2.0),
];

#[tokio::main]
async fn main() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let seed = std::env::args()
        .nth(1)
        .and_then(|d| d.parse().ok())
        .unwrap_or(now / 86_400);

    let mut heard = Vec::new();
    for (artist, title, weight) in SONGS {
        let query = format!("{artist} {title}");
        match server::ytmusic::search::music_search_tracks(&query, None).await {
            Ok(found) => match found.into_iter().next() {
                Some(track) => heard.push(Heard {
                    track,
                    weight: *weight,
                }),
                None => println!("no result for {query}"),
            },
            Err(e) => println!("search failed for {query}: {e}"),
        }
    }
    let likes: Vec<String> = heard
        .iter()
        .take(6)
        .map(|h| server::recommend::track_key(&h.track.path))
        .collect();

    let started = std::time::Instant::now();
    let mut genres = ArtistGenres::default();
    let input = Input {
        anchors: likes,
        heard,
        measured: None,
        exclude: HashSet::new(),
        cookies: String::new(),
        now,
        seed,
    };
    let shelf = taste_mixes::build(input, &mut genres, |partial, known| {
        println!(
            "{:5.1}s  {} mixes, {} artists known",
            started.elapsed().as_secs_f32(),
            partial.len(),
            known.len()
        );
        true
    })
    .await
    .unwrap_or_default();
    println!(
        "{:5.1}s  {} mixes, {} artists known\n",
        started.elapsed().as_secs_f32(),
        shelf.len(),
        genres.len()
    );
    for mix in &shelf {
        println!("## {} [{:?}] {} tracks", mix.name, mix.kind, mix.tracks.len());
        for t in &mix.tracks {
            let known: Vec<&str> = genres
                .get(&t.artist)
                .into_iter()
                .flatten()
                .map(|(l, _)| l.as_str())
                .collect();
            println!("   {} - {}  [{}]", t.artist, t.title, known.join(", "));
        }
    }
}
