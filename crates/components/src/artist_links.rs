use crate::NavigationController;
use dioxus::prelude::*;

/// Artist names of a track, each separately clickable (navigates to that
/// artist), joined by ", " and clamped to `lines` lines with an ellipsis so a
/// long feature list can't break the layout.
#[component]
pub fn ArtistLinks(
    names: Vec<String>,
    #[props(default = 1)] lines: u8,
    #[props(default = "")] class: &'static str,
    #[props(default = "")] style: &'static str,
    /// Clicks are ignored (rows in multi-select mode).
    #[props(default = false)]
    disabled: bool,
) -> Element {
    let nav_ctrl = use_context::<NavigationController>();
    let clamp = format!(
        "display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:{lines};overflow:hidden;{style}"
    );
    let last = names.len().saturating_sub(1);
    rsx! {
        span {
            class: "min-w-0 {class}",
            style: "{clamp}",
            title: "{names.join(\", \")}",
            for (i, name) in names.iter().cloned().enumerate() {
                span {
                    class: "cursor-pointer hover:underline",
                    onclick: {
                        let name = name.clone();
                        move |evt: MouseEvent| {
                            evt.stop_propagation();
                            if !disabled {
                                nav_ctrl.navigate_to_artist(name.clone());
                            }
                        }
                    },
                    ondoubleclick: move |evt| evt.stop_propagation(),
                    "{name}"
                }
                if i != last {
                    ", "
                }
            }
        }
    }
}
