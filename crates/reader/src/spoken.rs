//! Glue between spoken-word content and the rest of the app: telling spoken
//! queue entries apart from music, building queue tracks from episodes and
//! books, keeping audiobook folders out of the music scan, and the "Continue
//! listening" shelf.
//!
//! Convention (no new field on `Track`, which is built in many places):
//! * `Track::album_id` of every spoken track is `SpokenRef::to_key()`.
//! * Podcast episodes use the path `podcast:<feed_id>:<episode_id>`, resolved at
//!   play time to the downloaded file or the stream URL (like `jellyfin:` paths).
//! * Audiobook files use their real file path.
//!
//! Work packages: `SP-R15` (refs, tracks, roots), `SP-R16` (shelf).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use config::podcast::{Episode, Subscription};
use config::spoken::{
    PLAYED_TAIL_SECS, SHELF_MIN_SECS, SpokenKind, SpokenProgress, SpokenRef, is_valid_spoken_id,
};

use crate::audiobook::Book;
use crate::models::Track;

/// Path scheme of podcast episode queue entries.
pub const PODCAST_PATH_SCHEME: &str = "podcast";

/// `podcast:<feed_id>:<episode_id>`.
pub fn podcast_path(feed_id: &str, episode_id: &str) -> String {
    format!("{PODCAST_PATH_SCHEME}:{feed_id}:{episode_id}")
}

/// Inverse of [`podcast_path`]; `None` unless the scheme is exactly lower-case
/// `podcast`, both ids are valid (`config::spoken::is_valid_spoken_id`) and nothing
/// follows.
pub fn parse_podcast_path(path: &str) -> Option<(String, String)> {
    let mut parts = path.split(':');
    let (Some(scheme), Some(feed_id), Some(episode_id), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if scheme != PODCAST_PATH_SCHEME
        || !is_valid_spoken_id(feed_id)
        || !is_valid_spoken_id(episode_id)
    {
        return None;
    }
    Some((feed_id.to_string(), episode_id.to_string()))
}

/// The spoken reference of a track: `album_id` parsed as a [`SpokenRef`]; if that
/// fails and the path is a podcast path, the reference built from the path;
/// otherwise `None` (music, radio, server tracks).
pub fn spoken_ref(track: &Track) -> Option<SpokenRef> {
    if let Some(parsed) = SpokenRef::parse(&track.album_id) {
        return Some(parsed);
    }
    let (feed_id, episode_id) = parse_podcast_path(track.path.to_str()?)?;
    Some(SpokenRef::podcast(&feed_id, &episode_id))
}

pub fn is_spoken(track: &Track) -> bool {
    spoken_ref(track).is_some()
}

/// Every place that counts plays (`listen_counts`, `play_history`, `recently_played`,
/// `plays.jsonl`, scrobbles, For You, rediscover, smart-playlist history) must ask
/// this first. Spoken items never count as music listens.
pub fn counts_as_music_listen(track: &Track) -> bool {
    !is_spoken(track)
}

/// `tracks` without spoken ones (order kept).
pub fn without_spoken(tracks: &[Track]) -> Vec<Track> {
    tracks
        .iter()
        .filter(|t| counts_as_music_listen(t))
        .cloned()
        .collect()
}

/// Is `path` inside one of `roots`? Plain `Path::starts_with` semantics: a
/// component-wise prefix test (`/books2/x` is NOT inside `/books`), no
/// canonicalisation and no I/O. A root equal to the path counts as inside. Empty
/// `roots` -> `false`.
/// The music scanner skips files for which this is true.
pub fn is_in_spoken_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .filter(|root| !root.as_os_str().is_empty())
        .any(|root| path.starts_with(root))
}

