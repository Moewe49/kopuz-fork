use components::stat_card::StatCard;
use config::plays::{self, PlayEvent, Range, Stats};
use dioxus::prelude::*;

const SHOWN_TRACKS: usize = 10;
const SHOWN_ARTISTS: usize = 5;
const SHOWN_ALBUMS: usize = 5;

fn range_label(range: Range) -> String {
    match range {
        Range::Week => i18n::t("listening_week"),
        Range::Month => i18n::t("listening_month"),
        Range::Year => i18n::t("listening_year"),
        Range::All => i18n::t("listening_all_time"),
    }
}

/// Read the log off the UI thread. Missing log or no configured path = empty.
async fn load_events() -> Vec<PlayEvent> {
    let Some(path) = plays::log_path() else {
        return Vec::new();
    };
    tokio::task::spawn_blocking(move || plays::load(&path))
        .await
        .unwrap_or_default()
}

#[component]
fn RankedList(title: String, rows: Vec<(String, String, u32)>) -> Element {
    let max = rows.iter().map(|r| r.2).max().unwrap_or(1).max(1);
    rsx! {
        div { class: "bg-white/5 border border-white/10 rounded-xl p-4 min-w-0",
            h3 { class: "text-xs font-bold uppercase tracking-wider text-slate-400 mb-3", "{title}" }
            if rows.is_empty() {
                p { class: "text-sm text-slate-500", "-" }
            }
            for (i, (name, sub, n)) in rows.into_iter().enumerate() {
                div { key: "{i}-{name}", class: "mb-2.5 last:mb-0 min-w-0",
                    div { class: "flex items-baseline justify-between gap-3 text-sm",
                        span { class: "text-white truncate min-w-0",
                            "{name}"
                            if !sub.is_empty() {
                                span { class: "text-slate-500", " · {sub}" }
                            }
                        }
                        span { class: "text-slate-400 text-xs shrink-0 tabular-nums", "{n}" }
                    }
                    div { class: "h-1 mt-1 rounded-full bg-white/5 overflow-hidden",
                        div {
                            class: "h-full rounded-full bg-indigo-400/70",
                            style: "width: {n * 100 / max}%",
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ListeningStats() -> Element {
    let mut range = use_signal(Range::default);
    // Loaded once per mount; range switches only re-aggregate.
    let events = use_resource(load_events);

    let guard = events.read();
    let Some(list) = guard.as_ref() else {
        return rsx! {
            div { class: "p-6 text-slate-500 text-sm", "..." }
        };
    };
    let stats: Stats = plays::compute(list, range(), plays::now_secs());
    let hours = format!("{:.1}", stats.seconds as f64 / 3600.0);
    let tracks: Vec<(String, String, u32)> = stats
        .top_tracks
        .iter()
        .take(SHOWN_TRACKS)
        .map(|t| (t.title.clone(), t.artist.clone(), t.plays))
        .collect();
    let artists: Vec<(String, String, u32)> = stats
        .top_artists
        .iter()
        .take(SHOWN_ARTISTS)
        .map(|(n, c)| (n.clone(), String::new(), *c))
        .collect();
    let albums: Vec<(String, String, u32)> = stats
        .top_albums
        .iter()
        .take(SHOWN_ALBUMS)
        .cloned()
        .collect();

    rsx! {
        div { class: "absolute inset-0 overflow-y-auto px-4 md:px-8 pb-28 pt-2",
            div { class: "max-w-[1100px] mx-auto w-full",
                div { class: "flex flex-wrap gap-2 mb-5",
                    for r in Range::ALL {
                        button {
                            key: "{range_label(r)}",
                            class: if r == range() {
                                "min-h-10 px-4 rounded-full text-sm bg-white text-black font-medium"
                            } else {
                                "min-h-10 px-4 rounded-full text-sm bg-white/5 text-slate-300 hover:bg-white/10 border border-white/10"
                            },
                            onclick: move |_| range.set(r),
                            "{range_label(r)}"
                        }
                    }
                }
                if list.is_empty() {
                    p { class: "text-slate-400 text-sm", "{i18n::t(\"listening_stats_empty\")}" }
                } else {
                    div { class: "grid grid-cols-2 gap-3 mb-5",
                        StatCard {
                            label: i18n::t("plays"),
                            value: stats.plays.to_string(),
                            icon: "fa-play",
                        }
                        StatCard {
                            label: i18n::t_with("listening_hours", &[("hours", hours.clone())]),
                            value: hours,
                            icon: "fa-clock",
                        }
                    }
                    div { class: "grid grid-cols-1 md:grid-cols-2 gap-3",
                        RankedList { title: i18n::t("listening_top_artists"), rows: artists }
                        RankedList { title: i18n::t("listening_top_albums"), rows: albums }
                        div { class: "md:col-span-2",
                            RankedList { title: i18n::t("listening_top_tracks"), rows: tracks }
                        }
                    }
                }
            }
        }
    }
}
