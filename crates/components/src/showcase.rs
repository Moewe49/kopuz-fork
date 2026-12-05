use config::AppConfig;
use dioxus::prelude::*;
use reader::{Library, Track};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortField {
    Title,
    Artist,
    Album,
    Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

pub type SortState = Option<(SortField, SortDirection)>;

pub fn next_sort_state(current: SortState, field: SortField) -> SortState {
    match current {
        Some((current_field, SortDirection::Asc)) if current_field == field => {
            Some((field, SortDirection::Desc))
        }
        Some((current_field, SortDirection::Desc)) if current_field == field => None,
        _ => Some((field, SortDirection::Asc)),
    }
}

pub fn toggle_sort_state(mut sort_state: Signal<SortState>, field: SortField) {
    let next = next_sort_state(*sort_state.peek(), field);
    sort_state.set(next);
}

pub fn sort_icon(sort_state: SortState, field: SortField) -> &'static str {
    match sort_state {
        Some((current_field, SortDirection::Asc)) if current_field == field => {
            "fa-solid fa-sort-up"
        }
        Some((current_field, SortDirection::Desc)) if current_field == field => {
            "fa-solid fa-sort-down"
        }
        _ => "fa-solid fa-sort",
    }
}

pub fn sorted_track_pairs<T: Clone>(
    tracks: &[(Track, T)],
    sort_state: SortState,
) -> Vec<(Track, T)> {
    sort_indices(tracks.len(), |i| &tracks[i].0, sort_state)
        .into_iter()
        .map(|idx| tracks[idx].clone())
        .collect()
}

pub fn sorted_track_indices(tracks: &[Track], sort_state: SortState) -> Vec<usize> {
    sort_indices(tracks.len(), |i| &tracks[i], sort_state)
}

fn sort_indices<'a>(
    len: usize,
    get: impl Fn(usize) -> &'a Track,
    sort_state: SortState,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..len).collect();

    if let Some((field, direction)) = sort_state {
        // Lowercase keys computed once per track, indexed by track index.
        let keys: Vec<String> = match field {
            SortField::Title => (0..len).map(|i| get(i).title.to_lowercase()).collect(),
            SortField::Artist => (0..len).map(|i| get(i).artist.to_lowercase()).collect(),
            SortField::Album => (0..len).map(|i| get(i).album.to_lowercase()).collect(),
            SortField::Duration => Vec::new(),
        };
        indices.sort_by(|&left_idx, &right_idx| {
            let primary = match field {
                SortField::Title | SortField::Artist | SortField::Album => {
                    keys[left_idx].cmp(&keys[right_idx])
                }
                SortField::Duration => get(left_idx).duration.cmp(&get(right_idx).duration),
            };
            let directional = match direction {
                SortDirection::Asc => primary,
                SortDirection::Desc => primary.reverse(),
            };
            directional.then_with(|| left_idx.cmp(&right_idx))
        });
    }

    indices
}

#[derive(Props, Clone, PartialEq)]
pub struct ShowcaseProps {
    pub name: String,
    pub description: String,
    pub cover_url: Option<utils::CoverUrl>,
    pub tracks: Vec<Track>,
    pub library: Signal<Library>,
    pub on_play_all: EventHandler<()>,
    pub on_play: EventHandler<usize>,
    pub on_queue: Option<EventHandler<usize>>,
    pub on_add_to_playlist: Option<EventHandler<usize>>,
    pub on_delete_track: Option<EventHandler<usize>>,
    pub on_remove_from_playlist: Option<EventHandler<usize>>,
    pub on_view_metadata: Option<EventHandler<usize>>,
    pub on_download_track: Option<EventHandler<usize>>,
    /// Legacy: highlights every row with this path. Prefer `active_index`,
    /// which stays correct when a playlist contains the same track twice.
    pub active_track: Option<std::path::PathBuf>,
    /// Row (index into `tracks`) whose context menu is open.
    #[props(default)]
    pub active_index: Option<usize>,
    pub on_click_menu: Option<EventHandler<usize>>,
    pub on_close_menu: Option<EventHandler<()>>,
    pub actions: Option<Element>,
    pub on_download_all: Option<EventHandler<()>>,
    pub on_delete_all: Option<EventHandler<()>>,
    /// Delete the whole playlist (not just its tracks). When set, a trash
    /// button appears in the header. Used by the playlist detail view.
    pub on_delete_playlist: Option<EventHandler<()>>,
    /// Hide the "Delete" menu entry (pages that have no delete action).
    #[props(default = false)]
    pub hide_delete: bool,
    #[props(default = false)]
    pub is_album: bool,
    #[props(default = false)]
    pub is_downloading_all: bool,
    #[props(default = false)]
    pub is_selection_mode: bool,
    #[props(default = HashSet::new())]
    pub selected_tracks: HashSet<PathBuf>,
    pub on_select: Option<EventHandler<(usize, bool)>>,
    pub on_select_all: Option<EventHandler<bool>>,
    #[props(default = false)]
    pub all_selected: bool,
    pub on_long_press: Option<EventHandler<usize>>,
    pub on_cover_click: Option<EventHandler<()>>,
    #[props(default = false)]
    pub is_reorderable: bool,
    #[props(default)]
    pub on_move_up: EventHandler<usize>,
    #[props(default)]
    pub on_move_down: EventHandler<usize>,
}

