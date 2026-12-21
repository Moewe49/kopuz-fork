//! Loading, empty and error states of the "Made for you" shelf, and its
//! refresh button.

use ::server::mixes::{Mix, MixKind};
use dioxus::prelude::*;

use crate::server::mix_pipeline::MixState;

/// What a mix is called in the listener's language. Genre names and artists are
/// the same everywhere; the words around them are not.
pub fn title(mix: &Mix) -> String {
    match mix.kind {
        MixKind::Daily => i18n::t("mix_daily"),
        MixKind::NewArtists => i18n::t("mix_new_artists"),
        MixKind::Genre => i18n::t_with("mix_genre", &[("genre", mix.name.clone())]),
        MixKind::Direction => mix.name.clone(),
    }
}

/// Who is in it, which says more than how many tracks it has.
pub fn subtitle(mix: &Mix) -> String {
    let mut names: Vec<&str> = Vec::new();
    for t in &mix.tracks {
        let name = t.artist.trim_end_matches(" - Topic").trim();
        if !name.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name);
        }
        if names.len() == 3 {
            break;
        }
    }
    names.join(", ")
}

/// Refresh control for the shelf header. 36 px square, so it is a fair touch
/// target on a phone.
pub fn refresh_button(on_refresh: EventHandler<()>) -> Element {
    let loading = *crate::server::mix_pipeline::MIX_STATE.read() == MixState::Loading;
    rsx! {
        button {
            class: "w-9 h-9 rounded-full bg-white/5 hover:bg-white/10 flex items-center justify-center text-white transition-all active:scale-95",
            title: "{i18n::t(\"refresh_mixes\")}",
            "aria-label": "{i18n::t(\"refresh_mixes\")}",
            disabled: loading,
            onclick: move |_| on_refresh.call(()),
            i { class: if loading { "fa-solid fa-rotate text-sm animate-spin" } else { "fa-solid fa-rotate text-sm" } }
        }
    }
}

/// What the shelf shows while it has no mixes, or `None` to fall back to the
/// ordinary shelf (nothing is wrong, there is just nothing to say).
pub fn placeholder(
    state: MixState,
    is_modern: bool,
    on_refresh: EventHandler<()>,
) -> Option<Element> {
    let heading = rsx! {
        h2 { class: "text-2xl font-bold text-white tracking-tight mb-6", "{i18n::t(\"made_for_you\")}" }
    };
    let section = if is_modern { "mt-10" } else { "mt-12" };
    match state {
        MixState::Idle => None,
        MixState::Loading => Some(rsx! {
            section { class: "{section}",
                {heading}
                div { class: "flex gap-5 overflow-hidden pb-6", "aria-busy": "true", "aria-label": "{i18n::t(\"mixes_loading\")}",
                    for i in 0..4 {
                        div { key: "{i}", class: "flex-none w-36 md:w-48",
                            div { class: "aspect-square rounded-2xl bg-white/5 animate-pulse mb-4" }
                            div { class: "h-3 w-24 rounded bg-white/5 animate-pulse mb-2" }
                            div { class: "h-3 w-16 rounded bg-white/5 animate-pulse" }
                        }
                    }
                }
            }
        }),
        MixState::NoHistory | MixState::Failed => {
            let text = if state == MixState::Failed {
                i18n::t("mixes_failed")
            } else {
                i18n::t("mixes_empty_hint")
            };
            Some(rsx! {
                section { class: "{section}",
                    {heading}
                    div { class: "flex items-center justify-between gap-4 rounded-2xl bg-white/5 border border-white/5 px-5 py-4",
                        p { class: "text-sm text-white/60", "{text}" }
                        {refresh_button(on_refresh)}
                    }
                }
            })
        }
    }
}
