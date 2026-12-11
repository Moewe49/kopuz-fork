use dioxus::document::eval;
use dioxus::prelude::*;

/// Viewport position (clientX, clientY) of the last right-click that opened a
/// track menu. While set, the open menu is placed there instead of under its
/// three-dots button. Cleared when the button opens it or the menu closes.
pub static MENU_POS: GlobalSignal<Option<(f64, f64)>> = Signal::global(|| None);

/// Remembers where a context-menu event happened so the menu opens there.
pub fn set_menu_pos(evt: &MouseEvent) {
    let c = evt.client_coordinates();
    *MENU_POS.write() = Some((c.x, c.y));
}

/// Approximate panel size used to keep a cursor-placed menu inside the window.
const PANEL_WIDTH_PX: f64 = 240.0;
const ROW_HEIGHT_PX: f64 = 36.0;
const PANEL_PAD_PX: f64 = 16.0;

#[derive(Clone, PartialEq)]
pub struct MenuAction {
    pub label: String,
    pub icon: String,
    pub destructive: bool,
}

impl MenuAction {
    pub fn new(label: impl Into<String>, icon: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: icon.into(),
            destructive: false,
        }
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct DotsMenuProps {
    pub actions: Vec<MenuAction>,
    pub on_action: EventHandler<usize>,
    pub is_open: bool,
    pub on_open: EventHandler<()>,
    pub on_close: EventHandler<()>,
    #[props(default)]
    pub button_class: String,
    #[props(default = "right".to_string())]
    pub anchor: String,
    /// Open at this viewport position (right-click) instead of below the button.
    #[props(default)]
    pub pos: Option<(f64, f64)>,
}

#[component]
pub fn DotsMenu(props: DotsMenuProps) -> Element {
    let dropdown_align = if props.anchor == "left" {
        "left-0"
    } else {
        "right-0"
    };

    let base_button_class = format!(
        "w-8 h-8 flex items-center justify-center rounded-full hover:bg-white/10 text-slate-400 hover:text-white transition-colors {}",
        props.button_class
    );

    let panel_height = props.actions.len() as f64 * ROW_HEIGHT_PX + PANEL_PAD_PX;
    let (panel_class, panel_style) = match props.pos {
        Some((x, y)) => (
            "fixed".to_string(),
            format!(
                "left: max(8px, min({x}px, calc(100vw - {PANEL_WIDTH_PX}px))); top: max(8px, min({y}px, calc(100vh - {panel_height}px)));"
            ),
        ),
        None => (
            format!("absolute {dropdown_align} top-full mt-1"),
            String::new(),
        ),
    };

    rsx! {
        div {
            class: if props.is_open { "relative dots-menu-root" } else { "relative" },

            button {
                class: "{base_button_class}",
                "aria-haspopup": "menu",
                "aria-expanded": "{props.is_open}",
                onclick: move |evt| {
                    evt.stop_propagation();
                    if props.is_open {
                        props.on_close.call(());
                    } else {
                        props.on_open.call(());
                    }
                },
                i { class: "fa-solid fa-ellipsis-vertical" }
            }

            if props.is_open {
                div {
                    class: "fixed inset-0 dots-menu-backdrop",
                    onclick: move |evt| {
                        evt.stop_propagation();
                        props.on_close.call(());
                    },
                    // Right-click elsewhere: close, then replay the click on
                    // whatever is underneath so it opens that target's menu.
                    oncontextmenu: move |evt| {
                        evt.prevent_default();
                        evt.stop_propagation();
                        let c = evt.client_coordinates();
                        props.on_close.call(());
                        let _ = eval(&format!(
                            "setTimeout(() => {{ const el = document.elementFromPoint({x}, {y}); if (el) el.dispatchEvent(new MouseEvent('contextmenu', {{ bubbles: true, cancelable: true, clientX: {x}, clientY: {y}, button: 2, view: window }})); }}, 50);",
                            x = c.x,
                            y = c.y
                        ));
                    },
                }

                div {
                    class: "{panel_class} w-auto bg-neutral-900 border border-white/10 rounded-lg dots-menu-panel py-1 shadow-xl",
                    style: "{panel_style}",
                    onclick: move |evt| evt.stop_propagation(),

                    for (idx, action) in props.actions.iter().enumerate() {
                        {
                            let label = action.label.clone();
                            let icon  = action.icon.clone();
                            let text_color = if action.destructive {
                                "text-red-400 hover:text-red-300"
                            } else {
                                "text-white"
                            };

                            rsx! {
                                button {
                                    key: "{idx}",
                                    class: "w-full text-left px-4 py-2 text-sm {text_color} hover:bg-white/10 flex items-center gap-2 transition-colors whitespace-nowrap",
                                    onclick: move |_| {
                                        props.on_action.call(idx);
                                    },
                                    i { class: "{icon}" }
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
