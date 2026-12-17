//! In-app anonymous PoToken minter (issue #349).
//!
//! Stands up a hidden `wry` WebView at the music.youtube.com origin (same-origin
//! so BgUtils' WAA `fetch` isn't CORS-blocked), injects BgUtils, and mints
//! content pots on demand — feeding `server::ytmusic::botguard`'s channel. No
//! external binary, no yt-dlp. Desktop (Linux/macOS/Windows): only the webview
//! attach differs per platform (GTK vbox vs raw NSView/HWND); the mint channel
//! is drained from the event-loop tick on the main thread, so there's no
//! platform-specific async runtime.
//!
//! Proven standalone in /tmp/yt-wry-minter. Tricks: same-origin page for the
//! WAA fetch, `trustedTypes.createPolicy` to `new Function` the BotGuard VM
//! past YouTube's CSP, and capturing `BG` at document-start before the page
//! clobbers `window.module`.
//!
//! Memory: the minter is a whole YouTube page, so it is kept small when idle
//! (see `mem_policy`): low WebView2 memory target after a minute without mints,
//! dropped entirely after 15 minutes, rebuilt on the next mint request or when
//! the main window comes back into view. On Windows it joins the main window's
//! WebView2 environment as an InPrivate profile instead of starting a second
//! WebView2 instance with its own browser and GPU process.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};
use dioxus::desktop::tao::event_loop::EventLoopWindowTarget;
use dioxus::desktop::tao::window::{Window, WindowBuilder};
use dioxus::desktop::wry::{WebContext, WebView, WebViewBuilder};
use server::ytmusic::botguard::{self, MintRequest};
use tokio::sync::mpsc;

use crate::mem_policy::{IdleAction, minter_idle_action};
use crate::pot_minter_script::init_script;

#[cfg(target_os = "linux")]
use dioxus::desktop::tao::platform::unix::WindowExtUnix;
#[cfg(target_os = "windows")]
use dioxus::desktop::wry::WebViewBuilderExtWindows;
#[cfg(target_os = "linux")]
use dioxus::desktop::wry::WebViewBuilderExtUnix;

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
                  Chrome/131.0.0.0 Safari/537.36";

/// A freshly built minter gets mint requests only once its page reports the
/// integrity token is negotiated (`{"ready":1}`), or after this long anyway, so
/// a page that never reports ready still answers (with an error) instead of
/// leaving callers to their timeout.
const READY_FALLBACK: Duration = Duration::from_secs(20);

/// Posts `{"ready":1}` once BgUtils is loaded and the integrity token is
/// negotiated; runs after `init_script()` (same retry shape as its pre-warm).
const READY_SCRIPT: &str = r#"
(function ready(n) {
  if (!window.__KOPUZ_BGX || !window.__KOPUZ_BGX.BG || !window.__kopuzEnsureMinter) {
    if (n > 0) setTimeout(function() { ready(n - 1); }, 500);
    return;
  }
  window.__kopuzEnsureMinter().then(
    function() { try { window.ipc.postMessage('{"ready":1}'); } catch (e) {} },
    function() { if (n > 0) setTimeout(function() { ready(n - 1); }, 2000); });
})(40);
"#;

static REQ_ID: AtomicU64 = AtomicU64::new(1);
/// Set by the app when an anonymous YouTube Music server is active; the
/// event-loop handler then installs the minter on the next tick.
static WANT: AtomicBool = AtomicBool::new(false);

/// Called from the app (anon YT Music selected) to request the minter.
pub fn request() {
    WANT.store(true, Ordering::Relaxed);
}

type PotReply = tokio::sync::oneshot::Sender<Result<server::ytmusic::botguard::MintedPot, String>>;
type Pending = Rc<RefCell<HashMap<u64, PotReply>>>;

/// The live minter WebView. Dropped when idle; the request channel outlives it.
struct Minter {
    _window: Window,
    webview: WebView,
    // Non-Windows (and Windows without the main environment): a cookie-isolated
    // profile dir. Signed-in music.youtube.com serves a strict CSP (no
    // `unsafe-eval`) that blocks the BotGuard eval; the ANONYMOUS page keeps
    // `unsafe-eval`, so the minter must NOT inherit the app's YT cookies.
    _web_context: Option<WebContext>,
    pending: Pending,
    ready: Rc<Cell<bool>>,
    built_at: Instant,
    low: bool,
}

