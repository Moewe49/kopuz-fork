//! WebView2 memory hints (Windows; no-ops elsewhere).
//!
//! * The main window's WebView asks for the low memory target while the window
//!   is hidden in the tray or minimized (Microsoft's recommended pattern; scripts
//!   and playback keep running, the engine drops caches / pages out).
//! * A little later it is told that it is out of sight (`IsVisible = false`):
//!   WebView2 does not notice by itself and would keep composing frames. The
//!   page turns `hidden`, scripts keep running.
//! * The main WebView2 environment is handed to the PoToken minter so it joins
//!   the app's browser + GPU processes instead of starting a second full
//!   WebView2 instance (~230 MB measured).

use crate::mem_policy::HiddenTracker;
use dioxus::desktop::tao::window::Window;
use dioxus::desktop::wry::WebView;
use std::sync::Arc;

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use dioxus::desktop::wry::WebViewExtWindows;
    use std::cell::RefCell;
    use std::time::Instant;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC, ICoreWebView2, ICoreWebView2_19, ICoreWebView2Controller, ICoreWebView2Environment,
    };
    use windows_core::Interface;

    struct Main {
        core: ICoreWebView2,
        controller: ICoreWebView2Controller,
        env: ICoreWebView2Environment,
        window: Arc<Window>,
        tracker: HiddenTracker,
        /// What the controller was last told.
        shown: bool,
    }

    thread_local! {
        static MAIN: RefCell<Option<Main>> = const { RefCell::new(None) };
    }

    pub fn register_main(webview: &WebView, window: Arc<Window>) {
        MAIN.with(|m| {
            *m.borrow_mut() = Some(Main {
                core: webview.webview(),
                controller: webview.controller(),
                env: webview.environment(),
                window,
                tracker: HiddenTracker::default(),
                shown: true,
            });
        });
    }

    pub fn main_environment() -> Option<ICoreWebView2Environment> {
        MAIN.with(|m| m.borrow().as_ref().map(|m| m.env.clone()))
    }

    pub fn main_visible() -> bool {
        MAIN.with(|m| {
            m.borrow()
                .as_ref()
                .is_none_or(|m| m.window.is_visible() && !m.window.is_minimized())
        })
    }

    fn set_low_core(core: &ICoreWebView2, low: bool) {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // ICoreWebView2_19 needs runtime 1.0.1823+ (2023); older runtimes just
        // don't get the hint.
        match core.cast::<ICoreWebView2_19>() {
            Ok(c) => {
                // SAFETY: `c` is a live COM interface obtained by `cast` on the
                // main thread; the call takes a plain enum value.
                if let Err(e) = unsafe { c.SetMemoryUsageTargetLevel(level) } {
                    tracing::debug!("[webview-mem] SetMemoryUsageTargetLevel failed: {e}");
                }
            }
            Err(e) => tracing::debug!("[webview-mem] runtime without memory target API: {e}"),
        }
    }

    pub fn set_low(webview: &WebView, low: bool) {
        set_low_core(&webview.webview(), low);
    }

    pub fn pump() {
        MAIN.with(|m| {
            let mut guard = m.borrow_mut();
            let Some(main) = guard.as_mut() else {
                return;
            };
            let visible = main.window.is_visible() && !main.window.is_minimized();
            utils::ui_visibility::set(visible);
            let now = Instant::now();
            if let Some(low) = main.tracker.step(visible, now) {
                tracing::info!(
                    "[webview-mem] main window memory target: {}",
                    if low { "low" } else { "normal" }
                );
                set_low_core(&main.core, low);
                // Give the engine until the next tick to free its GPU memory
                // before the page may go off.
                if low {
                    return;
                }
            }
            // Runs for every event, so a restore shows the page in the same
            // loop iteration.
            let shown = main.tracker.page_shown(now);
            if shown != main.shown {
                main.shown = shown;
                // SAFETY: the controller is a live COM interface of the main
                // window's WebView, used on the thread that created it.
                if let Err(e) = unsafe { main.controller.SetIsVisible(shown) } {
                    tracing::debug!("[webview-mem] SetIsVisible failed: {e}");
                } else if shown && main.window.is_focused() {
                    // The window took focus before this ran, while the page was
                    // still invisible, so WebView2 may not have taken it over:
                    // keyboard shortcuts would wait for a click.
                    // SAFETY: as above.
                    let _ = unsafe {
                        main.controller
                            .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
                    };
                }
            }
        });
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::*;

    pub fn register_main(_webview: &WebView, _window: Arc<Window>) {
        let _ = HiddenTracker::default();
    }
    pub fn main_visible() -> bool {
        true
    }
    pub fn set_low(_webview: &WebView, _low: bool) {}
    pub fn pump() {}
}

pub use imp::*;
