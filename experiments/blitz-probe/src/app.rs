//! The probe UI, shared by every renderer variant.
use dioxus::prelude::*;

const CSS: &str = include_str!("probe.css");

#[component]
pub fn App() -> Element {
    let mut selected = use_signal(|| 0usize);
    // PROBE_ANIM=1: a continuously animated progress bar, the worst case for a
    // renderer that repaints on every frame.
    let animate = std::env::var_os("PROBE_ANIM").is_some();
    rsx! {
        style { {CSS} }
        div { class: "shell",
            aside { class: "sidebar",
                h1 { "kopuz probe" }
                for (i, name) in ["Home", "Library", "Albums", "Artists", "Playlists", "Settings"].iter().enumerate() {
                    button {
                        class: if selected() == i { "nav active" } else { "nav" },
                        onclick: move |_| selected.set(i),
                        "{name}"
                    }
                }
            }
            main { class: "content",
                h2 { "Tracks" }
                div { class: "list",
                    for i in 0..300usize {
                        div { key: "{i}", class: "row",
                            span { class: "num", "{i + 1}" }
                            span { class: "title", "Track title number {i}" }
                            span { class: "artist", "Artist {i % 17}" }
                            span { class: "dur", "{3 + i % 3}:{(i * 7) % 60:02}" }
                        }
                    }
                }
            }
            footer { class: "bar",
                "Now playing: Track title number 0"
                if animate {
                    div { class: "track", div { class: "fill" } }
                }
            }
        }
    }
}
