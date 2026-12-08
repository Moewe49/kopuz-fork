//! Round avatar button with a profile menu (account switcher).
//!
//! Purely presentational: the caller hands in the profiles to show and reacts to
//! the callbacks. Nothing here switches profile, touches the config or loads
//! avatars — the caller resolves each avatar to a data URI (or `None` for the
//! initials circle) and performs the switch (`profile_switch.rs`).
//!
//! Behaviour: the button toggles a menu anchored under it, right-aligned. Escape
//! or a click outside closes it; the arrow keys, Home/End move between entries
//! (wrapping), Enter/Space activate. Focus goes to the active profile on open and
//! back to the button when the menu closes through the keyboard or a pick.
//!
//! The menu is a plain `absolute` dropdown and the outside click is a document
//! listener, not a `fixed` backdrop: the mobile header uses `backdrop-filter`,
//! which makes `fixed` descendants position against the header instead of the
//! viewport.
//!
//! Not rendered on `wasm32` (the web build has one implicit profile).
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

use dioxus::document::eval;
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// One row of the menu.
#[derive(Clone, PartialEq, Debug)]
pub struct ProfileOption {
    /// `Profile::id`; handed back through `on_switch`.
    pub id: String,
    /// Stored profile name. The migrated profile is stored as `Default`
    /// ([`config::profiles::DEFAULT_PROFILE_NAME`]) and shown as `profile_default_name`.
    pub name: String,
    /// Locally cached avatar as a `data:` URI. `None` → initials circle.
    pub avatar_src: Option<String>,
    /// `true` when the profile has a YouTube account. `false` shows the
    /// "local only" hint instead of a subtitle.
    pub has_account: bool,
    /// Subtitle for profiles with an account (e.g. the YouTube handle).
    pub subtitle: Option<String>,
}

impl ProfileOption {
    /// Name as shown in the UI (localised for the migrated default profile).
    pub fn display_name(&self) -> String {
        if self.name == config::profiles::DEFAULT_PROFILE_NAME {
            i18n::t("profile_default_name")
        } else {
            self.name.clone()
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct ProfileSwitcherProps {
    pub profiles: Vec<ProfileOption>,
    /// `ProfileOption::id` of the active profile.
    pub active_id: String,
    /// A profile switch is in flight: show a spinner and disable the entries.
    #[props(default = false)]
    pub switching: bool,
    /// Smaller button for the floating placement in the system-titlebar mode.
    #[props(default = false)]
    pub compact: bool,
    /// A different profile was picked (never fired for the active one).
    pub on_switch: EventHandler<String>,
    pub on_add_account: EventHandler<()>,
    pub on_manage: EventHandler<()>,
}

// --- avatar colour ----------------------------------------------------------

/// Saturation/lightness (percent) of the initials circle. With white text this
/// keeps the contrast above 4.5:1 for every hue (checked in the tests).
const AVATAR_SATURATION: u32 = 55;
const AVATAR_LIGHTNESS: u32 = 28;

/// Hue 0..360 derived from the profile id (FNV-1a), stable across runs.
fn avatar_hue(id: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash % 360
}

fn avatar_background(id: &str) -> String {
    format!(
        "hsl({}, {AVATAR_SATURATION}%, {AVATAR_LIGHTNESS}%)",
        avatar_hue(id)
    )
}

/// One or two uppercase letters: the first letters of the first two words.
fn initials(display_name: &str) -> String {
    let letters: String = display_name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .flat_map(|c| c.to_uppercase())
        .collect();
    if letters.is_empty() {
        "?".to_string()
    } else {
        letters
    }
}

// --- DOM ids / focus / outside click ----------------------------------------

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);

fn button_dom_id(instance: u64) -> String {
    format!("kopuz-profile-btn-{instance}")
}

fn menu_dom_id(instance: u64) -> String {
    format!("kopuz-profile-menu-{instance}")
}

fn item_dom_id(instance: u64, index: usize) -> String {
    format!("kopuz-profile-item-{instance}-{index}")
}

/// Focus after the DOM has applied the pending render. `dom_id` is built from
/// numbers only, so it is safe to splice into the script.
fn focus_by_id(dom_id: &str) {
    let _ = eval(&format!(
        "setTimeout(() => {{ const el = document.getElementById('{dom_id}'); if (el) el.focus(); }}, 0);"
    ));
}

/// Index to focus after an arrow/Home/End key, wrapping around.
fn next_index(current: usize, count: usize, key: &Key) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        Key::ArrowDown => Some((current + 1) % count),
        Key::ArrowUp => Some((current + count - 1) % count),
        Key::Home => Some(0),
        Key::End => Some(count - 1),
        _ => None,
    }
}

