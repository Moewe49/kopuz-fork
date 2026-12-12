//! Create / edit dialog for a smart playlist: name, match mode, rule rows,
//! sort, limit and a live "N tracks match" preview.

use config::AppConfig;
use config::smart_playlist::{MatchMode, SmartPlaylist, SmartSort};
use dioxus::prelude::*;
use reader::{FavoritesStore, Library};
use std::collections::HashMap;

use crate::smart_playlist_model::{
    self as model, Draft, DraftError, NUMBER_OPS, RuleDraft, RuleKind, RuleShape, SORTS, TEXT_OPS,
};

const INPUT_CLASS: &str = "bg-white/5 border border-white/10 rounded-lg px-3 py-2 text-sm text-white placeholder-slate-500 focus:outline-none focus:border-indigo-500";
const SELECT_CLASS: &str = "bg-neutral-800 border border-white/10 rounded-lg px-2 py-2 text-sm text-white focus:outline-none focus:border-indigo-500";
const LABEL_CLASS: &str = "text-xs font-semibold uppercase tracking-wider text-white/40 mb-1.5";

#[component]
pub fn SmartPlaylistEditor(
    config: Signal<AppConfig>,
    library: Signal<Library>,
    favorites: Signal<FavoritesStore>,
    /// `None` = create a new playlist.
    editing: Option<SmartPlaylist>,
    on_close: EventHandler<()>,
    /// Called with the saved playlist's id after it is stored.
    on_saved: EventHandler<String>,
) -> Element {
    let is_new = editing.is_none();
    let mut draft = use_signal(move || match &editing {
        Some(p) => Draft::from_playlist(p),
        None => Draft::blank(),
    });

    // Skip counts load once, off the UI thread; the preview ignores them
    // until they arrive.
    let skips = use_resource(|| async {
        tokio::task::spawn_blocking(model::load_skip_counts)
            .await
            .unwrap_or_default()
    });

    let preview_count = use_memo(move || -> Option<usize> {
        let skip_map = skips.read();
        let skip_map: &HashMap<String, u64> = skip_map.as_ref()?;
        let conf = config.read();
        if model::library_source(&conf) == model::LibrarySource::Unsupported {
            return None;
        }
        let lib = library.read();
        let favs = favorites.read();
        Some(model::evaluate_playlist(&draft.read().preview(), &lib, &conf, &favs, skip_map).len())
    });

    let save = move |_| {
        let existing: Vec<SmartPlaylist> = config.peek().smart_playlists.clone();
        let built = draft
            .peek()
            .build(|| model::unique_id(&existing, model::now_millis()));
        let Ok(playlist) = built else { return };
        let id = playlist.id.clone();
        {
            let mut conf = config.write();
            match conf.smart_playlists.iter_mut().find(|p| p.id == id) {
                Some(slot) => *slot = playlist,
                None => conf.smart_playlists.push(playlist),
            }
        }
        on_saved.call(id);
        on_close.call(());
    };

    let current = draft.read().clone();
    let problem = current.build(String::new).err();
    let title = if is_new {
        i18n::t("new_smart_playlist")
    } else {
        i18n::t("edit_smart_playlist")
    };
    let problem_text = match problem {
        Some(DraftError::EmptyName) => Some(i18n::t("smart_error_name")),
        Some(DraftError::IncompleteRules(n)) => Some(i18n::t_with(
            "smart_error_incomplete",
            &[("count", n.to_string())],
        )),
        Some(DraftError::BadLimit) => Some(i18n::t("smart_error_limit")),
        None => None,
    };

    rsx! {
        div {
            class: "fixed inset-0 bg-black/70 flex items-center justify-center z-[70] p-4",
            onclick: move |_| on_close.call(()),
            div {
                class: "bg-neutral-900 border border-white/10 rounded-2xl w-full max-w-2xl max-h-full flex flex-col shadow-2xl",
                onclick: move |evt| evt.stop_propagation(),
                onkeydown: move |evt| {
                    // The root window owns global shortcuts (space, arrows,
                    // letters); typing in this dialog must not trigger them.
                    evt.stop_propagation();
                    if evt.key() == Key::Escape {
                        on_close.call(());
                    }
                },
                div { class: "px-6 pt-6 pb-3 shrink-0",
                    h2 { class: "text-lg font-bold text-white", "{title}" }
                }
                div { class: "px-6 pb-2 overflow-y-auto flex-1 min-h-0",
                    div { class: "mb-4",
                        div { class: LABEL_CLASS, "{i18n::t(\"smart_name\")}" }
                        input {
                            class: "w-full {INPUT_CLASS}",
                            value: "{current.name}",
                            placeholder: i18n::t("smart_name_placeholder"),
                            onmounted: move |evt| async move {
                                let _ = evt.set_focus(true).await;
                            },
                            oninput: move |evt| draft.write().name = evt.value(),
                            onkeydown: move |evt| evt.stop_propagation(),
                        }
                    }

                    div { class: "mb-3 flex items-center gap-2 flex-wrap",
                        span { class: "text-sm text-white/70", "{i18n::t(\"smart_match\")}" }
                        select {
                            onkeydown: move |e| e.stop_propagation(),
                            class: SELECT_CLASS,
                            value: "{model::match_mode_key(current.match_mode)}",
                            onchange: move |evt| {
                                draft.write().match_mode = if evt.value() == "any" {
                                    MatchMode::Any
                                } else {
                                    MatchMode::All
                                };
                            },
                            option { value: "all", "{i18n::t(\"smart_match_all\")}" }
                            option { value: "any", "{i18n::t(\"smart_match_any\")}" }
                        }
                    }

                    div { class: "flex flex-col gap-2 mb-3",
                        for (idx, rule) in current.rules.iter().cloned().enumerate() {
                            RuleRow {
                                key: "{idx}",
                                rule,
                                on_change: move |next: RuleDraft| {
                                    if let Some(slot) = draft.write().rules.get_mut(idx) {
                                        *slot = next;
                                    }
                                },
                                on_remove: move |_| {
                                    let mut d = draft.write();
                                    if idx < d.rules.len() {
                                        d.rules.remove(idx);
                                    }
                                },
                            }
                        }
                        if current.rules.is_empty() {
                            p { class: "text-sm text-white/40", "{i18n::t(\"smart_no_rules\")}" }
                        }
                    }
                    button {
                        class: "text-sm text-indigo-300 hover:text-indigo-200 flex items-center gap-2 mb-5",
                        onclick: move |_| draft.write().rules.push(RuleDraft::new(RuleKind::Artist)),
                        i { class: "fa-solid fa-plus text-xs" }
                        "{i18n::t(\"smart_add_rule\")}"
                    }

                    div { class: "grid grid-cols-2 gap-4 mb-4",
                        div {
                            div { class: LABEL_CLASS, "{i18n::t(\"smart_sort_by\")}" }
                            select {
                                onkeydown: move |e| e.stop_propagation(),
                                class: "w-full {SELECT_CLASS}",
                                value: "{model::sort_key(current.sort)}",
                                onchange: move |evt| {
                                    draft.write().sort =
                                        model::sort_from_key(&evt.value()).unwrap_or(SmartSort::Random);
                                },
                                for sort in SORTS {
                                    option { value: "{model::sort_key(sort)}", "{sort_label(sort)}" }
                                }
                            }
                        }
                        div {
                            div { class: LABEL_CLASS, "{i18n::t(\"smart_limit\")}" }
                            input {
                                class: "w-full {INPUT_CLASS}",
                                r#type: "number",
                                min: "1",
                                value: "{current.limit}",
                                placeholder: i18n::t("smart_limit_none"),
                                oninput: move |evt| draft.write().limit = evt.value(),
                                onkeydown: move |evt| evt.stop_propagation(),
                            }
                        }
                    }

                    p { class: "text-sm text-white/60 mb-2 min-h-5",
                        if model::library_source(&config.read()) == model::LibrarySource::Unsupported {
                            "{i18n::t(\"smart_unsupported_source\")}"
                        } else if let Some(n) = preview_count() {
                            i { class: "fa-solid fa-wand-magic-sparkles mr-2 text-indigo-300" }
                            "{i18n::t_with(\"smart_preview_count\", &[(\"count\", n.to_string())])}"
                        } else {
                            "{i18n::t(\"smart_preview_loading\")}"
                        }
                    }
                    if let Some(text) = problem_text {
                        p { class: "text-xs text-amber-300/80 mb-2", "{text}" }
                    }
                }
                div { class: "px-6 py-4 flex justify-end gap-2 shrink-0 border-t border-white/5",
                    button {
                        class: "px-3 py-2 rounded-lg text-sm text-slate-400 hover:text-white hover:bg-white/10 transition-colors",
                        onclick: move |_| on_close.call(()),
                        "{i18n::t(\"cancel\")}"
                    }
                    button {
                        class: "px-4 py-2 bg-white text-black rounded-lg text-sm font-medium hover:bg-slate-200 transition-colors disabled:opacity-50 disabled:cursor-not-allowed",
                        disabled: problem.is_some(),
                        onclick: save,
                        "{i18n::t(\"save\")}"
                    }
                }
            }
        }
    }
}

