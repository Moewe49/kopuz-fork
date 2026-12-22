#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{
    SystemEvent, init, refresh_now_playing, set_background_handler, set_tokio_waker,
    update_now_playing, wake_run_loop,
};

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::{SystemEvent, poll_event, update_now_playing, update_position};

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub use windows::{SystemEvent, init, poll_event, update_now_playing, wait_event};

#[cfg(target_os = "android")]
mod android;

#[cfg(target_os = "android")]
pub use android::{
    ExoEvent, SystemEvent, exo_clear, exo_error_queued, exo_event_ready, exo_next, exo_pause,
    exo_play, exo_position, exo_prev, exo_replace_upcoming, exo_resume, exo_seek,
    exo_set_crossfade, exo_set_pause_at_end, exo_set_upcoming, exo_set_volume, exo_stop,
    exo_trim_upcoming_from, get_android_music_dir, get_files_dir, init, install_apk,
    move_task_to_back, peek_exo_ui, request_permissions, set_background_handler, show_output_switcher, stop_session,
    take_back_pressed, take_exo_events, ui_visible, update_now_playing, wake_run_loop,
};

#[cfg(not(target_os = "android"))]
pub fn request_permissions() {}

/// Desktop windows keep their WebView running when hidden.
#[cfg(not(target_os = "android"))]
pub fn ui_visible() -> bool {
    true
}

#[cfg(not(target_os = "android"))]
pub fn get_android_music_dir() -> Option<String> {
    None
}

// --- In-app YouTube sign-in (Android WebView) -----------------------------------
// A phone has no managed desktop browser to drive over CDP, so on Android we host
// our own WebView (see android-src/.../YtLogin.kt) for the one-time Google/YT
// sign-in and read the cookies out of Android's CookieManager. The captured jar
// feeds the same `persist_yt_session` path the desktop browser-login uses.
use std::sync::Mutex;

static YT_LOGIN_RESULT: Mutex<Option<String>> = Mutex::new(None);

/// Desktop: what [`start_yt_login`] / [`start_yt_login_fresh`] asked the app's
/// event-loop pump to do on its next tick (the WebView must be created on the
/// main/event-loop thread, which this crate can't reach directly). Android
/// launches its dialog inline instead, so it doesn't use this.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
static YT_LOGIN_REQUEST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
const LOGIN_REQ_NONE: u8 = 0;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
const LOGIN_REQ_PERSISTENT: u8 = 1;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
const LOGIN_REQ_FRESH: u8 = 2;
/// Desktop: the sign-in window should be closed without a result.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
static YT_LOGIN_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Begin the in-app YouTube sign-in. This opens a real Google/YT sign-in in an
/// in-app WebView — no external browser to install, no F12/cookie-paste — and
/// the captured session feeds the same `persist_yt_session` path as every other
/// method. On Android it opens the WebView dialog inline; on desktop it raises a
/// flag the app's event-loop pump acts on (see `kopuz::yt_webview_login`). Poll
/// [`take_yt_login_result`] for the captured cookies either way.
pub fn start_yt_login() {
    start_yt_login_with(false, None);
}

/// Like [`start_yt_login`], but the desktop WebView keeps its (persistent) sign-in
/// in the directory `dir_name` (one plain path component under the login cache,
/// one per profile), so a second profile does not start out signed in with the
/// Google session of the first. `None` = the pre-profiles shared directory.
pub fn start_yt_login_in(dir_name: Option<String>) {
    start_yt_login_with(false, dir_name);
}

/// Like [`start_yt_login`], but the desktop WebView gets a brand-new, empty
/// profile directory that is deleted again afterwards, so nobody who is already
/// signed in on this machine is signed in silently (adding a second account).
/// On Android every sign-in starts from a signed-out WebView (its cookie jar is
/// process-wide), so this is the same there as [`start_yt_login`].
pub fn start_yt_login_fresh() {
    start_yt_login_with(true, None);
}

/// Desktop: directory name of the persistent sign-in profile the next
/// [`start_yt_login_in`] asked for (see [`take_yt_login_dir`]).
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
static YT_LOGIN_DIR: Mutex<Option<String>> = Mutex::new(None);

/// Desktop event-loop pump: the persistent sign-in directory name requested
/// together with the pending [`take_yt_login_want`], if any.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub fn take_yt_login_dir() -> Option<String> {
    YT_LOGIN_DIR.lock().ok().and_then(|mut d| d.take())
}

