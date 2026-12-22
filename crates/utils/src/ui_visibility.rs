//! Whether anyone can see the main window right now.
//!
//! The desktop event loop sets it (`false` while the window is minimized or
//! hidden in the tray). Loops that only feed the screen skip their work then.
//! Playback logic must not depend on it.

use std::sync::atomic::{AtomicBool, Ordering};

static VISIBLE: AtomicBool = AtomicBool::new(true);

pub fn set(visible: bool) {
    VISIBLE.store(visible, Ordering::Relaxed);
}

pub fn visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}
