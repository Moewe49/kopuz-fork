//! Keyboard shortcuts for the player: a pure key → action mapping.
//!
//! The root `onkeydown` in `kopuz/src/main.rs` converts the Dioxus event into
//! [`ShortcutKey`] + [`Mods`], asks [`action_for`] and runs the action. Keeping
//! the mapping free of Dioxus types makes it testable.
//!
//! Text fields stop keydown propagation themselves (`onkeydown: move |e|
//! e.stop_propagation()`), so typing never reaches this mapping.
//!
//! | Keys                          | Action                 |
//! |-------------------------------|------------------------|
//! | Space                         | play / pause           |
//! | Escape                        | leave fullscreen       |
//! | Shift + ← / →                 | seek −5 s / +5 s       |
//! | Ctrl/Cmd + ← / →              | previous / next track  |
//! | Ctrl/Cmd + ↑ / ↓              | volume +5 % / −5 %     |
//! | S                             | shuffle on/off         |
//! | R                             | cycle repeat mode      |
//! | L                             | like / unlike current  |
//! | F                             | fullscreen player      |
//! | Ctrl/Cmd + F, or /            | go to search           |
//!
//! Plain arrows are left alone (they scroll lists), and anything held with
//! Alt is ignored (window-manager territory).

/// Seek step for Shift + ←/→, in seconds.
pub const SEEK_STEP_SECS: i64 = 5;
/// Volume step for Ctrl + ↑/↓, in percent.
pub const VOLUME_STEP_PERCENT: i8 = 5;

/// The parts of a key event the mapping looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutKey<'a> {
    /// A printable key as the event reports it (`" "`, `"s"`, `"S"`, `"/"`).
    Char(&'a str),
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Escape,
    Other,
}

/// Modifier state. `meta` is Cmd on macOS and counts like Ctrl.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    TogglePlay,
    Next,
    Previous,
    /// Relative seek in seconds (negative = back).
    SeekBy(i64),
    /// Relative volume change in percent points (negative = quieter).
    VolumeBy(i8),
    ToggleShuffle,
    CycleRepeat,
    ToggleFavorite,
    ToggleFullscreen,
    CloseFullscreen,
    FocusSearch,
}

