//! A–B repeat: loop a section of the current track (for practising).
//!
//! One button cycles through the states:
//! `Off` → press → `ASet(a)` → press → `Looping { a, b }` → press → `Off`.
//! Pressing for B at or before A (or less than [`MIN_LOOP_MS`] after it) is
//! ignored and keeps `ASet(a)`. Any track change resets to `Off`.
//!
//! The player task calls [`AbRepeat::jump_target`] on every position tick and
//! seeks to the returned position.

/// Shortest loop that can be set, in milliseconds.
pub const MIN_LOOP_MS: u64 = 500;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AbRepeat {
    #[default]
    Off,
    /// A is set (ms), waiting for B.
    ASet(u64),
    /// Looping between `a` and `b` (ms).
    Looping { a: u64, b: u64 },
}

impl AbRepeat {
    /// The state after pressing the A–B button at `position_ms`.
    pub fn press(self, position_ms: u64) -> AbRepeat {
        match self {
            AbRepeat::Off => AbRepeat::ASet(position_ms),
            AbRepeat::ASet(a) => {
                if position_ms >= a.saturating_add(MIN_LOOP_MS) {
                    AbRepeat::Looping { a, b: position_ms }
                } else {
                    AbRepeat::ASet(a)
                }
            }
            AbRepeat::Looping { .. } => AbRepeat::Off,
        }
    }

    /// Where to seek when playback at `position_ms` has reached or passed B;
    /// `None` otherwise (also when not looping).
    pub fn jump_target(self, position_ms: u64) -> Option<u64> {
        match self {
            AbRepeat::Looping { a, b } if position_ms >= b => Some(a),
            _ => None,
        }
    }

    /// Short label for the button: "A–B", "A–", "A↔B".
    pub fn label(self) -> &'static str {
        match self {
            AbRepeat::Off => "A–B",
            AbRepeat::ASet(_) => "A–",
            AbRepeat::Looping { .. } => "A↔B",
        }
    }
}

#[derive(Clone, Copy)]
pub struct AbRepeatState(pub dioxus::prelude::Signal<AbRepeat>);

#[cfg(test)]
mod tests {
    use super::AbRepeat::*;
    use super::*;

    #[test]
    fn full_cycle() {
        let s = Off.press(10_000);
        assert_eq!(s, ASet(10_000));
        let s = s.press(20_000);
        assert_eq!(s, Looping { a: 10_000, b: 20_000 });
        assert_eq!(s.press(15_000), Off);
    }

    #[test]
    fn b_before_or_too_close_to_a_is_ignored() {
        assert_eq!(ASet(10_000).press(9_000), ASet(10_000));
        assert_eq!(ASet(10_000).press(10_000), ASet(10_000));
        assert_eq!(ASet(10_000).press(10_000 + MIN_LOOP_MS - 1), ASet(10_000));
        assert_eq!(
            ASet(10_000).press(10_000 + MIN_LOOP_MS),
            Looping { a: 10_000, b: 10_000 + MIN_LOOP_MS }
        );
    }

    #[test]
    fn a_at_track_start_is_allowed() {
        assert_eq!(Off.press(0), ASet(0));
    }

    #[test]
    fn jumps_back_to_a_at_or_after_b() {
        let s = Looping { a: 5_000, b: 8_000 };
        assert_eq!(s.jump_target(7_999), None);
        assert_eq!(s.jump_target(8_000), Some(5_000));
        assert_eq!(s.jump_target(12_000), Some(5_000));
        assert_eq!(s.jump_target(4_000), None, "before A: no jump");
    }

    #[test]
    fn no_jump_unless_looping() {
        assert_eq!(Off.jump_target(99_000), None);
        assert_eq!(ASet(1_000).jump_target(99_000), None);
    }

    #[test]
    fn labels() {
        assert_eq!(Off.label(), "A–B");
        assert_eq!(ASet(1).label(), "A–");
        assert_eq!(Looping { a: 1, b: 2_000 }.label(), "A↔B");
    }
}