fn start_yt_login_with(fresh: bool, dir_name: Option<String>) {
    if let Ok(mut slot) = YT_LOGIN_RESULT.lock() {
        *slot = None;
    }
    #[cfg(target_os = "android")]
    {
        // The WebView jar is global to the app, so every Android sign-in starts
        // signed out (`dir_name` is a desktop-only per-profile directory).
        let _ = (fresh, dir_name);
        android::launch_login(true);
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    {
        if let Ok(mut slot) = YT_LOGIN_DIR.lock() {
            *slot = dir_name;
        }
        YT_LOGIN_CANCEL.store(false, std::sync::atomic::Ordering::Relaxed);
        let request = if fresh {
            LOGIN_REQ_FRESH
        } else {
            LOGIN_REQ_PERSISTENT
        };
        YT_LOGIN_REQUEST.store(request, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
    let _ = (fresh, dir_name);
}

/// Close an open sign-in window (or drop a request not yet acted on) without
/// producing a result. No-op off desktop.
pub fn cancel_yt_login() {
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    {
        YT_LOGIN_REQUEST.store(LOGIN_REQ_NONE, std::sync::atomic::Ordering::Relaxed);
        YT_LOGIN_CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Desktop event-loop pump: `Some(fresh)` once per [`start_yt_login`] /
/// [`start_yt_login_fresh`], the signal to stand up the in-app sign-in WebView.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub fn take_yt_login_want() -> Option<bool> {
    match YT_LOGIN_REQUEST.swap(LOGIN_REQ_NONE, std::sync::atomic::Ordering::Relaxed) {
        LOGIN_REQ_PERSISTENT => Some(false),
        LOGIN_REQ_FRESH => Some(true),
        _ => None,
    }
}

/// Desktop event-loop pump: `true` once per [`cancel_yt_login`].
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub fn take_yt_login_cancel() -> bool {
    YT_LOGIN_CANCEL.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Poll the in-app sign-in result: `None` while the user is still signing in,
/// `Some(cookies)` once captured, or `Some("")` if they backed out.
pub fn take_yt_login_result() -> Option<String> {
    YT_LOGIN_RESULT.lock().ok().and_then(|mut s| s.take())
}

/// Freshly-rotated cookie jar from the headless keepalive (Android `YtRefresh`),
/// waiting for the app to adopt it as the active session.
static YT_REFRESHED_COOKIES: Mutex<Option<String>> = Mutex::new(None);

/// Start (or nudge) the background cookie keepalive: a signed-in
/// music.youtube.com that reloads itself periodically so YouTube rotates the
/// session cookies, then re-pulls them — the app then adopts the fresh jar via
/// [`take_yt_refreshed_cookies`]. This is what makes "sign in once, stays valid
/// for days" work on a phone. On Android it drives the offscreen `YtRefresh`
/// WebView; desktop keeps the session fresh through the managed-browser refresh
/// and the HTTP keepalive instead, so this is a no-op there.
pub fn start_yt_cookie_refresh() {
    #[cfg(target_os = "android")]
    android::launch_refresh();
}

/// Android: the process-wide WebView cookie jar holds another profile's login.
/// Replace its content with `cookies` (the active profile's own cookie header;
/// `""` = just empty it) and make the keepalive WebView re-pull. No-op elsewhere.
pub fn restore_yt_jar(cookies: &str) {
    #[cfg(target_os = "android")]
    android::restore_jar(cookies);
    #[cfg(not(target_os = "android"))]
    let _ = cookies;
}

/// Deliver a freshly-rotated cookie jar (Android JNI → here).
#[cfg(target_os = "android")]
pub(crate) fn set_yt_refreshed_cookies(cookies: String) {
    if let Ok(mut slot) = YT_REFRESHED_COOKIES.lock() {
        *slot = Some(cookies);
    }
}

/// Poll the latest keepalive-refreshed cookie jar (or `None`). The app persists
/// it as the active YT session so subsequent requests use the fresh cookies.
pub fn take_yt_refreshed_cookies() -> Option<String> {
    YT_REFRESHED_COOKIES.lock().ok().and_then(|mut s| s.take())
}

/// Delivered when sign-in completes or cancels — from the Android WebView via
/// JNI, or from the desktop in-app WebView pump. `""` means cancelled.
pub fn set_yt_login_result(cookies: String) {
    if let Ok(mut slot) = YT_LOGIN_RESULT.lock() {
        *slot = Some(cookies);
    }
}

// --- Android PoToken minter (headless System WebView) ---------------------------
// On a phone there's no managed desktop browser and no wry minter, so we host an
// offscreen System WebView (PotMinter.kt) that runs the same BgUtils BotGuard JS
// and mints a content PO token per video. The kopuz crate's Android driver wires
// these into `server::ytmusic::botguard`.

/// Stand up the Android BgUtils minter WebView with the shared document-start
/// init `script`, signed in with `cookies` (to skip the consent wall). No-op off
/// Android (desktop uses the wry minter).
pub fn pot_minter_init(script: &str, cookies: &str) {
    #[cfg(target_os = "android")]
    android::pot_minter_init(script, cookies);
    #[cfg(not(target_os = "android"))]
    {
        let _ = (script, cookies);
    }
}

/// Mint a content PO token for `video_id` via the Android WebView minter, and
/// return it together with the `visitor_data` of the session that minted it —
/// the two are only valid as a pair. Errors off Android.
pub async fn mint_pot(video_id: &str) -> Result<(String, String), String> {
    #[cfg(target_os = "android")]
    return android::mint_pot(video_id).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = video_id;
        Err("PoToken minter is Android-only".to_string())
    }
}

// --- Event-driven wakes for the background loops ---------------------------------
// Let the player/back loops sleep on a long interval while idle instead of busy-polling
// at 10Hz, then wake them the instant something happens (media command, track finished,
// back press). notify_one stores one permit, so a wake fired before the loop re-awaits
// is never lost. Compiled for all native targets (systemint is excluded on wasm).
use std::sync::OnceLock;
use tokio::sync::Notify;

fn bg_notify() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

/// Wake the player task loop now (media command or track finished). Sync, any thread.
pub fn bg_wake() {
    bg_notify().notify_one();
}

/// Awaited by the player task loop's adaptive sleep.
pub async fn bg_wait() {
    bg_notify().notified().await;
}

fn back_notify() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

/// Wake the Android back-handling loop now. Sync, any thread.
pub fn back_wake() {
    back_notify().notify_one();
}

/// Awaited by the back-handling loop's adaptive sleep.
pub async fn back_wait() {
    back_notify().notified().await;
}
