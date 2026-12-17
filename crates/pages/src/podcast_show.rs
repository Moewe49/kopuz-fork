//! One podcast (SP-U2): header, episode list (newest first) with state, play,
//! download / remove download, mark played / unplayed and unsubscribe.
//!
//! Titles and descriptions come from a hostile feed. The parser already reduced them to
//! plain text, and this page only ever renders them as text nodes (no HTML injection).

use std::collections::HashMap;

use components::toast::ToastState;
use config::podcast::{DownloadedFile, Episode, EpisodeProgress, Subscription};
use config::spoken::SpokenPaths;
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use hooks::use_spoken::{SpokenStore, downloaded_file_path};
use kopuz_route::Route;
use reader::podcast::date::civil_from_unix;
use reader::podcast::episode_file_name;
use reader::podcast::state::{
    EpisodeStatus, episode_status, mark_played, mark_unplayed, progress_key,
};

use crate::podcasts::{Busy, refresh_subscription};

/// Hard cap for one downloaded episode (guards the disk against a hostile feed).
const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

// ============================================================================
// Pure helpers (unit tested below)
// ============================================================================

/// `m:ss`, or `h:mm:ss` from one hour on.
pub fn format_clock(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Seconds left of a started episode; `None` when it is not in progress or the
/// length is unknown.
pub fn remaining_secs(
    progress: Option<&EpisodeProgress>,
    duration_secs: Option<u32>,
) -> Option<u32> {
    if episode_status(progress) != EpisodeStatus::InProgress {
        return None;
    }
    let position = progress.map_or(0, |p| p.position_secs);
    duration_secs
        .filter(|d| *d > 0)
        .map(|d| d.saturating_sub(position))
}

/// What the list shows for an episode's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeLabel {
    New,
    /// Started; `remaining` is `None` for unknown length.
    InProgress {
        remaining: Option<u32>,
    },
    Played,
}

pub fn episode_label(
    progress: Option<&EpisodeProgress>,
    duration_secs: Option<u32>,
) -> EpisodeLabel {
    match episode_status(progress) {
        EpisodeStatus::Unplayed => EpisodeLabel::New,
        EpisodeStatus::Played => EpisodeLabel::Played,
        EpisodeStatus::InProgress => EpisodeLabel::InProgress {
            remaining: remaining_secs(progress, duration_secs),
        },
    }
}

/// Fraction (0..=100) played of a started episode, for the progress bar.
pub fn played_percent(progress: Option<&EpisodeProgress>, duration_secs: Option<u32>) -> u32 {
    let (Some(p), Some(d)) = (progress, duration_secs.filter(|d| *d > 0)) else {
        return 0;
    };
    (u64::from(p.position_secs.min(d)) * 100 / u64::from(d)) as u32
}

/// Download progress in percent; `None` while the total size is unknown.
pub fn download_percent(done: u64, total: Option<u64>) -> Option<u32> {
    let total = total.filter(|t| *t > 0)?;
    Some((u128::from(done.min(total)) * 100 / u128::from(total)) as u32)
}

/// `yyyy-mm-dd` (UTC), empty for an unknown date.
pub fn format_date(published: Option<i64>) -> String {
    match published {
        Some(secs) => {
            let (y, m, d) = civil_from_unix(secs);
            format!("{y:04}-{m:02}-{d:02}")
        }
        None => String::new(),
    }
}

/// Episodes newest first (unknown dates last); the sort is stable, so episodes with
/// the same date keep their feed order.
pub fn newest_first(episodes: &[Episode]) -> Vec<Episode> {
    let mut list = episodes.to_vec();
    list.sort_by_key(|e| std::cmp::Reverse(e.published.unwrap_or(i64::MIN)));
    list
}

// ============================================================================
// Downloads
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadState {
    Running { done: u64, total: Option<u64> },
    Failed,
}

/// Download state by progress key. Global so downloads continue (and keep reporting)
/// when the page is left.
static DOWNLOADS: GlobalSignal<HashMap<String, DownloadState>> = Signal::global(HashMap::new);

