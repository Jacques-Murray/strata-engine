use crate::button::{ButtonInput, ButtonState, InputPhase};
use crate::devices::{GamepadAxis, GamepadButton, GamepadId, KeyCode, MouseButton};
use strata_core::math::Vec2;

/// Default radial dead zone for gamepad axes.
pub const DEFAULT_DEAD_ZONE: f32 = 0.15;

#[derive(Debug, Clone)]
struct GamepadState {
    id: GamepadId,
    buttons: ButtonInput<GamepadButton>,
    axes: [f32; GamepadAxis::ALL.len()],
}

impl GamepadState {
    fn new(id: GamepadId) -> Self {
        Self {
            id,
            buttons: ButtonInput::default(),
            axes: [0.0; GamepadAxis::ALL.len()],
        }
    }
}

/// Keyboard, mouse and gamepad state with per-frame transitions (FR-3.4).
///
/// The platform layer (`strata_app`) feeds events in through the `press_*`, `release_*` and
/// `set_*` methods; game code reads it. Reads answer for the current [`InputPhase`], which the
/// runner switches to [`InputPhase::Fixed`] around fixed ticks. Each phase clears its own
/// `JustPressed`/`JustReleased` flags, so:
///
/// - per-frame code sees a transition on exactly one frame;
/// - fixed-tick code sees it on exactly one tick: if several ticks run in a frame, only the
///   first sees it; if no tick runs, it waits for the next tick.
///
/// Storage is fixed-size apart from one entry per connected gamepad, so steady-state use does
/// not allocate (NFR-5.3).
#[derive(Debug, Clone)]
pub struct InputState {
    phase: InputPhase,
    keys: ButtonInput<KeyCode>,
    mouse: ButtonInput<MouseButton>,
    cursor: Option<Vec2>,
    scroll_frame: Vec2,
    scroll_fixed: Vec2,
    gamepads: Vec<GamepadState>,
    dead_zone: f32,
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

impl InputState {
    /// Creates an empty input state in the [`InputPhase::Frame`] phase.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            phase: InputPhase::Frame,
            keys: ButtonInput::new_const(),
            mouse: ButtonInput::new_const(),
            cursor: None,
            scroll_frame: Vec2::ZERO,
            scroll_fixed: Vec2::ZERO,
            gamepads: Vec::new(),
            dead_zone: DEFAULT_DEAD_ZONE,
        }
    }

    // ------------------------------------------------------------------ queries

    /// The phase reads currently answer for.
    #[must_use]
    pub const fn phase(&self) -> InputPhase {
        self.phase
    }

    /// State of a keyboard key.
    #[must_use]
    pub fn key(&self, key: KeyCode) -> ButtonState {
        self.keys.state(key, self.phase)
    }

    /// Whether `key` is held.
    #[must_use]
    pub fn key_pressed(&self, key: KeyCode) -> bool {
        self.keys.pressed(key)
    }

    /// Whether `key` went down since this phase last observed it.
    #[must_use]
    pub fn key_just_pressed(&self, key: KeyCode) -> bool {
        self.keys.just_pressed(key, self.phase)
    }

    /// Whether `key` went up since this phase last observed it.
    #[must_use]
    pub fn key_just_released(&self, key: KeyCode) -> bool {
        self.keys.just_released(key, self.phase)
    }

    /// Whether any key is held.
    #[must_use]
    pub const fn any_key_pressed(&self) -> bool {
        self.keys.any_pressed()
    }

    /// State of a mouse button.
    #[must_use]
    pub fn mouse_button(&self, button: MouseButton) -> ButtonState {
        self.mouse.state(button, self.phase)
    }

    /// Whether `button` is held.
    #[must_use]
    pub fn mouse_pressed(&self, button: MouseButton) -> bool {
        self.mouse.pressed(button)
    }

    /// Whether `button` went down since this phase last observed it.
    #[must_use]
    pub fn mouse_just_pressed(&self, button: MouseButton) -> bool {
        self.mouse.just_pressed(button, self.phase)
    }

    /// Whether `button` went up since this phase last observed it.
    #[must_use]
    pub fn mouse_just_released(&self, button: MouseButton) -> bool {
        self.mouse.just_released(button, self.phase)
    }

    /// Cursor position in physical window pixels (origin top-left, +Y down), or `None` when
    /// the cursor is outside the window.
    #[must_use]
    pub const fn cursor_position(&self) -> Option<Vec2> {
        self.cursor
    }

    /// Scroll wheel movement accumulated since this phase last observed it, in lines
    /// (+Y scrolls up / away from the user).
    #[must_use]
    pub const fn scroll_delta(&self) -> Vec2 {
        match self.phase {
            InputPhase::Frame => self.scroll_frame,
            InputPhase::Fixed => self.scroll_fixed,
        }
    }

    /// Connected gamepads, in ascending id order.
    pub fn gamepads(&self) -> impl Iterator<Item = GamepadId> + '_ {
        self.gamepads.iter().map(|g| g.id)
    }

    /// Whether `id` is connected.
    #[must_use]
    pub fn is_gamepad_connected(&self, id: GamepadId) -> bool {
        self.gamepad(id).is_some()
    }

    /// State of a gamepad button (`Released` for unknown pads).
    #[must_use]
    pub fn gamepad_button(&self, id: GamepadId, button: GamepadButton) -> ButtonState {
        self.gamepad(id).map_or(ButtonState::Released, |g| {
            g.buttons.state(button, self.phase)
        })
    }

    /// Whether a gamepad button is held.
    #[must_use]
    pub fn gamepad_pressed(&self, id: GamepadId, button: GamepadButton) -> bool {
        self.gamepad(id).is_some_and(|g| g.buttons.pressed(button))
    }

    /// Whether a gamepad button went down since this phase last observed it.
    #[must_use]
    pub fn gamepad_just_pressed(&self, id: GamepadId, button: GamepadButton) -> bool {
        self.gamepad(id)
            .is_some_and(|g| g.buttons.just_pressed(button, self.phase))
    }

    /// Whether a gamepad button went up since this phase last observed it.
    #[must_use]
    pub fn gamepad_just_released(&self, id: GamepadId, button: GamepadButton) -> bool {
        self.gamepad(id)
            .is_some_and(|g| g.buttons.just_released(button, self.phase))
    }

    /// Gamepad axis value with the dead zone applied: `0.0` inside it, then rescaled so the
    /// output still spans the full range (`0.0` for unknown pads).
    #[must_use]
    pub fn gamepad_axis(&self, id: GamepadId, axis: GamepadAxis) -> f32 {
        self.gamepad(id).map_or(0.0, |g| {
            apply_dead_zone(g.axes[axis.index()], self.dead_zone)
        })
    }

    /// Raw gamepad axis value, without the dead zone.
    #[must_use]
    pub fn gamepad_axis_raw(&self, id: GamepadId, axis: GamepadAxis) -> f32 {
        self.gamepad(id).map_or(0.0, |g| g.axes[axis.index()])
    }

    /// The dead zone applied by [`InputState::gamepad_axis`].
    #[must_use]
    pub const fn dead_zone(&self) -> f32 {
        self.dead_zone
    }

    fn gamepad(&self, id: GamepadId) -> Option<&GamepadState> {
        self.gamepads
            .binary_search_by_key(&id, |g| g.id)
            .ok()
            .map(|i| &self.gamepads[i])
    }

    // ------------------------------------------------------- platform / runner

    /// Sets the dead zone, clamped to `0.0..=0.95`. Non-finite values are ignored.
    pub fn set_dead_zone(&mut self, dead_zone: f32) {
        if dead_zone.is_finite() {
            self.dead_zone = dead_zone.clamp(0.0, 0.95);
        }
    }

    /// Selects which consumer's transitions reads report.
    pub const fn set_phase(&mut self, phase: InputPhase) {
        self.phase = phase;
    }

    /// Records a key press (repeats while held are ignored).
    pub fn press_key(&mut self, key: KeyCode) {
        self.keys.press(key);
    }

    /// Records a key release.
    pub fn release_key(&mut self, key: KeyCode) {
        self.keys.release(key);
    }

    /// Records a mouse button press.
    pub fn press_mouse_button(&mut self, button: MouseButton) {
        self.mouse.press(button);
    }

    /// Records a mouse button release.
    pub fn release_mouse_button(&mut self, button: MouseButton) {
        self.mouse.release(button);
    }

    /// Records the cursor position (`None` when it leaves the window).
    pub const fn set_cursor_position(&mut self, position: Option<Vec2>) {
        self.cursor = position;
    }

    /// Accumulates scroll wheel movement, in lines.
    pub fn add_scroll(&mut self, delta: Vec2) {
        self.scroll_frame += delta;
        self.scroll_fixed += delta;
    }

    /// Registers a gamepad. Connecting an already-connected pad does nothing.
    pub fn connect_gamepad(&mut self, id: GamepadId) {
        self.gamepad_mut(id);
    }

    /// Unregisters a gamepad and drops its state.
    pub fn disconnect_gamepad(&mut self, id: GamepadId) {
        if let Ok(i) = self.gamepads.binary_search_by_key(&id, |g| g.id) {
            self.gamepads.remove(i);
        }
    }

    /// Records a gamepad button press (connecting the pad if needed).
    pub fn press_gamepad_button(&mut self, id: GamepadId, button: GamepadButton) {
        self.gamepad_mut(id).buttons.press(button);
    }

    /// Records a gamepad button release.
    pub fn release_gamepad_button(&mut self, id: GamepadId, button: GamepadButton) {
        self.gamepad_mut(id).buttons.release(button);
    }

    /// Records a raw gamepad axis value, clamped to `-1.0..=1.0` (non-finite becomes `0.0`).
    pub fn set_gamepad_axis(&mut self, id: GamepadId, axis: GamepadAxis, value: f32) {
        let value = if value.is_finite() {
            value.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.gamepad_mut(id).axes[axis.index()] = value;
    }

    /// Releases all keys and buttons, e.g. when the window loses focus and further release
    /// events would be missed.
    pub fn release_all(&mut self) {
        self.keys.release_all();
        self.mouse.release_all();
        for pad in &mut self.gamepads {
            pad.buttons.release_all();
        }
    }

    /// Call after every fixed tick: the tick has observed the fixed-phase transitions.
    pub fn end_fixed_tick(&mut self) {
        self.keys.clear_transitions(InputPhase::Fixed);
        self.mouse.clear_transitions(InputPhase::Fixed);
        for pad in &mut self.gamepads {
            pad.buttons.clear_transitions(InputPhase::Fixed);
        }
        self.scroll_fixed = Vec2::ZERO;
    }

    /// Call at the end of every frame: per-frame code has observed the frame transitions.
    pub fn end_frame(&mut self) {
        self.keys.clear_transitions(InputPhase::Frame);
        self.mouse.clear_transitions(InputPhase::Frame);
        for pad in &mut self.gamepads {
            pad.buttons.clear_transitions(InputPhase::Frame);
        }
        self.scroll_frame = Vec2::ZERO;
    }

    fn gamepad_mut(&mut self, id: GamepadId) -> &mut GamepadState {
        let index = match self.gamepads.binary_search_by_key(&id, |g| g.id) {
            Ok(i) => i,
            Err(i) => {
                self.gamepads.insert(i, GamepadState::new(id));
                i
            }
        };
        &mut self.gamepads[index]
    }
}

