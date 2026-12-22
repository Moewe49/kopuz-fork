//! Desktop window shell: "close to tray" and the mini player window.
//!
//! One hook, [`use_desktop_shell`], called from the app root. It
//! - provides the [`MiniPlayerHandle`] context the player-bar button uses,
//! - runs the commands sent by the mini window (and the tray) against the
//!   player controller, inside the main app's runtime,
//! - creates the tray icon while `close_to_tray` is on and makes the close
//!   button hide the window instead of quitting.
//!
//! Everything degrades to the normal behaviour when the tray cannot be created
//! (typically Linux without an appindicator library).

use crate::mini_player;
use components::mini_player_button::MiniPlayerHandle;
use config::AppConfig;
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::tao::window::WindowId;
use dioxus::desktop::trayicon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
};
use dioxus::desktop::{
    WindowCloseBehaviour, use_muda_event_handler, use_tray_icon_event_handler,
    use_tray_menu_event_handler,
};
use dioxus::prelude::*;
use hooks::use_player_controller::PlayerController;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tokio::sync::mpsc::unbounded_channel;

/// Everything the mini window and the tray ask the main window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellCommand {
    TogglePlay,
    Next,
    Prev,
    /// Show/hide the main window (tray left click, tray menu).
    ToggleMain,
    /// Bring the main window back and put the mini player away.
    ExpandMain,
    ToggleMini,
    CloseMini,
    /// Sent by the mini window itself when it has gone away.
    MiniClosed,
    Quit,
}

const ID_TOGGLE: &str = "kopuz.tray.toggle";
const ID_PLAY: &str = "kopuz.tray.play";
const ID_NEXT: &str = "kopuz.tray.next";
const ID_PREV: &str = "kopuz.tray.prev";
const ID_MINI: &str = "kopuz.tray.mini";
const ID_QUIT: &str = "kopuz.tray.quit";

/// The command behind a tray menu item; `None` for ids that are not ours.
fn command_for_menu_id(id: &str) -> Option<ShellCommand> {
    Some(match id {
        ID_TOGGLE => ShellCommand::ToggleMain,
        ID_PLAY => ShellCommand::TogglePlay,
        ID_NEXT => ShellCommand::Next,
        ID_PREV => ShellCommand::Prev,
        ID_MINI => ShellCommand::ToggleMini,
        ID_QUIT => ShellCommand::Quit,
        _ => return None,
    })
}

/// Edge length of the tray icon bitmap; the OS scales it to its own size.
const TRAY_ICON_PX: u32 = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MiniState {
    Closed,
    Opening,
    Open(WindowId),
}

/// A live tray icon plus the menu item whose label follows the play state.
struct Tray {
    _icon: TrayIcon,
    play_item: MenuItem,
}

fn tray_icon_image() -> Option<Icon> {
    let image = utils::image_decode::decode_image(include_bytes!("../assets/logo-512.png")).ok()?;
    let image = image
        .resize(
            TRAY_ICON_PX,
            TRAY_ICON_PX,
            image::imageops::FilterType::Lanczos3,
        )
        .into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).ok()
}

fn play_pause_label(is_playing: bool) -> String {
    if is_playing {
        i18n::t("player_pause")
    } else {
        i18n::t("play")
    }
}

/// Builds the tray icon and its menu. `None` (after logging why) when the
/// platform cannot provide one: the Linux appindicator library is loaded at
/// runtime and its absence panics rather than returning an error.
fn create_tray(is_playing: bool) -> Option<Tray> {
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let toggle = MenuItem::with_id(ID_TOGGLE, i18n::t("tray_show_hide"), true, None);
        let play_item = MenuItem::with_id(ID_PLAY, play_pause_label(is_playing), true, None);
        let next = MenuItem::with_id(ID_NEXT, i18n::t("player_next"), true, None);
        let prev = MenuItem::with_id(ID_PREV, i18n::t("player_previous"), true, None);
        let mini = MenuItem::with_id(ID_MINI, i18n::t("mini_player"), true, None);
        let quit = MenuItem::with_id(ID_QUIT, i18n::t("tray_quit"), true, None);
        let separator = PredefinedMenuItem::separator();
        let menu = Menu::new();
        menu.append_items(&[
            &toggle, &separator, &play_item, &prev, &next, &separator, &mini, &separator, &quit,
        ])
        .map_err(|e| e.to_string())?;

        let mut builder = TrayIconBuilder::new()
            .with_tooltip("Kopuz")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false);
        if let Some(icon) = tray_icon_image() {
            builder = builder.with_icon(icon);
        }
        builder
            .build()
            .map(|icon| Tray {
                _icon: icon,
                play_item,
            })
            .map_err(|e| e.to_string())
    }));
    match built {
        Ok(Ok(tray)) => Some(tray),
        Ok(Err(e)) => {
            tracing::warn!("tray icon unavailable, closing quits as usual: {e}");
            None
        }
        Err(_) => {
            tracing::warn!(
                "tray icon unavailable (missing appindicator library?), closing quits as usual"
            );
            None
        }
    }
}

fn toggle_main(win: &dioxus::desktop::tao::window::Window) {
    if win.is_visible() && !win.is_minimized() {
        win.set_visible(false);
    } else {
        show_main(win);
    }
}

fn show_main(win: &dioxus::desktop::tao::window::Window) {
    win.set_visible(true);
    win.set_minimized(false);
    win.set_focus();
}

