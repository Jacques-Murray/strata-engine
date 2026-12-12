//! Translates `winit` window events and `gilrs` gamepad events into `strata_input` types, so
//! nothing above `strata_app` depends on the windowing or gamepad libraries (SRS §2.2.1).

use strata_core::math::Vec2;
use strata_input::{GamepadAxis, GamepadButton, GamepadId, InputState, KeyCode, MouseButton};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode as WinitKey, PhysicalKey};

/// Approximate pixels per scroll "line", for touchpads that report pixel deltas.
const PIXELS_PER_SCROLL_LINE: f32 = 20.0;

/// Applies a window event to `input`. Events that carry no input are ignored.
pub fn apply_window_event(input: &mut InputState, event: &WindowEvent) {
    match event {
        WindowEvent::KeyboardInput { event, .. } => {
            if let PhysicalKey::Code(code) = event.physical_key {
                if let Some(key) = map_key(code) {
                    match event.state {
                        ElementState::Pressed => input.press_key(key),
                        ElementState::Released => input.release_key(key),
                    }
                }
            }
        }
        WindowEvent::MouseInput { state, button, .. } => {
            if let Some(button) = map_mouse_button(*button) {
                match state {
                    ElementState::Pressed => input.press_mouse_button(button),
                    ElementState::Released => input.release_mouse_button(button),
                }
            }
        }
        WindowEvent::CursorMoved { position, .. } => {
            // Window coordinates fit comfortably in f32.
            #[allow(clippy::cast_possible_truncation)]
            input.set_cursor_position(Some(Vec2::new(position.x as f32, position.y as f32)));
        }
        WindowEvent::CursorLeft { .. } => input.set_cursor_position(None),
        WindowEvent::MouseWheel { delta, .. } => {
            let lines = match delta {
                MouseScrollDelta::LineDelta(x, y) => Vec2::new(*x, *y),
                #[allow(clippy::cast_possible_truncation)]
                MouseScrollDelta::PixelDelta(p) => {
                    Vec2::new(p.x as f32, p.y as f32) / PIXELS_PER_SCROLL_LINE
                }
            };
            input.add_scroll(lines);
        }
        // Releases are not delivered while unfocused, so drop everything held.
        WindowEvent::Focused(false) => input.release_all(),
        _ => {}
    }
}

/// Applies only the releases in `event` of keys and buttons the game holds. Used for events
/// the editor overlay consumed, so a key pressed before the overlay took focus is not left
/// stuck down.
#[cfg(feature = "editor")]
pub fn apply_held_release(input: &mut InputState, event: &WindowEvent) {
    match event {
        WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released => {
            if let PhysicalKey::Code(code) = event.physical_key {
                if let Some(key) = map_key(code).filter(|&k| input.key_pressed(k)) {
                    input.release_key(key);
                }
            }
        }
        WindowEvent::MouseInput {
            state: ElementState::Released,
            button,
            ..
        } => {
            if let Some(button) = map_mouse_button(*button).filter(|&b| input.mouse_pressed(b)) {
                input.release_mouse_button(button);
            }
        }
        _ => {}
    }
}

const fn map_mouse_button(button: winit::event::MouseButton) -> Option<MouseButton> {
    use winit::event::MouseButton as M;
    match button {
        M::Left => Some(MouseButton::Left),
        M::Right => Some(MouseButton::Right),
        M::Middle => Some(MouseButton::Middle),
        M::Back => Some(MouseButton::Back),
        M::Forward => Some(MouseButton::Forward),
        M::Other(_) => None,
    }
}

