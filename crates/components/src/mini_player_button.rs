//! Player-bar button that opens the mini player window (desktop only).
//!
//! The window itself lives in the `kopuz` binary; the app root provides a
//! [`MiniPlayerHandle`] context on desktop. Where no handle is provided
//! (Android, web) the button renders nothing.

use dioxus::prelude::*;

/// Context provided by the app root: toggles the mini player window.
#[derive(Clone, Copy)]
pub struct MiniPlayerHandle(pub Callback<()>);

#[component]
pub fn MiniPlayerButton(#[props(default = "w-7 h-7")] size_class: &'static str) -> Element {
    let Some(handle) = try_use_context::<MiniPlayerHandle>() else {
        return rsx! {};
    };
    rsx! {
        button {
            class: "{size_class} flex items-center justify-center text-slate-500 hover:text-white transition-colors",
            title: i18n::t("mini_player"),
            "aria-label": i18n::t("mini_player"),
            onclick: move |_| handle.0.call(()),
            i { class: "fa-regular fa-window-restore text-[10px]" }
        }
    }
}