#[component]
pub fn Showcase(props: ShowcaseProps) -> Element {
    let config = use_context::<Signal<AppConfig>>();
    // Memo so the whole showcase (and its track list) doesn't re-diff on every
    // unrelated config write — only when the UI style actually flips.
    let ui_style = use_memo(move || config.read().ui_style);
    match *ui_style.read() {
        config::UiStyle::Modern => rsx! {
            crate::modern::showcase::ShowcaseModern { ..props }
        },
        config::UiStyle::Normal => rsx! {
            crate::normal::showcase::ShowcaseNormal { ..props }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str) -> Track {
        Track {
            path: PathBuf::from(format!("{title}.flac")),
            album_id: "album-1".to_string(),
            title: title.to_string(),
            artist: "artist".to_string(),
            album: "album".to_string(),
            duration: 100,
            khz: 44,
            bitrate: 320,
            bit_depth: 16,
            format: "FLAC".to_string(),
            track_number: Some(1),
            disc_number: Some(1),
            musicbrainz_release_id: None,
            musicbrainz_recording_id: None,
            musicbrainz_track_id: None,
            playlist_item_id: None,
            artists: Vec::new(),
            replay_gain: config::ReplayGainInfo::default(),
        }
    }

    #[test]
    fn sort_indices_title_asc_is_case_insensitive() {
        let tracks = vec![track("b"), track("A"), track("c")];
        let state = Some((SortField::Title, SortDirection::Asc));
        assert_eq!(sorted_track_indices(&tracks, state), vec![1, 0, 2]);
    }

    #[test]
    fn sort_indices_title_desc() {
        let tracks = vec![track("b"), track("A"), track("c")];
        let state = Some((SortField::Title, SortDirection::Desc));
        assert_eq!(sorted_track_indices(&tracks, state), vec![2, 0, 1]);
    }

    #[test]
    fn sort_indices_none_keeps_original_order() {
        let tracks = vec![track("b"), track("A"), track("c")];
        assert_eq!(sorted_track_indices(&tracks, None), vec![0, 1, 2]);
    }

    #[test]
    fn sort_indices_equal_titles_keep_original_order() {
        let tracks = vec![track("x"), track("X")];
        let state = Some((SortField::Title, SortDirection::Asc));
        assert_eq!(sorted_track_indices(&tracks, state), vec![0, 1]);
    }

    #[test]
    fn sorted_track_pairs_matches_title_asc_order() {
        let pairs = vec![
            (track("b"), 10u32),
            (track("A"), 20),
            (track("c"), 30),
        ];
        let state = Some((SortField::Title, SortDirection::Asc));
        let sorted = sorted_track_pairs(&pairs, state);
        assert_eq!(
            sorted
                .iter()
                .map(|(t, _)| t.title.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "b", "c"]
        );
        assert_eq!(
            sorted
                .into_iter()
                .map(|(_, payload)| payload)
                .collect::<Vec<_>>(),
            vec![20, 10, 30]
        );
    }
}