/// Queue track for a podcast episode.
/// `path = podcast_path(&sub.id, &ep.id)`, `album_id = SpokenRef::podcast(..).to_key()`,
/// `title = ep.title`, `artist = album = sub.title`, `duration = ep.duration_secs or 0`,
/// `track_number = ep.episode_number`, `disc_number = ep.season`; format/quality
/// fields empty/zero, no MusicBrainz ids, no replay gain.
pub fn episode_track(sub: &Subscription, ep: &Episode) -> Track {
    Track {
        path: PathBuf::from(podcast_path(&sub.id, &ep.id)),
        album_id: SpokenRef::podcast(&sub.id, &ep.id).to_key(),
        title: ep.title.clone(),
        artist: sub.title.clone(),
        album: sub.title.clone(),
        duration: u64::from(ep.duration_secs.unwrap_or(0)),
        khz: 0,
        bitrate: 0,
        bit_depth: 0,
        format: String::new(),
        track_number: ep.episode_number,
        disc_number: ep.season,
        musicbrainz_release_id: None,
        musicbrainz_recording_id: None,
        musicbrainz_track_id: None,
        playlist_item_id: None,
        artists: vec![],
        replay_gain: Default::default(),
    }
}

/// Queue track for file `file_index` of `book`; `None` if the index is out of range.
/// `path = file.path`, `album_id = SpokenRef::audiobook(&book.id, file_index).to_key()`,
/// `title = file.title`, or the book title when that is empty, `artist = book.author`,
/// `album = book.title`, `duration = file.duration_secs`, `track_number = file_index + 1`.
pub fn book_file_track(book: &Book, file_index: usize) -> Option<Track> {
    let file = book.files.get(file_index)?;
    let title = if file.title.is_empty() {
        book.title.clone()
    } else {
        file.title.clone()
    };
    Some(Track {
        path: file.path.clone(),
        album_id: SpokenRef::audiobook(&book.id, file_index).to_key(),
        title,
        artist: book.author.clone(),
        album: book.title.clone(),
        duration: u64::from(file.duration_secs),
        khz: 0,
        bitrate: 0,
        bit_depth: 0,
        format: String::new(),
        track_number: u32::try_from(file_index.saturating_add(1)).ok(),
        disc_number: None,
        musicbrainz_release_id: None,
        musicbrainz_recording_id: None,
        musicbrainz_track_id: None,
        playlist_item_id: None,
        artists: vec![],
        replay_gain: Default::default(),
    })
}

// --- continue listening ------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ContinueItem {
    pub kind: SpokenKind,
    /// Feed id / book id.
    pub container: String,
    /// Episode id / file index.
    pub item: String,
    pub title: String,
    /// Show title / author.
    pub subtitle: String,
    /// Image URL or local path, whichever the item has.
    pub cover: Option<String>,
    /// Podcast: position in the episode. Book: GLOBAL position in the whole book.
    pub position_secs: u64,
    /// Podcast: episode duration. Book: `total_secs`. `None`/0 = unknown.
    pub duration_secs: Option<u64>,
    pub last_played_at: u64,
}

pub struct ShelfInput<'a> {
    pub subscriptions: &'a [Subscription],
    /// Episode metadata by feed id.
    pub episodes: &'a HashMap<String, Vec<Episode>>,
    pub progress: &'a SpokenProgress,
    pub books: &'a [Book],
}

