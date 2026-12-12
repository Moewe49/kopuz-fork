//! Settings -> "Profiles" (plan P12): list, rename, switch, delete, add a
//! local profile, add an account.
//!
//! The binary provides [`ProfileManagement`] as context (it owns the switch and
//! add-account flows, which live in the `kopuz` crate); without it (web build)
//! the section does not render. Rename and delete work on the store directly,
//! but only while no switch is running: a switch writes back its own copy of
//! the store and would undo the change.

use components::profile_options::profile_options;
use components::profile_switcher::{ProfileAvatar, ProfileOption};
use config::{ProfileError, ProfileStore};
use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// DOM id of the section (anchor for "Manage profiles").
pub const SECTION_ID: &str = "settings-profiles";

static SCROLL_REQUESTED: AtomicBool = AtomicBool::new(false);

/// "Manage profiles" in the switcher menu: scroll to this section once the
/// settings page has mounted.
pub fn request_scroll_to_profiles() {
    SCROLL_REQUESTED.store(true, Ordering::SeqCst);
}

/// What the section needs from the app. Provided as context by `kopuz`.
#[derive(Clone, Copy)]
pub struct ProfileManagement {
    pub store: Signal<ProfileStore>,
    /// A profile switch is running; rename/delete/add are refused meanwhile.
    pub switching: Signal<bool>,
    pub switch: Callback<String>,
    /// Opens the "Add account" sign-in dialog.
    pub add_account: Callback<()>,
    /// Creates a profile without account (does not switch to it); the error is
    /// already user-presentable.
    pub create_local: Callback<String, Result<(), String>>,
}

/// User-facing text for a store error.
fn error_text(e: &ProfileError) -> String {
    match e {
        ProfileError::EmptyName => i18n::t("profile_name_empty"),
        ProfileError::ActiveProfile | ProfileError::LastProfile => i18n::t("profile_delete_active"),
        other => i18n::t_with("profile_action_failed", &[("error", other.to_string())]),
    }
}

