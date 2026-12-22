use config::MusicSource;
#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
use dioxus::desktop::use_window;
use dioxus::prelude::*;

use crate::sidebar::{NavItem, SidebarProps, nav_sections, nav_tools, swapped_order};

#[component]
pub fn SidebarNormal(props: SidebarProps) -> Element {
    let mut config = use_context::<Signal<config::AppConfig>>();
    let mut width = use_signal(|| 240);
    let mut is_collapsed = use_signal(|| false);
    let mut is_resizing = use_signal(|| false);

    let is_android = cfg!(target_os = "android");
    let fallback_collapse = use_signal(|| true);
    let mut mobile_collapsed = try_consume_context::<crate::sidebar::SidebarCollapsed>()
        .map(|c| c.0)
        .unwrap_or(fallback_collapse);

    let current_width = if *is_collapsed.read() {
        72
    } else {
        *width.read()
    };

    let onmousemove = move |evt: MouseEvent| {
        if *is_resizing.read() {
            let new_width = evt.client_coordinates().x as i32;
            if *is_collapsed.read() {
                if new_width > 180 {
                    is_collapsed.set(false);
                    width.set(new_width);
                }
            } else if new_width < 150 {
                is_collapsed.set(true);
            } else if new_width < 450 {
                width.set(new_width);
            }
        }
    };

    let onmouseup = move |_| is_resizing.set(false);

    let extra_padding = if cfg!(target_os = "macos") {
        "pt-10"
    } else {
        ""
    };

    let is_rtl = i18n::is_rtl();
    let border_side = if is_rtl { "border-l" } else { "border-r" };

    let is_server = config.read().active_source == MusicSource::Server;
    let local_class = if !is_server {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };
    let server_class = if is_server {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };
    let slider_style = match (is_rtl, is_server) {
        (false, false) => "left: 4px; width: calc(50% - 4px);",
        (false, true) => "left: calc(50% + 2px); width: calc(50% - 4px);",
        (true, false) => "right: 4px; width: calc(50% - 4px);",
        (true, true) => "right: calc(50% + 2px); width: calc(50% - 4px);",
    };

    let sections = nav_sections(&config.read());

    let root_class = if is_android {
        "h-full bg-[#0a0a0a]/97 text-slate-400 flex flex-col flex-shrink-0 select-none relative border-r border-white/10 overflow-hidden transition-all duration-300 ease-out".to_string()
    } else {
        format!(
            "h-full bg-black/40 text-slate-400 flex flex-col flex-shrink-0 select-none relative {border_side} border-white/5 {extra_padding}"
        )
    };
    let root_style = if is_android {
        crate::sidebar::android_drawer_style(*mobile_collapsed.read(), "")
    } else {
        format!("width: {current_width}px")
    };

    rsx! {
        if *is_resizing.read() {
            div {
                class: "fixed inset-0 z-[100] cursor-col-resize",
                onmousemove: onmousemove,
                onmouseup: onmouseup,
            }
        }

        if is_android && !*mobile_collapsed.read() {
            div {
                // No backdrop blur: under 80% black it is invisible, but it made
                // the GPU re-blur the whole screen on every frame of the slide.
                class: "fixed inset-0 bg-black/80 z-[90]",
                onclick: move |_| mobile_collapsed.set(true),
            }
        }

        div {
            class: "{root_class}",
            style: "{root_style}",

            if is_android {
                div {
                    class: "flex items-center justify-between px-5 border-b border-white/5 bg-white/5 shrink-0",
                    style: "padding-top: max(env(safe-area-inset-top), 16px); padding-bottom: 16px;",
                    h2 {
                        class: "text-base font-bold tracking-widest text-white/90 uppercase",
                        style: "font-family: 'JetBrains Mono', monospace;",
                        "KOPUZ"
                    }
                    button {
                        class: "p-2 rounded-xl bg-white/10 text-white active:scale-95 transition-all flex items-center justify-center border border-white/10 w-9 h-9",
                        aria_label: i18n::t("close"),
                        onclick: move |_| mobile_collapsed.set(true),
                        i { class: "fa-solid fa-xmark text-base" }
                    }
                }
            }

            if cfg!(all(not(target_arch = "wasm32"), target_os = "macos")) {
                div {
                    class: "absolute top-0 left-0 w-full h-10 z-50",
                    onmousedown: move |_| {
                        #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
                        use_window().drag();
                    }
                }
            }

            div {
                class: "flex-1 flex flex-col overflow-y-auto overflow-x-hidden pt-2",

                if !*is_collapsed.read() && !cfg!(target_arch = "wasm32") && config.read().show_source_toggle {
                    div {
                        class: "px-4 mb-6",
                        div {
                            class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5",
                            div {
                                class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                                style: "{slider_style}"
                            }
                            button {
                                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 {local_class}",
                                onclick: move |_| {
                                    let mut cfg = config.write();
                                    cfg.active_source = MusicSource::Local;
                                    cfg.source_explicitly_set = true;
                                },
                                "{i18n::t(\"local\").to_uppercase()}"
                            }
                            button {
                                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 {server_class}",
                                onclick: move |_| {
                                    let mut cfg = config.write();
                                    cfg.active_source = MusicSource::Server;
                                    cfg.source_explicitly_set = true;
                                },
                                "{i18n::t(\"server\").to_uppercase()}"
                            }
                        }
                    }
                }

                nav {
                    class: "flex-1 px-3 pb-3",
                    for (section_idx, section) in sections.into_iter().enumerate() {
                        div { key: "{section_idx}", class: "space-y-0.5",
                            if let Some(title) = section.title {
                                if *is_collapsed.read() {
                                    div { class: "h-px bg-white/10 mx-3 my-3" }
                                } else {
                                    div {
                                        class: "px-3 pt-5 pb-1.5 text-[11px] font-bold tracking-widest uppercase text-white/35",
                                        "{i18n::t(title)}"
                                    }
                                }
                            }
                            for (idx, item) in section.items.iter().copied().enumerate() {
                                SidebarLink {
                                    key: "{item.key}",
                                    item,
                                    collapsed: is_collapsed,
                                    active: crate::sidebar::route_is_active(*props.current_route.read(), item.route),
                                    is_rtl,
                                    move_up: idx.checked_sub(1).map(|i| section.items[i].key),
                                    move_down: section.items.get(idx + 1).map(|i| i.key),
                                    onclick: move |_| {
                                        props.on_navigate.call(item.route);
                                        if is_android { mobile_collapsed.set(true); }
                                    },
                                    on_swap: move |other: &'static str| {
                                        let order = swapped_order(&config.peek().sidebar_order, item.key, other);
                                        config.write().sidebar_order = order;
                                    },
                                }
                            }
                        }
                    }
                    if !*is_collapsed.read() {
                        crate::sidebar_playlists::SidebarPlaylists {
                            modern: false,
                            on_select: move |id: String| {
                                props.on_select_playlist.call(id);
                                if is_android { mobile_collapsed.set(true); }
                            },
                        }
                    }
                }
            }

            nav {
                class: "shrink-0 px-3 pt-2 space-y-0.5 border-t border-white/5",
                style: "padding-bottom: max(env(safe-area-inset-bottom), 8px);",
                for item in nav_tools().iter().copied() {
                    SidebarLink {
                        key: "{item.key}",
                        item,
                        collapsed: is_collapsed,
                        active: crate::sidebar::route_is_active(*props.current_route.read(), item.route),
                        is_rtl,
                        onclick: move |_| {
                            props.on_navigate.call(item.route);
                            if is_android { mobile_collapsed.set(true); }
                        },
                    }
                }
            }

            if !is_rtl {
                div {
                    class: "absolute top-0 right-0 w-2 h-full cursor-col-resize group/handle z-50",
                    onmousedown: move |_| is_resizing.set(true),
                    div { class: "absolute inset-y-0 right-0 w-px bg-white/0 group-hover/handle:bg-white/10 transition-colors" }
                }
            } else {
                div {
                    class: "absolute top-0 left-0 w-2 h-full cursor-col-resize group/handle z-50",
                    onmousedown: move |_| is_resizing.set(true),
                    div { class: "absolute inset-y-0 left-0 w-px bg-white/0 group-hover/handle:bg-white/10 transition-colors" }
                }
            }
        }
    }
}

