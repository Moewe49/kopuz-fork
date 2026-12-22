//! Choosing the audio output: a button with a menu for the player bar and fullscreen
//! player, and a dropdown for the settings page.
//!
//! The choice lives in `AppConfig::output_device`; the app root hands it to the player.
//! Android routes audio itself, so there the button opens the system's output switcher.

use config::{AppConfig, OutputDeviceChoice};
use dioxus::prelude::*;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use player::output::{OutputDevice, OutputKind};

/// Asks the system for its outputs, off the UI thread. An error reads as "none found".
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
async fn load_devices() -> Vec<OutputDevice> {
    match tokio::task::spawn_blocking(player::output::list_devices).await {
        Ok(Ok(devices)) => devices,
        Ok(Err(e)) => {
            tracing::warn!("[output] {e}");
            Vec::new()
        }
        Err(e) => {
            tracing::warn!("[output] listing outputs failed: {e}");
            Vec::new()
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn icon(kind: OutputKind) -> &'static str {
    match kind {
        OutputKind::Speaker => "fa-solid fa-volume-low",
        OutputKind::Headphones => "fa-solid fa-headphones",
        OutputKind::Bluetooth => "fa-brands fa-bluetooth-b",
        OutputKind::Display => "fa-solid fa-tv",
        OutputKind::Virtual => "fa-solid fa-diagram-project",
    }
}

/// The saved choice when it is not among the connected devices.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn missing_choice(
    chosen: Option<&OutputDeviceChoice>,
    devices: &[OutputDevice],
) -> Option<OutputDeviceChoice> {
    chosen
        .filter(|c| !devices.iter().any(|d| d.id == c.id))
        .cloned()
}

fn choose(mut config: Signal<AppConfig>, choice: Option<OutputDeviceChoice>) {
    if config.peek().output_device != choice {
        config.write().output_device = choice;
    }
}

/// `large` = touch-sized trigger for the fullscreen player. `down` opens the menu below
/// the button (player bar at the top of the window).
#[component]
pub fn OutputDeviceButton(
    #[props(default = false)] large: bool,
    #[props(default = false)] down: bool,
) -> Element {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (large, down);
        rsx! {}
    }

    #[cfg(target_os = "android")]
    {
        let _ = down;
        let size = if large {
            "w-11 h-11 text-xl"
        } else {
            "w-9 h-9 text-sm"
        };
        rsx! {
            button {
                class: "shrink-0 {size} flex items-center justify-center text-white/50 active:scale-90 transition-transform",
                "aria-label": i18n::t("output_device"),
                onclick: move |evt| {
                    evt.stop_propagation();
                    player::systemint::show_output_switcher();
                },
                i { class: "fa-solid fa-headphones" }
            }
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
        let config = use_context::<Signal<AppConfig>>();
        // `None` while the list is loading; asked again on every opening, because devices
        // come and go.
        let mut devices = use_signal(|| None::<Vec<OutputDevice>>);
        let mut open = use_signal(|| false);
        let chosen = use_memo(move || config.read().output_device.clone());

        // The language is loaded after the first render; without this the label stays English.
        let language = use_memo(move || config.read().language.clone());
        let _ = language.read();
        let title = i18n::t("output_device");
        let tooltip = match chosen.read().as_ref() {
            Some(c) => format!("{title}: {}", c.name),
            None => title.clone(),
        };
        let color = match (chosen.read().is_some(), large) {
            (true, _) => "text-indigo-300 hover:text-indigo-200",
            (false, true) => "text-white/50 hover:text-white",
            (false, false) => "text-slate-500 hover:text-white",
        };
        let (size, icon_size) = if large {
            ("shrink-0 w-11 h-11", "text-xl")
        } else {
            ("w-7 h-7", "text-[10px]")
        };
        let menu_pos = match (down, large) {
            (true, _) => "top-9",
            (false, true) => "bottom-12",
            (false, false) => "bottom-9",
        };

        rsx! {
            div { class: "relative",
                button {
                    class: "{size} flex items-center justify-center {color} transition-colors",
                    title: "{tooltip}",
                    "aria-label": "{tooltip}",
                    "aria-haspopup": "menu",
                    "aria-expanded": "{open}",
                    onclick: move |evt| {
                        evt.stop_propagation();
                        if open() {
                            open.set(false);
                            return;
                        }
                        open.set(true);
                        spawn(async move {
                            let found = load_devices().await;
                            devices.set(Some(found));
                        });
                    },
                    i { class: "fa-solid fa-headphones {icon_size}" }
                }
                if open() {
                    // Any click outside closes the menu.
                    div {
                        class: "fixed inset-0 z-40",
                        onclick: move |evt| {
                            evt.stop_propagation();
                            open.set(false);
                        },
                    }
                    div {
                        class: "absolute {menu_pos} right-0 bg-neutral-900 border border-white/10 rounded-lg shadow-xl p-1.5 z-50 w-72 max-h-80 overflow-y-auto",
                        role: "menu",
                        onclick: move |evt| evt.stop_propagation(),
                        p { class: "text-[10px] uppercase tracking-wider text-white/40 px-2 py-1", "{title}" }
                        OutputRow {
                            icon: "fa-solid fa-desktop",
                            name: i18n::t("output_system_default"),
                            detail: devices
                                .read()
                                .as_ref()
                                .and_then(|l| l.iter().find(|d| d.is_default))
                                .map(|d| d.name.clone()),
                            active: chosen.read().is_none(),
                            onselect: move |_| {
                                choose(config, None);
                                open.set(false);
                            },
                        }
                        if let Some(list) = devices.read().as_ref() {
                            if let Some(missing) = missing_choice(chosen.read().as_ref(), list) {
                                OutputRow {
                                    icon: "fa-solid fa-plug-circle-xmark",
                                    name: missing.name,
                                    detail: Some(i18n::t("output_not_connected")),
                                    active: true,
                                    onselect: move |_| open.set(false),
                                }
                            }
                            for device in list.iter().cloned() {
                                OutputRow {
                                    key: "{device.id}",
                                    icon: icon(device.kind),
                                    name: device.name.clone(),
                                    active: chosen.read().as_ref().is_some_and(|c| c.id == device.id),
                                    onselect: move |_| {
                                        choose(config, Some(OutputDeviceChoice {
                                            id: device.id.clone(),
                                            name: device.name.clone(),
                                        }));
                                        open.set(false);
                                    },
                                }
                            }
                            if list.is_empty() {
                                p { class: "text-xs text-white/50 px-2 py-1.5", "{i18n::t(\"output_none_found\")}" }
                            }
                        } else {
                            div { class: "px-2 py-1.5 text-white/40 text-xs",
                                i { class: "fa-solid fa-circle-notch fa-spin" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
#[component]
fn OutputRow(
    icon: &'static str,
    name: String,
    #[props(default)] detail: Option<String>,
    active: bool,
    onselect: EventHandler<()>,
) -> Element {
    let color = if active {
        "text-indigo-300"
    } else {
        "text-white/80"
    };
    rsx! {
        button {
            class: "w-full text-left px-2 py-1.5 rounded text-xs flex items-center gap-2.5 hover:bg-white/10 transition-colors {color}",
            role: "menuitemradio",
            "aria-checked": "{active}",
            title: "{name}",
            onclick: move |_| onselect.call(()),
            i { class: "{icon} w-4 text-center shrink-0" }
            span { class: "flex-1 min-w-0",
                span { class: "block truncate", "{name}" }
                if let Some(detail) = detail {
                    span { class: "block truncate text-[10px] text-white/40", "{detail}" }
                }
            }
            if active {
                i { class: "fa-solid fa-check shrink-0" }
            }
        }
    }
}

/// Dropdown for the settings page (desktop only).
#[component]
pub fn OutputDeviceSelect() -> Element {
    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    {
        rsx! {}
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
        let config = use_context::<Signal<AppConfig>>();
        let devices = use_resource(load_devices);
        let list = devices.read().clone().unwrap_or_default();
        let chosen = config.read().output_device.clone();
        // While loading, the saved choice is listed plainly instead of as "not connected".
        let loaded = devices.read().is_some();
        let missing = missing_choice(chosen.as_ref(), &list);
        let options = list.clone();

        rsx! {
            select {
                class: "bg-stone-800 text-white rounded-lg px-3 py-2 text-sm border border-white/10 focus:outline-none focus:border-indigo-500 max-w-72",
                onkeydown: move |e| e.stop_propagation(),
                onchange: move |evt| {
                    let id = evt.value();
                    let picked = options.iter().find(|d| d.id == id);
                    if id.is_empty() || picked.is_some() {
                        choose(config, picked.map(|d| OutputDeviceChoice {
                            id: d.id.clone(),
                            name: d.name.clone(),
                        }));
                    }
                },
                option { value: "", selected: chosen.is_none(), "{i18n::t(\"output_system_default\")}" }
                if let Some(missing) = missing {
                    option { value: "{missing.id}", selected: true,
                        if loaded {
                            "{missing.name} – {i18n::t(\"output_not_connected\")}"
                        } else {
                            "{missing.name}"
                        }
                    }
                }
                for device in list {
                    option {
                        key: "{device.id}",
                        value: "{device.id}",
                        selected: chosen.as_ref().is_some_and(|c| c.id == device.id),
                        "{device.name}"
                    }
                }
            }
        }
    }
}
