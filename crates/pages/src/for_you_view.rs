//! Shared rendering and data plumbing for the "For You" home section.
//!
//! Both the local and the server home build their rows with
//! [`rows_from_sections`] (cover resolution differs per mode, so it is passed
//! in) and render them with [`render_for_you`].

use config::plays;
use dioxus::prelude::*;
use reader::for_you::{self, ForYouInput, ForYouKind, ForYouSection};
use reader::{Album, Track};
use std::collections::HashMap;

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// `(id, title, artist, cover url)`.
pub type AlbumTile = (String, String, String, Option<String>);

/// One titled horizontal group of tiles, ready to render.
#[derive(Clone)]
pub struct ForYouRow {
    pub scroll_id: String,
    pub title: String,
    pub tracks: Vec<Track>,
    pub covers: Vec<Option<String>>,
    pub albums: Vec<AlbumTile>,
    /// Genre-based row (overlaps the local "made for you" genre shelf).
    pub is_genre: bool,
    /// Placeholder row: renders the cold-start hint instead of tiles.
    pub is_hint: bool,
}

/// Memo equality: same rows in the same order with the same tracks/albums/covers.
impl PartialEq for ForYouRow {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.is_hint == other.is_hint
            && self.covers == other.covers
            && self.albums == other.albums
            && self.tracks.len() == other.tracks.len()
            && self
                .tracks
                .iter()
                .zip(&other.tracks)
                .all(|(a, b)| a.path == b.path)
    }
}

/// Marks a skip entry inside the play-log vector handed to the callers. Skips
/// travel in the same `(unix_secs, key)` list as plays so the home pages, which
/// only pass that list on to [`build_sections`], need no extra plumbing.
const SKIP_KEY_PREFIX: &str = "<skip>";

/// Plays and skips as one list (see [`SKIP_KEY_PREFIX`]).
fn merge_log(plays: Vec<(u64, String)>, skips: Vec<(u64, String)>) -> Vec<(u64, String)> {
    let mut all = plays;
    all.extend(
        skips
            .into_iter()
            .map(|(t, id)| (t, format!("{SKIP_KEY_PREFIX}{id}"))),
    );
    all
}

/// Inverse of [`merge_log`]: `(plays, skips)`.
type LogEntries = Vec<(u64, String)>;

fn split_log(log: &[(u64, String)]) -> (LogEntries, LogEntries) {
    let mut plays = Vec::new();
    let mut skips = Vec::new();
    for (t, key) in log {
        match key.strip_prefix(SKIP_KEY_PREFIX) {
            Some(id) => skips.push((*t, id.to_string())),
            None => plays.push((*t, key.clone())),
        }
    }
    (plays, skips)
}

/// Timestamped play events and skips from `plays.jsonl`, loaded off the UI
/// thread in one pass. The resource value is `None` until loaded: callers then
/// rank from the play history alone. Pass the value to [`build_sections`],
/// which separates skips from plays again.
///
/// Reloads when the number of tracks in the play history changes.
pub fn use_play_events(config: Signal<config::AppConfig>) -> Resource<Vec<(u64, String)>> {
    let history_len = use_memo(move || config.read().play_history.len());
    use_resource(move || async move {
        let _ = history_len();
        let Some(path) = plays::log_path() else {
            return Vec::new();
        };
        tokio::task::spawn_blocking(move || {
            let log = plays::load_log(&path);
            merge_log(
                log.plays.into_iter().map(|e| (e.t, e.id)).collect(),
                log.skips.into_iter().map(|e| (e.t, e.id)).collect(),
            )
        })
        .await
        .unwrap_or_default()
    })
}

/// Rank the library. The seed is the day number, so the page is stable within
/// a day but rotates between days. `events` is the value of
/// [`use_play_events`] (plays and skips).
pub fn build_sections(
    tracks: &[Track],
    albums: &[Album],
    history: &HashMap<String, config::PlayRecord>,
    recent: &[String],
    favorites: &[String],
    events: Option<&[(u64, String)]>,
) -> Vec<ForYouSection> {
    let now = plays::now_secs();
    let (plays_only, skips) = events.map(split_log).unzip();
    for_you::build(&ForYouInput {
        tracks,
        albums,
        history,
        recent,
        favorites,
        events: plays_only.as_deref(),
        skips: skips.as_deref(),
        now,
        seed: now / SECONDS_PER_DAY,
    })
}

fn section_title(kind: &ForYouKind) -> String {
    match kind {
        ForYouKind::HeavyRotation => i18n::t("home_section_for_you_heavy_rotation"),
        ForYouKind::Rediscover => i18n::t("home_section_for_you_rediscover"),
        ForYouKind::MoreFromArtist { artist } => {
            i18n::t_with("home_section_for_you_more_from", &[("artist", artist.clone())])
        }
        ForYouKind::Genre { genre } => {
            i18n::t_with("home_section_for_you_genre", &[("genre", genre.clone())])
        }
        ForYouKind::Favorites => i18n::t("home_section_for_you_favorites"),
    }
}