/// Maps a `winit` physical key to the engine's [`KeyCode`]. Keys the engine does not model
/// (media keys, IME keys, ...) map to `None`.
#[allow(clippy::too_many_lines)]
const fn map_key(code: WinitKey) -> Option<KeyCode> {
    use KeyCode as K;
    use WinitKey as W;
    Some(match code {
        W::KeyA => K::A,
        W::KeyB => K::B,
        W::KeyC => K::C,
        W::KeyD => K::D,
        W::KeyE => K::E,
        W::KeyF => K::F,
        W::KeyG => K::G,
        W::KeyH => K::H,
        W::KeyI => K::I,
        W::KeyJ => K::J,
        W::KeyK => K::K,
        W::KeyL => K::L,
        W::KeyM => K::M,
        W::KeyN => K::N,
        W::KeyO => K::O,
        W::KeyP => K::P,
        W::KeyQ => K::Q,
        W::KeyR => K::R,
        W::KeyS => K::S,
        W::KeyT => K::T,
        W::KeyU => K::U,
        W::KeyV => K::V,
        W::KeyW => K::W,
        W::KeyX => K::X,
        W::KeyY => K::Y,
        W::KeyZ => K::Z,
        W::Digit0 => K::Digit0,
        W::Digit1 => K::Digit1,
        W::Digit2 => K::Digit2,
        W::Digit3 => K::Digit3,
        W::Digit4 => K::Digit4,
        W::Digit5 => K::Digit5,
        W::Digit6 => K::Digit6,
        W::Digit7 => K::Digit7,
        W::Digit8 => K::Digit8,
        W::Digit9 => K::Digit9,
        W::F1 => K::F1,
        W::F2 => K::F2,
        W::F3 => K::F3,
        W::F4 => K::F4,
        W::F5 => K::F5,
        W::F6 => K::F6,
        W::F7 => K::F7,
        W::F8 => K::F8,
        W::F9 => K::F9,
        W::F10 => K::F10,
        W::F11 => K::F11,
        W::F12 => K::F12,
        W::ArrowUp => K::ArrowUp,
        W::ArrowDown => K::ArrowDown,
        W::ArrowLeft => K::ArrowLeft,
        W::ArrowRight => K::ArrowRight,
        W::Space => K::Space,
        W::Enter => K::Enter,
        W::Escape => K::Escape,
        W::Tab => K::Tab,
        W::Backspace => K::Backspace,
        W::Delete => K::Delete,
        W::Insert => K::Insert,
        W::Home => K::Home,
        W::End => K::End,
        W::PageUp => K::PageUp,
        W::PageDown => K::PageDown,
        W::ShiftLeft => K::ShiftLeft,
        W::ShiftRight => K::ShiftRight,
        W::ControlLeft => K::ControlLeft,
        W::ControlRight => K::ControlRight,
        W::AltLeft => K::AltLeft,
        W::AltRight => K::AltRight,
        W::SuperLeft => K::SuperLeft,
        W::SuperRight => K::SuperRight,
        W::CapsLock => K::CapsLock,
        W::Minus => K::Minus,
        W::Equal => K::Equal,
        W::BracketLeft => K::BracketLeft,
        W::BracketRight => K::BracketRight,
        W::Backslash => K::Backslash,
        W::Semicolon => K::Semicolon,
        W::Quote => K::Quote,
        W::Backquote => K::Backquote,
        W::Comma => K::Comma,
        W::Period => K::Period,
        W::Slash => K::Slash,
        W::Numpad0 => K::Numpad0,
        W::Numpad1 => K::Numpad1,
        W::Numpad2 => K::Numpad2,
        W::Numpad3 => K::Numpad3,
        W::Numpad4 => K::Numpad4,
        W::Numpad5 => K::Numpad5,
        W::Numpad6 => K::Numpad6,
        W::Numpad7 => K::Numpad7,
        W::Numpad8 => K::Numpad8,
        W::Numpad9 => K::Numpad9,
        W::NumpadAdd => K::NumpadAdd,
        W::NumpadSubtract => K::NumpadSubtract,
        W::NumpadMultiply => K::NumpadMultiply,
        W::NumpadDivide => K::NumpadDivide,
        W::NumpadDecimal => K::NumpadDecimal,
        W::NumpadEnter => K::NumpadEnter,
        _ => return None,
    })
}

/// Gamepad backend (`gilrs`). Absent when the platform has no gamepad support, in which case
/// gamepad input is simply unavailable.
pub struct Gamepads {
    gilrs: gilrs::Gilrs,
}

impl Gamepads {
    /// Initializes `gilrs`, logging a warning and returning `None` if it is unavailable.
    pub fn new() -> Option<Self> {
        match gilrs::Gilrs::new() {
            Ok(gilrs) => Some(Self { gilrs }),
            Err(gilrs::Error::NotImplemented(_)) => {
                log::warn!("Gamepads are not supported on this platform");
                None
            }
            Err(e) => {
                log::warn!("Gamepad support unavailable: {e}");
                None
            }
        }
    }