/// One candidate per started item: for every `progress.episodes` entry whose feed and
/// episode still exist (key `SpokenRef::podcast(feed, ep).to_key()`; entries with
/// `played == true` are skipped) and for every book that has a `progress.books` entry
/// (finished books skipped). Cover: episode image, else the show's image; for books the
/// `cover_path`. Order unspecified; no further filtering (that is [`continue_listening`]).
pub fn build_continue_items(input: &ShelfInput) -> Vec<ContinueItem> {
    let mut items = Vec::new();

    for sub in input.subscriptions {
        let Some(episodes) = input.episodes.get(&sub.id) else {
            continue;
        };
        for ep in episodes {
            let key = SpokenRef::podcast(&sub.id, &ep.id).to_key();
            let Some(progress) = input.progress.episodes.get(&key) else {
                continue;
            };
            if progress.played {
                continue;
            }
            items.push(ContinueItem {
                kind: SpokenKind::Podcast,
                container: sub.id.clone(),
                item: ep.id.clone(),
                title: ep.title.clone(),
                subtitle: sub.title.clone(),
                cover: ep.image_url.clone().or_else(|| sub.image_url.clone()),
                position_secs: u64::from(progress.position_secs),
                duration_secs: ep.duration_secs.map(u64::from),
                last_played_at: progress.last_played_at,
            });
        }
    }

    for book in input.books {
        let Some(progress) = input.progress.books.get(&book.id) else {
            continue;
        };
        if progress.finished {
            continue;
        }
        let before: u64 = book
            .files
            .iter()
            .take(progress.file_index as usize)
            .map(|f| u64::from(f.duration_secs))
            .sum();
        items.push(ContinueItem {
            kind: SpokenKind::Audiobook,
            container: book.id.clone(),
            item: progress.file_index.to_string(),
            title: book.title.clone(),
            subtitle: book.author.clone(),
            cover: book
                .cover_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            position_secs: before.saturating_add(u64::from(progress.offset_secs)),
            duration_secs: Some(book.total_secs),
            last_played_at: progress.last_played_at,
        });
    }

    items
}

