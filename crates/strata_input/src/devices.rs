//! Engine-owned device enums. They mirror the physical layout of common hardware so that
//! `strata_input` needs no windowing dependency; `strata_app` translates platform events.

use crate::button::InputButton;
use std::fmt;

macro_rules! button_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        #[allow(missing_docs)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }

        impl InputButton for $name {
            const COUNT: usize = Self::ALL.len();

            fn index(self) -> usize {
                self as usize
            }
        }
    };
}

button_enum! {
    /// A physical keyboard key, named after its position on a US layout (so `W` is the key
    /// above `S` on every layout). Layout-independent physical keys suit game controls.
    KeyCode {
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
        ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
        Space, Enter, Escape, Tab, Backspace, Delete, Insert, Home, End, PageUp, PageDown,
        ShiftLeft, ShiftRight, ControlLeft, ControlRight, AltLeft, AltRight,
        SuperLeft, SuperRight, CapsLock,
        Minus, Equal, BracketLeft, BracketRight, Backslash, Semicolon, Quote, Backquote,
        Comma, Period, Slash,
        Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8,
        Numpad9, NumpadAdd, NumpadSubtract, NumpadMultiply, NumpadDivide, NumpadDecimal,
        NumpadEnter,
    }
}

// Button state lives in fixed 256-bit sets; every button enum must fit.
const _: () = assert!(KeyCode::COUNT <= crate::button::BitSet::CAPACITY);
const _: () = assert!(GamepadButton::COUNT <= crate::button::BitSet::CAPACITY);

button_enum! {
    /// A mouse button.
    MouseButton {
        Left, Right, Middle, Back, Forward,
    }
}

button_enum! {
    /// A gamepad button, using positional names (`South` is A on Xbox, Cross on `PlayStation`).
    GamepadButton {
        South, East, North, West,
        LeftTrigger, LeftTrigger2, RightTrigger, RightTrigger2,
        Select, Start, Mode, LeftThumb, RightThumb,
        DPadUp, DPadDown, DPadLeft, DPadRight,
    }
}

/// An analog gamepad axis. Sticks report `-1.0..=1.0` (+Y is up); `LeftZ`/`RightZ` (analog
/// triggers) report `0.0..=1.0` on most pads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum GamepadAxis {
    /// Left stick, horizontal.
    LeftStickX,
    /// Left stick, vertical (+ is up).
    LeftStickY,
    /// Left analog trigger.
    LeftZ,
    /// Right stick, horizontal.
    RightStickX,
    /// Right stick, vertical (+ is up).
    RightStickY,
    /// Right analog trigger.
    RightZ,
}

impl GamepadAxis {
    /// Every axis, in declaration order.
    pub const ALL: [Self; 6] = [
        Self::LeftStickX,
        Self::LeftStickY,
        Self::LeftZ,
        Self::RightStickX,
        Self::RightStickY,
        Self::RightZ,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}

/// Identifies a connected gamepad. Stable for as long as the pad stays connected (FR-3.6); a
/// pad that reconnects may receive its previous id again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GamepadId(pub u32);

impl fmt::Display for GamepadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "gamepad {}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_are_dense_and_fit_the_bitset() {
        for (i, key) in KeyCode::ALL.iter().enumerate() {
            assert_eq!(key.index(), i);
        }
        assert_eq!(MouseButton::COUNT, 5);
        assert_eq!(
            GamepadButton::ALL.last().unwrap().index(),
            GamepadButton::COUNT - 1
        );
        assert_eq!(GamepadAxis::RightZ.index(), GamepadAxis::ALL.len() - 1);
        assert_eq!(GamepadId(2).to_string(), "gamepad 2");
    }
}