pub fn rows_from_sections(
    sections: &[ForYouSection],
    track_cover: impl Fn(&Track) -> Option<String>,
    album_cover: impl Fn(&Album) -> Option<String>,
) -> Vec<ForYouRow> {
    sections
        .iter()
        .enumerate()
        .map(|(i, s)| ForYouRow {
            scroll_id: format!("for-you-scroll-{i}"),
            title: section_title(&s.kind),
            is_genre: matches!(s.kind, ForYouKind::Genre { .. }),
            is_hint: false,
            covers: s.tracks.iter().map(&track_cover).collect(),
            tracks: s.tracks.clone(),
            albums: s
                .albums
                .iter()
                .map(|a| (a.id.clone(), a.title.clone(), a.artist.clone(), album_cover(a)))
                .collect(),
        })
        .collect()
}

/// Adds the cold-start hint row, but only when there is genuinely nothing to
/// learn from: no play history and a loaded, empty play log. While the log
/// still loads (`events == None`) or when history exists but no section
/// qualifies, the section stays empty and renders nothing.
pub fn with_cold_start_hint(
    mut rows: Vec<ForYouRow>,
    history: &HashMap<String, config::PlayRecord>,
    events: Option<&[(u64, String)]>,
) -> Vec<ForYouRow> {
    // Skip lines travel in the same list (see SKIP_KEY_PREFIX); only real
    // plays count as something to learn from.
    let no_plays_logged =
        events.is_some_and(|e| e.iter().all(|(_, k)| k.starts_with(SKIP_KEY_PREFIX)));
    if rows.is_empty() && history.is_empty() && no_plays_logged {
        rows.push(ForYouRow {
            scroll_id: String::new(),
            title: String::new(),
            tracks: Vec::new(),
            covers: Vec::new(),
            albums: Vec::new(),
            is_genre: false,
            is_hint: true,
        });
    }
    rows
}

/// The queue for a tile click: the section's tracks starting at `idx`,
/// wrapping around so the earlier ones still follow.
pub fn rotate_from(mut tracks: Vec<Track>, idx: usize) -> Vec<Track> {
    if idx < tracks.len() {
        tracks.rotate_left(idx);
    }
    tracks
}

/// What a song tile click plays: a song radio seeded by the clicked track, so
/// listening continues in that song's direction rather than running through
/// the rest of the row (e.g. every "Rediscover" pick back to back). The row,
/// starting at the clicked track, is the fallback when no radio can be built.
pub fn play_tile(
    tracks: Vec<Track>,
    idx: usize,
    config: Signal<config::AppConfig>,
    library: Signal<reader::Library>,
    ctrl: hooks::use_player_controller::PlayerController,
) {
    let Some(seed) = tracks.get(idx).cloned() else {
        return;
    };
    components::track_menu::play_song_radio(
        &seed,
        config,
        library,
        ctrl,
        Some(rotate_from(tracks, idx)),
    );
}

fn scroll_buttons(
    scroll_id: String,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    let left_id = scroll_id.clone();
    rsx! {
        div { class: "flex gap-2",
            button {
                class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                onclick: move |_| scroll_container(&left_id, -1),
                i { class: "fa-solid fa-chevron-left text-sm" }
            }
            button {
                class: "w-8 h-8 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all",
                onclick: move |_| scroll_container(&scroll_id, 1),
                i { class: "fa-solid fa-chevron-right text-sm" }
            }
        }
    }
}

// Tailwind hover: variants never fire on touch screens.
const PLAY_BTN_STYLE: &str = if cfg!(target_os = "android") {
    "opacity: 1; translate: 0 0;"
} else {
    ""
};

