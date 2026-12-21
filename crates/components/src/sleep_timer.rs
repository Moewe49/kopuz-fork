//! Sleep timer button + menu. State and driver live in `hooks::sleep_timer`
//! (app-level context), so the countdown survives switching bottombar styles.

use dioxus::prelude::*;
use hooks::PlayerController;
use hooks::sleep_timer::{SleepAfter, SleepTimerState, now_secs, remaining_minutes};

const CHOICES_MIN: [u64; 5] = [15, 30, 45, 60, 90];

/// `large` = touch-sized trigger and rows, for the fullscreen player.
#[component]
pub fn SleepTimerButton(#[props(default = false)] large: bool) -> Element {
    let mut state = use_context::<SleepTimerState>().0;
    let ctrl = use_context::<PlayerController>();
    let mut open = use_signal(|| false);
    // Only a clock tick to refresh the countdown while the menu/badge shows.
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        let watch = hooks::SignalWatch::new();
        loop {
            watch.until(|| state.read().is_some()).await;
            utils::sleep(std::time::Duration::from_secs(5)).await;
            tick += 1;
        }
    });
    let _ = tick.read();

    let current = state.read().clone();
    let is_eot = matches!(current, Some(SleepAfter::EndOfTrack { .. }));
    let is_eoc = matches!(current, Some(SleepAfter::EndOfChapter { .. }));
    // "End of chapter" is only offered while a podcast episode / audiobook plays.
    let spoken_playing = ctrl
        .current_track_snapshot
        .read()
        .as_ref()
        .is_some_and(|t| hooks::spoken_policy::kind_of(t).is_some());
    let remaining_min = match &current {
        Some(SleepAfter::Deadline(d)) => Some(remaining_minutes(*d, now_secs())).filter(|m| *m > 0),
        _ => None,
    };
    let active = current.is_some();

    let btn_class = match (large, active) {
        (true, true) => {
            "shrink-0 w-11 h-11 flex items-center justify-center text-indigo-300 active:scale-90 transition-transform"
        }
        (true, false) => {
            "shrink-0 w-11 h-11 flex items-center justify-center text-white/50 active:scale-90 transition-transform"
        }
        (false, true) => {
            "w-7 h-7 flex items-center justify-center text-indigo-300 hover:text-indigo-200 transition-colors"
        }
        (false, false) => {
            "w-7 h-7 flex items-center justify-center text-slate-500 hover:text-white transition-colors"
        }
    };
    let icon_class = if large {
        "fa-solid fa-moon text-xl"
    } else {
        "fa-solid fa-moon text-[10px]"
    };
    let popover_pos = if large { "bottom-12" } else { "bottom-9" };
    let row = if large {
        "w-full text-left px-3 min-h-11 flex items-center rounded text-sm"
    } else {
        "w-full text-left px-2 py-1.5 rounded text-xs"
    };
    let title = match remaining_min {
        Some(m) => i18n::t_with("sleep_timer_left", &[("minutes", m.to_string())]),
        None if is_eot => i18n::t("sleep_timer_end_of_track"),
        None if is_eoc => i18n::t("sleep_timer_end_of_chapter"),
        None => i18n::t("sleep_timer"),
    };

    rsx! {
        div { class: "relative",
            button {
                class: "{btn_class}",
                title: "{title}",
                "aria-label": "{title}",
                "aria-haspopup": "menu",
                "aria-expanded": "{*open.read()}",
                onclick: move |evt| {
                    evt.stop_propagation();
                    let c = *open.read();
                    open.set(!c);
                },
                i { class: "{icon_class}" }
                if let Some(min) = remaining_min {
                    span { class: "absolute -top-1 -right-1 text-[8px] font-bold text-indigo-300",
                        "{min}"
                    }
                } else if is_eot || is_eoc {
                    i { class: "fa-solid fa-flag-checkered absolute -top-0.5 -right-0.5 text-[8px] text-indigo-300" }
                }
            }
            if *open.read() {
                div {
                    class: "absolute {popover_pos} right-0 bg-neutral-900 border border-white/10 rounded-lg shadow-xl p-1.5 z-50 min-w-40",
                    onclick: move |evt| evt.stop_propagation(),
                    p { class: "text-[10px] uppercase tracking-wider text-white/40 px-2 py-1",
                        "{title}"
                    }
                    for min in CHOICES_MIN {
                        button {
                            key: "{min}",
                            class: "{row} text-white/80 hover:bg-white/10 transition-colors",
                            onclick: move |_| {
                                state.set(Some(SleepAfter::Deadline(now_secs() + min * 60)));
                                open.set(false);
                            },
                            {i18n::t_with("sleep_timer_minutes", &[("min", min.to_string())])}
                        }
                    }
                    button {
                        class: "{row} text-white/80 hover:bg-white/10 transition-colors",
                        onclick: move |_| {
                            state.set(Some(SleepAfter::EndOfTrack { armed: None }));
                            open.set(false);
                        },
                        {i18n::t("sleep_timer_end_of_track")}
                    }
                    if spoken_playing {
                        button {
                            class: "{row} text-white/80 hover:bg-white/10 transition-colors",
                            onclick: move |_| {
                                state.set(Some(SleepAfter::EndOfChapter { armed: None }));
                                open.set(false);
                            },
                            {i18n::t("sleep_timer_end_of_chapter")}
                        }
                    }
                    if active {
                        button {
                            class: "{row} text-rose-300 hover:bg-white/10 transition-colors",
                            onclick: move |_| {
                                state.set(None);
                                open.set(false);
                            },
                            {i18n::t("sleep_timer_off")}
                        }
                    }
                }
            }
        }
    }
}