/// Installs a capture-phase `pointerdown` listener that reports a press outside
/// the button and the menu, and tears itself down when asked to (or after it
/// fired). Either way it sends one message so the Rust side stops listening.
fn outside_listener_script(instance: u64) -> String {
    let button = button_dom_id(instance);
    let menu = menu_dom_id(instance);
    format!(
        "(() => {{
            const slot = '__kopuzProfileOutside{instance}';
            if (window[slot]) window[slot]('replaced');
            const inside = (target) => {{
                const b = document.getElementById('{button}');
                const m = document.getElementById('{menu}');
                return (b && b.contains(target)) || (m && m.contains(target));
            }};
            const onDown = (e) => {{ if (!inside(e.target)) stop('outside'); }};
            const stop = (reason) => {{
                document.removeEventListener('pointerdown', onDown, true);
                window[slot] = null;
                dioxus.send(reason);
            }};
            window[slot] = stop;
            document.addEventListener('pointerdown', onDown, true);
        }})();"
    )
}

fn remove_outside_listener_script(instance: u64) -> String {
    format!(
        "(() => {{ const stop = window['__kopuzProfileOutside{instance}']; if (stop) stop('closed'); }})();"
    )
}

// --- components -------------------------------------------------------------

#[component]
pub fn ProfileAvatar(
    id: String,
    display_name: String,
    avatar_src: Option<String>,
    size_class: &'static str,
    text_class: &'static str,
) -> Element {
    match avatar_src {
        Some(src) => rsx! {
            img {
                class: "{size_class} rounded-full object-cover shrink-0 bg-white/10",
                src: "{src}",
                alt: "",
                "aria-hidden": "true",
                draggable: "false",
            }
        },
        None => {
            let background = avatar_background(&id);
            let letters = initials(&display_name);
            // Fixed white, not `text-white`: the light themes remap that class to
            // a dark colour, which would lose the contrast guaranteed above.
            rsx! {
                span {
                    class: "{size_class} {text_class} rounded-full shrink-0 flex items-center justify-center font-semibold select-none",
                    style: "background-color: {background}; color: #ffffff;",
                    "aria-hidden": "true",
                    "{letters}"
                }
            }
        }
    }
}