/// Maps one key press to a player action, or `None` to let it through.
pub fn action_for(key: ShortcutKey<'_>, mods: Mods) -> Option<ShortcutAction> {
    let primary = mods.ctrl || mods.meta;
    if mods.alt {
        return None;
    }
    match key {
        ShortcutKey::Char(c) => {
            let c = c.to_lowercase();
            match c.as_str() {
                " " if !primary => Some(ShortcutAction::TogglePlay),
                "f" => Some(if primary {
                    ShortcutAction::FocusSearch
                } else {
                    ShortcutAction::ToggleFullscreen
                }),
                "/" if !primary => Some(ShortcutAction::FocusSearch),
                "s" if !primary => Some(ShortcutAction::ToggleShuffle),
                "r" if !primary => Some(ShortcutAction::CycleRepeat),
                "l" if !primary => Some(ShortcutAction::ToggleFavorite),
                _ => None,
            }
        }
        ShortcutKey::Escape => Some(ShortcutAction::CloseFullscreen),
        ShortcutKey::ArrowRight => Some(if primary {
            ShortcutAction::Next
        } else if mods.shift {
            ShortcutAction::SeekBy(SEEK_STEP_SECS)
        } else {
            return None;
        }),
        ShortcutKey::ArrowLeft => Some(if primary {
            ShortcutAction::Previous
        } else if mods.shift {
            ShortcutAction::SeekBy(-SEEK_STEP_SECS)
        } else {
            return None;
        }),
        ShortcutKey::ArrowUp => {
            if primary {
                Some(ShortcutAction::VolumeBy(VOLUME_STEP_PERCENT))
            } else {
                None
            }
        }
        ShortcutKey::ArrowDown => {
            if primary {
                Some(ShortcutAction::VolumeBy(-VOLUME_STEP_PERCENT))
            } else {
                None
            }
        }
        ShortcutKey::Other => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ShortcutAction::*;
    use super::*;

    const NONE: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const META: Mods = Mods { meta: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };

    #[test]
    fn space_toggles_play() {
        assert_eq!(action_for(ShortcutKey::Char(" "), NONE), Some(TogglePlay));
    }

    #[test]
    fn escape_closes_fullscreen() {
        assert_eq!(action_for(ShortcutKey::Escape, NONE), Some(CloseFullscreen));
    }

    #[test]
    fn shift_arrows_seek() {
        assert_eq!(
            action_for(ShortcutKey::ArrowRight, SHIFT),
            Some(SeekBy(SEEK_STEP_SECS))
        );
        assert_eq!(
            action_for(ShortcutKey::ArrowLeft, SHIFT),
            Some(SeekBy(-SEEK_STEP_SECS))
        );
    }

    #[test]
    fn plain_arrows_are_left_for_scrolling() {
        for key in [
            ShortcutKey::ArrowLeft,
            ShortcutKey::ArrowRight,
            ShortcutKey::ArrowUp,
            ShortcutKey::ArrowDown,
        ] {
            assert_eq!(action_for(key, NONE), None, "{key:?}");
        }
    }

    #[test]
    fn ctrl_or_cmd_arrows_skip_tracks() {
        for m in [CTRL, META] {
            assert_eq!(action_for(ShortcutKey::ArrowRight, m), Some(Next));
            assert_eq!(action_for(ShortcutKey::ArrowLeft, m), Some(Previous));
        }
    }

    #[test]
    fn ctrl_or_cmd_up_down_change_volume() {
        for m in [CTRL, META] {
            assert_eq!(
                action_for(ShortcutKey::ArrowUp, m),
                Some(VolumeBy(VOLUME_STEP_PERCENT))
            );
            assert_eq!(
                action_for(ShortcutKey::ArrowDown, m),
                Some(VolumeBy(-VOLUME_STEP_PERCENT))
            );
        }
    }

    #[test]
    fn letters_work_in_either_case() {
        let cases = [
            ("s", ToggleShuffle),
            ("r", CycleRepeat),
            ("l", ToggleFavorite),
            ("f", ToggleFullscreen),
        ];
        for (c, want) in cases {
            assert_eq!(action_for(ShortcutKey::Char(c), NONE), Some(want), "{c}");
            let upper = c.to_uppercase();
            assert_eq!(
                action_for(ShortcutKey::Char(&upper), SHIFT),
                Some(want),
                "{upper}"
            );
        }
    }

    #[test]
    fn search_shortcuts() {
        assert_eq!(action_for(ShortcutKey::Char("f"), CTRL), Some(FocusSearch));
        assert_eq!(action_for(ShortcutKey::Char("F"), META), Some(FocusSearch));
        assert_eq!(action_for(ShortcutKey::Char("/"), NONE), Some(FocusSearch));
    }

    #[test]
    fn ctrl_letters_other_than_f_are_not_ours() {
        // Ctrl+S, Ctrl+R, Ctrl+L belong to the webview/OS (save, reload, …).
        for c in ["s", "r", "l", " "] {
            assert_eq!(action_for(ShortcutKey::Char(c), CTRL), None, "{c}");
        }
    }

    #[test]
    fn alt_is_ignored_entirely() {
        assert_eq!(action_for(ShortcutKey::Char(" "), ALT), None);
        assert_eq!(action_for(ShortcutKey::Char("s"), ALT), None);
        assert_eq!(action_for(ShortcutKey::ArrowRight, ALT), None);
        let alt_shift = Mods {
            alt: true,
            shift: true,
            ..NONE
        };
        assert_eq!(action_for(ShortcutKey::ArrowRight, alt_shift), None);
    }

    #[test]
    fn unknown_keys_do_nothing() {
        assert_eq!(action_for(ShortcutKey::Other, NONE), None);
        assert_eq!(action_for(ShortcutKey::Char("x"), NONE), None);
        assert_eq!(action_for(ShortcutKey::Char("7"), NONE), None);
    }
}
