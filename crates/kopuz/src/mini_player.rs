//! Mini player: a small always-on-top second window (desktop only).
//!
//! It is a second Dioxus `VirtualDom` that runs on the same UI thread as the
//! main app, so the player controller's signals can be handed to it directly:
//! the mini window only *reads* them (title, artist, cover, progress, play
//! state) and re-renders when the main window's player task writes them.
//! Button presses are not executed here — controller methods spawn tasks and
//! look up contexts that only exist in the main app's runtime — they are sent
//! over a channel to the main window, which runs them (see `desktop_shell`).

use crate::desktop_shell::ShellCommand;
use dioxus::desktop::{Config, LogicalPosition, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use tokio::sync::mpsc::UnboundedSender;

pub const MINI_WIDTH: f64 = 340.0;
pub const MINI_HEIGHT: f64 = 110.0;
/// Distance kept from the screen edges when the window first appears.
const SCREEN_MARGIN: f64 = 24.0;
const TASKBAR_ALLOWANCE: f64 = 48.0;

const MINI_CSS: &str = r#"
html,body{margin:0;padding:0;background:#0d0d12;overflow:hidden;
  font-family:system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;color:#f4f4f5;
  -webkit-user-select:none;user-select:none;cursor:default}
.mini{box-sizing:border-box;width:100vw;height:100vh;display:flex;align-items:center;gap:12px;
  padding:10px 12px 12px;border:1px solid rgba(255,255,255,.12);
  background:linear-gradient(135deg,#17171f,#0d0d12);position:relative}
.mini .cover{width:84px;height:84px;border-radius:8px;flex:none;overflow:hidden;background:#24242e;
  display:flex;align-items:center;justify-content:center;font-size:30px;color:rgba(255,255,255,.25)}
.mini .cover img{width:100%;height:100%;object-fit:cover;pointer-events:none}
.mini .body{flex:1;min-width:0;display:flex;flex-direction:column;gap:2px}
.mini .title{font-size:14px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.mini .artist{font-size:12px;color:rgba(255,255,255,.6);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.mini .controls{display:flex;align-items:center;gap:4px;margin-top:6px}
.mini button{all:unset;box-sizing:border-box;width:30px;height:30px;border-radius:50%;display:flex;
  align-items:center;justify-content:center;cursor:pointer;color:rgba(255,255,255,.8);
  transition:background .12s,color .12s,transform .08s}
.mini button:hover{background:rgba(255,255,255,.12);color:#fff}
.mini button:active{transform:scale(.92)}
.mini button:focus-visible{outline:2px solid #818cf8;outline-offset:1px}
.mini button.play{width:36px;height:36px;background:#f4f4f5;color:#0d0d12}
.mini button.play:hover{background:#fff}
.mini svg{width:16px;height:16px;fill:currentColor}
.mini .play svg{width:18px;height:18px}
.mini .spacer{flex:1}
.mini .corner{position:absolute;top:4px;right:4px;display:flex;gap:0}
.mini .corner button{width:22px;height:22px;color:rgba(255,255,255,.45)}
.mini .corner svg{width:11px;height:11px}
.mini .bar{position:absolute;left:0;right:0;bottom:0;height:3px;background:rgba(255,255,255,.12)}
.mini .bar>div{height:100%;background:#818cf8}
"#;

#[derive(Clone)]
struct MiniProps {
    ctrl: PlayerController,
    tx: UnboundedSender<ShellCommand>,
}

impl PartialEq for MiniProps {
    // The root component is never re-rendered by a parent.
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Tells the main window when this one goes away, however that happens (the
/// close button, the taskbar, the main window quitting): the `VirtualDom` is
/// dropped with the window, which drops this guard.
struct ClosedGuard(UnboundedSender<ShellCommand>);

impl Drop for ClosedGuard {
    fn drop(&mut self) {
        let _ = self.0.send(ShellCommand::MiniClosed);
    }
}

/// Builds the mini window's DOM and desktop config, ready for
/// `DesktopContext::new_window`.
pub fn build(
    ctrl: PlayerController,
    tx: UnboundedSender<ShellCommand>,
    always_on_top: bool,
    anchor: &dioxus::desktop::tao::window::Window,
) -> (VirtualDom, Config) {
    let dom = VirtualDom::new_with_props(MiniPlayer, MiniProps { ctrl, tx });

    let mut window = WindowBuilder::new()
        .with_title("Kopuz")
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top(always_on_top)
        .with_inner_size(LogicalSize::new(MINI_WIDTH, MINI_HEIGHT));
    if let Some(pos) = initial_position(anchor) {
        window = window.with_position(pos);
    }
    if let Some(icon) = crate::build_window_icon() {
        window = window.with_window_icon(Some(icon));
    }

    let cfg = Config::new()
        .with_window(window)
        // Same profile dir as the main window, or WebView2 starts a second
        // instance (own browser + GPU process) just for the mini player.
        .with_data_directory(crate::webview_data_dir())
        .with_menu(None)
        .with_disable_context_menu(true)
        .with_background_color((13, 13, 18, 255))
        // The edit-ack fix keeps the mini player from freezing while it draws
        // no frames (see `EDIT_ACK_FILTER`).
        .with_custom_head(format!(
            "<style>{MINI_CSS}</style>{}",
            crate::EDIT_ACK_FILTER
        ))
        // Local covers are served through the app's own `artwork` protocol,
        // which every webview has to register for itself.
        .with_asynchronous_custom_protocol("artwork", crate::artwork_protocol);
    // Must match the main window's arguments: same profile dir, same options.
    #[cfg(target_os = "windows")]
    let cfg = cfg.with_windows_browser_args(crate::webview2_browser_args());
    (dom, cfg)
}

/// Bottom-right corner of the monitor the main window is on.
fn initial_position(anchor: &dioxus::desktop::tao::window::Window) -> Option<LogicalPosition<f64>> {
    let monitor = anchor.current_monitor()?;
    let scale = monitor.scale_factor();
    let size = monitor.size().to_logical::<f64>(scale);
    let origin = monitor.position().to_logical::<f64>(scale);
    Some(LogicalPosition::new(
        origin.x + (size.width - MINI_WIDTH - SCREEN_MARGIN).max(0.0),
        origin.y + (size.height - MINI_HEIGHT - SCREEN_MARGIN - TASKBAR_ALLOWANCE).max(0.0),
    ))
}

fn percent(progress: u64, duration: u64) -> f64 {
    if duration == 0 {
        0.0
    } else {
        ((progress as f64 / duration as f64) * 100.0).clamp(0.0, 100.0)
    }
}

#[component]
fn MiniPlayer(props: MiniProps) -> Element {
    let ctrl = props.ctrl;
    let tx = props.tx;
    let _closed = use_hook({
        let tx = tx.clone();
        move || std::rc::Rc::new(ClosedGuard(tx))
    });
    let send = use_callback(move |cmd: ShellCommand| {
        let _ = tx.send(cmd);
    });

    let title = ctrl.current_song_title.read().clone();
    let artist = ctrl.current_song_artist.read().clone();
    let cover = ctrl.current_song_cover_url.read().clone();
    let playing = *ctrl.is_playing.read();
    let pct = percent(
        *ctrl.current_song_progress.read(),
        *ctrl.current_song_duration.read(),
    );
    let play_label = if playing {
        i18n::t("player_pause")
    } else {
        i18n::t("play")
    };

    rsx! {
        div {
            class: "mini",
            // Anywhere that is not a button drags the borderless window.
            onmousedown: move |_| dioxus::desktop::window().drag(),
            div { class: "cover",
                if cover.is_empty() {
                    "♪"
                } else {
                    img { src: "{cover}", alt: "" }
                }
            }
            div { class: "body",
                div { class: "title", title: "{title}", "{title}" }
                div { class: "artist", title: "{artist}", "{artist}" }
                div { class: "controls",
                    button {
                        title: i18n::t("player_previous"),
                        "aria-label": i18n::t("player_previous"),
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| send.call(ShellCommand::Prev),
                        svg { view_box: "0 0 24 24", path { d: "M6 6h2v12H6zM9.5 12 18 18V6z" } }
                    }
                    button {
                        class: "play",
                        title: "{play_label}",
                        "aria-label": "{play_label}",
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| send.call(ShellCommand::TogglePlay),
                        svg { view_box: "0 0 24 24",
                            if playing {
                                path { d: "M6 5h4v14H6zM14 5h4v14h-4z" }
                            } else {
                                path { d: "M8 5v14l11-7z" }
                            }
                        }
                    }
                    button {
                        title: i18n::t("player_next"),
                        "aria-label": i18n::t("player_next"),
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| send.call(ShellCommand::Next),
                        svg { view_box: "0 0 24 24", path { d: "M16 6h2v12h-2zM6 18l8.5-6L6 6z" } }
                    }
                }
            }
            div { class: "corner",
                button {
                    title: i18n::t("mini_player_expand"),
                    "aria-label": i18n::t("mini_player_expand"),
                    onmousedown: move |e| e.stop_propagation(),
                    onclick: move |_| send.call(ShellCommand::ExpandMain),
                    svg { view_box: "0 0 24 24",
                        path { d: "M14 3h7v7h-2V6.4l-5.3 5.3-1.4-1.4L17.6 5H14zM5 5h5v2H7v10h10v-3h2v5H5z" }
                    }
                }
                button {
                    title: i18n::t("close"),
                    "aria-label": i18n::t("close"),
                    onmousedown: move |e| e.stop_propagation(),
                    onclick: move |_| send.call(ShellCommand::CloseMini),
                    svg { view_box: "0 0 24 24",
                        path { d: "M6.4 5 12 10.6 17.6 5 19 6.4 13.4 12 19 17.6 17.6 19 12 13.4 6.4 19 5 17.6 10.6 12 5 6.4z" }
                    }
                }
            }
            div { class: "bar", div { style: "width:{pct}%" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn percent_handles_zero_duration_and_overshoot() {
        assert_eq!(percent(10, 0), 0.0);
        assert_eq!(percent(50, 200), 25.0);
        assert_eq!(percent(300, 200), 100.0);
    }
}