    /// Registers pads that were connected before startup (they emit no `Connected` event).
    pub fn register_connected(&self, input: &mut InputState) {
        for (id, gamepad) in self.gilrs.gamepads() {
            log::info!("Gamepad connected: {} ({})", gamepad.name(), to_id(id));
            input.connect_gamepad(to_id(id));
        }
    }

    /// Drains pending gamepad events into `input` (FR-3.6).
    pub fn poll(&mut self, input: &mut InputState) {
        use gilrs::EventType as E;
        while let Some(event) = self.gilrs.next_event() {
            let id = to_id(event.id);
            match event.event {
                E::Connected => {
                    log::info!(
                        "Gamepad connected: {} ({id})",
                        self.gilrs.gamepad(event.id).name()
                    );
                    input.connect_gamepad(id);
                }
                E::Disconnected => {
                    log::info!("Gamepad disconnected ({id})");
                    input.disconnect_gamepad(id);
                }
                E::ButtonPressed(button, _) => {
                    if let Some(button) = map_gamepad_button(button) {
                        input.press_gamepad_button(id, button);
                    }
                }
                E::ButtonReleased(button, _) => {
                    if let Some(button) = map_gamepad_button(button) {
                        input.release_gamepad_button(id, button);
                    }
                }
                // Analog triggers are exposed as the `LeftZ` / `RightZ` axes.
                E::ButtonChanged(gilrs::Button::LeftTrigger2, value, _) => {
                    input.set_gamepad_axis(id, GamepadAxis::LeftZ, value);
                }
                E::ButtonChanged(gilrs::Button::RightTrigger2, value, _) => {
                    input.set_gamepad_axis(id, GamepadAxis::RightZ, value);
                }
                E::AxisChanged(axis, value, _) => {
                    if let Some(axis) = map_gamepad_axis(axis) {
                        input.set_gamepad_axis(id, axis, value);
                    }
                }
                _ => {}
            }
        }
    }
}

fn to_id(id: gilrs::GamepadId) -> GamepadId {
    GamepadId(u32::try_from(usize::from(id)).unwrap_or(u32::MAX))
}

const fn map_gamepad_button(button: gilrs::Button) -> Option<GamepadButton> {
    use GamepadButton as G;
    use gilrs::Button as B;
    Some(match button {
        B::South => G::South,
        B::East => G::East,
        B::North => G::North,
        B::West => G::West,
        B::LeftTrigger => G::LeftTrigger,
        B::LeftTrigger2 => G::LeftTrigger2,
        B::RightTrigger => G::RightTrigger,
        B::RightTrigger2 => G::RightTrigger2,
        B::Select => G::Select,
        B::Start => G::Start,
        B::Mode => G::Mode,
        B::LeftThumb => G::LeftThumb,
        B::RightThumb => G::RightThumb,
        B::DPadUp => G::DPadUp,
        B::DPadDown => G::DPadDown,
        B::DPadLeft => G::DPadLeft,
        B::DPadRight => G::DPadRight,
        _ => return None,
    })
}