#[component]
fn SidebarLink(
    item: NavItem,
    collapsed: Signal<bool>,
    active: bool,
    is_rtl: bool,
    /// Neighbours in the same group this entry can trade places with.
    #[props(default)]
    move_up: Option<&'static str>,
    #[props(default)]
    move_down: Option<&'static str>,
    onclick: EventHandler<MouseEvent>,
    #[props(default)]
    on_swap: EventHandler<&'static str>,
) -> Element {
    let can_move_up = move_up.is_some();
    let can_move_down = move_down.is_some();
    // Touch targets stay large; a desktop row can be denser so everything fits.
    let row_padding = if cfg!(target_os = "android") { "py-3" } else { "py-1.5" };
    let is_collapsed = *collapsed.read();
    let alignment_class = if is_collapsed {
        "justify-center"
    } else {
        "justify-start px-3"
    };
    let indicator_base = if is_rtl {
        "absolute right-0 w-0.5 rounded-l-full transition-all duration-300"
    } else {
        "absolute left-0 w-0.5 rounded-r-full transition-all duration-300"
    };

    let active_class = if active {
        "bg-white/10 text-white"
    } else {
        "text-slate-400 hover:text-white/90 hover:bg-white/5"
    };

    let opacity_class = if active {
        "opacity-100"
    } else {
        "opacity-70 group-hover:opacity-100"
    };

    rsx! {
        div { class: "flex items-center group",
            a {
                class: "flex flex-1 items-center {alignment_class} relative {row_padding} rounded-lg transition-all duration-200 cursor-pointer {active_class}",
                title: if is_collapsed { i18n::t(item.label) } else { String::new() },
                onclick: move |evt| onclick.call(evt),

                div {
                    class: "flex items-center justify-center w-6 h-6 shrink-0 transition-transform group-active:scale-95",
                    i { class: "{item.icon} text-base" }
                }

                if !is_collapsed {
                    span {
                        class: "ml-3 text-sm font-medium tracking-tight {opacity_class} transition-opacity",
                        "{i18n::t(item.label)}"
                    }
                }

                div {
                    class: if active {
                        "{indicator_base} h-6 bg-white"
                    } else {
                        "{indicator_base} h-0 bg-white/40 group-hover:h-4"
                    }
                }
            }

            if !is_collapsed && (can_move_up || can_move_down) {
                div { class: "flex flex-col opacity-0 group-hover:opacity-100 transition-opacity pr-1",
                    button {
                        class: if can_move_up {
                            "text-slate-500 hover:text-white transition-colors leading-none px-1"
                        } else {
                            "text-slate-700 cursor-default leading-none px-1"
                        },
                        onclick: move |evt| {
                            evt.stop_propagation();
                            if let Some(other) = move_up { on_swap.call(other); }
                        },
                        i { class: "fa-solid fa-chevron-up text-[9px]" }
                    }
                    button {
                        class: if can_move_down {
                            "text-slate-500 hover:text-white transition-colors leading-none px-1"
                        } else {
                            "text-slate-700 cursor-default leading-none px-1"
                        },
                        onclick: move |evt| {
                            evt.stop_propagation();
                            if let Some(other) = move_down { on_swap.call(other); }
                        },
                        i { class: "fa-solid fa-chevron-down text-[9px]" }
                    }
                }
            }
        }
    }
}