thread_local! {
    static STATE: RefCell<Option<Minter>> = const { RefCell::new(None) };
    /// Registered with `botguard` once and kept for the app's lifetime, so
    /// requests made while the WebView is torn down wait in `QUEUE`.
    static RX: RefCell<Option<mpsc::UnboundedReceiver<MintRequest>>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<MintRequest>> = const { RefCell::new(VecDeque::new()) };
    static LAST_ACTIVITY: Cell<Option<Instant>> = const { Cell::new(None) };
    static EVER_BUILT: Cell<bool> = const { Cell::new(false) };
    static MAIN_WAS_VISIBLE: Cell<bool> = const { Cell::new(true) };
}

fn ensure_channel() {
    RX.with(|rx| {
        let mut rx = rx.borrow_mut();
        if rx.is_none() {
            let (tx, new_rx) = mpsc::unbounded_channel::<MintRequest>();
            let _ = botguard::set_minter(tx);
            *rx = Some(new_rx);
        }
    });
}

fn drain_channel() {
    RX.with(|rx| {
        let mut rx = rx.borrow_mut();
        let Some(rx) = rx.as_mut() else {
            return;
        };
        QUEUE.with(|q| {
            let mut q = q.borrow_mut();
            while let Ok(req) = rx.try_recv() {
                q.push_back(req);
            }
            // A caller that already timed out is not worth a rebuild.
            q.retain(|r| !r.reply.is_closed());
        });
    });
}

/// Build the minter WebView when it is wanted and not running: at startup (to
/// pre-warm), when a mint request is waiting, or when the main window has just
/// come back into view (the user is likely about to play something). Called
/// every event-loop tick from `Config::with_custom_event_handler`.
pub fn install_if_wanted<T: 'static>(target: &EventLoopWindowTarget<T>) {
    if !WANT.load(Ordering::Relaxed) {
        return;
    }
    ensure_channel();
    drain_channel();

    let visible = crate::webview_mem::main_visible();
    let just_shown = visible && !MAIN_WAS_VISIBLE.with(|v| v.replace(visible));
    if !visible {
        MAIN_WAS_VISIBLE.with(|v| v.set(false));
    }
    if STATE.with(|s| s.borrow().is_some()) {
        return;
    }
    let queued = QUEUE.with(|q| !q.borrow().is_empty());
    if EVER_BUILT.with(|b| b.get()) && !queued && !just_shown {
        return;
    }
    // On failure nothing is stored, so the next tick tries again (as before).
    if let Some(minter) = build(target) {
        STATE.with(|s| *s.borrow_mut() = Some(minter));
        EVER_BUILT.with(|b| b.set(true));
        LAST_ACTIVITY.with(|a| a.set(Some(Instant::now())));
        tracing::info!("[pot-minter] installed (anon PoToken minting via webview)");
    }
}

