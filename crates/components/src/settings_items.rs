use config::spoken::{MAX_SPEED, MIN_SPEED, SPEED_STEP, clamp_speed, format_speed};
use config::{
    AppConfig, BackBehavior, ChannelMode, EqPreset, EqualizerSettings as EqualizerConfig,
    MusicServer, ReplayGainMode, SavedServer,
};
use dioxus::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
use rfd::AsyncFileDialog;
use scrobble::lastfm;

#[component]
pub fn SettingItem(title: String, control: Element) -> Element {
    rsx! {
        div { class: "flex items-center justify-between py-2",
            p { class: "text-white font-medium", "{title}" }
            {control}
        }
    }
}

#[component]
pub fn LanguageSelector(current_language: String, on_change: EventHandler<String>) -> Element {
    rsx! {
        select {
            onkeydown: move |e| e.stop_propagation(),
            class: "bg-white/5 border border-white/10 rounded px-3 py-1 text-sm text-white focus:outline-none focus:border-white/20",
            onchange: move |evt| on_change.call(evt.value()),
            for (code, name) in i18n::available_languages() {
                option {
                    value: *code,
                    selected: *code == current_language.as_str(),
                    "{name}"
                }
            }
        }
    }
}

#[component]
pub fn ThemeSelector(current_theme: String, on_change: EventHandler<String>) -> Element {
    let config = use_context::<Signal<AppConfig>>();
    let mut custom: Vec<(String, String)> = config
        .read()
        .custom_themes
        .iter()
        .map(|(id, ct)| (id.clone(), ct.name.clone()))
        .collect();
    custom.sort_by(|a, b| a.1.cmp(&b.1));

    rsx! {
        select {
            onkeydown: move |e| e.stop_propagation(),
            class: "bg-white/5 border border-white/10 rounded px-3 py-1 text-sm text-white focus:outline-none focus:border-white/20",
            value: "{current_theme}",
            onchange: move |evt| on_change.call(evt.value()),
            optgroup { label: "{i18n::t(\"theme_group_dynamic\")}",
                option { value: "album-art", "{i18n::t(\"album_art_gradient\")}" }
            }
            optgroup { label: "{i18n::t(\"theme_group_dark\")}",
                option { value: "default", "{i18n::t(\"default_theme\")}" }
                option { value: "gruvbox", "{i18n::t(\"gruvbox_material\")}" }
                option { value: "gruvbox-classic", "{i18n::t(\"gruvbox_classic\")}" }
                option { value: "gruvbox-dark-soft", "{i18n::t(\"gruvbox_dark_soft\")}" }
                option { value: "dracula", "{i18n::t(\"dracula\")}" }
                option { value: "nord", "{i18n::t(\"nord\")}" }
                option { value: "catppuccin", "{i18n::t(\"catppuccin_mocha\")}" }
                option { value: "ef-night", "{i18n::t(\"ef_night\")}" }
                option { value: "ayu-dark", "{i18n::t(\"ayu_dark\")}" }
                option { value: "ayu-mirage", "{i18n::t(\"ayu_mirage\")}" }
                option { value: "vague", "{i18n::t(\"vague\")}" }
                option { value: "onedarkpro", "{i18n::t(\"one_dark_pro\")}" }
                option { value: "osmium", "{i18n::t(\"osmium\")}" }
                option { value: "kanagawa-dragon", "{i18n::t(\"kanagawa_dragon\")}" }
                option { value: "everforest", "{i18n::t(\"everforest\")}" }
                option { value: "rosepine", "{i18n::t(\"rosepine\")}" }
                option { value: "kettek16", "kettek16" }
            }
            optgroup { label: "{i18n::t(\"theme_group_light\")}",
                option { value: "default-light", "{i18n::t(\"default_light\")}" }
                option { value: "catppuccin-latte", "{i18n::t(\"catppuccin_latte\")}" }
                option { value: "rosepine-dawn", "{i18n::t(\"rosepine_dawn\")}" }
                option { value: "everforest-light", "{i18n::t(\"everforest_light\")}" }
                option { value: "ayu-light", "{i18n::t(\"ayu_light\")}" }
                option { value: "one-light", "{i18n::t(\"one_light\")}" }
                option { value: "gruvbox-light", "{i18n::t(\"gruvbox_light_soft\")}" }
            }
            if !custom.is_empty() {
                optgroup { label: "{i18n::t(\"theme_group_custom\")}",
                    for (id, name) in &custom {
                        option { value: "{id}", "{name}" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn MultiDirectoryPicker(
    current_paths: Vec<std::path::PathBuf>,
    on_add: EventHandler<std::path::PathBuf>,
    on_remove: EventHandler<usize>,
    /// Text for the empty state; `None` = the music-folder wording.
    empty_text: Option<String>,
) -> Element {
    let add_text = i18n::t("add_folder");
    let remove_text = i18n::t("remove");
    let no_folders_text = empty_text.unwrap_or_else(|| i18n::t("no_music_folders"));

    rsx! {
        div { class: "flex flex-col gap-2 w-full",
            if current_paths.is_empty() {
                p { class: "text-xs text-slate-500 italic", "{no_folders_text}" }
            }
            for (i, path) in current_paths.iter().enumerate() {
                {
                    let display = path.display().to_string();
                    let row_key = format!("{i}-{display}");
                    rsx! {
                        div { key: "{row_key}",
                            class: "flex items-center justify-between gap-3 bg-white/5 p-2 rounded w-full",
                            span {
                                class: "text-xs text-slate-400 font-mono truncate flex-1",
                                "{display}"
                            }
                            button {
                                onclick: move |_| {
                                    on_remove.call(i);
                                },
                                class: "text-red-400 hover:text-red-300 text-xs px-2 py-0.5 rounded transition-colors shrink-0",
                                "{remove_text}"
                            }
                        }
                    }
                }
            }
            AddFolderButton { on_add, add_text }
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[component]
fn AddFolderButton(on_add: EventHandler<std::path::PathBuf>, add_text: String) -> Element {
    rsx! {
        button {
            onclick: move |_| {
                spawn(async move {
                    if let Some(handle) = AsyncFileDialog::new().pick_folder().await {
                        on_add.call(handle.path().to_path_buf());
                    }
                });
            },
            class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors self-start",
            "{add_text}"
        }
    }
}

// Android has no native folder dialog (rfd doesn't work), so request storage permission
// and auto-detect the system Music directory via JNI, falling back to common paths.
#[cfg(any(target_os = "android", target_os = "ios"))]
#[component]
fn AddFolderButton(on_add: EventHandler<std::path::PathBuf>, add_text: String) -> Element {
    rsx! {
        button {
            onclick: move |_| {
                player::systemint::request_permissions();
                let mut paths = Vec::new();
                if let Some(android_music) = player::systemint::get_android_music_dir() {
                    paths.push(std::path::PathBuf::from(android_music));
                }
                paths.push(std::path::PathBuf::from("/storage/emulated/0/Music"));
                paths.push(std::path::PathBuf::from("/sdcard/Music"));
                if let Ok(home) = std::env::var("HOME") {
                    paths.push(std::path::PathBuf::from(home).join("Music"));
                }
                for path in paths {
                    if path.exists() {
                        on_add.call(path);
                        break;
                    }
                }
            },
            class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors self-start",
            "{add_text}"
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[component]
fn AddFolderButton(on_add: EventHandler<std::path::PathBuf>, add_text: String) -> Element {
    let _ = on_add;
    let _ = add_text;
    rsx! {}
}

/// Reveal a folder in the OS file manager. Desktop-only.
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
fn reveal_folder(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

/// Settings row for the browsable downloads folder: shows the resolved path,
/// plus Open / Choose / Reset controls on desktop. Downloads are saved here as
/// readable `Artist - Title.ext` files.
#[component]
pub fn DownloadFolderSetting(config: Signal<AppConfig>) -> Element {
    let display = config.read().resolved_download_dir().display().to_string();
    let is_custom = config.read().download_directory.is_some();
    rsx! {
        div { class: "flex flex-col gap-2 w-full",
            div { class: "flex items-center justify-between gap-3 bg-white/5 p-2 rounded w-full",
                span {
                    class: "text-xs text-slate-400 font-mono truncate flex-1",
                    title: "{display}",
                    "{display}"
                }
                OpenFolderButton { config }
            }
            div { class: "flex items-center gap-2",
                ChooseDownloadFolderButton { config }
                if is_custom {
                    button {
                        class: "text-xs text-white/50 hover:text-white px-2 py-1 rounded bg-white/5 hover:bg-white/10 transition-colors",
                        onclick: move |_| { config.write().download_directory = None; },
                        "{i18n::t(\"reset_to_default\")}"
                    }
                }
            }
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[component]
fn OpenFolderButton(config: Signal<AppConfig>) -> Element {
    rsx! {
        button {
            class: "text-white/50 hover:text-white px-2 py-1 rounded bg-white/5 hover:bg-white/10 transition-colors shrink-0",
            title: "{i18n::t(\"download_folder\")}",
            onclick: move |_| reveal_folder(&config.read().resolved_download_dir()),
            i { class: "fa-solid fa-folder-open" }
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
#[component]
fn OpenFolderButton(config: Signal<AppConfig>) -> Element {
    let _ = config;
    rsx! {}
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[component]
fn ChooseDownloadFolderButton(config: Signal<AppConfig>) -> Element {
    rsx! {
        button {
            class: "text-xs text-white px-3 py-1 rounded bg-white/10 hover:bg-white/20 transition-colors",
            onclick: move |_| {
                let mut config = config;
                spawn(async move {
                    if let Some(handle) = AsyncFileDialog::new().pick_folder().await {
                        config.write().download_directory = Some(handle.path().to_path_buf());
                    }
                });
            },
            i { class: "fa-solid fa-folder mr-1" }
            "{i18n::t(\"choose_folder\")}"
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
#[component]
fn ChooseDownloadFolderButton(config: Signal<AppConfig>) -> Element {
    let _ = config;
    rsx! {}
}

#[component]
pub fn ServerSettings(
    active: Option<MusicServer>,
    servers: Vec<SavedServer>,
    on_add: EventHandler<()>,
    on_delete: EventHandler<String>,
    on_switch: EventHandler<String>,
    on_login: EventHandler<()>,
) -> Element {
    let login_text = i18n::t("login");
    let delete_text = i18n::t("delete");
    let switch_text = i18n::t("switch_to_server");
    let active_text = i18n::t("active_server");
    let active_id = active.as_ref().and_then(|s| s.id.clone());

    rsx! {
        div { class: "flex flex-col gap-2 w-full",
            if servers.is_empty() {
                p { class: "text-xs text-white/50 italic", "{i18n::t(\"no_saved_servers\")}" }
            }
            for srv in servers.iter().cloned() {
                {
                    let id = srv.id.clone();
                    let is_active = active_id.as_deref() == Some(srv.id.as_str());
                    let connected = is_active
                        && active
                            .as_ref()
                            .and_then(|s| s.access_token.clone())
                            .is_some();
                    let id_switch = id.clone();
                    let id_delete = id;
                    rsx! {
                        div { key: "{srv.id}",
                            class: "flex items-center justify-between gap-4 bg-white/5 p-2 rounded w-full",
                            div { class: "min-w-0 flex-1",
                                div { class: "flex items-center gap-2",
                                    p { class: "text-sm font-medium text-white truncate", "{srv.name}" }
                                    if is_active {
                                        span { class: "text-[10px] uppercase tracking-wider px-2 py-0.5 rounded bg-indigo-500/30 text-indigo-200",
                                            "{active_text}"
                                        }
                                    }
                                }
                                p { class: "text-xs text-white/60", "{i18n::t_with(\"service\", &[(\"name\", srv.service.display_name().to_string())])}" }
                                p { class: "text-xs text-white/60 truncate", "{srv.url}" }
                                if is_active {
                                    if connected {
                                        p { class: "text-xs text-green-400 mt-1", "{i18n::t(\"connected\")}" }
                                    } else {
                                        div { class: "flex items-center gap-2 mt-1",
                                            p { class: "text-xs text-red-400", "{i18n::t(\"disconnected\")}" }
                                            button {
                                                onclick: move |_| on_login.call(()),
                                                class: "text-xs bg-white/10 hover:bg-white/20 px-2 py-0.5 rounded text-white transition-colors",
                                                "{login_text}"
                                            }
                                        }
                                    }
                                }
                            }
                            div { class: "flex items-center gap-2 shrink-0",
                                if !is_active {
                                    button {
                                        onclick: move |_| on_switch.call(id_switch.clone()),
                                        class: "text-xs bg-white/10 hover:bg-white/20 px-2 py-1 rounded text-white transition-colors",
                                        "{switch_text}"
                                    }
                                }
                                button {
                                    onclick: move |_| on_delete.call(id_delete.clone()),
                                    class: "text-red-400 hover:text-red-300 text-sm px-2 py-1 transition-colors",
                                    "{delete_text}"
                                }
                            }
                        }
                    }
                }
            }
            button {
                onclick: move |_| on_add.call(()),
                class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors self-start",
                "{i18n::t(\"add_server\")}"
            }
        }
    }
}

#[component]
pub fn DiscordPresenceSettings(enabled: bool, on_change: EventHandler<bool>) -> Element {
    let slider_style = if enabled {
        "inset-inline-start: 4px; width: calc(50% - 4px);"
    } else {
        "inset-inline-start: calc(50% + 2px); width: calc(50% - 4px);"
    };

    let enable_class = if enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    let disable_class = if !enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    rsx! {
        div {
            class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5 w-48",
            div {
                class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                style: "{slider_style}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {enable_class}",
                onclick: move |_| on_change.call(true),
                "{i18n::t(\"enabled\")}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {disable_class}",
                onclick: move |_| on_change.call(false),
                "{i18n::t(\"disabled\")}"
            }
        }
    }
}

#[component]
pub fn DiscordPresencePausedSettings(enabled: bool, on_change: EventHandler<bool>) -> Element {
    let slider_style = if enabled {
        "inset-inline-start: 4px; width: calc(50% - 4px);"
    } else {
        "inset-inline-start: calc(50% + 2px); width: calc(50% - 4px);"
    };

    let enable_class = if enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    let disable_class = if !enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    rsx! {
        div {
            class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5 w-48",
            div {
                class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                style: "{slider_style}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {enable_class}",
                onclick: move |_| on_change.call(true),
                "{i18n::t(\"enabled\")}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {disable_class}",
                onclick: move |_| on_change.call(false),
                "{i18n::t(\"disabled\")}"
            }
        }
    }
}

#[component]
pub fn ToggleSetting(enabled: bool, on_change: EventHandler<bool>) -> Element {
    let slider_style = if enabled {
        "inset-inline-start: 4px; width: calc(50% - 4px);"
    } else {
        "inset-inline-start: calc(50% + 2px); width: calc(50% - 4px);"
    };

    let enable_class = if enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    let disable_class = if !enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    rsx! {
        div {
            class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5 w-48",
            div {
                class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                style: "{slider_style}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {enable_class}",
                onclick: move |_| on_change.call(true),
                "{i18n::t(\"enabled\")}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {disable_class}",
                onclick: move |_| on_change.call(false),
                "{i18n::t(\"disabled\")}"
            }
        }
    }
}

#[component]
pub fn MusicBrainzSettings(current: String, on_save: EventHandler<String>) -> Element {
    let mut input = use_signal(move || current);

    rsx! {
        div {
            class: "flex items-center gap-2 w-full max-w-xl",
            div {
                class: "flex-1 bg-white/5 p-1 rounded-xl border border-white/5",
                input {
                    class: "bg-transparent w-full px-3 py-2 text-sm text-white placeholder:text-white/50 outline-none",
                    placeholder: "{i18n::t(\"listenbrainz_token_placeholder\")}",
                    value: "{input()}",
                    onkeydown: move |e| e.stop_propagation(),
                    oninput: move |evt| {
                        input.set(evt.value());
                        on_save.call(evt.value());
                    },
                    r#type: "password",
                }
            }
        }
    }
}

#[component]
pub fn LastFmSettings(
    api_key: String,
    api_secret: String,
    session_key: String,
    on_api_key_save: EventHandler<String>,
    on_api_secret_save: EventHandler<String>,
    on_session_key_save: EventHandler<String>,
) -> Element {
    let mut api_key_input = use_signal(move || api_key);
    let mut api_secret_input = use_signal(move || api_secret);

    rsx! {
        div {
            class: "flex flex-col gap-3 w-full max-w-xl",
            div {
                class: "bg-white/5 p-1 rounded-xl border border-white/5",
                input {
                    class: "bg-transparent w-full px-3 py-2 text-sm text-white placeholder:text-white/50 outline-none",
                    placeholder: "{i18n::t(\"lastfm_api_key_placeholder\")}",
                    value: "{api_key_input()}",
                    onkeydown: move |e| e.stop_propagation(),
                    oninput: move |evt| {
                        let value = evt.value();
                        api_key_input.set(value.clone());
                        on_api_key_save.call(value);
                        on_session_key_save.call(String::new());
                    },
                    r#type: "password",
                }
            }

            div {
                class: "bg-white/5 p-1 rounded-xl border border-white/5",

                input {
                    class: "bg-transparent w-full px-3 py-2 text-sm text-white placeholder:text-white/50 outline-none",
                    placeholder: "{i18n::t(\"lastfm_api_secret_placeholder\")}",
                    value: "{api_secret_input()}",
                    onkeydown: move |e| e.stop_propagation(),
                    oninput: move |evt| {
                        api_secret_input.set(evt.value());
                        on_api_secret_save.call(evt.value());
                    },
                    r#type: "password",
                }
            }
            button {
                class: "bg-white/10 hover:bg-white/20 px-5 py-2 rounded text-sm text-white transition-colors self-start mx-auto w-fit",
                onclick: move |_| {
                    let api_key = api_key_input();
                    let api_secret = api_secret_input();

                    spawn(async move {
                        match lastfm::get_auth_token(&api_key).await {
                            Ok(token) => {
                                let url = lastfm::auth_url(&api_key, &token);

                                if let Err(e) = webbrowser::open(&url) {
                                    tracing::warn!("Failed to open browser: {}", e);
                                    return;
                                }
                                let mut connected = false;
                                for _ in 0..30 {
                                    match lastfm::get_session_key(&api_key, &api_secret, &token).await {
                                        Ok(session_key) => {
                                            on_session_key_save.call(session_key);
                                            tracing::info!("Last.fm connected successfully");
                                            connected = true;
                                            break;
                                        }
                                        Err(_) => {
                                            utils::sleep(std::time::Duration::from_secs(2)).await;
                                        }
                                    }
                                }
                            if !connected {
                                tracing::warn!("Timed out waiting for Last.fm authorization");
                            }

                            }
                            Err(e) => {
                                tracing::warn!("Failed to get auth token: {}", e);
                            }
                        }
                    });
                },

                if session_key.is_empty() || api_key_input.is_empty() || api_secret_input.is_empty() {
                    "{i18n::t(\"connect_to_lastfm\")}"
                } else {
                    "{i18n::t(\"lastfm_connected\")}"
                }
            }
        }
    }
}

const EQ_MIN_DB: f64 = -12.0;
const EQ_MAX_DB: f64 = 12.0;
const EQ_GRAPH_WIDTH: f64 = 760.0;
const EQ_GRAPH_HEIGHT: f64 = 280.0;
const EQ_GRAPH_PAD_X: f64 = 36.0;
const EQ_GRAPH_PAD_TOP: f64 = 22.0;
const EQ_GRAPH_PAD_BOTTOM: f64 = 42.0;

fn eq_plot_width() -> f64 {
    EQ_GRAPH_WIDTH - EQ_GRAPH_PAD_X * 2.0
}

fn eq_plot_height() -> f64 {
    EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_TOP - EQ_GRAPH_PAD_BOTTOM
}

fn eq_band_x(index: usize, total: usize) -> f64 {
    let span = eq_plot_width();
    if total <= 1 {
        return EQ_GRAPH_PAD_X + span / 2.0;
    }
    EQ_GRAPH_PAD_X + (span * index as f64 / (total.saturating_sub(1)) as f64)
}

fn eq_gain_to_y(gain: f32) -> f64 {
    let ratio = (EQ_MAX_DB - gain as f64) / (EQ_MAX_DB - EQ_MIN_DB);
    EQ_GRAPH_PAD_TOP + ratio.clamp(0.0, 1.0) * eq_plot_height()
}

fn eq_y_to_gain(y: f64) -> f32 {
    let clamped = y.clamp(EQ_GRAPH_PAD_TOP, EQ_GRAPH_PAD_TOP + eq_plot_height());
    let ratio = 1.0 - ((clamped - EQ_GRAPH_PAD_TOP) / eq_plot_height().max(1.0));
    let gain = EQ_MIN_DB + ratio * (EQ_MAX_DB - EQ_MIN_DB);
    ((gain * 2.0).round() / 2.0) as f32
}

fn eq_nearest_band(x: f64, total: usize) -> usize {
    let mut nearest = 0usize;
    let mut distance = f64::MAX;
    for index in 0..total {
        let band_x = eq_band_x(index, total);
        let delta = (band_x - x).abs();
        if delta < distance {
            distance = delta;
            nearest = index;
        }
    }
    nearest
}

fn eq_apply_band_gain(base: &EqualizerConfig, index: usize, gain: f32) -> EqualizerConfig {
    let mut next = base.clone();
    let mut bands = base.resolved_bands();
    bands[index] = gain.clamp(EQ_MIN_DB as f32, EQ_MAX_DB as f32);
    next.bands = bands;
    next.preset = EqPreset::Custom;
    next
}

fn eq_apply_drag(base: &EqualizerConfig, index: usize, y: f64) -> EqualizerConfig {
    eq_apply_band_gain(base, index, eq_y_to_gain(y))
}

fn eq_interpolate_bands(
    from: [f32; config::EQ_BAND_COUNT],
    to: [f32; config::EQ_BAND_COUNT],
    progress: f32,
) -> [f32; config::EQ_BAND_COUNT] {
    std::array::from_fn(|index| from[index] + (to[index] - from[index]) * progress)
}

fn eq_drag_readout_position(index: usize, gain: f32, total: usize) -> (f64, f64) {
    let x = eq_band_x(index, total).clamp(76.0, EQ_GRAPH_WIDTH - 76.0);
    let y = (eq_gain_to_y(gain) - 30.0).clamp(18.0, EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_BOTTOM - 18.0);
    (x, y)
}

fn eq_preset_label(preset: EqPreset) -> String {
    match preset {
        EqPreset::Flat => i18n::t("eq_preset_flat"),
        EqPreset::BassBoost => i18n::t("eq_preset_bass_boost"),
        EqPreset::TrebleBoost => i18n::t("eq_preset_treble_boost"),
        EqPreset::VocalBoost => i18n::t("eq_preset_vocal_boost"),
        EqPreset::Loudness => i18n::t("eq_preset_loudness"),
        EqPreset::Custom => i18n::t("eq_preset_custom"),
    }
}

#[component]
pub fn EqualizerPanel(
    current: EqualizerConfig,
    on_preview: EventHandler<EqualizerConfig>,
    on_commit: EventHandler<EqualizerConfig>,
) -> Element {
        const BAND_LABELS: [&str; config::EQ_BAND_COUNT] =
            ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

    let config = use_context::<Signal<AppConfig>>();
    let mut draft = use_signal(|| current.clone());
    let mut dragging_band = use_signal(|| None::<usize>);
    let mut hovered_band = use_signal(|| None::<usize>);
    let mut displayed_bands = use_signal(|| current.resolved_bands());
    let mut animation_token = use_signal(|| 0_u64);
    let reduce_animations = config.read().reduce_animations;
    let enabled = draft.read().enabled;
    let resolved_bands = *displayed_bands.read();
    let slider_style = if enabled {
        "inset-inline-start: 4px; width: calc(50% - 4px);"
    } else {
        "inset-inline-start: calc(50% + 2px); width: calc(50% - 4px);"
    };

    let enable_class = if enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    let disable_class = if !enabled {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };
    let active_drag_band = *dragging_band.read();
    let active_hover_band = *hovered_band.read();
    let highlighted_band = active_drag_band.or(active_hover_band);
    let graph_class = if active_drag_band.is_some() {
        "block mx-auto cursor-grabbing"
    } else {
        "block mx-auto cursor-row-resize"
    };

    let graph_path = resolved_bands
        .iter()
        .enumerate()
        .map(|(index, gain)| {
            let command = if index == 0 { "M" } else { "L" };
            format!(
                "{command} {:.2} {:.2}",
                eq_band_x(index, BAND_LABELS.len()),
                eq_gain_to_y(*gain)
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    let graph_fill_path = format!(
        "{} L {:.2} {:.2} L {:.2} {:.2} Z",
        graph_path,
        eq_band_x(BAND_LABELS.len().saturating_sub(1), BAND_LABELS.len()),
        EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_BOTTOM,
        eq_band_x(0, BAND_LABELS.len()),
        EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_BOTTOM
    );
    let curve_fill_style = {
        let opacity = if enabled {
            if highlighted_band.is_some() {
                0.94
            } else {
                0.82
            }
        } else {
            0.22
        };

        if reduce_animations {
            format!("fill: url(#eq-curve-fill); opacity: {opacity:.2};")
        } else {
            format!(
                "fill: url(#eq-curve-fill); opacity: {opacity:.2}; transition: opacity 160ms ease-out;"
            )
        }
    };
    let curve_stroke_style = if enabled {
        if highlighted_band.is_some() {
            if reduce_animations {
                "stroke: var(--color-indigo-400);".to_string()
            } else {
                "stroke: var(--color-indigo-400); transition: stroke 140ms ease-out;".to_string()
            }
        } else if reduce_animations {
            "stroke: var(--color-indigo-500);".to_string()
        } else {
            "stroke: var(--color-indigo-500); transition: stroke 140ms ease-out;".to_string()
        }
    } else if reduce_animations {
        "stroke: color-mix(in oklab, var(--color-indigo-500) 52%, var(--color-slate-400));"
            .to_string()
    } else {
        "stroke: color-mix(in oklab, var(--color-indigo-500) 52%, var(--color-slate-400)); transition: stroke 180ms ease-out;"
            .to_string()
    };

    rsx! {
        div { class: "flex flex-col gap-4 w-full",
            div { class: "flex flex-wrap items-center gap-3",
                div {
                    class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5 w-48",
                    div {
                        class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                        style: "{slider_style}"
                    }
                    button {
                        class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {enable_class}",
                        onclick: move |_| {
                            let mut next = draft.peek().clone();
                            next.enabled = true;
                            draft.set(next.clone());
                            on_preview.call(next.clone());
                            on_commit.call(next);
                        },
                        "{i18n::t(\"enabled\")}"
                    }
                    button {
                        class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {disable_class}",
                        onclick: move |_| {
                            let mut next = draft.peek().clone();
                            next.enabled = false;
                            draft.set(next.clone());
                            on_preview.call(next.clone());
                            on_commit.call(next);
                        },
                        "{i18n::t(\"disabled\")}"
                    }
                }

                div { class: "flex items-center gap-2 bg-white/5 border border-white/10 rounded-xl px-3 py-2",
                    span { class: "text-xs uppercase tracking-[0.18em] text-slate-400", "{i18n::t(\"eq_preset\")}" }
                    select {
                        onkeydown: move |e| e.stop_propagation(),
                        class: "bg-transparent text-sm text-white focus:outline-none",
                        value: "{draft.read().preset.as_storage()}",
                        onchange: move |evt| {
                            let mut next = draft.peek().clone();
                            let preset = EqPreset::from_storage(&evt.value());
                            let previous_bands = *displayed_bands.peek();
                            next.preset = preset;
                            if let Some(default_preamp_db) = preset.default_preamp_db() {
                                next.preamp_db = default_preamp_db;
                            }
                            let next_bands = next.resolved_bands();
                            draft.set(next.clone());
                            let token = *animation_token.read() + 1;
                            animation_token.set(token);
                            if reduce_animations {
                                displayed_bands.set(next_bands);
                            } else {
                                spawn(async move {
                                    const STEPS: u32 = 10;
                                    const FRAME_MS: u64 = 18;
                                    for step in 1..=STEPS {
                                        if *animation_token.read() != token {
                                            return;
                                        }
                                        let progress = step as f32 / STEPS as f32;
                                        displayed_bands.set(eq_interpolate_bands(
                                            previous_bands,
                                            next_bands,
                                            progress,
                                        ));
                                        if step < STEPS {
                                            utils::sleep(std::time::Duration::from_millis(FRAME_MS)).await;
                                        }
                                    }
                                });
                            }
                            on_preview.call(next.clone());
                            on_commit.call(next);
                        },
                        for preset in EqPreset::all() {
                            option {
                                value: "{preset.as_storage()}",
                                selected: preset == draft.read().preset,
                                "{eq_preset_label(preset)}"
                            }
                        }
                    }
                }

                div { class: "flex items-center gap-3 bg-white/5 border border-white/10 rounded-xl px-3 py-2 min-w-[220px] flex-1",
                    div { class: "min-w-0",
                        p { class: "text-xs uppercase tracking-[0.18em] text-slate-400", "{i18n::t(\"eq_preamp\")}" }
                        p { class: "text-[11px] text-slate-500", "{i18n::t(\"eq_preamp_desc\")}" }
                    }
                    input {
                        onkeydown: move |e| e.stop_propagation(),
                        r#type: "range",
                        min: "-12",
                        max: "6",
                        step: "0.5",
                        value: format!("{:.1}", draft.read().preamp_db),
                        class: "flex-1",
                        style: "accent-color: var(--color-indigo-500);",
                        oninput: move |evt| {
                            if let Ok(value) = evt.value().parse::<f32>() {
                                let mut next = draft.peek().clone();
                                next.preamp_db = value;
                                draft.set(next.clone());
                                on_preview.call(next);
                            }
                        },
                        onchange: move |evt| {
                            if let Ok(value) = evt.value().parse::<f32>() {
                                let mut next = draft.peek().clone();
                                next.preamp_db = value;
                                draft.set(next.clone());
                                on_commit.call(next);
                            }
                        }
                    }
                    span { class: "text-xs font-mono text-white/80 w-14 text-right", {format!("{:+.1} dB", draft.read().preamp_db)} }
                }
            }

            p { class: "text-xs text-slate-500", "{i18n::t(\"eq_graph_hint\")}" }

            div {
                class: "rounded-2xl border border-white/8 bg-white/5 p-4 select-none overflow-x-auto",
                style: "background: color-mix(in oklab, var(--color-neutral-900) 78%, transparent); border-color: color-mix(in oklab, var(--color-white) 8%, transparent);",
                svg {
                    class: "{graph_class}",
                    style: "width: 760px; height: 280px; min-width: 760px;",
                    view_box: "0 0 760 280",
                    onmousedown: move |evt: MouseEvent| {
                        let point = evt.element_coordinates();
                        let index = eq_nearest_band(point.x, BAND_LABELS.len());
                        dragging_band.set(Some(index));
                        hovered_band.set(Some(index));
                        let next = eq_apply_drag(&draft.peek().clone(), index, point.y);
                        draft.set(next.clone());
                        let token = *animation_token.read() + 1;
                        animation_token.set(token);
                        displayed_bands.set(next.resolved_bands());
                        on_preview.call(next);
                    },
                    onmousemove: move |evt: MouseEvent| {
                        let point = evt.element_coordinates();
                        let index = eq_nearest_band(point.x, BAND_LABELS.len());
                        hovered_band.set(Some(index));
                        if let Some(index) = *dragging_band.read() {
                            let next = eq_apply_drag(&draft.peek().clone(), index, point.y);
                            draft.set(next.clone());
                            displayed_bands.set(next.resolved_bands());
                            on_preview.call(next);
                        }
                    },
                    onmouseup: move |_| {
                        if dragging_band.peek().is_some() {
                            on_commit.call(draft.peek().clone());
                        }
                        dragging_band.set(None);
                        hovered_band.set(None);
                    },
                    onmouseleave: move |_| {
                        if dragging_band.peek().is_some() {
                            on_commit.call(draft.peek().clone());
                        }
                        dragging_band.set(None);
                        hovered_band.set(None);
                    },
                    defs {
                        linearGradient {
                            id: "eq-curve-fill",
                            x1: "0",
                            y1: "0",
                            x2: "0",
                            y2: "1",
                            stop {
                                offset: "0%",
                                style: "stop-color: color-mix(in oklab, var(--color-indigo-400) 34%, transparent); stop-opacity: 1;",
                            }
                            stop {
                                offset: "100%",
                                style: "stop-color: color-mix(in oklab, var(--color-indigo-500) 3%, transparent); stop-opacity: 1;",
                            }
                        }
                    }
                    for db in [-12.0_f64, -6.0, 0.0, 6.0, 12.0] {
                        line {
                            x1: "{EQ_GRAPH_PAD_X}",
                            x2: "{EQ_GRAPH_WIDTH - EQ_GRAPH_PAD_X}",
                            y1: "{eq_gain_to_y(db as f32)}",
                            y2: "{eq_gain_to_y(db as f32)}",
                            stroke_width: if db == 0.0 { "1.5" } else { "1" },
                            stroke_dasharray: if db == 0.0 { "0" } else { "4 6" },
                            style: if db == 0.0 {
                                "stroke: color-mix(in oklab, var(--color-white) 22%, transparent);"
                            } else {
                                "stroke: color-mix(in oklab, var(--color-slate-400) 16%, transparent);"
                            },
                        }
                        text {
                            x: "10",
                            y: "{eq_gain_to_y(db as f32) + 4.0}",
                            font_size: "10",
                            font_family: "JetBrains Mono, monospace",
                            style: "fill: color-mix(in oklab, var(--color-slate-400) 72%, transparent);",
                            {format!("{:+.0}", db)}
                        }
                    }
                    for (index, label) in BAND_LABELS.iter().enumerate() {
                        line {
                            x1: "{eq_band_x(index, BAND_LABELS.len())}",
                            x2: "{eq_band_x(index, BAND_LABELS.len())}",
                            y1: "{EQ_GRAPH_PAD_TOP}",
                            y2: "{EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_BOTTOM}",
                            stroke_width: "1",
                            style: "stroke: color-mix(in oklab, var(--color-slate-500) 34%, transparent);",
                        }
                        text {
                            x: "{eq_band_x(index, BAND_LABELS.len())}",
                            y: "{EQ_GRAPH_HEIGHT - 14.0}",
                            text_anchor: "middle",
                            font_size: "11",
                            font_family: "JetBrains Mono, monospace",
                            style: "fill: color-mix(in oklab, var(--color-white) 58%, transparent);",
                            "{label}"
                        }
                    }
                    path {
                        d: "{graph_fill_path}",
                        style: "{curve_fill_style}",
                    }
                    if let Some(index) = highlighted_band {
                        line {
                            x1: "{eq_band_x(index, BAND_LABELS.len())}",
                            x2: "{eq_band_x(index, BAND_LABELS.len())}",
                            y1: "{EQ_GRAPH_PAD_TOP}",
                            y2: "{EQ_GRAPH_HEIGHT - EQ_GRAPH_PAD_BOTTOM}",
                            stroke_width: "1.5",
                            style: if reduce_animations {
                                "stroke: color-mix(in oklab, var(--color-indigo-400) 34%, transparent);"
                            } else {
                                "stroke: color-mix(in oklab, var(--color-indigo-400) 34%, transparent); transition: stroke 140ms ease-out;"
                            },
                        }
                    }
                    path {
                        d: "{graph_path}",
                        fill: "none",
                        stroke_width: "2.5",
                        stroke_linecap: "round",
                        stroke_linejoin: "round",
                        style: "{curve_stroke_style}",
                    }
                    for (index, gain) in resolved_bands.iter().enumerate() {
                        {
                            let is_highlighted = highlighted_band == Some(index);
                            rsx! {
                                circle {
                                    cx: "{eq_band_x(index, BAND_LABELS.len())}",
                                    cy: "{eq_gain_to_y(*gain)}",
                                    r: if active_drag_band == Some(index) {
                                        "8"
                                    } else if is_highlighted {
                                        "7"
                                    } else {
                                        "6"
                                    },
                                    style: if active_drag_band == Some(index) {
                                        if reduce_animations {
                                            "fill: var(--color-indigo-400);"
                                        } else {
                                            "fill: var(--color-indigo-400); transition: r 140ms ease-out, fill 140ms ease-out;"
                                        }
                                    } else if is_highlighted {
                                        if reduce_animations {
                                            "fill: var(--color-indigo-400);"
                                        } else {
                                            "fill: var(--color-indigo-400); transition: r 140ms ease-out, fill 140ms ease-out;"
                                        }
                                    } else if reduce_animations {
                                        "fill: var(--color-white);"
                                    } else {
                                        "fill: var(--color-white); transition: r 140ms ease-out, fill 140ms ease-out;"
                                    },
                                }
                                circle {
                                    cx: "{eq_band_x(index, BAND_LABELS.len())}",
                                    cy: "{eq_gain_to_y(*gain)}",
                                    r: if is_highlighted { "16" } else { "14" },
                                    fill: "transparent",
                                    stroke_width: "1",
                                    style: if active_drag_band == Some(index) {
                                        if reduce_animations {
                                            "stroke: color-mix(in oklab, var(--color-indigo-400) 40%, transparent);"
                                        } else {
                                            "stroke: color-mix(in oklab, var(--color-indigo-400) 40%, transparent); transition: r 140ms ease-out, stroke 140ms ease-out;"
                                        }
                                    } else if is_highlighted {
                                        if reduce_animations {
                                            "stroke: color-mix(in oklab, var(--color-indigo-400) 28%, transparent);"
                                        } else {
                                            "stroke: color-mix(in oklab, var(--color-indigo-400) 28%, transparent); transition: r 140ms ease-out, stroke 140ms ease-out;"
                                        }
                                    } else if reduce_animations {
                                        "stroke: color-mix(in oklab, var(--color-white) 10%, transparent);"
                                    } else {
                                        "stroke: color-mix(in oklab, var(--color-white) 10%, transparent); transition: r 140ms ease-out, stroke 140ms ease-out;"
                                    },
                                }
                            }
                        }
                    }
                    if let Some(index) = active_drag_band {
                        {
                            let gain = resolved_bands[index];
                            let (tooltip_x, tooltip_y) =
                                eq_drag_readout_position(index, gain, BAND_LABELS.len());
                            rsx! {
                                rect {
                                    x: "{tooltip_x - 34.0}",
                                    y: "{tooltip_y - 12.0}",
                                    rx: "10",
                                    ry: "10",
                                    width: "68",
                                    height: "24",
                                    style: "fill: color-mix(in oklab, var(--color-neutral-900) 92%, transparent); stroke: color-mix(in oklab, var(--color-indigo-400) 26%, transparent);",
                                    stroke_width: "1",
                                }
                                text {
                                    x: "{tooltip_x}",
                                    y: "{tooltip_y + 3.5}",
                                    text_anchor: "middle",
                                    font_size: "11",
                                    font_family: "JetBrains Mono, monospace",
                                    font_weight: "700",
                                    style: "fill: var(--color-white);",
                                    {format!("{gain:+.1} dB")}
                                }
                            }
                        }
                    }
                }

            }

        }
    }
}

#[component]
pub fn BackBehaviorSelector(
    current: BackBehavior,
    on_change: EventHandler<BackBehavior>,
) -> Element {
    let is_rewind = current == BackBehavior::RewindThenPrev;

    let slider_style = if is_rewind {
        "inset-inline-start: 4px; width: calc(50% - 4px);"
    } else {
        "inset-inline-start: calc(50% + 2px); width: calc(50% - 4px);"
    };

    let rewind_class = if is_rewind {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    let always_class = if !is_rewind {
        "text-white"
    } else {
        "text-slate-500 hover:text-slate-300"
    };

    rsx! {
        div {
            class: "bg-white/5 p-1 rounded-xl flex relative h-10 items-center border border-white/5 w-48",
            div {
                class: "absolute h-8 bg-white/10 rounded-lg transition-all duration-300 ease-out",
                style: "{slider_style}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {rewind_class}",
                title: "{i18n::t(\"back_behavior_rewind\")}",
                onclick: move |_| on_change.call(BackBehavior::RewindThenPrev),
                "{i18n::t(\"back_behavior_rewind\")}"
            }
            button {
                class: "flex-1 text-[11px] font-bold z-10 transition-colors duration-300 cursor-pointer {always_class}",
                title: "{i18n::t(\"back_behavior_always_prev\")}",
                onclick: move |_| on_change.call(BackBehavior::AlwaysPrev),
                "{i18n::t(\"back_behavior_always_prev\")}"
            }
        }
    }
}

fn channel_mode_label(mode: ChannelMode) -> String {
    match mode {
        ChannelMode::Stereo => i18n::t("channel_mode_stereo"),
        ChannelMode::Mono => i18n::t("channel_mode_mono"),
        ChannelMode::LeftOnly => i18n::t("channel_mode_left_only"),
        ChannelMode::RightOnly => i18n::t("channel_mode_right_only"),
        ChannelMode::SwapLeftRight => i18n::t("channel_mode_swap_left_right"),
    }
}

#[component]
pub fn ChannelModeSelector(current: ChannelMode, on_change: EventHandler<ChannelMode>) -> Element {
    rsx! {
        select {
            onkeydown: move |e| e.stop_propagation(),
            class: "bg-white/5 border border-white/10 rounded px-3 py-1 text-sm text-white focus:outline-none focus:border-white/20",
            value: current.value_str(),
            onchange: move |evt| on_change.call(ChannelMode::from_value_str(&evt.value())),
            for mode in ChannelMode::ALL {
                option {
                    value: mode.value_str(),
                    selected: *mode == current,
                    "{channel_mode_label(*mode)}"
                }
            }
        }
    }
}

// port/audio
#[component]
pub fn ReplayGainModeSelector(
    current: ReplayGainMode,
    on_change: EventHandler<ReplayGainMode>,
) -> Element {
    rsx! {
        select {
            onkeydown: move |e| e.stop_propagation(),
            class: "bg-white/5 border border-white/10 rounded px-3 py-1 text-sm text-white focus:outline-none focus:border-white/20",
            value: current.value_str(),
            onchange: move |evt| on_change.call(ReplayGainMode::from_value_str(&evt.value())),
            for mode in ReplayGainMode::ALL {
                option {
                    value: mode.value_str(),
                    selected: *mode == current,
                    "{i18n::t(mode.i18n_key())}"
                }
            }
        }
    }
}

/// Signed dB slider (-15..15, 0.5 steps) with a monospace readout.
#[component]
pub fn GainSlider(value: f32, on_change: EventHandler<f32>) -> Element {
    rsx! {
        div { class: "flex items-center gap-3 min-w-[220px]",
            input {
                onkeydown: move |e| e.stop_propagation(),
                r#type: "range",
                min: "-15",
                max: "15",
                step: "0.5",
                value: format!("{value}"),
                class: "w-40",
                style: "accent-color: var(--color-indigo-500);",
                oninput: move |evt| {
                    if let Ok(db) = evt.value().parse::<f32>() {
                        on_change.call(db.clamp(-15.0, 15.0));
                    }
                }
            }
            span {
                class: "text-xs font-mono text-white/80 w-16 text-right",
                "{value:+.1} dB"
            }
        }
    }
}

#[component]
pub fn RadioRegistryDropdown(
    registries: Vec<config::RegistryEntry>,
    on_toggle: EventHandler<usize>,
    on_add: EventHandler<()>,
    on_delete: EventHandler<usize>,
    error: Signal<Option<String>>,
) -> Element {
    let mut expanded = use_signal(|| false);
    let is_open = expanded();
    let chevron = if is_open { "▾" } else { "▸" };
    let add_text = i18n::t("add");
    let delete_text = i18n::t("delete");
    let default_registry = i18n::t("radio_default_registry");
    rsx! {
        div { class: "flex flex-col w-full",
            button {
                class: "flex items-center justify-between w-full py-2 cursor-pointer group",
                onclick: move |_| expanded.set(!is_open),
                div { class: "flex items-center gap-2",
                    span { class: "text-white font-medium", "{i18n::t(\"radio\")}" }
                    span {
                        class: "text-xs text-slate-500",
                        {
                            let enabled_count = registries.iter().filter(|r| r.enabled).count();
                            let total = registries.len();
                            i18n::t_with("radio_registries_active", &[("enabled_count", enabled_count.to_string()), ("total", total.to_string())])
                        }
                    }
                }
                span {
                    class: "text-white/60 group-hover:text-white transition-colors text-sm",
                    "{chevron}"
                }
            }
            // Expandable panel
            if is_open {
                div { class: "flex flex-col gap-2 pl-2 pb-2 border-l border-white/5 ml-1",
                    if registries.is_empty() {
                        p { class: "text-xs text-slate-500 italic py-1", "{i18n::t(\"radio_registries_empty\")}" }
                    }
                    if let Some(err) = error() {
                        p { class: "text-xs text-red-400 py-1 mb-1", "{err}" }
                    }
                    for (i, entry) in registries.iter().enumerate() {
                        {
                            let url_display = if entry.is_default {
                                default_registry.to_string()
                            } else {
                                entry.url.clone()
                            };
                            let row_key = format!("{i}-{}", entry.url);
                            let is_default = entry.is_default;
                            let is_enabled = entry.enabled;
                            rsx! {
                                div { key: "{row_key}",
                                    class: "flex items-center gap-3 bg-white/5 p-2 rounded w-full",
                                    input {
                                        onkeydown: move |e| e.stop_propagation(),
                                        r#type: "checkbox",
                                        checked: is_enabled,
                                        onchange: move |_| on_toggle.call(i),
                                        class: "accent-indigo-500 w-4 h-4 shrink-0 cursor-pointer",
                                    }
                                    span {
                                        class: if is_enabled {
                                            "text-xs text-slate-300 font-mono truncate flex-1"
                                        } else {
                                            "text-xs text-slate-600 font-mono truncate flex-1 line-through"
                                        },
                                        "{url_display}"
                                    }
                                    if !is_default {
                                        button {
                                            onclick: move |_| on_delete.call(i),
                                            class: "text-red-400 hover:text-red-300 text-xs px-2 py-0.5 rounded transition-colors shrink-0",
                                            "{delete_text}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    button {
                        onclick: move |_| on_add.call(()),
                        class: "bg-white/10 hover:bg-white/20 px-3 py-1 rounded text-sm text-white transition-colors self-start mt-1",
                        "{add_text}"
                    }
                }
            }
        }
    }
}

/// Turn audio analysis on, and show what that costs while it happens.
///
/// Deliberately not a bare toggle. Switching this on downloads an inference
/// runtime and a model — around 96 MB, of which 32 stays on disk — and the
/// model's licence is non-commercial, so it is not something to fetch on
/// someone's behalf without saying so. The text below is what says so.
///
/// Desktop only: the runtime has no verified aarch64-android build, and the
/// phone is meant to consume the result rather than compute it.
/// Where this device's siblings can be reached.
///
/// Two fields and a button that answers the only question worth asking: does
/// it work. Without that button, a typo in either field is discovered days
/// later as "the mixes never showed up on my phone", which is a bug report
/// nobody can act on -- least of all the person who filed it.
#[component]
pub fn RelaySetting(config: Signal<config::AppConfig>) -> Element {
    let mut url = use_signal(|| config.peek().relay_url.clone());
    let mut token = use_signal(|| config.peek().relay_token.clone());
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);
    // The token is a long random secret; a password field hides it so a
    // shoulder cannot read it, and this reveals it so the person typing can
    // check they got it right. Both matter, which is why it is a toggle.
    let mut show_token = use_signal(|| false);

    // Recomputed as the address is typed, so the warning appears while the
    // decision is still being made rather than after it.
    let in_the_clear = use_memo(move || relay::token_travels_in_the_clear(&url()));
    let ready = use_memo(move || !url().trim().is_empty() && !token().trim().is_empty());

    // Fill both fields from whatever was typed or pasted into the address box.
    // A pairing code carries the address *and* the token, so pasting one --
    // the thing the desktop hands you, sent to yourself by any means -- means
    // never transcribing a 43-character secret on a phone keyboard. Anything
    // that is not a code is treated as a plain address, exactly as before.
    let mut take_url_input = move |value: String| {
        if let Some(paired) = relay::pairing::decode(&value) {
            url.set(paired.url.clone());
            token.set(paired.token.clone());
            config.write().relay_url = paired.url;
            config.write().relay_token = paired.token;
            status.set("Filled in from the code.".to_string());
        } else {
            url.set(value.clone());
            config.write().relay_url = value.trim().to_string();
            status.set(String::new());
        }
    };

    let mut test = move || {
        if *busy.peek() {
            return;
        }
        // Normalised on test rather than on every keystroke: rewriting the
        // field under someone mid-type is how a text box fights its user.
        let tidy = relay::normalise_url(&url.peek());
        url.set(tidy.clone());
        let conf = relay::RelayConfig {
            url: tidy.clone(),
            token: token.peek().trim().to_string(),
        };
        config.write().relay_url = tidy;
        config.write().relay_token = conf.token.clone();
        busy.set(true);
        status.set("Checking…".to_string());
        // `spawn_forever`: leaving the settings screen mid-check should not
        // leave the result unreported.
        dioxus::core::spawn_forever(async move {
            let result = relay::client::check(&conf).await;
            // The error types spell out what to check; none of them carries
            // the token, which must not reach a status line or a log.
            let text = match result {
                Ok(()) => "Connected.".to_string(),
                Err(e) => e.to_string(),
            };
            // `busy`/`status` belong to this component: if the settings screen
            // was left mid-check they are already freed, and a plain `set`
            // would panic. `try_write` just skips them in that case.
            let _ = busy.try_write().map(|mut b| *b = false);
            let _ = status.try_write().map(|mut s| *s = text);
        });
    };

    rsx! {
        div { class: "flex flex-col gap-2 w-full",
            div { class: "min-w-0",
                div { class: "text-white text-sm font-medium", "My own relay" }
                p { class: "text-white/40 text-xs mt-0.5",
                    "A machine you run yourself, so this device and your others can hand mixes to each other. Off unless you have one."
                }
            }
            div { class: "flex flex-col sm:flex-row gap-2 w-full max-w-xl",
                div { class: "flex-1 bg-white/5 p-1 rounded-xl border border-white/5",
                    input {
                        class: "bg-transparent w-full px-3 py-2 text-sm text-white placeholder:text-white/50 outline-none",
                        placeholder: "ms-01:8484  or  paste a code",
                        value: "{url()}",
                        onkeydown: move |e| e.stop_propagation(),
                        oninput: move |evt| take_url_input(evt.value()),
                    }
                }
                // The token box, with an eye to reveal what was typed. The
                // reveal is why the code exists to be pasted instead: on a
                // phone, a hidden 43-character secret is a transcription error
                // waiting to happen.
                div { class: "flex-1 flex items-center bg-white/5 p-1 rounded-xl border border-white/5",
                    input {
                        class: "bg-transparent w-full px-3 py-2 text-sm text-white placeholder:text-white/50 outline-none",
                        placeholder: "shared secret",
                        value: "{token()}",
                        r#type: if show_token() { "text" } else { "password" },
                        onkeydown: move |e| e.stop_propagation(),
                        oninput: move |evt| {
                            token.set(evt.value());
                            config.write().relay_token = evt.value().trim().to_string();
                            status.set(String::new());
                        },
                    }
                    button {
                        class: "px-2 py-2 text-xs text-white/50 hover:text-white transition-colors shrink-0",
                        r#type: "button",
                        onclick: move |_| {
                            let now = *show_token.peek();
                            show_token.set(!now);
                        },
                        if show_token() { "hide" } else { "show" }
                    }
                }
                button {
                    class: "px-4 py-2 rounded-xl text-sm border border-white/10 text-white/80 hover:text-white hover:bg-white/10 disabled:opacity-40 disabled:hover:bg-transparent transition-colors",
                    disabled: !ready() || busy(),
                    onclick: move |_| test(),
                    if busy() { "Checking…" } else { "Test" }
                }
            }
            // The pairing code: this device's two fields packed into one string
            // to send to another. Only offered once there is something to pack.
            if ready() {
                div { class: "flex items-center gap-3",
                    button {
                        class: "text-xs text-white/60 hover:text-white underline underline-offset-2 transition-colors",
                        r#type: "button",
                        onclick: move |_| {
                            let code = relay::pairing::encode(&relay::RelayConfig {
                                url: url.peek().clone(),
                                token: token.peek().clone(),
                            });
                            crate::track_row::copy_to_clipboard(&code);
                            status.set("Code copied — paste it into the address box on your other device.".to_string());
                        },
                        "Copy a code for my other device"
                    }
                }
            }
            if in_the_clear() {
                p { class: "text-xs text-amber-300/80",
                    "This address is plain HTTP and not on your own network — the secret would travel readable. Put it behind HTTPS, or use Tailscale."
                }
            }
            if !status.read().is_empty() {
                p { class: "text-xs text-white/50", "{status}" }
            }
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[component]
pub fn AudioAnalysisSetting(config: Signal<config::AppConfig>) -> Element {
    let enabled = config.read().audio_analysis;
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);

    // Already-installed is worth showing: it is the difference between "this
    // will download 96 MB" and "this costs nothing more".
    let installed = use_memo(embed::setup::is_installed);

    let mut start_setup = move || {
        if *busy.peek() {
            return;
        }
        busy.set(true);
        status.set("Preparing…".to_string());
        let shared =
            std::sync::Arc::new(std::sync::Mutex::new(embed::setup::SetupProgress::default()));
        let watch = shared.clone();
        // `spawn_forever`: leaving the settings page must not abandon a
        // 96 MB download half-written.
        dioxus::core::spawn_forever(async move {
            let ticker = {
                let watch = watch.clone();
                dioxus::core::spawn_forever(async move {
                    loop {
                        utils::sleep(std::time::Duration::from_millis(400)).await;
                        let p = watch.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if p.done || p.error.is_some() {
                            return;
                        }
                        if let Some(step) = p.step {
                            let what = match step {
                                embed::setup::Step::Runtime => "runtime",
                                embed::setup::Step::Model => "model",
                            };
                            let text = match p.fraction() {
                                Some(f) => format!("Downloading {what} — {:.0}%", f * 100.0),
                                None => format!("Downloading {what}…"),
                            };
                            // The settings page was left: `status` is freed, so
                            // stop reporting (the download itself carries on).
                            if status.try_write().map(|mut s| *s = text).is_err() {
                                return;
                            }
                        }
                    }
                })
            };
            let result = embed::setup::ensure(shared).await;
            ticker.cancel();
            // `busy`/`status` are freed if the settings page was left during the
            // download; `try_write` skips them instead of panicking. `config` is
            // app-level, so the outcome is still recorded.
            let _ = busy.try_write().map(|mut b| *b = false);
            match result {
                Ok(()) => {
                    let _ = status.try_write().map(|mut s| {
                        *s = "Ready — your library will be analysed in the background".into()
                    });
                    config.write().audio_analysis = true;
                }
                Err(e) => {
                    let _ = status.try_write().map(|mut s| *s = format!("Setup failed: {e}"));
                    config.write().audio_analysis = false;
                }
            }
        });
    };

    rsx! {
        div { class: "flex flex-col gap-1.5 w-full",
            div { class: "flex items-center justify-between gap-4",
                div { class: "min-w-0",
                    div { class: "text-white text-sm font-medium", "Analyse my music" }
                    p { class: "text-white/40 text-xs mt-0.5",
                        if enabled {
                            "Mixes are grouped by how tracks actually sound."
                        } else if installed() {
                            "Everything needed is already downloaded."
                        } else {
                            "Downloads about 96 MB once (32 MB kept). The model is licensed for non-commercial use."
                        }
                    }
                }
                ToggleSetting {
                    enabled,
                    on_change: move |val: bool| {
                        if !val {
                            // Switching off leaves the files and the vectors
                            // alone — turning it back on should not pay for
                            // either again.
                            config.write().audio_analysis = false;
                            status.set(String::new());
                            return;
                        }
                        if installed() {
                            config.write().audio_analysis = true;
                            status.set("Ready — your library will be analysed in the background".into());
                        } else {
                            start_setup();
                        }
                    },
                }
            }
            if !status.read().is_empty() {
                p { class: "text-xs text-white/50", "{status}" }
            }
        }
    }
}

// --- Podcasts & audiobooks ---------------------------------------------------

/// Skip buttons: 1 s .. 10 min.
const SPOKEN_SKIP_RANGE: (u32, u32) = (1, 600);
/// Wait after "played" before the download is deleted: 0 h .. 30 days.
const SPOKEN_GRACE_RANGE: (u32, u32) = (0, 720);
/// Feed refresh interval: 0 (manual only) .. 1 week.
const SPOKEN_REFRESH_RANGE: (u32, u32) = (0, 168);
/// Episodes kept per feed.
const SPOKEN_MAX_EPISODES_RANGE: (u32, u32) = (10, 2000);
/// More audiobook folders than this are never useful; keeps a hostile config.json bounded.
const SPOKEN_MAX_ROOTS: usize = 32;

/// Parse a number typed into a settings field and clamp it to `min..=max`.
/// Only plain digits are accepted (no sign, no decimals); digit strings too long for
/// `u64` saturate to `max`. Anything else gives `None` (the field keeps its old value).
fn parse_clamped_u32(text: &str, min: u32, max: u32) -> Option<u32> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = t.parse::<u64>().unwrap_or(u64::MAX);
    Some(n.clamp(min as u64, max as u64) as u32)
}

/// Add an audiobook folder; `false` when it is empty, a duplicate or the list is full.
fn add_audiobook_root(roots: &mut Vec<std::path::PathBuf>, path: std::path::PathBuf) -> bool {
    if path.as_os_str().is_empty()
        || roots.contains(&path)
        || roots.len() >= SPOKEN_MAX_ROOTS
    {
        return false;
    }
    roots.push(path);
    true
}

/// Remove the folder at `index`; `false` when the index is out of range.
fn remove_audiobook_root(roots: &mut Vec<std::path::PathBuf>, index: usize) -> bool {
    if index < roots.len() {
        roots.remove(index);
        true
    } else {
        false
    }
}

/// Whole-number field that commits on change/blur (not per keystroke, so typing "15"
/// is not clamped to the minimum after the "1"). Invalid text snaps back.
#[component]
fn SpokenNumberField(
    value: u32,
    range: (u32, u32),
    unit: String,
    on_change: EventHandler<u32>,
) -> Element {
    let mut draft = use_signal(move || value.to_string());
    rsx! {
        div { class: "flex items-center gap-2",
            input {
                class: "bg-white/5 border border-white/5 rounded-lg w-24 px-3 py-1.5 text-sm text-white outline-none text-right",
                r#type: "text",
                inputmode: "numeric",
                value: "{draft}",
                onkeydown: move |e| e.stop_propagation(),
                oninput: move |evt| draft.set(evt.value()),
                onchange: move |evt| {
                    let committed = parse_clamped_u32(&evt.value(), range.0, range.1).unwrap_or(value);
                    draft.set(committed.to_string());
                    on_change.call(committed);
                },
            }
            span { class: "text-xs text-white/50 w-8", "{unit}" }
        }
    }
}

/// Settings block for podcasts and audiobooks, editing `AppConfig::spoken`.
/// Every value is clamped before it is stored.
#[component]
pub fn SpokenSettingsSection(config: Signal<AppConfig>) -> Element {
    let spoken = config.read().spoken.clone();
    let unit_secs = i18n::t("spoken-unit-seconds");
    let unit_hours = i18n::t("spoken-unit-hours");
    let speed = clamp_speed(spoken.default_speed);
    let max_episodes = spoken.max_episodes_per_feed.min(u32::MAX as usize) as u32;
    let skip_back = spoken.skip_back_secs.clamp(SPOKEN_SKIP_RANGE.0, SPOKEN_SKIP_RANGE.1);
    let skip_forward = spoken
        .skip_forward_secs
        .clamp(SPOKEN_SKIP_RANGE.0, SPOKEN_SKIP_RANGE.1);

    rsx! {
        SettingItem {
            title: i18n::t("spoken-speed"),
            control: rsx! {
                div { class: "flex items-center gap-3 min-w-[220px]",
                    input {
                        onkeydown: move |e| e.stop_propagation(),
                        r#type: "range",
                        min: "{MIN_SPEED}",
                        max: "{MAX_SPEED}",
                        step: "{SPEED_STEP}",
                        value: "{speed}",
                        class: "w-40",
                        style: "accent-color: var(--color-indigo-500);",
                        oninput: move |evt| {
                            if let Ok(v) = evt.value().parse::<f32>() {
                                config.write().spoken.default_speed = clamp_speed(v);
                            }
                        },
                    }
                    span {
                        class: "text-xs font-mono text-white/80 w-16 text-right",
                        "{format_speed(speed)}"
                    }
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-skip-back"),
            control: rsx! {
                SpokenNumberField {
                    value: skip_back,
                    range: SPOKEN_SKIP_RANGE,
                    unit: unit_secs.clone(),
                    on_change: move |v: u32| config.write().spoken.skip_back_secs = v,
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-skip-forward"),
            control: rsx! {
                SpokenNumberField {
                    value: skip_forward,
                    range: SPOKEN_SKIP_RANGE,
                    unit: unit_secs,
                    on_change: move |v: u32| config.write().spoken.skip_forward_secs = v,
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-smart-rewind"),
            control: rsx! {
                ToggleSetting {
                    enabled: spoken.smart_rewind,
                    on_change: move |val| config.write().spoken.smart_rewind = val,
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-refresh-interval"),
            control: rsx! {
                div { class: "flex flex-col items-end gap-1",
                    SpokenNumberField {
                        value: spoken.refresh_interval_hours.min(SPOKEN_REFRESH_RANGE.1),
                        range: SPOKEN_REFRESH_RANGE,
                        unit: unit_hours.clone(),
                        on_change: move |v: u32| config.write().spoken.refresh_interval_hours = v,
                    }
                    if spoken.refresh_interval_hours == 0 {
                        span { class: "text-xs text-white/40", "{i18n::t(\"spoken-refresh-manual\")}" }
                    }
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-max-episodes"),
            control: rsx! {
                SpokenNumberField {
                    value: max_episodes.clamp(SPOKEN_MAX_EPISODES_RANGE.0, SPOKEN_MAX_EPISODES_RANGE.1),
                    range: SPOKEN_MAX_EPISODES_RANGE,
                    unit: String::new(),
                    on_change: move |v: u32| config.write().spoken.max_episodes_per_feed = v as usize,
                }
            }
        }
        SettingItem {
            title: i18n::t("spoken-auto-delete"),
            control: rsx! {
                ToggleSetting {
                    enabled: spoken.auto_delete_played,
                    on_change: move |val| config.write().spoken.auto_delete_played = val,
                }
            }
        }
        if spoken.auto_delete_played {
            SettingItem {
                title: i18n::t("spoken-auto-delete-grace"),
                control: rsx! {
                    SpokenNumberField {
                        value: spoken.auto_delete_grace_hours.min(SPOKEN_GRACE_RANGE.1),
                        range: SPOKEN_GRACE_RANGE,
                        unit: unit_hours,
                        on_change: move |v: u32| config.write().spoken.auto_delete_grace_hours = v,
                    }
                }
            }
        }
        if !cfg!(target_arch = "wasm32") {
            SettingItem {
                title: i18n::t("spoken-audiobook-folders"),
                control: rsx! {
                    MultiDirectoryPicker {
                        current_paths: spoken.audiobook_roots.clone(),
                        empty_text: Some(i18n::t("spoken-no-audiobook-folders")),
                        on_add: move |path: std::path::PathBuf| {
                            add_audiobook_root(&mut config.write().spoken.audiobook_roots, path);
                        },
                        on_remove: move |index: usize| {
                            remove_audiobook_root(&mut config.write().spoken.audiobook_roots, index);
                        },
                    }
                }
            }
            SpokenDownloadDirSetting { config }
        }
    }
}

/// Where podcast downloads go; `None` = `<download folder>/Podcasts`.
#[component]
fn SpokenDownloadDirSetting(config: Signal<AppConfig>) -> Element {
    let custom = config.read().spoken.podcast_download_dir.clone();
    let display = custom
        .clone()
        .unwrap_or_else(|| config.read().resolved_download_dir().join("Podcasts"))
        .display()
        .to_string();
    rsx! {
        SettingItem {
            title: i18n::t("spoken-download-dir"),
            control: rsx! {
                div { class: "flex flex-col gap-2 w-full max-w-xl",
                    div { class: "bg-white/5 p-2 rounded w-full",
                        span {
                            class: "text-xs text-slate-400 font-mono truncate block",
                            title: "{display}",
                            "{display}"
                        }
                    }
                    div { class: "flex items-center gap-2",
                        ChooseSpokenDownloadDirButton { config }
                        if custom.is_some() {
                            button {
                                class: "text-xs text-white/50 hover:text-white px-2 py-1 rounded bg-white/5 hover:bg-white/10 transition-colors",
                                onclick: move |_| { config.write().spoken.podcast_download_dir = None; },
                                "{i18n::t(\"reset_to_default\")}"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[component]
fn ChooseSpokenDownloadDirButton(config: Signal<AppConfig>) -> Element {
    rsx! {
        button {
            class: "text-xs text-white px-3 py-1 rounded bg-white/10 hover:bg-white/20 transition-colors",
            onclick: move |_| {
                let mut config = config;
                spawn(async move {
                    if let Some(handle) = AsyncFileDialog::new().pick_folder().await {
                        config.write().spoken.podcast_download_dir = Some(handle.path().to_path_buf());
                    }
                });
            },
            i { class: "fa-solid fa-folder mr-1" }
            "{i18n::t(\"choose_folder\")}"
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
#[component]
fn ChooseSpokenDownloadDirButton(config: Signal<AppConfig>) -> Element {
    let _ = config;
    rsx! {}
}

#[cfg(test)]
mod spoken_settings_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parse_clamped_accepts_digits_and_clamps() {
        assert_eq!(parse_clamped_u32("15", 1, 600), Some(15));
        assert_eq!(parse_clamped_u32(" 15 ", 1, 600), Some(15));
        assert_eq!(parse_clamped_u32("0", 1, 600), Some(1));
        assert_eq!(parse_clamped_u32("9999", 1, 600), Some(600));
        assert_eq!(parse_clamped_u32("0", 0, 168), Some(0));
    }

    #[test]
    fn parse_clamped_rejects_garbage() {
        assert_eq!(parse_clamped_u32("", 1, 600), None);
        assert_eq!(parse_clamped_u32("   ", 1, 600), None);
        assert_eq!(parse_clamped_u32("-5", 1, 600), None);
        assert_eq!(parse_clamped_u32("+5", 1, 600), None);
        assert_eq!(parse_clamped_u32("1.5", 1, 600), None);
        assert_eq!(parse_clamped_u32("abc", 1, 600), None);
        assert_eq!(parse_clamped_u32("1e3", 1, 600), None);
    }

    #[test]
    fn parse_clamped_saturates_on_overflow() {
        assert_eq!(parse_clamped_u32("99999999999999999999999999", 1, 600), Some(600));
    }

    #[test]
    fn add_root_skips_duplicates_and_empty() {
        let mut roots = Vec::new();
        assert!(add_audiobook_root(&mut roots, PathBuf::from("/books")));
        assert!(!add_audiobook_root(&mut roots, PathBuf::from("/books")));
        assert!(!add_audiobook_root(&mut roots, PathBuf::new()));
        assert_eq!(roots, vec![PathBuf::from("/books")]);
    }

    #[test]
    fn add_root_stops_at_the_cap() {
        let mut roots: Vec<PathBuf> = (0..SPOKEN_MAX_ROOTS)
            .map(|i| PathBuf::from(format!("/b{i}")))
            .collect();
        assert!(!add_audiobook_root(&mut roots, PathBuf::from("/one-more")));
        assert_eq!(roots.len(), SPOKEN_MAX_ROOTS);
    }

    #[test]
    fn remove_root_ignores_out_of_range() {
        let mut roots = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        assert!(!remove_audiobook_root(&mut roots, 2));
        assert!(remove_audiobook_root(&mut roots, 0));
        assert_eq!(roots, vec![PathBuf::from("/b")]);
    }
}