#[component]
pub fn ProfileSwitcher(props: ProfileSwitcherProps) -> Element {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = props;
        return rsx! {};
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let ProfileSwitcherProps {
            profiles,
            active_id,
            switching,
            compact,
            on_switch,
            on_add_account,
            on_manage,
        } = props;

        let mut open = use_signal(|| false);
        let instance = use_hook(|| NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed));
        let button_id = button_dom_id(instance);
        let menu_id = menu_dom_id(instance);

        let is_android = cfg!(target_os = "android");
        // Entries: every profile, then "Add account", then "Manage profiles".
        let item_count = profiles.len() + 2;
        let active_index = profiles.iter().position(|p| p.id == active_id);
        let first_focus = active_index.unwrap_or(0);
        let active = active_index.and_then(|i| profiles.get(i)).cloned();

        let label = i18n::t("profile_switcher_label");
        let title = i18n::t("profile_menu_title");
        let switching_text = i18n::t("profile_switching");
        let add_text = i18n::t("profile_add_account");
        let manage_text = i18n::t("profile_manage");
        let local_only_text = i18n::t("profile_local_only");

        // A press outside the button/menu closes it. The listener only exists
        // while the menu is open.
        use_effect(move || {
            if open() {
                spawn(async move {
                    let mut listener = eval(&outside_listener_script(instance));
                    // One message per listener: "outside" closes the menu;
                    // "closed" / "replaced" just mean it is gone.
                    if let Ok(reason) = listener.recv::<String>().await
                        && reason == "outside"
                    {
                        open.set(false);
                    }
                });
            } else {
                let _ = eval(&remove_outside_listener_script(instance));
            }
        });

        // Keyboard handling, shared by every entry (`index` = its position).
        // All captures are `Copy`, so the closure is too.
        let mut on_item_key = move |index: usize, evt: KeyboardEvent| {
            let key = evt.key();
            match key {
                Key::Escape => {
                    evt.prevent_default();
                    evt.stop_propagation();
                    open.set(false);
                    focus_by_id(&button_dom_id(instance));
                }
                // Tab leaves the menu; let the browser move focus on, just close.
                Key::Tab => open.set(false),
                Key::ArrowDown | Key::ArrowUp | Key::Home | Key::End => {
                    evt.prevent_default();
                    if let Some(next) = next_index(index, item_count, &key) {
                        focus_by_id(&item_dom_id(instance, next));
                    }
                }
                _ => {}
            }
        };

        // Button geometry: Android needs a >= 44 px touch target, so the hit
        // area is 44 px around a 36 px avatar. Desktop: 28 px (24 px compact).
        let (button_class, avatar_size, avatar_text) = if is_android {
            ("w-11 h-11", "w-9 h-9", "text-sm")
        } else if compact {
            ("w-6 h-6", "w-6 h-6", "text-[10px]")
        } else {
            ("w-7 h-7", "w-7 h-7", "text-[11px]")
        };

        // Same surface as the other popovers (dots menu): theme-aware via the
        // remapped `neutral-900` / `white` utilities. Rows are >= 44 px (48 px on
        // Android) tall; the panel is capped to the viewport (fits 360 px).
        let panel_class = "absolute right-0 top-full mt-2 z-[910] w-[260px] max-w-[calc(100vw-16px)] rounded-xl border border-white/10 bg-neutral-900 shadow-2xl py-1.5 animate-in fade-in zoom-in-95 duration-150";
        let panel_style = "max-height: min(70vh, 480px); overflow-y: auto;";
        let row_class = "w-full flex items-center gap-3 px-3 py-1.5 text-left text-sm text-white hover:bg-white/10 focus-visible:bg-white/10 focus-visible:outline-none transition-colors disabled:opacity-50 disabled:hover:bg-transparent disabled:cursor-default";
        let row_height = if is_android {
            "min-h-[48px]"
        } else {
            "min-h-[44px]"
        };

        rsx! {
            div { class: "relative flex items-center shrink-0",
                button {
                    id: "{button_id}",
                    r#type: "button",
                    class: "{button_class} rounded-full flex items-center justify-center shrink-0 transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-indigo-400",
                    title: "{label}",
                    "aria-label": "{label}",
                    "aria-haspopup": "menu",
                    "aria-expanded": if open() { "true" } else { "false" },
                    "aria-controls": "{menu_id}",
                    onclick: move |evt| {
                        evt.stop_propagation();
                        if open() {
                            open.set(false);
                        } else {
                            open.set(true);
                            focus_by_id(&item_dom_id(instance, first_focus));
                        }
                    },
                    onkeydown: move |evt| match evt.key() {
                        Key::ArrowDown if !open() => {
                            evt.prevent_default();
                            open.set(true);
                            focus_by_id(&item_dom_id(instance, first_focus));
                        }
                        Key::Escape if open() => {
                            evt.prevent_default();
                            open.set(false);
                        }
                        _ => {}
                    },
                    if let Some(active) = active {
                        ProfileAvatar {
                            id: active.id.clone(),
                            display_name: active.display_name(),
                            avatar_src: active.avatar_src.clone(),
                            size_class: avatar_size,
                            text_class: avatar_text,
                        }
                    } else {
                        // No active profile resolved (should not happen): neutral circle.
                        span {
                            class: "{avatar_size} {avatar_text} rounded-full bg-white/15 flex items-center justify-center text-white/70",
                            "aria-hidden": "true",
                            i { class: "fa-solid fa-user" }
                        }
                    }
                }

                if open() {
                    div {
                        id: "{menu_id}",
                        class: "{panel_class}",
                        style: "{panel_style}",
                        role: "menu",
                        "aria-label": "{title}",
                        onclick: move |evt| evt.stop_propagation(),

                        div {
                            class: "px-3 pb-1 pt-1 text-[10px] font-bold uppercase tracking-widest text-white/40",
                            "aria-hidden": "true",
                            "{title}"
                        }

                        for (index, profile) in profiles.iter().enumerate() {
                            {
                                let is_active = profile.id == active_id;
                                let id = profile.id.clone();
                                let name = profile.display_name();
                                let subtitle = if profile.has_account {
                                    profile.subtitle.clone()
                                } else {
                                    Some(local_only_text.clone())
                                };
                                let avatar_src = profile.avatar_src.clone();
                                let handler_id = profile.id.clone();
                                rsx! {
                                    button {
                                        key: "{id}",
                                        id: "{item_dom_id(instance, index)}",
                                        r#type: "button",
                                        class: "{row_class} {row_height}",
                                        role: "menuitemradio",
                                        "aria-checked": if is_active { "true" } else { "false" },
                                        disabled: switching,
                                        tabindex: if index == first_focus { "0" } else { "-1" },
                                        onkeydown: move |evt| on_item_key(index, evt),
                                        onclick: move |_| {
                                            open.set(false);
                                            focus_by_id(&button_dom_id(instance));
                                            // Already there: nothing to switch.
                                            if !is_active {
                                                on_switch.call(handler_id.clone());
                                            }
                                        },
                                        ProfileAvatar {
                                            id: id.clone(),
                                            display_name: name.clone(),
                                            avatar_src,
                                            size_class: "w-8 h-8",
                                            text_class: "text-xs",
                                        }
                                        span { class: "flex-1 min-w-0 flex flex-col",
                                            span { class: "truncate font-medium", "{name}" }
                                            if let Some(subtitle) = subtitle {
                                                span { class: "truncate text-[11px] text-white/45", "{subtitle}" }
                                            }
                                        }
                                        if is_active {
                                            i {
                                                class: "fa-solid fa-check text-indigo-400 text-xs shrink-0",
                                                "aria-hidden": "true",
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if switching {
                            div {
                                class: "px-3 py-1.5 flex items-center gap-2 text-[11px] text-white/50",
                                role: "status",
                                i { class: "fa-solid fa-spinner fa-spin text-xs", "aria-hidden": "true" }
                                "{switching_text}"
                            }
                        }

                        div { class: "my-1 h-px bg-white/10", role: "separator" }

                        button {
                            id: "{item_dom_id(instance, profiles.len())}",
                            r#type: "button",
                            class: "{row_class} {row_height}",
                            role: "menuitem",
                            tabindex: "-1",
                            disabled: switching,
                            onkeydown: {
                                let index = profiles.len();
                                move |evt| on_item_key(index, evt)
                            },
                            onclick: move |_| {
                                open.set(false);
                                on_add_account.call(());
                            },
                            i { class: "fa-solid fa-plus w-8 text-center text-white/60", "aria-hidden": "true" }
                            span { class: "flex-1 truncate", "{add_text}" }
                        }
                        button {
                            id: "{item_dom_id(instance, profiles.len() + 1)}",
                            r#type: "button",
                            class: "{row_class} {row_height}",
                            role: "menuitem",
                            tabindex: "-1",
                            disabled: switching,
                            onkeydown: {
                                let index = profiles.len() + 1;
                                move |evt| on_item_key(index, evt)
                            },
                            onclick: move |_| {
                                open.set(false);
                                on_manage.call(());
                            },
                            i { class: "fa-solid fa-gear w-8 text-center text-white/60", "aria-hidden": "true" }
                            span { class: "flex-1 truncate", "{manage_text}" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_is_stable_and_in_range() {
        assert_eq!(avatar_hue("default"), avatar_hue("default"));
        assert_ne!(avatar_hue("default"), avatar_hue("other-profile"));
        for id in ["", "a", "default", "0b8f1c0e-aaaa-bbbb-cccc-123456789012"] {
            assert!(avatar_hue(id) < 360);
        }
    }

    #[test]
    fn initials_use_first_letters_of_two_words() {
        assert_eq!(initials("Anna Maria Schmidt"), "AM");
        assert_eq!(initials("lena"), "L");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("émile zola"), "ÉZ");
    }

    #[test]
    fn default_name_is_localised_others_untouched() {
        let mut option = ProfileOption {
            id: "default".into(),
            name: config::profiles::DEFAULT_PROFILE_NAME.into(),
            avatar_src: None,
            has_account: false,
            subtitle: None,
        };
        assert_eq!(option.display_name(), i18n::t("profile_default_name"));
        option.name = "Lena".into();
        assert_eq!(option.display_name(), "Lena");
    }

    #[test]
    fn arrow_keys_wrap_around() {
        assert_eq!(next_index(0, 4, &Key::ArrowUp), Some(3));
        assert_eq!(next_index(3, 4, &Key::ArrowDown), Some(0));
        assert_eq!(next_index(2, 4, &Key::Home), Some(0));
        assert_eq!(next_index(1, 4, &Key::End), Some(3));
        assert_eq!(next_index(1, 4, &Key::Enter), None);
        assert_eq!(next_index(0, 0, &Key::ArrowDown), None);
    }

    #[test]
    fn dom_ids_are_unique_per_instance_and_script_safe() {
        assert_ne!(button_dom_id(1), button_dom_id(2));
        assert_ne!(item_dom_id(1, 0), item_dom_id(1, 1));
        for id in [button_dom_id(7), menu_dom_id(7), item_dom_id(7, 3)] {
            assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        }
        let script = outside_listener_script(7);
        assert!(script.contains("kopuz-profile-btn-7"));
        assert!(script.contains("kopuz-profile-menu-7"));
    }

    fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let m = l - c / 2.0;
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        (r + m, g + m, b + m)
    }

    fn luminance((r, g, b): (f64, f64, f64)) -> f64 {
        let lin = |c: f64| {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    #[test]
    fn white_initials_meet_aa_contrast_for_every_hue() {
        for hue in 0..360 {
            let bg = hsl_to_rgb(
                f64::from(hue),
                f64::from(AVATAR_SATURATION) / 100.0,
                f64::from(AVATAR_LIGHTNESS) / 100.0,
            );
            let contrast = 1.05 / (luminance(bg) + 0.05);
            assert!(contrast >= 4.5, "hue {hue}: contrast {contrast:.2}");
        }
    }
}