fn build<T: 'static>(target: &EventLoopWindowTarget<T>) -> Option<Minter> {
    // Hidden, undecorated, parked off-screen — the webview runs (JS, fetch)
    // regardless of visibility. On Linux wry attaches to the window's GTK vbox
    // container (the generic raw-handle `build` isn't supported here).
    let window = match WindowBuilder::new()
        .with_title("kopuz pot minter")
        .with_inner_size(LogicalSize::new(1.0, 1.0))
        .with_position(LogicalPosition::new(-32000.0, -32000.0))
        .with_decorations(false)
        .with_visible(false)
        .build(target)
    {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("[pot-minter] window build failed: {e}");
            return None;
        }
    };
    let pending: Pending = Rc::new(RefCell::new(HashMap::new()));
    let pending_ipc = pending.clone();
    let ready = Rc::new(Cell::new(false));
    let ready_ipc = ready.clone();

    // Windows: join the main window's WebView2 environment (shared browser + GPU
    // process) as an InPrivate profile — anonymous, no cookies shared with the
    // app's own profile, which is what the separate profile dir below is for.
    #[cfg(target_os = "windows")]
    let shared_env = crate::webview_mem::main_environment();
    #[cfg(not(target_os = "windows"))]
    let shared_env: Option<()> = None;

    // Otherwise a dedicated, cookie-isolated profile dir so the minter loads
    // YouTube ANONYMOUSLY. Signed-in music.youtube.com serves a strict CSP with
    // NO `unsafe-eval`, which blocks the BotGuard `new Function`; anonymous
    // www.youtube.com keeps `unsafe-eval`, so an isolated profile + the www
    // origin is what lets the mint run (combined with the Trusted-Types
    // Function patch in init_script).
    let mut web_context = if shared_env.is_some() {
        None
    } else {
        let profile = std::env::temp_dir().join("kopuz-minter-profile");
        let _ = std::fs::create_dir_all(&profile);
        Some(WebContext::new(Some(profile)))
    };

    let builder = match web_context.as_mut() {
        Some(ctx) => WebViewBuilder::new_with_web_context(ctx),
        None => WebViewBuilder::new(),
    };
    #[cfg(target_os = "windows")]
    let builder = match shared_env {
        Some(env) => builder.with_environment(env).with_incognito(true),
        None => builder,
    };

    let builder = builder
        .with_url("https://www.youtube.com/")
        .with_user_agent(UA)
        .with_initialization_script(&init_script())
        .with_initialization_script(READY_SCRIPT)
        .with_ipc_handler(move |req| {
            let body = req.into_body();
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            if v.get("ready").is_some() {
                if !ready_ipc.replace(true) {
                    tracing::info!("[pot-minter] ready (integrity token negotiated)");
                }
                return;
            }
            let Some(id) = v.get("id").and_then(|i| i.as_u64()) else {
                return;
            };
            let result = match v.get("pot").and_then(|p| p.as_str()) {
                Some(pot) => Ok(server::ytmusic::botguard::MintedPot {
                    pot: pot.to_string(),
                    visitor_data: v
                        .get("vd")
                        .and_then(|d| d.as_str())
                        .filter(|d| !d.is_empty())
                        .map(|d| d.to_string()),
                }),
                None => Err(v
                    .get("err")
                    .and_then(|e| e.as_str())
                    .unwrap_or("mint failed")
                    .to_string()),
            };
            if let Some(reply) = pending_ipc.borrow_mut().remove(&id) {
                let _ = reply.send(result);
            }
        });

    // The only platform-specific bit: Linux wry attaches to the window's GTK
    // vbox; macOS/Windows take the raw NSView/HWND via the generic `build`.
    #[cfg(target_os = "linux")]
    let built = match window.default_vbox() {
        Some(vbox) => builder.build_gtk(vbox),
        None => {
            tracing::error!("[pot-minter] no GTK vbox on window");
            return None;
        }
    };
    #[cfg(not(target_os = "linux"))]
    let built = builder.build(&window);

    let webview = match built {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("[pot-minter] webview build failed: {e}");
            return None;
        }
    };

    Some(Minter {
        _window: window,
        webview,
        _web_context: web_context,
        pending,
        ready,
        built_at: Instant::now(),
        low: false,
    })
}

/// Dispatch queued mint requests once the WebView is ready, and shrink or drop
/// it when idle. Called every event-loop tick from the custom event handler —
/// runs on the main thread on all platforms.
pub fn pump() {
    drain_channel();
    let now = Instant::now();
    STATE.with(|s| {
        let mut guard = s.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };
        // Callers that timed out dropped their receiver; a reply that never
        // arrives would otherwise leave its sender in the map forever.
        state.pending.borrow_mut().retain(|_, reply| !reply.is_closed());

        let ready = state.ready.get() || now.duration_since(state.built_at) >= READY_FALLBACK;
        let queued = QUEUE.with(|q| !q.borrow().is_empty());
        if ready && queued {
            if state.low {
                crate::webview_mem::set_low(&state.webview, false);
                state.low = false;
            }
            QUEUE.with(|q| {
                for req in q.borrow_mut().drain(..) {
                    dispatch(state, req);
                }
            });
            LAST_ACTIVITY.with(|a| a.set(Some(now)));
        }

        let busy = QUEUE.with(|q| !q.borrow().is_empty()) || !state.pending.borrow().is_empty();
        let last = LAST_ACTIVITY.with(|a| a.get()).unwrap_or(state.built_at);
        match minter_idle_action(now.duration_since(last), state.low, busy) {
            IdleAction::Keep => {}
            IdleAction::Low => {
                crate::webview_mem::set_low(&state.webview, true);
                state.low = true;
            }
            IdleAction::Teardown => {
                tracing::info!("[pot-minter] idle, dropping webview (rebuilt on demand)");
                *guard = None;
            }
        }
    });
}

fn dispatch(state: &Minter, req: MintRequest) {
    let id = REQ_ID.fetch_add(1, Ordering::Relaxed);
    state.pending.borrow_mut().insert(id, req.reply);
    let vid: String = req
        .video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let _ = state.webview.evaluate_script(&format!(
        "window.__kopuzMint && window.__kopuzMint('{vid}', {id})"
    ));
}