const fn map_gamepad_axis(axis: gilrs::Axis) -> Option<GamepadAxis> {
    use GamepadAxis as G;
    use gilrs::Axis as A;
    Some(match axis {
        A::LeftStickX => G::LeftStickX,
        A::LeftStickY => G::LeftStickY,
        A::LeftZ => G::LeftZ,
        A::RightStickX => G::RightStickX,
        A::RightStickY => G::RightStickY,
        A::RightZ => G::RightZ,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_button_mappings() {
        assert_eq!(map_key(WinitKey::KeyW), Some(KeyCode::W));
        assert_eq!(map_key(WinitKey::NumpadEnter), Some(KeyCode::NumpadEnter));
        assert_eq!(map_key(WinitKey::MediaPlayPause), None);
        assert_eq!(
            map_mouse_button(winit::event::MouseButton::Back),
            Some(MouseButton::Back)
        );
        assert_eq!(map_mouse_button(winit::event::MouseButton::Other(9)), None);
        assert_eq!(
            map_gamepad_button(gilrs::Button::South),
            Some(GamepadButton::South)
        );
        assert_eq!(map_gamepad_button(gilrs::Button::C), None);
        assert_eq!(
            map_gamepad_axis(gilrs::Axis::RightStickY),
            Some(GamepadAxis::RightStickY)
        );
        assert_eq!(map_gamepad_axis(gilrs::Axis::DPadX), None);
    }

    #[test]
    #[allow(clippy::too_many_lines)] // A flat list of keys.
    fn every_engine_key_has_a_winit_source() {
        // Guards against adding a KeyCode variant without wiring it up.
        use winit::keyboard::KeyCode as W;
        const KEYS: &[W] = &[
            W::KeyA,
            W::KeyB,
            W::KeyC,
            W::KeyD,
            W::KeyE,
            W::KeyF,
            W::KeyG,
            W::KeyH,
            W::KeyI,
            W::KeyJ,
            W::KeyK,
            W::KeyL,
            W::KeyM,
            W::KeyN,
            W::KeyO,
            W::KeyP,
            W::KeyQ,
            W::KeyR,
            W::KeyS,
            W::KeyT,
            W::KeyU,
            W::KeyV,
            W::KeyW,
            W::KeyX,
            W::KeyY,
            W::KeyZ,
            W::Digit0,
            W::Digit1,
            W::Digit2,
            W::Digit3,
            W::Digit4,
            W::Digit5,
            W::Digit6,
            W::Digit7,
            W::Digit8,
            W::Digit9,
            W::F1,
            W::F2,
            W::F3,
            W::F4,
            W::F5,
            W::F6,
            W::F7,
            W::F8,
            W::F9,
            W::F10,
            W::F11,
            W::F12,
            W::ArrowUp,
            W::ArrowDown,
            W::ArrowLeft,
            W::ArrowRight,
            W::Space,
            W::Enter,
            W::Escape,
            W::Tab,
            W::Backspace,
            W::Delete,
            W::Insert,
            W::Home,
            W::End,
            W::PageUp,
            W::PageDown,
            W::ShiftLeft,
            W::ShiftRight,
            W::ControlLeft,
            W::ControlRight,
            W::AltLeft,
            W::AltRight,
            W::SuperLeft,
            W::SuperRight,
            W::CapsLock,
            W::Minus,
            W::Equal,
            W::BracketLeft,
            W::BracketRight,
            W::Backslash,
            W::Semicolon,
            W::Quote,
            W::Backquote,
            W::Comma,
            W::Period,
            W::Slash,
            W::Numpad0,
            W::Numpad1,
            W::Numpad2,
            W::Numpad3,
            W::Numpad4,
            W::Numpad5,
            W::Numpad6,
            W::Numpad7,
            W::Numpad8,
            W::Numpad9,
            W::NumpadAdd,
            W::NumpadSubtract,
            W::NumpadMultiply,
            W::NumpadDivide,
            W::NumpadDecimal,
            W::NumpadEnter,
        ];
        let mapped: Vec<KeyCode> = KEYS.iter().filter_map(|&k| map_key(k)).collect();
        for key in KeyCode::ALL {
            assert!(mapped.contains(key), "{key:?} is never produced by map_key");
        }
    }

    #[test]
    fn window_events_update_input() {
        let mut input = InputState::new();
        let device_id = winit::event::DeviceId::dummy();

        apply_window_event(
            &mut input,
            &WindowEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Left,
            },
        );
        assert!(input.mouse_just_pressed(MouseButton::Left));

        apply_window_event(
            &mut input,
            &WindowEvent::CursorMoved {
                device_id,
                position: winit::dpi::PhysicalPosition::new(12.0, 34.0),
            },
        );
        assert_eq!(input.cursor_position(), Some(Vec2::new(12.0, 34.0)));
        apply_window_event(&mut input, &WindowEvent::CursorLeft { device_id });
        assert_eq!(input.cursor_position(), None);

        apply_window_event(
            &mut input,
            &WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, 40.0)),
                phase: winit::event::TouchPhase::Moved,
            },
        );
        assert_eq!(input.scroll_delta(), Vec2::new(0.0, 2.0));

        input.end_frame();
        apply_window_event(&mut input, &WindowEvent::Focused(false));
        assert!(input.mouse_just_released(MouseButton::Left));
    }
}