/// Localised name of a sort order.
pub fn sort_label(sort: SmartSort) -> String {
    i18n::t(&format!("smart_sort_{}", model::sort_key(sort)))
}

/// Localised name of an operator (`key` from `text_op_key` / `number_op_key`).
fn op_label(key: &str) -> String {
    i18n::t(&format!("smart_op_{key}"))
}

#[component]
fn RuleRow(
    rule: RuleDraft,
    on_change: EventHandler<RuleDraft>,
    on_remove: EventHandler<()>,
) -> Element {
    let shape = rule.kind.shape();
    let kind_rule = rule.clone();
    let op_rule = rule.clone();
    let value_rule = rule.clone();
    let flag_rule = rule.clone();

    rsx! {
        div { class: "flex items-center gap-2 flex-wrap bg-white/5 rounded-xl p-2",
            select {
                onkeydown: move |e| e.stop_propagation(),
                class: SELECT_CLASS,
                value: "{rule.kind.key()}",
                onchange: move |evt| {
                    if let Some(kind) = RuleKind::from_key(&evt.value()) {
                        on_change.call(kind_rule.with_kind(kind));
                    }
                },
                for kind in RuleKind::ALL {
                    option { value: "{kind.key()}", "{i18n::t(&kind.i18n_key())}" }
                }
            }
            match shape {
                RuleShape::Text => rsx! {
                    select {
                        onkeydown: move |e| e.stop_propagation(),
                        class: SELECT_CLASS,
                        value: "{model::text_op_key(rule.text_op)}",
                        onchange: move |evt| {
                            if let Some(op) = model::text_op_from_key(&evt.value()) {
                                let mut next = op_rule.clone();
                                next.text_op = op;
                                on_change.call(next);
                            }
                        },
                        for op in TEXT_OPS {
                            option {
                                value: "{model::text_op_key(op)}",
                                "{op_label(model::text_op_key(op))}"
                            }
                        }
                    }
                    ValueInput { rule: value_rule.clone(), numeric: false, on_change }
                },
                RuleShape::Number => rsx! {
                    select {
                        onkeydown: move |e| e.stop_propagation(),
                        class: SELECT_CLASS,
                        value: "{model::number_op_key(rule.number_op)}",
                        onchange: move |evt| {
                            if let Some(op) = model::number_op_from_key(&evt.value()) {
                                let mut next = op_rule.clone();
                                next.number_op = op;
                                on_change.call(next);
                            }
                        },
                        for op in NUMBER_OPS {
                            option {
                                value: "{model::number_op_key(op)}",
                                "{op_label(model::number_op_key(op))}"
                            }
                        }
                    }
                    ValueInput { rule: value_rule.clone(), numeric: true, on_change }
                },
                RuleShape::Days => rsx! {
                    ValueInput { rule: value_rule.clone(), numeric: true, on_change }
                    span { class: "text-sm text-white/60", "{i18n::t(\"smart_days\")}" }
                },
                RuleShape::Flag => rsx! {
                    select {
                        onkeydown: move |e| e.stop_propagation(),
                        class: SELECT_CLASS,
                        value: if rule.flag { "yes" } else { "no" },
                        onchange: move |evt| {
                            let mut next = flag_rule.clone();
                            next.flag = evt.value() == "yes";
                            on_change.call(next);
                        },
                        option { value: "yes", "{i18n::t(\"smart_favorite_yes\")}" }
                        option { value: "no", "{i18n::t(\"smart_favorite_no\")}" }
                    }
                },
            }
            button {
                class: "ml-auto w-8 h-8 flex items-center justify-center rounded-full text-slate-400 hover:text-red-300 hover:bg-white/10 transition-colors",
                title: i18n::t("smart_remove_rule"),
                aria_label: i18n::t("smart_remove_rule"),
                onclick: move |_| on_remove.call(()),
                i { class: "fa-solid fa-xmark" }
            }
        }
    }
}

#[component]
fn ValueInput(rule: RuleDraft, numeric: bool, on_change: EventHandler<RuleDraft>) -> Element {
    let base = rule.clone();
    rsx! {
        input {
            class: if numeric { "w-28 {INPUT_CLASS}" } else { "flex-1 min-w-32 {INPUT_CLASS}" },
            r#type: if numeric { "number" } else { "text" },
            min: if numeric { "0" } else { "" },
            value: "{rule.value}",
            placeholder: i18n::t("smart_value_placeholder"),
            oninput: move |evt| {
                let mut next = base.clone();
                next.value = evt.value();
                on_change.call(next);
            },
            onkeydown: move |evt| evt.stop_propagation(),
        }
    }
}