/// A finished download is recorded only for the profile that started it and while the
/// show is still subscribed.
fn download_still_wanted(started_profile: &str, current_profile: &str, subscribed: bool) -> bool {
    subscribed && started_profile == current_profile
}

fn start_download(store: SpokenStore, sub: &Subscription, ep: &Episode, toast: Option<ToastState>) {
    let key = progress_key(&sub.id, &ep.id);
    if matches!(
        DOWNLOADS.peek().get(&key),
        Some(DownloadState::Running { .. })
    ) {
        return;
    }
    let Some(dir) = SpokenPaths::download_dir(&store.download_root(), &store.profile_id(), &sub.id)
    else {
        return;
    };
    let started_profile = store.profile_id();
    let file_name = episode_file_name(ep);
    let dest = dir.join(&file_name);
    let dest_dir = dir.clone();
    let (feed_id, episode_id, url) = (sub.id.clone(), ep.id.clone(), ep.enclosure_url.clone());
    DOWNLOADS.write().insert(
        key.clone(),
        DownloadState::Running {
            done: 0,
            total: None,
        },
    );

    dioxus::core::spawn_forever(async move {
        let result = match server::podcast::build_client() {
            Ok(client) => {
                let progress_key = key.clone();
                server::podcast::download_enclosure(
                    &client,
                    &url,
                    &dest,
                    MAX_DOWNLOAD_BYTES,
                    &move |done, total| {
                        DOWNLOADS
                            .write()
                            .insert(progress_key.clone(), DownloadState::Running { done, total });
                    },
                )
                .await
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(bytes) => {
                DOWNLOADS.write().remove(&key);
                if !download_still_wanted(
                    &started_profile,
                    &store.profile_id(),
                    store.subscription(&feed_id).is_some(),
                ) {
                    // Profile switched or unsubscribed meanwhile: do not leave the file
                    // (or an empty folder) behind. `remove_dir` only removes empty folders.
                    let _ = std::fs::remove_file(&dest);
                    let _ = std::fs::remove_dir(&dest_dir);
                    return;
                }
                let prev = store.episode_progress(&feed_id, &episode_id);
                store.set_episode_progress(
                    &feed_id,
                    &episode_id,
                    EpisodeProgress {
                        download: Some(DownloadedFile {
                            file_name,
                            bytes,
                            downloaded_at: config::plays::now_secs(),
                        }),
                        ..prev.unwrap_or_default()
                    },
                );
            }
            Err(e) => {
                tracing::warn!("podcast download failed: {e:?}");
                DOWNLOADS.write().insert(key, DownloadState::Failed);
                if let Some(toast) = toast {
                    toast.show(i18n::t("podcast-download-failed"));
                }
            }
        }
    });
}

fn remove_download(store: SpokenStore, feed_id: &str, episode_id: &str) {
    let Some(prev) = store.episode_progress(feed_id, episode_id) else {
        return;
    };
    let path = downloaded_file_path(&store.download_root(), &store.profile_id(), feed_id, &prev);
    let (feed_id, episode_id) = (feed_id.to_string(), episode_id.to_string());
    dioxus::core::spawn_forever(async move {
        if let Some(path) = path {
            let removed = tokio::task::spawn_blocking(move || match std::fs::remove_file(&path) {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            })
            .await
            .unwrap_or(false);
            if !removed {
                tracing::warn!("podcast download could not be removed");
                return;
            }
        }
        // Re-read: the progress may have moved on while the file was being removed.
        let current = store.episode_progress(&feed_id, &episode_id);
        if let Some(current) = current {
            store.set_episode_progress(
                &feed_id,
                &episode_id,
                EpisodeProgress {
                    download: None,
                    ..current
                },
            );
        }
        DOWNLOADS
            .write()
            .remove(&progress_key(&feed_id, &episode_id));
    });
}

fn toggle_played(store: SpokenStore, feed_id: &str, episode_id: &str, played: bool) {
    let prev = store.episode_progress(feed_id, episode_id);
    let next = if played {
        mark_unplayed(prev.as_ref())
    } else {
        mark_played(prev.as_ref(), config::plays::now_secs())
    };
    store.set_episode_progress(feed_id, episode_id, next);
}

// ============================================================================
// Page
// ============================================================================

const ACTION_BUTTON: &str = "w-9 h-9 flex items-center justify-center rounded-full text-white/60 \
    hover:text-white hover:bg-white/10 transition-colors disabled:opacity-40";

#[component]
pub fn PodcastShowPage(
    config: Signal<config::AppConfig>,
    mut selected_podcast_id: Signal<Option<String>>,
    mut current_route: Signal<Route>,
) -> Element {
    let store = use_context::<SpokenStore>();
    let is_modern = config.read().ui_style == config::UiStyle::Modern;

    let mut confirming = use_signal(|| false);
    let mut refreshing = use_signal(|| false);

    let wrapper = if cfg!(target_os = "android") {
        "px-4 pt-2 pb-28 w-full h-full overflow-y-auto"
    } else if is_modern {
        "px-6 pt-6 pb-24 w-full h-full overflow-y-auto"
    } else {
        "p-8 w-full h-full overflow-y-auto"
    };

    let feed_id = selected_podcast_id.read().clone();
    let sub = feed_id.as_deref().and_then(|id| {
        store
            .subscriptions
            .read()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    });

    let back = move |_| {
        selected_podcast_id.set(None);
        current_route.set(Route::Podcasts);
    };
    let back_button = rsx! {
        button {
            class: "mb-4 text-sm text-white/50 hover:text-white transition-colors flex items-center gap-2",
            onclick: back,
            i { class: "fa-solid fa-arrow-left text-xs" }
            "{i18n::t(\"podcasts-title\")}"
        }
    };

    let Some(sub) = sub else {
        return rsx! {
            div { class: "{wrapper}",
                {back_button}
                p { class: "text-sm text-white/40", "{i18n::t(\"podcast-not-found\")}" }
            }
        };
    };

    let episodes = newest_first(
        store
            .episodes
            .read()
            .get(&sub.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
    );
    let title = if sub.title.is_empty() {
        sub.feed_url.clone()
    } else {
        sub.title.clone()
    };
    let busy = *crate::podcasts::BUSY.read() != Busy::Idle;
    let is_refreshing = *refreshing.read();
    let id_refresh = sub.id.clone();
    let id_unsub = sub.id.clone();

    rsx! {
        div { class: "{wrapper}",
            {back_button}
            div { class: "flex flex-col sm:flex-row gap-6 mb-8",
                div { class: "w-40 h-40 shrink-0 rounded-2xl overflow-hidden bg-white/5 flex items-center justify-center",
                    if let Some(image) = sub.image_url.clone() {
                        img { src: "{image}", alt: "", class: "w-full h-full object-cover" }
                    } else {
                        i { class: "fa-solid fa-podcast text-4xl text-white/30" }
                    }
                }
                div { class: "min-w-0 flex-1",
                    h1 { class: "text-3xl font-bold text-white mb-1", "{title}" }
                    if !sub.author.is_empty() {
                        p { class: "text-base text-slate-400 mb-3", "{sub.author}" }
                    }
                    if !sub.description.is_empty() {
                        p {
                            class: "text-sm text-white/60 mb-4 max-w-3xl whitespace-pre-line",
                            style: "display: -webkit-box; -webkit-line-clamp: 5; -webkit-box-orient: vertical; overflow: hidden;",
                            "{sub.description}"
                        }
                    }
                    div { class: "flex items-center gap-2 flex-wrap",
                        button {
                            class: "px-3 py-1.5 rounded-full text-sm text-indigo-300 hover:text-indigo-200 hover:bg-white/10 disabled:opacity-40 transition-colors flex items-center gap-2",
                            disabled: is_refreshing || busy,
                            onclick: move |_| {
                                let id = id_refresh.clone();
                                refreshing.set(true);
                                spawn(async move {
                                    if let Ok(client) = server::podcast::build_client() {
                                        let _ = refresh_subscription(store, &client, &id).await;
                                    }
                                    refreshing.set(false);
                                });
                            },
                            i { class: if is_refreshing { "fa-solid fa-arrows-rotate text-xs fa-spin" } else { "fa-solid fa-arrows-rotate text-xs" } }
                            "{i18n::t(\"podcast-refresh\")}"
                        }
                        if *confirming.read() {
                            span { class: "text-sm text-white/70", role: "alert",
                                "{i18n::t_with(\"podcast-unsubscribe-confirm\", &[(\"title\", title.clone())])}"
                            }
                            button {
                                class: "px-3 py-1.5 rounded-full text-sm font-semibold text-white bg-red-500/80 hover:bg-red-500 transition-colors",
                                onclick: move |_| {
                                    store.unsubscribe(&id_unsub);
                                    confirming.set(false);
                                    selected_podcast_id.set(None);
                                    current_route.set(Route::Podcasts);
                                },
                                "{i18n::t(\"podcast-unsubscribe\")}"
                            }
                            button {
                                class: "px-3 py-1.5 rounded-full text-sm text-white/70 hover:bg-white/10 transition-colors",
                                onclick: move |_| confirming.set(false),
                                "{i18n::t(\"cancel\")}"
                            }
                        } else {
                            button {
                                class: "px-3 py-1.5 rounded-full text-sm text-red-300 hover:text-red-200 hover:bg-white/10 transition-colors flex items-center gap-2",
                                onclick: move |_| confirming.set(true),
                                i { class: "fa-solid fa-circle-minus text-xs" }
                                "{i18n::t(\"podcast-unsubscribe\")}"
                            }
                        }
                    }
                }
            }

            if episodes.is_empty() {
                p { class: "text-sm text-white/40", "{i18n::t(\"podcast-no-episodes\")}" }
            } else {
                div { class: "flex flex-col divide-y divide-white/5",
                    for ep in episodes {
                        EpisodeRow { key: "{ep.id}", sub: sub.clone(), ep }
                    }
                }
            }
        }
    }
}

#[component]
fn EpisodeRow(sub: Subscription, ep: Episode) -> Element {
    let store = use_context::<SpokenStore>();
    let mut ctrl = use_context::<PlayerController>();
    let toast = try_consume_context::<ToastState>();

    let key = progress_key(&sub.id, &ep.id);
    let progress = store.progress.read().episodes.get(&key).cloned();
    let download_state = DOWNLOADS.read().get(&key).copied();
    let label = episode_label(progress.as_ref(), ep.duration_secs);
    let percent = played_percent(progress.as_ref(), ep.duration_secs);
    let is_downloaded = progress.as_ref().is_some_and(|p| p.download.is_some());
    let is_played = label == EpisodeLabel::Played;

    let mut meta: Vec<String> = Vec::new();
    let date = format_date(ep.published);
    if !date.is_empty() {
        meta.push(date);
    }
    if let Some(d) = ep.duration_secs.filter(|d| *d > 0) {
        meta.push(format_clock(d));
    }
    let meta = meta.join(" · ");

    let status_text = match label {
        EpisodeLabel::New => Some(i18n::t("podcast-status-new")),
        EpisodeLabel::Played => Some(i18n::t("podcast-status-played")),
        EpisodeLabel::InProgress {
            remaining: Some(left),
        } => Some(i18n::t_with(
            "podcast-time-left",
            &[("time", format_clock(left))],
        )),
        EpisodeLabel::InProgress { remaining: None } => None,
    };
    let status_class = match label {
        EpisodeLabel::New => "text-indigo-300",
        _ => "text-white/40",
    };

    let (sub_play, ep_play) = (sub.clone(), ep.clone());
    let (sub_dl, ep_dl) = (sub.clone(), ep.clone());
    let (feed_id, episode_id) = (sub.id.clone(), ep.id.clone());
    let (feed_id_rm, episode_id_rm) = (sub.id.clone(), ep.id.clone());
    let title_attr = ep.title.clone();

    rsx! {
        div { class: "py-3 flex items-center gap-3",
            button {
                class: ACTION_BUTTON,
                title: "{i18n::t(\"podcast-play\")}",
                aria_label: "{i18n::t(\"podcast-play\")}",
                onclick: move |_| {
                    let track = reader::spoken::episode_track(&sub_play, &ep_play);
                    ctrl.play_queue_at(vec![track], 0, 0);
                },
                i { class: "fa-solid fa-play text-sm" }
            }
            div { class: "min-w-0 flex-1",
                h3 {
                    class: if is_played { "text-sm font-semibold text-white/50 truncate" } else { "text-sm font-semibold text-white truncate" },
                    title: "{title_attr}",
                    "{ep.title}"
                }
                p { class: "text-xs text-white/40 truncate", "{meta}" }
                if !ep.description.is_empty() {
                    p {
                        class: "text-xs text-white/30 mt-1",
                        style: "display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;",
                        "{ep.description}"
                    }
                }
                if matches!(label, EpisodeLabel::InProgress { .. }) && percent > 0 {
                    div { class: "mt-2 h-1 w-40 rounded-full bg-white/10 overflow-hidden",
                        div {
                            class: "h-full bg-indigo-400",
                            style: "width: {percent}%;",
                        }
                    }
                }
            }
            if let Some(text) = status_text {
                span { class: "text-xs shrink-0 {status_class}", "{text}" }
            }
            {
                match download_state {
                    Some(DownloadState::Running { done, total }) => {
                        let text = match download_percent(done, total) {
                            Some(p) => i18n::t_with("podcast-downloading", &[("percent", p.to_string())]),
                            None => i18n::t_with("podcast-downloading", &[("percent", "…".to_string())]),
                        };
                        rsx! {
                            span { class: "text-xs text-white/50 shrink-0 flex items-center gap-2",
                                i { class: "fa-solid fa-spinner fa-spin text-xs" }
                                "{text}"
                            }
                        }
                    }
                    _ if is_downloaded => rsx! {
                        button {
                            class: ACTION_BUTTON,
                            title: "{i18n::t(\"podcast-remove-download\")}",
                            aria_label: "{i18n::t(\"podcast-remove-download\")}",
                            onclick: move |_| remove_download(store, &feed_id_rm, &episode_id_rm),
                            i { class: "fa-solid fa-circle-check text-sm text-emerald-400" }
                        }
                    },
                    state => rsx! {
                        button {
                            class: ACTION_BUTTON,
                            title: if state == Some(DownloadState::Failed) { i18n::t("podcast-download-failed") } else { i18n::t("podcast-download") },
                            aria_label: "{i18n::t(\"podcast-download\")}",
                            onclick: move |_| start_download(store, &sub_dl, &ep_dl, toast),
                            i { class: if state == Some(DownloadState::Failed) { "fa-solid fa-triangle-exclamation text-sm text-red-400" } else { "fa-solid fa-download text-sm" } }
                        }
                    },
                }
            }
            button {
                class: ACTION_BUTTON,
                title: if is_played { i18n::t("podcast-mark-unplayed") } else { i18n::t("podcast-mark-played") },
                aria_label: if is_played { i18n::t("podcast-mark-unplayed") } else { i18n::t("podcast-mark-played") },
                onclick: move |_| toggle_played(store, &feed_id, &episode_id, is_played),
                i { class: if is_played { "fa-solid fa-rotate-left text-sm" } else { "fa-solid fa-check text-sm" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn download_is_wanted_only_for_same_profile_and_subscription() {
        assert!(download_still_wanted("a", "a", true));
        assert!(!download_still_wanted("a", "b", true));
        assert!(!download_still_wanted("a", "a", false));
    }

    use super::*;

    fn progress(position: u32, played: bool) -> EpisodeProgress {
        EpisodeProgress {
            position_secs: position,
            played,
            ..Default::default()
        }
    }

    fn ep(id: &str, published: Option<i64>) -> Episode {
        Episode {
            id: id.into(),
            published,
            ..Default::default()
        }
    }

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(format_clock(0), "0:00");
        assert_eq!(format_clock(9), "0:09");
        assert_eq!(format_clock(65), "1:05");
        assert_eq!(format_clock(3599), "59:59");
        assert_eq!(format_clock(3600), "1:00:00");
        assert_eq!(format_clock(3725), "1:02:05");
        assert_eq!(format_clock(u32::MAX), "1193046:28:15");
    }

    #[test]
    fn remaining_only_for_started_episodes_with_known_length() {
        assert_eq!(
            remaining_secs(Some(&progress(600, false)), Some(1800)),
            Some(1200)
        );
        assert_eq!(remaining_secs(Some(&progress(600, false)), None), None);
        assert_eq!(remaining_secs(Some(&progress(600, false)), Some(0)), None);
        // position beyond the (wrong) duration never underflows
        assert_eq!(
            remaining_secs(Some(&progress(900, false)), Some(600)),
            Some(0)
        );
        // below the resume threshold = still new
        assert_eq!(remaining_secs(Some(&progress(1, false)), Some(600)), None);
        assert_eq!(remaining_secs(Some(&progress(600, true)), Some(1800)), None);
        assert_eq!(remaining_secs(None, Some(1800)), None);
    }

    #[test]
    fn label_follows_the_status() {
        assert_eq!(episode_label(None, Some(60)), EpisodeLabel::New);
        assert_eq!(
            episode_label(Some(&progress(1, false)), Some(60)),
            EpisodeLabel::New
        );
        assert_eq!(
            episode_label(Some(&progress(0, true)), Some(60)),
            EpisodeLabel::Played
        );
        assert_eq!(
            episode_label(Some(&progress(600, false)), Some(1800)),
            EpisodeLabel::InProgress {
                remaining: Some(1200)
            }
        );
        assert_eq!(
            episode_label(Some(&progress(600, false)), None),
            EpisodeLabel::InProgress { remaining: None }
        );
    }

    #[test]
    fn played_percent_is_bounded() {
        assert_eq!(played_percent(Some(&progress(900, false)), Some(1800)), 50);
        assert_eq!(
            played_percent(Some(&progress(5000, false)), Some(1800)),
            100
        );
        assert_eq!(played_percent(Some(&progress(900, false)), None), 0);
        assert_eq!(played_percent(Some(&progress(900, false)), Some(0)), 0);
        assert_eq!(played_percent(None, Some(100)), 0);
    }

    #[test]
    fn download_percent_needs_a_total() {
        assert_eq!(download_percent(50, Some(200)), Some(25));
        assert_eq!(download_percent(0, Some(200)), Some(0));
        assert_eq!(download_percent(500, Some(200)), Some(100));
        assert_eq!(download_percent(50, None), None);
        assert_eq!(download_percent(50, Some(0)), None);
        assert_eq!(download_percent(u64::MAX, Some(u64::MAX)), Some(100));
    }

    #[test]
    fn dates_are_iso() {
        assert_eq!(format_date(Some(0)), "1970-01-01");
        assert_eq!(format_date(Some(1_700_000_000)), "2023-11-14");
        assert_eq!(format_date(None), "");
    }

    #[test]
    fn newest_first_keeps_unknown_dates_last_and_ties_stable() {
        let list = vec![
            ep("none", None),
            ep("old", Some(100)),
            ep("a", Some(300)),
            ep("b", Some(300)),
        ];
        let ids: Vec<String> = newest_first(&list).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["a", "b", "old", "none"]);
        assert!(newest_first(&[]).is_empty());
    }
}