/// Zero inside `dead_zone`, then linearly rescaled so the output still reaches `±1.0`.
fn apply_dead_zone(value: f32, dead_zone: f32) -> f32 {
    let magnitude = value.abs();
    if magnitude <= dead_zone {
        0.0
    } else {
        value.signum() * ((magnitude - dead_zone) / (1.0 - dead_zone)).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates a frame with `ticks` fixed ticks, returning how many ticks saw `Space` as
    /// just pressed.
    fn frame(input: &mut InputState, ticks: u32) -> u32 {
        let mut seen = 0;
        input.set_phase(InputPhase::Fixed);
        for _ in 0..ticks {
            if input.key_just_pressed(KeyCode::Space) {
                seen += 1;
            }
            input.end_fixed_tick();
        }
        input.set_phase(InputPhase::Frame);
        input.end_frame();
        seen
    }

    #[test]
    fn fixed_ticks_observe_a_press_exactly_once() {
        // Several ticks in the frame of the press: only the first sees it.
        let mut input = InputState::new();
        input.press_key(KeyCode::Space);
        assert_eq!(frame(&mut input, 3), 1);
        assert_eq!(frame(&mut input, 3), 0);

        // No tick in the frame of the press: the next frame's tick still sees it.
        let mut input = InputState::new();
        input.press_key(KeyCode::Space);
        assert_eq!(frame(&mut input, 0), 0);
        assert_eq!(frame(&mut input, 1), 1);
        assert_eq!(frame(&mut input, 1), 0);
    }

    #[test]
    fn frame_phase_sees_a_press_for_one_frame() {
        let mut input = InputState::new();
        input.press_key(KeyCode::W);
        assert_eq!(input.key(KeyCode::W), ButtonState::JustPressed);
        assert!(input.key_just_pressed(KeyCode::W));
        input.end_frame();
        assert_eq!(input.key(KeyCode::W), ButtonState::Pressed);
        assert!(input.key_pressed(KeyCode::W) && input.any_key_pressed());
        input.release_key(KeyCode::W);
        assert!(input.key_just_released(KeyCode::W));
        input.end_frame();
        assert_eq!(input.key(KeyCode::W), ButtonState::Released);
    }

    #[test]
    fn mouse_cursor_and_scroll() {
        let mut input = InputState::default();
        input.press_mouse_button(MouseButton::Left);
        assert_eq!(
            input.mouse_button(MouseButton::Left),
            ButtonState::JustPressed
        );
        assert!(
            input.mouse_pressed(MouseButton::Left) && input.mouse_just_pressed(MouseButton::Left)
        );
        input.release_mouse_button(MouseButton::Left);
        assert!(input.mouse_just_released(MouseButton::Left));

        assert_eq!(input.cursor_position(), None);
        input.set_cursor_position(Some(Vec2::new(10.0, 20.0)));
        assert_eq!(input.cursor_position(), Some(Vec2::new(10.0, 20.0)));

        input.add_scroll(Vec2::new(0.0, 1.0));
        input.add_scroll(Vec2::new(0.0, 2.0));
        assert_eq!(input.scroll_delta(), Vec2::new(0.0, 3.0));
        input.end_frame();
        assert_eq!(input.scroll_delta(), Vec2::ZERO);
        input.set_phase(InputPhase::Fixed);
        assert_eq!(input.phase(), InputPhase::Fixed);
        assert_eq!(
            input.scroll_delta(),
            Vec2::new(0.0, 3.0),
            "fixed view still unread"
        );
        input.end_fixed_tick();
        assert_eq!(input.scroll_delta(), Vec2::ZERO);
    }

    #[test]
    fn gamepads_connect_sorted_and_disconnect() {
        let mut input = InputState::new();
        input.connect_gamepad(GamepadId(5));
        input.press_gamepad_button(GamepadId(1), GamepadButton::South); // Implicit connect.
        input.connect_gamepad(GamepadId(5)); // Idempotent.
        assert_eq!(
            input.gamepads().collect::<Vec<_>>(),
            vec![GamepadId(1), GamepadId(5)]
        );

        let pad = GamepadId(1);
        assert_eq!(
            input.gamepad_button(pad, GamepadButton::South),
            ButtonState::JustPressed
        );
        assert!(input.gamepad_pressed(pad, GamepadButton::South));
        assert!(input.gamepad_just_pressed(pad, GamepadButton::South));
        input.release_gamepad_button(pad, GamepadButton::South);
        assert!(input.gamepad_just_released(pad, GamepadButton::South));

        input.disconnect_gamepad(pad);
        assert!(!input.is_gamepad_connected(pad));
        assert_eq!(
            input.gamepad_button(pad, GamepadButton::South),
            ButtonState::Released
        );
        assert!(!input.gamepad_pressed(pad, GamepadButton::South));
        assert_eq!(input.gamepad_axis(pad, GamepadAxis::LeftStickX), 0.0);
        input.disconnect_gamepad(pad); // Unknown pad: no-op.
    }

    #[test]
    fn axis_dead_zone_and_clamping() {
        let mut input = InputState::new();
        let pad = GamepadId(0);
        input.set_dead_zone(0.2);
        assert!((input.dead_zone() - 0.2).abs() < f32::EPSILON);

        input.set_gamepad_axis(pad, GamepadAxis::LeftStickX, 0.1);
        assert_eq!(input.gamepad_axis(pad, GamepadAxis::LeftStickX), 0.0);
        assert!((input.gamepad_axis_raw(pad, GamepadAxis::LeftStickX) - 0.1).abs() < 1e-6);

        input.set_gamepad_axis(pad, GamepadAxis::LeftStickX, -0.6);
        assert!((input.gamepad_axis(pad, GamepadAxis::LeftStickX) + 0.5).abs() < 1e-6);

        input.set_gamepad_axis(pad, GamepadAxis::LeftStickY, 3.0);
        assert!((input.gamepad_axis(pad, GamepadAxis::LeftStickY) - 1.0).abs() < 1e-6);
        input.set_gamepad_axis(pad, GamepadAxis::LeftStickY, f32::NAN);
        assert_eq!(input.gamepad_axis_raw(pad, GamepadAxis::LeftStickY), 0.0);

        input.set_dead_zone(f32::NAN);
        input.set_dead_zone(2.0);
        assert!((input.dead_zone() - 0.95).abs() < f32::EPSILON);
    }

    #[test]
    fn release_all_on_focus_loss() {
        let mut input = InputState::new();
        input.press_key(KeyCode::A);
        input.press_mouse_button(MouseButton::Right);
        input.press_gamepad_button(GamepadId(0), GamepadButton::Start);
        input.end_frame();
        input.release_all();
        assert!(input.key_just_released(KeyCode::A));
        assert!(!input.mouse_pressed(MouseButton::Right));
        assert!(input.gamepad_just_released(GamepadId(0), GamepadButton::Start));
    }
}