/// Delete the persistent in-app sign-in WebView profile of a removed profile
/// (it holds that profile's Google session). Best effort and off the UI thread:
/// the delete retries for a few seconds while WebView2 lets go of its files.
#[cfg(not(target_arch = "wasm32"))]
fn remove_login_dir_in_background(profile_id: String) {
    let Some(dirs) = directories::ProjectDirs::from("com", "temidaradev", "kopuz") else {
        return;
    };
    let base = dirs.cache_dir().to_path_buf();
    std::thread::spawn(move || {
        if !reader::profile_add::remove_profile_login_dir(&base, &profile_id) {
            tracing::warn!("sign-in data of a removed profile could not be deleted");
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn remove_login_dir_in_background(_profile_id: String) {}

/// Stored name as shown (the migrated `Default` is localised).
fn display_name(name: &str) -> String {
    if name == config::profiles::DEFAULT_PROFILE_NAME {
        i18n::t("profile_default_name")
    } else {
        name.to_string()
    }
}

const BUTTON: &str =
    "text-xs bg-white/10 hover:bg-white/20 px-2 py-1 rounded text-white transition-colors";
const INPUT: &str = "bg-white/5 border border-white/10 rounded px-3 py-1 text-sm text-white focus:outline-none focus:border-white/20 min-w-0 flex-1";

#[component]
pub fn ProfileSettings() -> Element {
    let Some(mgmt) = try_use_context::<ProfileManagement>() else {
        return rsx! {};
    };
    let store = mgmt.store;
    let switching = mgmt.switching;

    // (profile id, name draft) of the row being renamed.
    let mut renaming = use_signal(|| None::<(String, String)>);
    // (profile id, stored name) awaiting delete confirmation.
    let mut pending_delete = use_signal(|| None::<(String, String)>);
    // Draft name of the "new local profile" form while it is open.
    let mut new_local = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);

    // Avatars are small files: read them off the render path. The cheap rows
    // (initials) show until that is done or if it lags a rename.
    let avatar_rows = use_resource(move || {
        let snapshot = store.read().clone();
        async move {
            tokio::task::spawn_blocking(move || profile_options(&snapshot))
                .await
                .ok()
        }
    });

    let current = store.read();
    let heading = i18n::t("profile_settings_title");
    if !current.is_initialised() {
        return rsx! {
            section { id: SECTION_ID,
                h2 { class: "text-lg font-semibold text-white/80 mb-4 border-b border-white/5 pb-2",
                    "{heading}"
                }
                p { class: "text-xs text-white/50 italic", "{i18n::t(\"profile_settings_unavailable\")}" }
            }
        };
    }
    let active_id = current.active_id().to_string();
    let rows: Vec<ProfileOption> = match &*avatar_rows.read() {
        Some(Some(rows))
            if rows.len() == current.list().len()
                && rows
                    .iter()
                    .zip(current.list())
                    .all(|(row, p)| row.id == p.id && row.name == p.name) =>
        {
            rows.clone()
        }
        _ => components::profile_options::profile_options_without_avatars(&current),
    };
    drop(current);
    let busy = *switching.read();

    // Runs `f` on the store unless a switch is running.
    let mut mutate = move |f: &dyn Fn(&mut ProfileStore) -> Result<(), ProfileError>| -> bool {
        if *switching.peek() {
            error.set(Some(i18n::t("profile_busy")));
            return false;
        }
        let mut store = store;
        match store.with_mut(|s| f(s)) {
            Ok(()) => {
                error.set(None);
                true
            }
            Err(e) => {
                error.set(Some(error_text(&e)));
                false
            }
        }
    };

    let mut commit_rename = {
        let mut mutate = mutate;
        move || {
            let Some((id, draft)) = renaming.peek().clone() else {
                return;
            };
            let unchanged = store
                .peek()
                .get(&id)
                .is_none_or(|p| display_name(&p.name) == draft.trim());
            if unchanged
                || mutate(&|s: &mut ProfileStore| {
                    reader::profile_manage::rename_profile(s, &id, &draft)
                })
            {
                renaming.set(None);
            }
        }
    };

    let mut commit_new_local = move || {
        let Some(name) = new_local.peek().clone() else {
            return;
        };
        if *switching.peek() {
            error.set(Some(i18n::t("profile_busy")));
            return;
        }
        if name.trim().is_empty() {
            error.set(Some(i18n::t("profile_name_empty")));
            return;
        }
        match mgmt.create_local.call(name) {
            Ok(()) => {
                error.set(None);
                new_local.set(None);
            }
            Err(e) => error.set(Some(e)),
        }
    };

    rsx! {
        section {
            id: SECTION_ID,
            onmounted: move |e| async move {
                if SCROLL_REQUESTED.swap(false, Ordering::SeqCst) {
                    let _ = e.scroll_to(ScrollBehavior::Smooth).await;
                }
            },
            h2 { class: "text-lg font-semibold text-white/80 mb-4 border-b border-white/5 pb-2",
                "{heading}"
            }

            div { class: "flex flex-col gap-2 w-full",
                for row in rows.iter().cloned() {
                    {
                        let is_active = row.id == active_id;
                        let name = row.display_name();
                        let subtitle = if row.has_account {
                            row.subtitle.clone().unwrap_or_else(|| "YouTube Music".to_string())
                        } else {
                            i18n::t("profile_local_only")
                        };
                        let editing = renaming
                            .read()
                            .as_ref()
                            .filter(|(id, _)| *id == row.id)
                            .map(|(_, draft)| draft.clone());
                        let (id_rename, id_switch, id_delete) =
                            (row.id.clone(), row.id.clone(), row.id.clone());
                        let (name_rename, stored_name) = (name.clone(), row.name.clone());
                        rsx! {
                            div {
                                key: "{row.id}",
                                class: "flex items-center justify-between gap-4 bg-white/5 p-2 rounded w-full",
                                div { class: "flex items-center gap-3 min-w-0 flex-1",
                                    ProfileAvatar {
                                        id: row.id.clone(),
                                        display_name: name.clone(),
                                        avatar_src: row.avatar_src.clone(),
                                        size_class: "w-9 h-9",
                                        text_class: "text-xs",
                                    }
                                    div { class: "min-w-0 flex-1",
                                        if let Some(draft) = editing {
                                            div { class: "flex items-center gap-2",
                                                input {
                                                    class: INPUT,
                                                    r#type: "text",
                                                    "aria-label": "{i18n::t(\"profile_name_label\")}",
                                                    maxlength: "{config::profiles::MAX_PROFILE_NAME_CHARS}",
                                                    autofocus: true,
                                                    value: "{draft}",
                                                    oninput: move |e| {
                                                        let value = e.value();
                                                        renaming.with_mut(|r| {
                                                            if let Some((_, d)) = r.as_mut() {
                                                                *d = value;
                                                            }
                                                        });
                                                    },
                                                    onkeydown: move |e| {
                                                        e.stop_propagation();
                                                        match e.key() {
                                                            Key::Enter => commit_rename(),
                                                            Key::Escape => {
                                                                renaming.set(None);
                                                                error.set(None);
                                                            }
                                                            _ => {}
                                                        }
                                                    },
                                                }
                                                button {
                                                    class: BUTTON,
                                                    onclick: move |_| commit_rename(),
                                                    "{i18n::t(\"save\")}"
                                                }
                                                button {
                                                    class: BUTTON,
                                                    onclick: move |_| {
                                                        renaming.set(None);
                                                        error.set(None);
                                                    },
                                                    "{i18n::t(\"cancel\")}"
                                                }
                                            }
                                        } else {
                                            div { class: "flex items-center gap-2",
                                                p { class: "text-sm font-medium text-white truncate", "{name}" }
                                                if is_active {
                                                    span { class: "text-[10px] uppercase tracking-wider px-2 py-0.5 rounded bg-indigo-500/30 text-indigo-200",
                                                        "{i18n::t(\"profile_active_badge\")}"
                                                    }
                                                }
                                            }
                                            p { class: "text-xs text-white/60 truncate", "{subtitle}" }
                                        }
                                    }
                                }
                                if renaming.read().as_ref().is_none_or(|(id, _)| *id != row.id) {
                                    div { class: "flex items-center gap-2 shrink-0",
                                        if !is_active {
                                            button {
                                                class: BUTTON,
                                                disabled: busy,
                                                onclick: move |_| mgmt.switch.call(id_switch.clone()),
                                                "{i18n::t(\"profile_switch_to\")}"
                                            }
                                        }
                                        button {
                                            class: BUTTON,
                                            disabled: busy,
                                            onclick: move |_| {
                                                error.set(None);
                                                renaming.set(Some((id_rename.clone(), name_rename.clone())));
                                            },
                                            "{i18n::t(\"profile_rename\")}"
                                        }
                                        button {
                                            class: "text-red-400 hover:text-red-300 text-sm px-2 py-1 transition-colors",
                                            disabled: busy,
                                            onclick: move |_| {
                                                if is_active {
                                                    // Never the active profile: say so, switch first.
                                                    error.set(Some(i18n::t("profile_delete_active")));
                                                } else {
                                                    error.set(None);
                                                    pending_delete.set(Some((id_delete.clone(), stored_name.clone())));
                                                }
                                            },
                                            "{i18n::t(\"profile_delete\")}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(message) = error() {
                    p { class: "text-xs text-red-400", role: "alert", "{message}" }
                }

                if let Some(draft) = new_local() {
                    div { class: "flex items-center gap-2",
                        input {
                            class: INPUT,
                            r#type: "text",
                            "aria-label": "{i18n::t(\"profile_name_label\")}",
                            placeholder: "{i18n::t(\"profile_name_label\")}",
                            maxlength: "{config::profiles::MAX_PROFILE_NAME_CHARS}",
                            autofocus: true,
                            value: "{draft}",
                            oninput: move |e| new_local.set(Some(e.value())),
                            onkeydown: move |e| {
                                e.stop_propagation();
                                match e.key() {
                                    Key::Enter => commit_new_local(),
                                    Key::Escape => {
                                        new_local.set(None);
                                        error.set(None);
                                    }
                                    _ => {}
                                }
                            },
                        }
                        button { class: BUTTON, onclick: move |_| commit_new_local(), "{i18n::t(\"create\")}" }
                        button {
                            class: BUTTON,
                            onclick: move |_| {
                                new_local.set(None);
                                error.set(None);
                            },
                            "{i18n::t(\"cancel\")}"
                        }
                    }
                } else {
                    div { class: "flex items-center gap-2 flex-wrap",
                        button {
                            class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors",
                            disabled: busy,
                            onclick: move |_| mgmt.add_account.call(()),
                            "{i18n::t(\"profile_add_account\")}"
                        }
                        button {
                            class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors",
                            disabled: busy,
                            onclick: move |_| {
                                error.set(None);
                                new_local.set(Some(String::new()));
                            },
                            "{i18n::t(\"profile_new_local\")}"
                        }
                    }
                }
            }

            if let Some((del_id, del_name)) = pending_delete() {
                crate::local::album::ConfirmDialog {
                    title: i18n::t("profile_delete"),
                    message: i18n::t_with("profile_delete_confirm", &[("name", display_name(&del_name))]),
                    on_cancel: move |_| pending_delete.set(None),
                    on_confirm: move |_| {
                        pending_delete.set(None);
                        let removed = mutate(&|s: &mut ProfileStore| {
                            reader::profile_manage::remove_profile(s, &del_id, |server_id| {
                                // The isolated browser profile of the YouTube server.
                                let _ = ::server::ytmusic::isolated_profile::delete_profile(server_id);
                            })
                            .map(|_| ())
                        });
                        if removed {
                            remove_login_dir_in_background(del_id.clone());
                        }
                    },
                }
            }
        }
    }
}