fn render_row(
    row: ForYouRow,
    is_modern: bool,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    on_play_tracks: EventHandler<(Vec<Track>, usize)>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    let ForYouRow {
        scroll_id,
        title,
        tracks,
        covers,
        albums,
        is_genre: _,
        is_hint,
    } = row;
    if is_hint {
        return rsx! {
            section { class: if is_modern { "mt-10" } else { "mt-12" },
                div { class: "bg-white/5 border border-white/10 rounded-2xl p-6 text-sm text-white/60 flex items-center gap-3",
                    i { class: "fa-solid fa-wand-magic-sparkles text-white/30" }
                    "{i18n::t(\"for_you_empty\")}"
                }
            }
        };
    }
    if tracks.is_empty() && albums.is_empty() {
        return rsx! {};
    }
    let has_tracks = !tracks.is_empty();
    let first_scroll = if has_tracks {
        format!("{scroll_id}-tracks")
    } else {
        format!("{scroll_id}-albums")
    };
    let tiles: Vec<(usize, Track, Option<String>)> = tracks
        .iter()
        .cloned()
        .zip(covers)
        .enumerate()
        .map(|(i, (t, c))| (i, t, c))
        .collect();
    rsx! {
        section { class: if is_modern { "mt-10" } else { "cv-section mt-12" },
            div { class: "flex items-center justify-between mb-6",
                h2 { class: if is_modern { "text-2xl font-bold text-white" } else { "text-2xl font-bold text-white tracking-tight" }, "{title}" }
                {scroll_buttons(first_scroll, scroll_container)}
            }
            if has_tracks {
                div {
                    id: "{scroll_id}-tracks",
                    class: "flex overflow-x-auto gap-5 pb-6 pt-2 scrollbar-hide scroll-smooth -mx-2 px-2",
                    for (idx, track, cover) in tiles {
                        div {
                            key: "{track.path.to_string_lossy()}",
                            class: "flex-none w-36 md:w-44 group cursor-pointer",
                            onclick: {
                                let tracks = tracks.clone();
                                move |_| on_play_tracks.call((tracks.clone(), idx))
                            },
                            div { class: "aspect-square rounded-xl bg-stone-800 mb-3 overflow-hidden relative gpu-hover",
                                if let Some(url) = cover {
                                    img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500", decoding: "async", loading: "lazy" }
                                } else {
                                    div { class: "w-full h-full flex items-center justify-center",
                                        i { class: "fa-solid fa-music text-3xl text-white/20" }
                                    }
                                }
                                div {
                                    class: "absolute right-2 bottom-2 w-10 h-10 bg-white text-black rounded-full flex items-center justify-center opacity-0 group-hover:opacity-100 transition-all translate-y-2 group-hover:translate-y-0",
                                    style: PLAY_BTN_STYLE,
                                    i { class: "fa-solid fa-play text-xs ml-0.5" }
                                }
                            }
                            h3 { class: "text-white font-semibold truncate text-sm px-1", title: "{track.title}", "{track.title}" }
                            p { class: "text-xs truncate mt-0.5 text-white/50 px-1", title: "{track.artist}", "{track.artist}" }
                        }
                    }
                }
            }
            if !albums.is_empty() {
                div {
                    id: "{scroll_id}-albums",
                    class: "flex overflow-x-auto gap-5 pb-6 pt-2 scrollbar-hide scroll-smooth -mx-2 px-2",
                    for (album_id, album_title, artist, cover) in albums {
                        div {
                            key: "{album_id}",
                            class: "flex-none w-36 md:w-44 group cursor-pointer",
                            onclick: {
                                let id = album_id.clone();
                                move |_| on_select_album.call(id.clone())
                            },
                            div { class: "aspect-square rounded-2xl bg-stone-800/80 mb-4 overflow-hidden transition-all duration-300 relative gpu-hover",
                                if let Some(url) = cover {
                                    img { src: "{url}", class: "w-full h-full object-cover group-hover:scale-105 transition-transform duration-500", decoding: "async", loading: "lazy" }
                                } else {
                                    div { class: "w-full h-full flex items-center justify-center border border-white/5 rounded-2xl",
                                        i { class: "fa-solid fa-compact-disc text-3xl text-white/20" }
                                    }
                                }
                                div { class: "absolute inset-0 bg-black/0 group-hover:bg-black/20 transition-colors duration-300" }
                                div {
                                    class: "absolute right-3 bottom-3 w-10 h-10 bg-white text-black rounded-full flex items-center justify-center translate-y-4 opacity-0 group-hover:translate-y-0 group-hover:opacity-100 transition-all duration-300",
                                    style: PLAY_BTN_STYLE,
                                    onclick: {
                                        let id = album_id;
                                        move |evt| {
                                            evt.stop_propagation();
                                            on_play_album.call(id.clone());
                                        }
                                    },
                                    i { class: "fa-solid fa-play text-xs ml-0.5" }
                                }
                            }
                            h3 { class: "text-white font-bold truncate text-sm md:text-base px-1", title: "{album_title}", "{album_title}" }
                            p { class: "text-xs md:text-sm text-white/50 truncate px-1 font-semibold mt-1", title: "{artist}", "{artist}" }
                        }
                    }
                }
            }
        }
    }
}

/// All "For You" rows (possibly a single hint row, see [`with_cold_start_hint`]).
pub fn render_for_you(
    rows: Vec<ForYouRow>,
    is_modern: bool,
    on_select_album: EventHandler<String>,
    on_play_album: EventHandler<String>,
    on_play_tracks: EventHandler<(Vec<Track>, usize)>,
    scroll_container: impl Fn(&str, i32) + Copy + 'static,
) -> Element {
    rsx! {
        for row in rows {
            {render_row(row, is_modern, on_select_album, on_play_album, on_play_tracks, scroll_container)}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_round_trips_plays_and_skips() {
        let log = merge_log(vec![(1, "a".into())], vec![(2, "b".into())]);
        assert_eq!(log.len(), 2);
        let (plays, skips) = split_log(&log);
        assert_eq!(plays, vec![(1, "a".to_string())]);
        assert_eq!(skips, vec![(2, "b".to_string())]);
    }
}