/// The shelf: drops items with `position_secs < SHELF_MIN_SECS`, items with a known
/// duration (> 0) and `duration - position <= PLAYED_TAIL_SECS`; keeps only the most
/// recently played item per `(kind, container)` (one episode per show, one entry per
/// book); sorts by `last_played_at` descending (ties by `title` ascending); keeps `limit`.
pub fn continue_listening(candidates: Vec<ContinueItem>, limit: usize) -> Vec<ContinueItem> {
    let mut items: Vec<ContinueItem> = candidates
        .into_iter()
        .filter(|c| c.position_secs >= u64::from(SHELF_MIN_SECS))
        .filter(|c| match c.duration_secs {
            Some(d) if d > 0 => d.saturating_sub(c.position_secs) > u64::from(PLAYED_TAIL_SECS),
            _ => true,
        })
        .collect();

    items.sort_by(|a, b| {
        b.last_played_at
            .cmp(&a.last_played_at)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.item.cmp(&b.item))
    });

    // Sorted newest first, so the first entry seen per container is the newest.
    let mut seen: HashSet<(SpokenKind, String)> = HashSet::new();
    items.retain(|c| seen.insert((c.kind, c.container.clone())));
    items.truncate(limit);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiobook::BookFile;
    use config::audiobook::BookProgress;
    use config::podcast::EpisodeProgress;

    fn music(path: &str, album_id: &str) -> Track {
        Track {
            path: PathBuf::from(path),
            album_id: album_id.into(),
            title: "t".into(),
            artist: "a".into(),
            album: "al".into(),
            duration: 200,
            khz: 44_100,
            bitrate: 0,
            bit_depth: 0,
            format: String::new(),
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

    fn sub() -> Subscription {
        Subscription {
            id: "feed1".into(),
            feed_url: "https://a.example/f".into(),
            title: "The Show".into(),
            image_url: Some("https://a.example/show.jpg".into()),
            ..Default::default()
        }
    }

    fn episode(id: &str, title: &str) -> Episode {
        Episode {
            id: id.into(),
            guid: id.into(),
            title: title.into(),
            duration_secs: Some(3600),
            episode_number: Some(4),
            season: Some(2),
            enclosure_url: "https://a.example/x.mp3".into(),
            ..Default::default()
        }
    }

    fn book() -> Book {
        Book {
            id: "book1".into(),
            title: "Dune".into(),
            author: "Frank Herbert".into(),
            files: vec![
                BookFile {
                    path: PathBuf::from("/b/Dune/01.mp3"),
                    title: "Part 1".into(),
                    duration_secs: 1000,
                    chapters: vec![],
                },
                BookFile {
                    path: PathBuf::from("/b/Dune/02.mp3"),
                    title: String::new(),
                    duration_secs: 2000,
                    chapters: vec![],
                },
            ],
            total_secs: 3000,
            cover_path: Some(PathBuf::from("/b/Dune/cover.jpg")),
            added_at: 0,
        }
    }

    // ---- paths and refs ------------------------------------------------------

    #[test]
    fn podcast_path_round_trip() {
        let p = podcast_path("feed1", "ep-2");
        assert_eq!(p, "podcast:feed1:ep-2");
        assert_eq!(
            parse_podcast_path(&p),
            Some(("feed1".into(), "ep-2".into()))
        );
    }

    #[test]
    fn parse_podcast_path_rejects_malformed() {
        for bad in [
            "",
            "podcast:",
            "podcast:a",
            "podcast:a:b:c",
            "podcast::b",
            "jellyfin:a:b",
            "podcast:a/b:c",
            "podcast:a:b c",
            "/podcast:a:b",
            "Podcast:a:b",
        ] {
            assert_eq!(parse_podcast_path(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn spoken_ref_from_album_id_and_from_path() {
        let by_album = music("/anything.mp3", "spoken:book:book1:3");
        assert_eq!(
            spoken_ref(&by_album),
            Some(SpokenRef::audiobook("book1", 3))
        );
        let by_path = music("podcast:feed1:ep2", "");
        assert_eq!(
            spoken_ref(&by_path),
            Some(SpokenRef::podcast("feed1", "ep2"))
        );
        assert!(is_spoken(&by_path));
    }

    #[test]
    fn music_is_not_spoken() {
        for t in [
            music("/music/a.flac", "album-1"),
            music("jellyfin:abc:def", "x"),
            music("radio:foo", ""),
            music("/music/a.flac", "spoken:garbage"),
        ] {
            assert!(!is_spoken(&t), "{:?}", t.path);
            assert!(counts_as_music_listen(&t));
        }
    }

    #[test]
    fn spoken_tracks_do_not_count_as_music_listens() {
        assert!(!counts_as_music_listen(&music(
            "/b/x.mp3",
            "spoken:book:b:0"
        )));
        assert!(!counts_as_music_listen(&music("podcast:f:e", "")));
    }

    #[test]
    fn without_spoken_filters_and_keeps_order() {
        let tracks = vec![
            music("/m/1.mp3", "a"),
            music("podcast:f:e", ""),
            music("/m/2.mp3", "b"),
            music("/b/x.mp3", "spoken:book:b:0"),
        ];
        let kept = without_spoken(&tracks);
        let paths: Vec<String> = kept
            .iter()
            .map(|t| t.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(paths, ["/m/1.mp3", "/m/2.mp3"]);
    }

    // ---- roots ---------------------------------------------------------------

    #[test]
    fn spoken_root_matching_is_component_wise() {
        let roots = vec![
            PathBuf::from("/books"),
            PathBuf::from("/data/audio/podcasts"),
        ];
        assert!(is_in_spoken_root(Path::new("/books/Dune/01.mp3"), &roots));
        assert!(is_in_spoken_root(Path::new("/books"), &roots));
        assert!(is_in_spoken_root(
            Path::new("/data/audio/podcasts/x/y.mp3"),
            &roots
        ));
        assert!(!is_in_spoken_root(Path::new("/books2/x.mp3"), &roots));
        assert!(!is_in_spoken_root(Path::new("/music/books/x.mp3"), &roots));
        assert!(!is_in_spoken_root(
            Path::new("/data/audio/other.mp3"),
            &roots
        ));
        assert!(!is_in_spoken_root(Path::new("/books/x.mp3"), &[]));
    }

    // ---- track builders ------------------------------------------------------

    #[test]
    fn episode_track_fields() {
        let t = episode_track(&sub(), &episode("ep1", "Pilot"));
        assert_eq!(t.path, PathBuf::from("podcast:feed1:ep1"));
        assert_eq!(t.album_id, "spoken:podcast:feed1:ep1");
        assert_eq!(
            (t.title.as_str(), t.artist.as_str(), t.album.as_str()),
            ("Pilot", "The Show", "The Show")
        );
        assert_eq!(t.duration, 3600);
        assert_eq!((t.track_number, t.disc_number), (Some(4), Some(2)));
        assert!(is_spoken(&t));
        assert_eq!(spoken_ref(&t), Some(SpokenRef::podcast("feed1", "ep1")));
    }

    #[test]
    fn episode_track_without_duration_is_zero() {
        let mut e = episode("ep1", "Pilot");
        e.duration_secs = None;
        assert_eq!(episode_track(&sub(), &e).duration, 0);
    }

    #[test]
    fn book_file_track_fields() {
        let b = book();
        let t = book_file_track(&b, 1).unwrap();
        assert_eq!(t.path, PathBuf::from("/b/Dune/02.mp3"));
        assert_eq!(t.album_id, "spoken:book:book1:1");
        assert_eq!(t.title, "Dune"); // empty file title -> book title
        assert_eq!(
            (t.artist.as_str(), t.album.as_str()),
            ("Frank Herbert", "Dune")
        );
        assert_eq!((t.duration, t.track_number), (2000, Some(2)));
        assert_eq!(book_file_track(&b, 0).unwrap().title, "Part 1");
        assert!(book_file_track(&b, 2).is_none());
    }

    // ---- shelf ---------------------------------------------------------------

    fn item(
        kind: SpokenKind,
        container: &str,
        id: &str,
        title: &str,
        pos: u64,
        dur: Option<u64>,
        last: u64,
    ) -> ContinueItem {
        ContinueItem {
            kind,
            container: container.into(),
            item: id.into(),
            title: title.into(),
            subtitle: String::new(),
            cover: None,
            position_secs: pos,
            duration_secs: dur,
            last_played_at: last,
        }
    }

    #[test]
    fn shelf_drops_unstarted_and_finished() {
        let c = vec![
            item(
                SpokenKind::Podcast,
                "f1",
                "e1",
                "barely",
                9,
                Some(3600),
                100,
            ),
            item(
                SpokenKind::Podcast,
                "f2",
                "e1",
                "started",
                10,
                Some(3600),
                100,
            ),
            item(
                SpokenKind::Podcast,
                "f3",
                "e1",
                "done",
                3575,
                Some(3600),
                100,
            ),
            item(
                SpokenKind::Podcast,
                "f4",
                "e1",
                "unknown length",
                500,
                None,
                100,
            ),
            item(
                SpokenKind::Podcast,
                "f5",
                "e1",
                "zero length",
                500,
                Some(0),
                100,
            ),
        ];
        let titles: Vec<String> = continue_listening(c, 10)
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(titles, ["started", "unknown length", "zero length"]);
    }

    #[test]
    fn shelf_keeps_one_item_per_container_the_newest() {
        let c = vec![
            item(SpokenKind::Podcast, "f1", "e1", "old", 100, Some(3600), 10),
            item(SpokenKind::Podcast, "f1", "e2", "new", 100, Some(3600), 20),
            item(
                SpokenKind::Podcast,
                "f2",
                "e1",
                "other",
                100,
                Some(3600),
                15,
            ),
        ];
        let titles: Vec<String> = continue_listening(c, 10)
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(titles, ["new", "other"]);
    }

    #[test]
    fn shelf_same_id_in_different_kinds_is_not_a_clash() {
        let c = vec![
            item(SpokenKind::Podcast, "x", "1", "pod", 100, Some(3600), 10),
            item(SpokenKind::Audiobook, "x", "0", "book", 100, Some(3600), 20),
        ];
        assert_eq!(continue_listening(c, 10).len(), 2);
    }

    #[test]
    fn shelf_sorts_by_recency_then_title_and_limits() {
        let c = vec![
            item(
                SpokenKind::Audiobook,
                "b1",
                "0",
                "Zeta",
                100,
                Some(3600),
                50,
            ),
            item(
                SpokenKind::Audiobook,
                "b2",
                "0",
                "Alpha",
                100,
                Some(3600),
                50,
            ),
            item(
                SpokenKind::Podcast,
                "f1",
                "e",
                "Newest",
                100,
                Some(3600),
                90,
            ),
            item(SpokenKind::Podcast, "f2", "e", "Oldest", 100, Some(3600), 1),
        ];
        let titles: Vec<String> = continue_listening(c.clone(), 10)
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(titles, ["Newest", "Alpha", "Zeta", "Oldest"]);
        assert_eq!(continue_listening(c.clone(), 2).len(), 2);
        assert!(continue_listening(c, 0).is_empty());
    }

    #[test]
    fn build_items_from_stores() {
        let subs = vec![sub()];
        let mut episodes = HashMap::new();
        episodes.insert(
            "feed1".to_string(),
            vec![
                episode("ep1", "Pilot"),
                episode("ep2", "Second"),
                episode("ep3", "Third"),
            ],
        );
        let mut progress = SpokenProgress::default();
        progress.episodes.insert(
            "spoken:podcast:feed1:ep1".into(),
            EpisodeProgress {
                position_secs: 300,
                last_played_at: 77,
                ..Default::default()
            },
        );
        progress.episodes.insert(
            "spoken:podcast:feed1:ep2".into(),
            EpisodeProgress {
                played: true,
                last_played_at: 80,
                ..Default::default()
            },
        );
        progress.episodes.insert(
            "spoken:podcast:feed1:gone".into(),
            EpisodeProgress {
                position_secs: 300,
                last_played_at: 90,
                ..Default::default()
            },
        );
        progress.episodes.insert(
            "spoken:podcast:nofeed:ep1".into(),
            EpisodeProgress {
                position_secs: 300,
                last_played_at: 91,
                ..Default::default()
            },
        );
        progress.books.insert(
            "book1".into(),
            BookProgress {
                file_index: 1,
                offset_secs: 100,
                last_played_at: 120,
                ..Default::default()
            },
        );
        progress.books.insert(
            "book2".into(),
            BookProgress {
                finished: true,
                last_played_at: 130,
                ..Default::default()
            },
        );
        let books = vec![book()];
        let mut items = build_continue_items(&ShelfInput {
            subscriptions: &subs,
            episodes: &episodes,
            progress: &progress,
            books: &books,
        });
        items.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(items.len(), 2);
        let book_item = items
            .iter()
            .find(|i| i.kind == SpokenKind::Audiobook)
            .unwrap();
        assert_eq!(
            (book_item.container.as_str(), book_item.item.as_str()),
            ("book1", "1")
        );
        assert_eq!(book_item.position_secs, 1100); // global: file 0 (1000) + 100
        assert_eq!(book_item.duration_secs, Some(3000));
        assert_eq!(book_item.subtitle, "Frank Herbert");
        assert_eq!(
            book_item.cover.as_deref().map(|c| c.replace('\\', "/")),
            Some("/b/Dune/cover.jpg".into())
        );
        let pod = items
            .iter()
            .find(|i| i.kind == SpokenKind::Podcast)
            .unwrap();
        assert_eq!(
            (pod.title.as_str(), pod.subtitle.as_str()),
            ("Pilot", "The Show")
        );
        assert_eq!(pod.position_secs, 300);
        assert_eq!(pod.duration_secs, Some(3600));
        assert_eq!(pod.cover.as_deref(), Some("https://a.example/show.jpg")); // episode has no image
        assert_eq!(pod.last_played_at, 77);
    }
}
