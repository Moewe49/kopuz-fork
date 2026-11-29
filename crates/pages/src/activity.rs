use config::{AppConfig, MusicSource};
use dioxus::prelude::*;
use reader::Library;

use crate::listening_stats::ListeningStats;
use crate::local::activity::LocalLogs;
use crate::server::activity::ServerLogs;

const TAB_ON: &str = "min-h-10 px-4 rounded-full text-sm bg-white text-black font-medium";
const TAB_OFF: &str = "min-h-10 px-4 rounded-full text-sm bg-white/5 text-slate-300 hover:bg-white/10 border border-white/10";

#[component]
pub fn Activity(library: Signal<Library>, config: Signal<AppConfig>) -> Element {
    let is_server = config.read().active_source == MusicSource::Server;
    let mut show_stats = use_signal(|| false);

    // The log pages are `absolute inset-0` with their own virtual scroller, so
    // they live in a relative box under the tab bar instead of being nested.
    rsx! {
        div { class: "absolute inset-0 flex flex-col",
            div { class: "shrink-0 flex gap-2 px-4 md:px-8 pt-3 pb-1 z-10",
                button {
                    class: if show_stats() { TAB_OFF } else { TAB_ON },
                    onclick: move |_| show_stats.set(false),
                    "{i18n::t(\"listening_tab_most_played\")}"
                }
                button {
                    class: if show_stats() { TAB_ON } else { TAB_OFF },
                    onclick: move |_| show_stats.set(true),
                    "{i18n::t(\"listening_tab_stats\")}"
                }
            }
            div { class: "relative flex-1 min-h-0",
                if show_stats() {
                    ListeningStats {}
                } else if is_server {
                    ServerLogs { library, config }
                } else {
                    LocalLogs { library, config }
                }
            }
        }
    }
}
