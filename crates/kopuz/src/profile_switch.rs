//! Switching the active account profile while the app runs (plan section 3).
//!
//! The persistence rules (outgoing profile written first, the target
//! activated last, nothing changed on error) live in
//! [`reader::profile_boot`] where they are unit-tested; this module drives them
//! from the UI and swaps the in-memory state:
//!
//! 1. `initial_load_done = false` — every save effect and the config/queue
//!    writers in `main.rs` stand down, so nothing of the old profile can land
//!    in the files of the new one.
//! 2. Pause, write the old queue, read the target's files, write everything of
//!    the old profile and commit `profiles.json` (blocking thread). Any error
//!    up to here leaves the old profile active and untouched.
//! 3. Apply, in one synchronous block: stop playback, replace config /
//!    library / favourites / playlists / queue, point the play log and the mix
//!    file at the new profile, reset navigation and the mix state, re-arm the
//!    server-identity watcher, remount the content row.
//!    The global profile epoch (`config::services`) is bumped first, so tasks
//!    that outlive the old profile can tell and stop writing.
//! 4. `initial_load_done = true` (the save effects re-run and store the fresh
//!    state in the new profile's files), `switching = false`.

// `ProfileSwitcherHost` is placed in the UI by P7; until then most of this is
// reachable only through it.

use crate::queue_state::PersistedQueueState;
use components::profile_options::{profile_options, profile_options_without_avatars};
use components::profile_switcher::ProfileSwitcher;
use components::settings_popups::AddAccountPopup;
use components::toast::ToastState;
use config::{AppConfig, MusicService, Profile, ProfileData, ProfileStore};
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use kopuz_route::Route;
use reader::profile_boot::{self, DataPaths, IncomingData, Outgoing};
use reader::{FavoritesStore, Library, PlaylistStore};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::time::SystemTime;

/// Why a profile action did not happen. `Display` is what the toast shows
/// after `profile_switch_failed`.
#[derive(Debug)]
pub enum ProfileActionError {
    /// Legacy mode: the profile index is unusable (see `reader::profile_boot`).
    Unavailable,
    /// Another switch is running.
    Busy,
    UnknownProfile,
    /// Reading or writing profile files failed; nothing was changed.
    Io(String),
}

