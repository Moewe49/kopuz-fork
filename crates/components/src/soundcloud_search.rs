//! SoundCloud search view for the unified search bar (source = SoundCloud).
//!
//! Searching shells out to yt-dlp, so we auto-search the *settled* query (the
//! search bar already debounces keystrokes). Each row plays through the
//! SoundCloud→yt-dlp resolve path, can be added to a playlist (via the
//! app-wide picker), and can be sent to the yt-dlp Downloads page.

use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use reader::models::Track;

use crate::NavigationController;
use crate::track_menu::{TrackContextMenu, TrackMenuSpec, use_menu_gestures};

/// Navigate to the yt-dlp Downloads page with `url` prefilled. The
/// Downloads route (`Route::Ytdlp`) doesn't exist on mobile, so this is a
/// no-op there — and SoundCloud itself only shows when yt-dlp is present,
/// which mobile never is.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn open_downloads_with(url: String, nav: NavigationController, prefill: Option<YtdlpPrefillUrl>) {
    if let Some(p) = prefill {
        let mut sig = p.0;
        sig.set(Some(url));
    }
    let mut route = nav.current_route;
    route.set(kopuz_route::Route::Ytdlp);
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn open_downloads_with(_url: String, _nav: NavigationController, _prefill: Option<YtdlpPrefillUrl>) {
}

/// Set by a SoundCloud row's download button; the Downloads (yt-dlp) page
/// reads it on open and prefills its URL field. Provided once in main.
#[derive(Clone, Copy)]
pub struct YtdlpPrefillUrl(pub Signal<Option<String>>);

fn cover_for(track: &Track) -> Option<utils::CoverUrl> {
    let path_str = track.path.to_string_lossy();
    utils::map_cover_url(utils::jellyfin_image::track_cover_url_with_album_fallback(
        &path_str,
        &track.album_id,
        "",
        None,
        80,
        80,
    ))
}

/// Auto-searching SoundCloud results view. Drives off the shared, debounced
/// `search_query` signal so picking "SoundCloud" in the search dropdown shows
/// results without an extra click.
#[component]
pub fn SoundCloudSearchView(search_query: Signal<String>) -> Element {
    // Re-runs whenever the (debounced) query changes. yt-dlp is slow-ish, so
    // one resolve per settled query is the right cadence.
    let results = use_resource(move || async move {
        let q = search_query.read().trim().to_string();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        server::soundcloud::search(&q, 30).await
    });

    if !server::soundcloud::is_available() {
        return rsx! {
            div { class: "max-w-2xl mt-6 rounded-lg bg-amber-500/10 border border-amber-400/30 text-amber-200 text-sm p-4",
                i { class: "fa-brands fa-soundcloud mr-2" }
                "{i18n::t(\"soundcloud_needs_ytdlp\")}"
            }
        };
    }

    let query_empty = search_query.read().trim().is_empty();

    rsx! {
        div { class: "flex-1 min-h-0 overflow-y-auto pb-24",
            match &*results.read_unchecked() {
                _ if query_empty => rsx! {
                    div { class: "text-slate-500 text-sm mt-8 px-1",
                        i { class: "fa-brands fa-soundcloud text-orange-400 mr-2" }
                        "{i18n::t(\"soundcloud_hint\")}"
                    }
                },
                None => rsx! {
                    div { class: "flex items-center gap-2 text-slate-400 text-sm mt-8 px-1",
                        i { class: "fa-solid fa-arrows-rotate fa-spin" }
                        "{i18n::t(\"soundcloud_searching\")}"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "max-w-2xl mt-6 rounded-lg bg-rose-500/10 border border-rose-400/30 text-rose-200 text-sm p-4 break-words",
                        "{e}"
                    }
                },
                Some(Ok(tracks)) if tracks.is_empty() => rsx! {
                    div { class: "text-slate-500 text-sm mt-8 px-1", "{i18n::t(\"no_results\")}" }
                },
                Some(Ok(tracks)) => rsx! {
                    div { class: "flex flex-col gap-1 max-w-3xl",
                        for (idx, track) in tracks.iter().enumerate() {
                            SoundCloudRow { key: "{idx}-{track.path.display()}", track: track.clone() }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn SoundCloudRow(track: Track) -> Element {
    let mut ctrl = use_context::<PlayerController>();
    let cover = cover_for(&track);

    let track_play = track.clone();
    let mut menu_open = use_signal(|| false);
    let gestures = use_menu_gestures(EventHandler::new(move |_: ()| menu_open.set(true)));
    // SoundCloud tracks always have a permalink, so `for_track` enables the
    // yt-dlp download entry; album navigation is meaningless here.
    let mut spec = TrackMenuSpec::for_track(&track);
    spec.can_go_to_album = false;

    rsx! {
        div {
            class: "group flex items-center gap-3 px-3 py-2 rounded-lg hover:bg-white/5 transition-colors cursor-pointer",
            onclick: move |_| {
                if gestures.take_consumed() {
                    return;
                }
                ctrl.play_queue_linear(vec![track_play.clone()]);
            },
            oncontextmenu: move |e| gestures.on_context_menu(&e),
            ontouchstart: move |e| gestures.on_touch_start(&e),
            ontouchmove: move |e| gestures.on_touch_move(&e),
            ontouchend: move |e| gestures.on_touch_end(&e),
            ontouchcancel: move |_| gestures.cancel(),
            div {
                class: "w-10 h-10 rounded bg-white/5 shrink-0 overflow-hidden flex items-center justify-center",
                if let Some(c) = &cover {
                    img { src: "{c.as_ref()}", class: "w-full h-full object-cover", loading: "lazy" }
                } else {
                    i { class: "fa-brands fa-soundcloud text-orange-400/50" }
                }
            }
            div { class: "flex flex-col min-w-0 flex-1",
                span { class: "text-sm text-white/90 truncate", "{track.title}" }
                span { class: "text-xs text-slate-400 truncate", "{track.artist}" }
            }
            TrackContextMenu {
                track: track.clone(),
                spec,
                is_open: *menu_open.read(),
                on_open: move |_| menu_open.set(true),
                on_close: move |_| menu_open.set(false),
                button_class: if cfg!(target_os = "android") {
                    String::new()
                } else {
                    "opacity-0 group-hover:opacity-100 focus:opacity-100".to_string()
                },
            }
        }
    }
}
