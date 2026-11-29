//! Remember the window size and maximized state across restarts (desktop).
//!
//! Resize events only update an in-memory snapshot; the config file is written
//! once, when the window goes away, so dragging the window edge never hits disk.

use dioxus::desktop::tao::dpi::LogicalSize;
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::tao::window::Window;
use std::sync::Mutex;

const MIN_DIM: f64 = 600.0;
const MAX_DIM: f64 = 8000.0;
pub const DEFAULT_SIZE: (f64, f64) = (1350.0, 800.0);

#[derive(Clone, Copy, Default)]
struct Snapshot {
    size: Option<(f64, f64)>,
    maximized: bool,
    dirty: bool,
}

static SNAPSHOT: Mutex<Snapshot> = Mutex::new(Snapshot {
    size: None,
    maximized: false,
    dirty: false,
});

/// A stored dimension is only trusted when finite; absurd values are clamped.
fn sanitize_dim(v: f64) -> Option<f64> {
    v.is_finite().then(|| v.clamp(MIN_DIM, MAX_DIM))
}

/// The size to open with: the saved one when both sides are valid, else the default.
pub fn initial_size(cfg: &config::AppConfig) -> (f64, f64) {
    match (
        cfg.window_width.and_then(sanitize_dim),
        cfg.window_height.and_then(sanitize_dim),
    ) {
        (Some(w), Some(h)) => (w, h),
        _ => DEFAULT_SIZE,
    }
}

fn config_file() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("com", "temidaradev", "kopuz")
        .map(|d| d.config_dir().join("config.json"))
}

/// Config as stored on disk, if present and parseable. Deliberately not
/// `AppConfig::load`, which falls back to defaults — saving those back would
/// wipe the user's settings.
fn read_config() -> Option<config::AppConfig> {
    let text = std::fs::read_to_string(config_file()?).ok()?;
    serde_json::from_str(&text).ok()
}

/// Saved state for the WindowBuilder: (size, maximized).
pub fn saved_state() -> ((f64, f64), bool) {
    match read_config() {
        Some(cfg) => (initial_size(&cfg), cfg.window_maximized),
        None => (DEFAULT_SIZE, false),
    }
}

fn lock() -> std::sync::MutexGuard<'static, Snapshot> {
    SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner())
}

fn record(window: &Window) {
    // Minimized windows report a 0x0 client area; fullscreen is transient.
    if window.is_minimized() || window.fullscreen().is_some() {
        return;
    }
    let maximized = window.is_maximized();
    let size = (!maximized).then(|| {
        let s: LogicalSize<f64> = window.inner_size().to_logical(window.scale_factor());
        (s.width, s.height)
    });
    let mut snap = lock();
    snap.maximized = maximized;
    // While maximized keep the last normal size, so un-maximizing next launch
    // still has something sensible to go back to.
    if let Some(size) = size {
        snap.size = Some(size);
    }
    snap.dirty = true;
}

/// Copy the recorded window state onto a config that is about to be saved, so
/// a regular settings save can never revert it to the value loaded at startup.
pub fn overlay(cfg: &mut config::AppConfig) {
    let snap = *lock();
    if !snap.dirty {
        return;
    }
    if let Some((w, h)) = snap.size {
        cfg.window_width = Some(w);
        cfg.window_height = Some(h);
    }
    cfg.window_maximized = snap.maximized;
}

fn flush() {
    {
        let mut snap = lock();
        if !snap.dirty {
            return;
        }
        snap.dirty = false;
    }
    let (Some(path), Some(mut cfg)) = (config_file(), read_config()) else {
        return;
    };
    overlay(&mut cfg);
    if let Err(e) = cfg.save(&path) {
        tracing::warn!("could not save window state: {e}");
    }
}

/// For `use_wry_event_handler` inside the app: track size/maximized changes.
pub fn track<T: 'static>(window: &Window, event: &Event<'_, T>) {
    if let Event::WindowEvent {
        window_id,
        event: WindowEvent::Resized(_),
        ..
    } = event
        && *window_id == window.id()
    {
        record(window);
    }
}

/// For the global event handler, which outlives the app's components: write the
/// recorded state out once the window is closing.
pub fn flush_on_close<T: 'static>(event: &Event<'_, T>) {
    match event {
        Event::WindowEvent {
            event: WindowEvent::CloseRequested | WindowEvent::Destroyed,
            ..
        }
        | Event::LoopDestroyed => flush(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_clamps_and_rejects_non_finite() {
        assert_eq!(sanitize_dim(100.0), Some(MIN_DIM));
        assert_eq!(sanitize_dim(99999.0), Some(MAX_DIM));
        assert_eq!(sanitize_dim(f64::NAN), None);
        assert_eq!(sanitize_dim(1200.0), Some(1200.0));
    }

    #[test]
    fn initial_size_falls_back_to_default() {
        let mut cfg = config::AppConfig::default();
        assert_eq!(initial_size(&cfg), DEFAULT_SIZE);
        cfg.window_width = Some(1000.0);
        assert_eq!(initial_size(&cfg), DEFAULT_SIZE);
        cfg.window_height = Some(700.0);
        assert_eq!(initial_size(&cfg), (1000.0, 700.0));
    }
}