impl fmt::Display for ProfileActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "profiles are unavailable"),
            Self::Busy => write!(f, "another switch is in progress"),
            Self::UnknownProfile => write!(f, "unknown profile"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// UI state that must not leak from one profile to the next.
#[derive(Clone, Copy)]
pub struct UiResetSignals {
    pub current_route: Signal<Route>,
    pub selected_album_id: Signal<String>,
    pub selected_playlist_id: Signal<Option<String>>,
    pub discover_selected_playlist_id: Signal<Option<String>>,
    pub discover_selected_playlist_title: Signal<Option<String>>,
    pub selected_artist_name: Signal<String>,
    pub selected_artist_channel_id: Signal<Option<String>>,
    pub selected_mix_id: Signal<Option<String>>,
    pub search_query: Signal<String>,
    pub discover_now_playing: Signal<Option<String>>,
    pub discover_prefetch_cache: Signal<HashMap<String, Vec<reader::Track>>>,
    pub generated_mixes: Signal<::server::mixes::MixSet>,
}

impl UiResetSignals {
    fn reset(self) {
        let (mut route, mut album, mut playlist) = (
            self.current_route,
            self.selected_album_id,
            self.selected_playlist_id,
        );
        let (mut discover_playlist, mut discover_title) = (
            self.discover_selected_playlist_id,
            self.discover_selected_playlist_title,
        );
        let (mut artist, mut channel, mut mix, mut query) = (
            self.selected_artist_name,
            self.selected_artist_channel_id,
            self.selected_mix_id,
            self.search_query,
        );
        let (mut now_playing, mut prefetch, mut mixes) = (
            self.discover_now_playing,
            self.discover_prefetch_cache,
            self.generated_mixes,
        );
        route.set(Route::Home);
        album.set(String::new());
        playlist.set(None);
        discover_playlist.set(None);
        discover_title.set(None);
        artist.set(String::new());
        channel.set(None);
        mix.set(None);
        query.set(String::new());
        now_playing.set(None);
        prefetch.set(HashMap::new());
        mixes.set(::server::mixes::MixSet::default());
    }
}

/// Everything the switch flow needs from `App`; provided as context there.
#[derive(Clone, Copy)]
pub struct ProfileSwitchCtx {
    pub profile_store: Signal<ProfileStore>,
    pub config: Signal<AppConfig>,
    pub library: Signal<Library>,
    pub playlist_store: Signal<PlaylistStore>,
    pub favorites_store: Signal<FavoritesStore>,
    pub ctrl: PlayerController,
    pub volume: Signal<f32>,
    pub data_paths: Memo<DataPaths>,
    pub config_path: Memo<PathBuf>,
    /// While `false` all persistence in `main.rs` is paused.
    pub initial_load_done: Signal<bool>,
    /// A switch is running (spinner, entries disabled).
    pub switching: Signal<bool>,
    /// Bumped by every switch; the content row is keyed on it so every
    /// page-local signal and resource starts empty.
    pub profile_epoch: Signal<u64>,
    pub last_server_playlist_key: Signal<Option<String>>,
    pub pending_config_snapshot: Signal<Option<AppConfig>>,
    pub pending_queue_state_snapshot: Signal<Option<PersistedQueueState>>,
    /// Makes the queue saver write the whole queue next time, not just the position.
    pub pending_queue_is_edited: Signal<bool>,
    pub toast: ToastState,
    pub ui: UiResetSignals,
    /// The "Add account" sign-in dialog ([`AddAccountHost`]) is open.
    pub add_account_open: Signal<bool>,
}

/// Re-enables persistence and clears `switching` however the flow ends
/// (success, error, early return).
struct SwitchGuard {
    switching: Signal<bool>,
    initial_load_done: Signal<bool>,
}

impl Drop for SwitchGuard {
    fn drop(&mut self) {
        self.initial_load_done.set(true);
        self.switching.set(false);
    }
}

impl ProfileSwitchCtx {
    /// Switch to `target_id` in the background; failures become a toast and
    /// leave the current profile active. Safe to call from any component:
    /// the task is not tied to the caller's scope.
    pub fn begin_switch(self, target_id: String) {
        dioxus::core::spawn_forever(async move {
            if let Err(e) = self.switch_profile(&target_id).await {
                tracing::error!("profile switch to {target_id} failed: {e}");
                self.toast.show(i18n::t_with(
                    "profile_switch_failed",
                    &[("error", e.to_string())],
                ));
            }
        });
    }

    /// The whole switch (plan section 3). Returns `Ok` without doing anything
    /// when `target_id` is already active.
    pub async fn switch_profile(self, target_id: &str) -> Result<(), ProfileActionError> {
        let mut switching = self.switching;
        if *switching.peek() {
            // A second click while one switch runs: ignore.
            return Ok(());
        }
        if !*self.initial_load_done.peek() {
            // Boot still loading: the signals hold defaults, saving them would
            // overwrite the active profile's files.
            return Err(ProfileActionError::Busy);
        }
        let (old_paths, target_paths) = {
            let store = self.profile_store.peek();
            if !store.is_initialised() {
                return Err(ProfileActionError::Unavailable);
            }
            if store.active_id() == target_id {
                return Ok(());
            }
            let old_paths = self.data_paths.peek().clone();
            let target = store
                .paths(target_id)
                .ok_or(ProfileActionError::UnknownProfile)?;
            (
                old_paths.clone(),
                profile_boot::data_paths_for(old_paths.library, target),
            )
        };

        switching.set(true);
        let mut initial_load_done = self.initial_load_done;
        initial_load_done.set(false);
        let _guard = SwitchGuard {
            switching,
            initial_load_done,
        };

        // 1. Stop the audio and keep the old queue.
        let mut ctrl = self.ctrl;
        ctrl.pause();
        crate::persist_queue_state_snapshot(queue_snapshot(&ctrl), old_paths.queue_state.clone())
            .await;

        // 2. Read the target's files. A broken one aborts here.
        let (incoming, incoming_queue) = {
            let paths = target_paths.clone();
            tokio::task::spawn_blocking(move || {
                let data = profile_boot::load_incoming(&paths)?;
                let queue = match PersistedQueueState::load(&paths.queue_state) {
                    Ok(queue) => Some(queue),
                    Err(e) => {
                        // Only the resume position is lost; not worth blocking.
                        tracing::warn!("ignoring unreadable queue state: {e}");
                        None
                    }
                };
                std::io::Result::Ok((data, queue))
            })
            .await
            .map_err(|e| ProfileActionError::Io(e.to_string()))?
            .map_err(|e| ProfileActionError::Io(e.to_string()))?
        };

        // 3. Persist the outgoing profile and activate the target. Snapshots
        // are taken as late as possible: whatever changes after this point
        // (rare: a background cookie rotation) is not carried over.
        let mut next_store = self.profile_store.peek().clone();
        let mut outgoing_config = self.config.peek().clone();
        outgoing_config.volume = *self.volume.peek();
        #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
        crate::window_state::overlay(&mut outgoing_config);
        let library = self.library.peek().clone();
        let playlists = self.playlist_store.peek().clone();
        let favorites = self.favorites_store.peek().clone();
        let config_path = self.config_path.peek().clone();
        let target = target_id.to_string();
        let old_for_commit = old_paths.clone();
        let (next_store, new_config) = tokio::task::spawn_blocking(move || {
            let new_config = profile_boot::commit_switch(
                &mut next_store,
                &Outgoing {
                    config: &outgoing_config,
                    library: &library,
                    playlists: &playlists,
                    favorites: &favorites,
                    paths: &old_for_commit,
                    config_path: &config_path,
                },
                &target,
            )?;
            std::io::Result::Ok((next_store, new_config))
        })
        .await
        .map_err(|e| ProfileActionError::Io(e.to_string()))?
        .map_err(|e| ProfileActionError::Io(e.to_string()))?;

        // 4. Swap the in-memory state. No `.await` from here on, so nothing
        // can observe a half-applied switch.
        self.apply(
            next_store,
            new_config,
            incoming,
            incoming_queue,
            &target_paths,
        );
        tracing::info!("switched to profile {target_id}");

        // 5. Name and avatar of the YouTube account, in the background.
        self.refresh_active_account();
        Ok(())
    }

    fn apply(
        self,
        next_store: ProfileStore,
        new_config: AppConfig,
        incoming: IncomingData,
        incoming_queue: Option<PersistedQueueState>,
        paths: &DataPaths,
    ) {
        let mut ctrl = self.ctrl;
        // First of all: from here on every background task that started for the
        // old profile (cookie refreshes, mix pipeline, radio top-ups) sees that
        // it is stale and drops its result instead of writing into this one.
        config::services::bump_epoch();
        config::plays::set_log_path(paths.plays_log.clone());
        pages::server::mix_pipeline::set_mixes_path(paths.mixes.clone());
        pages::server::mix_pipeline::reset_mix_state();

        // Playback and queue.
        ctrl.reset_for_backend_switch();
        let restored = incoming_queue.and_then(crate::sanitize_queue_state);
        match &restored {
            Some(q) => ctrl.restore_queue_state(
                q.queue.clone(),
                q.current_queue_index,
                q.progress_secs,
                q.shuffle_order.clone(),
                q.shuffle_enabled,
            ),
            None => ctrl.restore_queue_state(Vec::new(), 0, 0, Vec::new(), false),
        }
        // A writer that is still waiting out its debounce must find the new
        // profile's state, not the old one.
        let mut pending_queue = self.pending_queue_state_snapshot;
        pending_queue.set(restored);
        // `sanitize_queue_state` may have dropped tracks, so the file can hold another
        // queue than the one restored here.
        let mut queue_is_edited = self.pending_queue_is_edited;
        queue_is_edited.set(true);
        let mut pending_config = self.pending_config_snapshot;
        pending_config.set(Some(new_config.clone()));

        // The server-identity watcher must see "no change", or it wipes the
        // server data loaded below (it is for switching servers *within* a
        // profile).
        let mut server_key = self.last_server_playlist_key;
        server_key.set(crate::server_identity_key(&new_config));

        let (mut store, mut config, mut library) = (self.profile_store, self.config, self.library);
        let (mut playlist_store, mut favorites_store) = (self.playlist_store, self.favorites_store);
        let new_library = library.peek().clone().with_server(incoming.server);
        store.set(next_store);
        config.set(new_config);
        library.set(new_library);
        playlist_store.set(incoming.playlists);
        favorites_store.set(incoming.favorites);

        self.ui.reset();
        let mut epoch = self.profile_epoch;
        epoch.with_mut(|e| *e += 1);
    }

    /// Create a profile without a YouTube account; does not switch to it.
    pub fn create_local_profile(self, name: &str) -> Result<Profile, ProfileActionError> {
        let mut store = self.profile_store;
        if *self.switching.peek() {
            return Err(ProfileActionError::Busy);
        }
        if !store.peek().is_initialised() {
            return Err(ProfileActionError::Unavailable);
        }
        store
            .with_mut(|s| s.create(name, &ProfileData::default(), config::plays::now_secs()))
            .map_err(|e| ProfileActionError::Io(e.to_string()))
    }

    /// Add the YouTube account behind `cookies` as a new profile and switch to
    /// it; an account that already is a profile is only switched to. Runs in the
    /// background, every failure ends as a toast and creates nothing half-done.
    pub fn begin_add_account(self, cookies: String) {
        dioxus::core::spawn_forever(async move {
            match self.add_account(cookies).await {
                Ok(AddOutcome::Added(id)) => tracing::info!("added account as profile {id}"),
                Ok(AddOutcome::AlreadyPresent(id)) => {
                    self.toast.show(i18n::t("profile_already_added"));
                    if let Err(e) = self.switch_profile(&id).await {
                        tracing::error!("profile switch to {id} failed: {e}");
                        self.toast.show(i18n::t_with(
                            "profile_switch_failed",
                            &[("error", e.to_string())],
                        ));
                    }
                }
                Err(e) => {
                    tracing::error!("adding an account failed: {e}");
                    self.toast.show(i18n::t_with(
                        "profile_add_failed",
                        &[("error", e.to_string())],
                    ));
                }
            }
        });
    }

    /// Plan section 6: sign in first (done by the caller), then
    /// validate -> duplicate check -> create the profile with the cookies in
    /// *its* files only -> name/avatar -> switch. Cookies never reach a log or
    /// an error message.
    async fn add_account(self, cookies: String) -> Result<AddOutcome, ProfileActionError> {
        self.ensure_idle()?;
        let header = ::server::ytmusic::manual_cookies::sanitize_header(&cookies)
            .map_err(ProfileActionError::Io)?;
        ::server::ytmusic::YouTubeMusicClient::with_cookies(header.clone())
            .validate_cookies()
            .await
            .map_err(|_| ProfileActionError::Io(i18n::t("yt_paste_invalid")))?;
        let user_id = ::server::ytmusic::derive_user_id(&header).ok_or_else(|| {
            ProfileActionError::Io("the session has no account identifier".to_string())
        })?;

        // Already a profile? (reads the profiles' files, so off the UI thread)
        let snapshot = self.profile_store.peek().clone();
        let live = yt_cookies(&self.config.peek());
        let wanted = user_id.clone();
        let existing = tokio::task::spawn_blocking(move || {
            reader::profile_add::find_duplicate_account(
                &snapshot,
                &wanted,
                ::server::ytmusic::derive_user_id,
                live.as_deref(),
            )
        })
        .await
        .map_err(|e| ProfileActionError::Io(e.to_string()))?;
        if let Some(id) = existing {
            return Ok(AddOutcome::AlreadyPresent(id));
        }

        // Create synchronously after the last wait: a switch started meanwhile
        // would write back a store without the new profile.
        self.ensure_idle()?;
        let data = reader::profile_add::yt_account_data(&header, &user_id);
        let mut store = self.profile_store;
        let (profile, dir) = {
            let created = store
                .with_mut(|s| {
                    s.create(
                        reader::profile_add::PLACEHOLDER_NAME,
                        &data,
                        config::plays::now_secs(),
                    )
                })
                .map_err(|e| ProfileActionError::Io(e.to_string()))?;
            let dir = store.peek().paths(&created.id).map(|p| p.dir);
            (created, dir)
        };

        // Name and avatar. Failing here only leaves the placeholder name; the
        // refresh after the switch tries again.
        if let Some(dir) = dir {
            match ::server::ytmusic::account::fetch_account(&header, &dir).await {
                Ok(fetched) => {
                    if let Some(e) = &fetched.avatar_error {
                        tracing::debug!("avatar of the new profile not stored: {e}");
                    }
                    if !*self.switching.peek() {
                        let applied = store.with_mut(|s| {
                            profile_boot::apply_account_info(
                                s,
                                &profile.id,
                                fetched.info.name.as_deref(),
                                fetched.info.avatar_url.as_deref(),
                                fetched.avatar_file.as_deref(),
                            )
                        });
                        if let Err(e) = applied {
                            tracing::warn!("could not store the new account's info: {e}");
                        }
                    }
                }
                Err(e) => tracing::debug!("account info of the new profile unavailable: {e}"),
            }
        }

        if let Err(e) = self.switch_profile(&profile.id).await {
            // Plan: a failed add leaves nothing behind (the profile is not
            // active, so removing it is allowed).
            let removed = store.with_mut(|s| {
                reader::profile_manage::remove_profile(s, &profile.id, |server_id| {
                    let _ = ::server::ytmusic::isolated_profile::delete_profile(server_id);
                })
            });
            if let Err(re) = removed {
                tracing::warn!("could not roll back the new profile: {re}");
            }
            return Err(e);
        }
        Ok(AddOutcome::Added(profile.id))
    }

    /// Open the "Add account" sign-in dialog (toast instead when a switch is
    /// running or profiles are unavailable).
    pub fn open_add_account(self) {
        if let Err(e) = self.ensure_idle() {
            self.toast.show(i18n::t_with(
                "profile_add_failed",
                &[("error", e.to_string())],
            ));
            return;
        }
        let mut open = self.add_account_open;
        open.set(true);
    }

    fn ensure_idle(self) -> Result<(), ProfileActionError> {
        if *self.switching.peek() || !*self.initial_load_done.peek() {
            return Err(ProfileActionError::Busy);
        }
        if !self.profile_store.peek().is_initialised() {
            return Err(ProfileActionError::Unavailable);
        }
        Ok(())
    }

    /// Fetch the active profile's YouTube name and avatar if they are missing
    /// or stale (placeholder name, no avatar, avatar older than a week). Never
    /// blocks and never fails loudly: without it the UI shows initials.
    pub fn refresh_active_account(self) {
        // A local profile that just got a YouTube server in Settings becomes an
        // account profile first (switcher/settings read `yt_server_id`).
        // Skipped while a switch runs: its store copy would overwrite this.
        if !*self.switching.peek() {
            let (active, stale) = {
                let store = self.profile_store.peek();
                let wanted = profile_boot::yt_account_server_id(&self.config.peek());
                let stale = store.is_initialised()
                    && store.active().is_some_and(|p| p.yt_server_id != wanted);
                (store.active_id().to_string(), stale)
            };
            if stale {
                let config = self.config.peek().clone();
                let mut store = self.profile_store;
                if let Err(e) =
                    store.with_mut(|s| profile_boot::sync_yt_server_id(s, &active, &config))
                {
                    tracing::warn!("could not link the YouTube account to the profile: {e}");
                }
            }
        }
        let (id, dir, cookies) = {
            let store = self.profile_store.peek();
            let Some(profile) = store.active() else {
                return;
            };
            if !profile_boot::account_refresh_due(&store, &profile.id, SystemTime::now()) {
                return;
            }
            let Some(paths) = store.paths(&profile.id) else {
                return;
            };
            let Some(cookies) = yt_cookies(&self.config.peek()) else {
                return;
            };
            (profile.id.clone(), paths.dir, cookies)
        };
        dioxus::core::spawn_forever(async move {
            let fetched = match ::server::ytmusic::account::fetch_account(&cookies, &dir).await {
                Ok(fetched) => fetched,
                Err(e) => {
                    tracing::debug!("account refresh for profile {id} skipped: {e}");
                    return;
                }
            };
            if let Some(e) = &fetched.avatar_error {
                tracing::debug!("avatar of profile {id} not stored: {e}");
            }
            // A switch clones the store and later writes its copy back; an
            // update made in between would be lost. The next activation
            // retries, so just drop this one.
            if *self.switching.peek() {
                return;
            }
            let mut store = self.profile_store;
            let applied = store.with_mut(|s| {
                profile_boot::apply_account_info(
                    s,
                    &id,
                    fetched.info.name.as_deref(),
                    fetched.info.avatar_url.as_deref(),
                    fetched.avatar_file.as_deref(),
                )
            });
            if let Err(e) = applied {
                tracing::warn!("could not store the account info of profile {id}: {e}");
            }
        });
    }
}

/// Result of [`ProfileSwitchCtx::add_account`].
enum AddOutcome {
    /// A new profile was created (its id) and is now active.
    Added(String),
    /// The account already is this profile.
    AlreadyPresent(String),
}

/// The YouTube cookie header of the active server, if it is a cookie session.
fn yt_cookies(config: &AppConfig) -> Option<String> {
    let server = config.server.as_ref()?;
    if server.service != MusicService::YtMusic {
        return None;
    }
    server
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The live queue as it would be persisted (paused: exact position).
fn queue_snapshot(ctrl: &PlayerController) -> Option<PersistedQueueState> {
    let queue = ctrl.queue.peek();
    let shuffle_order = ctrl.shuffle_order.peek();
    crate::build_queue_state_snapshot(
        &queue,
        *ctrl.current_queue_index.peek(),
        *ctrl.current_song_progress.peek(),
        false,
        &shuffle_order,
        *ctrl.shuffle.peek(),
    )
}

/// The account switcher wired to the app: profile list from the store, switch
/// through [`ProfileSwitchCtx`], "Manage profiles" opens Settings. Renders
/// nothing while profiles are unavailable (legacy mode).
///
/// Drop it in wherever the avatar button belongs; it needs the context that
/// `App` provides.
#[component]
pub fn ProfileSwitcherHost(#[props(default = false)] compact: bool) -> Element {
    let ctx = use_context::<ProfileSwitchCtx>();
    let store = ctx.profile_store;

    // Rows with avatars: reads small files, so off the render path. Until it
    // is done (or if it lags a rename) the cheap rows without avatars show.
    let avatar_rows = use_resource(move || {
        let snapshot = store.read().clone();
        async move {
            tokio::task::spawn_blocking(move || profile_options(&snapshot))
                .await
                .ok()
        }
    });

    let current = store.read();
    if !current.is_initialised() {
        return rsx! {};
    }
    let options = match &*avatar_rows.read() {
        Some(Some(rows))
            if rows.len() == current.list().len()
                && rows
                    .iter()
                    .zip(current.list())
                    .all(|(row, p)| row.id == p.id && row.name == p.name) =>
        {
            rows.clone()
        }
        _ => profile_options_without_avatars(&current),
    };
    let active_id = current.active_id().to_string();
    drop(current);
    let switching = *ctx.switching.read() || !*ctx.initial_load_done.read();

    rsx! {
        ProfileSwitcher {
            profiles: options,
            active_id,
            switching,
            compact,
            on_switch: move |id: String| ctx.begin_switch(id),
            on_add_account: move |_| ctx.open_add_account(),
            on_manage: move |_| {
                pages::settings_profiles::request_scroll_to_profiles();
                let mut route = ctx.ui.current_route;
                route.set(Route::Settings);
            },
        }
    }
}

/// The "Add account" sign-in dialog. Mounted once at the top of `App`
/// (a fixed overlay inside the title bar would be clipped by its
/// `backdrop-filter`); the switcher menu only opens it.
#[component]
pub fn AddAccountHost() -> Element {
    let ctx = use_context::<ProfileSwitchCtx>();
    let mut open = ctx.add_account_open;
    if !*open.read() {
        return rsx! {};
    }
    rsx! {
        AddAccountPopup {
            on_result: move |result: Option<String>| {
                open.set(false);
                match result {
                    Some(cookies) => ctx.begin_add_account(cookies),
                    None => ctx.toast.show(i18n::t("profile_signin_cancelled")),
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with_server(service: MusicService, token: Option<&str>) -> AppConfig {
        let mut server = config::MusicServer::new_with_service(
            "s".into(),
            "https://music.youtube.com".into(),
            service,
        );
        server.access_token = token.map(str::to_string);
        AppConfig {
            server: Some(server),
            ..AppConfig::default()
        }
    }

    #[test]
    fn cookies_come_from_the_active_youtube_server_only() {
        let yt = config_with_server(MusicService::YtMusic, Some(" SAPISID=x "));
        assert_eq!(yt_cookies(&yt).as_deref(), Some("SAPISID=x"));
        assert_eq!(
            yt_cookies(&config_with_server(MusicService::YtMusic, Some("  "))),
            None
        );
        assert_eq!(
            yt_cookies(&config_with_server(MusicService::YtMusic, None)),
            None
        );
        assert_eq!(
            yt_cookies(&config_with_server(MusicService::Jellyfin, Some("tok"))),
            None
        );
        assert_eq!(yt_cookies(&AppConfig::default()), None);
    }
}