pub fn use_desktop_shell(ctrl: PlayerController, config: Signal<AppConfig>) {
    let win = dioxus::desktop::use_window();
    let main_id = win.id();
    let mut mini = use_signal(|| MiniState::Closed);
    // Whether closing the main window currently hides it (tray is up).
    let hides_on_close = use_hook(|| Rc::new(Cell::new(false)));
    let tray: Rc<RefCell<Option<Tray>>> = use_hook(|| Rc::new(RefCell::new(None)));
    let (tx, rx) = use_hook(|| {
        let (tx, rx) = unbounded_channel::<ShellCommand>();
        (tx, Rc::new(RefCell::new(Some(rx))))
    });

    // One entry point for every command, wherever it came from.
    let dispatch = use_callback({
        let win = win.clone();
        let tx = tx.clone();
        move |cmd: ShellCommand| {
            let mut ctrl = ctrl;
            let mini_state = *mini.peek();
            match cmd {
                ShellCommand::TogglePlay => ctrl.toggle(),
                ShellCommand::Next => ctrl.play_next(),
                ShellCommand::Prev => ctrl.play_prev(),
                ShellCommand::ToggleMain => toggle_main(&win.window),
                ShellCommand::ExpandMain => {
                    show_main(&win.window);
                    if let MiniState::Open(id) = mini_state {
                        win.close_window(id);
                    }
                }
                ShellCommand::CloseMini => {
                    if let MiniState::Open(id) = mini_state {
                        win.close_window(id);
                    }
                }
                ShellCommand::MiniClosed => mini.set(MiniState::Closed),
                ShellCommand::ToggleMini => match mini_state {
                    MiniState::Open(id) => win.close_window(id),
                    MiniState::Opening => {}
                    MiniState::Closed => {
                        mini.set(MiniState::Opening);
                        let always_on_top = config.peek().mini_player_on_top;
                        let (dom, cfg) =
                            mini_player::build(ctrl, tx.clone(), always_on_top, &win.window);
                        let pending = win.new_window(dom, cfg);
                        spawn(async move {
                            match pending.try_resolve().await {
                                Ok(ctx) => mini.set(MiniState::Open(ctx.window.id())),
                                Err(_) => mini.set(MiniState::Closed),
                            }
                        });
                    }
                },
                ShellCommand::Quit => {
                    if let MiniState::Open(id) = mini_state {
                        win.close_window(id);
                    }
                    win.set_close_behavior(WindowCloseBehaviour::WindowCloses);
                    win.close();
                }
            }
        }
    });

    use_context_provider(|| {
        MiniPlayerHandle(Callback::new(move |()| {
            dispatch.call(ShellCommand::ToggleMini)
        }))
    });

    // Commands from the mini window.
    use_future(move || {
        let rx = rx.borrow_mut().take();
        async move {
            let Some(mut rx) = rx else { return };
            while let Some(cmd) = rx.recv().await {
                dispatch.call(cmd);
            }
        }
    });

    // Memo: the effect below must not re-run on every unrelated config write.
    let close_to_tray = use_memo(move || config.read().close_to_tray);

    // Tray icon + close behaviour follow the setting.
    use_effect({
        let win = win.clone();
        let tray = tray.clone();
        let hides_on_close = hides_on_close.clone();
        move || {
            let wanted = *close_to_tray.read();
            let mut slot = tray.borrow_mut();
            if wanted && slot.is_none() {
                *slot = create_tray(*ctrl.is_playing.peek());
            } else if !wanted {
                *slot = None;
            }
            let hides = slot.is_some();
            hides_on_close.set(hides);
            win.set_close_behavior(if hides {
                WindowCloseBehaviour::WindowHides
            } else {
                WindowCloseBehaviour::WindowCloses
            });
        }
    });

    // The tray's play/pause label follows the playback state.
    use_effect({
        let tray = tray.clone();
        move || {
            let playing = *ctrl.is_playing.read();
            if let Some(t) = tray.borrow().as_ref() {
                t.play_item.set_text(play_pause_label(playing));
            }
        }
    });

    // tray-icon re-exports muda, and muda keeps only the first event handler set
    // in the process. Dioxus sets the window menu's first, so tray menu clicks
    // arrive as `MudaMenuEvent` and its own tray menu hook stays silent. Listen
    // to both: a click is delivered through exactly one of them.
    let on_menu = move |id: &str| {
        if let Some(cmd) = command_for_menu_id(id) {
            dispatch.call(cmd);
        }
    };
    use_muda_event_handler(move |event| on_menu(event.id().0.as_str()));
    use_tray_menu_event_handler(move |event| on_menu(event.id().0.as_str()));

    // Left click toggles the window. Only the release counts: the press and
    // the release both arrive as `Click` events.
    use_tray_icon_event_handler(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            dispatch.call(ShellCommand::ToggleMain);
        }
    });

    // Closing the main window for real (not hiding it) must not leave the mini
    // player behind, or the app would keep running with only the mini window.
    dioxus::desktop::use_wry_event_handler(move |event, _| {
        if let Event::WindowEvent {
            window_id,
            event: WindowEvent::CloseRequested,
            ..
        } = event
            && *window_id == main_id
            && !hides_on_close.get()
        {
            dispatch.call(ShellCommand::CloseMini);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tray_menu_item_has_its_command() {
        for (id, cmd) in [
            (ID_TOGGLE, ShellCommand::ToggleMain),
            (ID_PLAY, ShellCommand::TogglePlay),
            (ID_NEXT, ShellCommand::Next),
            (ID_PREV, ShellCommand::Prev),
            (ID_MINI, ShellCommand::ToggleMini),
            (ID_QUIT, ShellCommand::Quit),
        ] {
            assert_eq!(command_for_menu_id(id), Some(cmd), "{id}");
        }
        // The window menu shares the channel; its ids must not trigger anything.
        assert_eq!(command_for_menu_id("dioxus-toggle-dev-tools"), None);
    }
}
