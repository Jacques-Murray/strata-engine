use crate::button::ButtonState;
use crate::devices::{GamepadAxis, GamepadButton, KeyCode, MouseButton};
use crate::state::InputState;

/// A physical button bound to an action. Gamepad bindings match any connected gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binding {
    /// A keyboard key.
    Key(KeyCode),
    /// A mouse button.
    Mouse(MouseButton),
    /// A gamepad button on any connected pad.
    Gamepad(GamepadButton),
}

impl From<KeyCode> for Binding {
    fn from(key: KeyCode) -> Self {
        Self::Key(key)
    }
}

impl From<MouseButton> for Binding {
    fn from(button: MouseButton) -> Self {
        Self::Mouse(button)
    }
}

impl From<GamepadButton> for Binding {
    fn from(button: GamepadButton) -> Self {
        Self::Gamepad(button)
    }
}

/// A source of a `-1.0..=1.0` value bound to an axis action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisBinding {
    /// Two keys: `negative` gives `-1.0`, `positive` gives `+1.0`, both cancel out.
    Keys {
        /// Key for the negative direction.
        negative: KeyCode,
        /// Key for the positive direction.
        positive: KeyCode,
    },
    /// Two gamepad buttons (e.g. D-pad left/right) on any connected pad.
    GamepadButtons {
        /// Button for the negative direction.
        negative: GamepadButton,
        /// Button for the positive direction.
        positive: GamepadButton,
    },
    /// An analog gamepad axis (dead zone applied) on any connected pad.
    GamepadAxis(GamepadAxis),
}

impl From<GamepadAxis> for AxisBinding {
    fn from(axis: GamepadAxis) -> Self {
        Self::GamepadAxis(axis)
    }
}

#[derive(Debug, Clone, Default)]
struct Action {
    name: String,
    buttons: Vec<Binding>,
    axes: Vec<AxisBinding>,
}

/// Maps logical actions (`"Jump"`, `"MoveHorizontal"`) to any number of physical inputs
/// (FR-3.5), so gameplay code reads intent rather than devices.
///
/// ```
/// use strata_input::{ActionMap, AxisBinding, GamepadAxis, GamepadButton, InputState, KeyCode};
///
/// let mut actions = ActionMap::new();
/// actions
///     .bind("Jump", KeyCode::Space)
///     .bind("Jump", GamepadButton::South)
///     .bind_axis("MoveHorizontal", AxisBinding::Keys { negative: KeyCode::A, positive: KeyCode::D })
///     .bind_axis("MoveHorizontal", GamepadAxis::LeftStickX);
///
/// let mut input = InputState::new();
/// input.press_key(KeyCode::D);
/// input.press_key(KeyCode::Space);
/// assert!(actions.just_pressed("Jump", &input));
/// assert_eq!(actions.axis("MoveHorizontal", &input), 1.0);
/// ```
///
/// Button actions combine their bindings: the action is pressed while any binding is held,
/// *just pressed* when the first binding goes down, and *just released* when the last one
/// goes up. Axis actions return the binding value with the largest magnitude. Unknown action
/// names read as released / `0.0`.
#[derive(Debug, Clone, Default)]
pub struct ActionMap {
    actions: Vec<Action>,
}

/// Per-binding (pressed, just pressed, just released) for the input's current phase.
fn binding_flags(binding: Binding, input: &InputState) -> (bool, bool, bool) {
    match binding {
        Binding::Key(key) => (
            input.key_pressed(key),
            input.key_just_pressed(key),
            input.key_just_released(key),
        ),
        Binding::Mouse(button) => (
            input.mouse_pressed(button),
            input.mouse_just_pressed(button),
            input.mouse_just_released(button),
        ),
        Binding::Gamepad(button) => input.gamepads().fold((false, false, false), |acc, id| {
            (
                acc.0 || input.gamepad_pressed(id, button),
                acc.1 || input.gamepad_just_pressed(id, button),
                acc.2 || input.gamepad_just_released(id, button),
            )
        }),
    }
}

fn direction(negative: bool, positive: bool) -> f32 {
    f32::from(u8::from(positive)) - f32::from(u8::from(negative))
}

fn axis_value(binding: AxisBinding, input: &InputState) -> f32 {
    let strongest = |values: &mut dyn Iterator<Item = f32>| {
        values.fold(
            0.0f32,
            |best, v| if v.abs() > best.abs() { v } else { best },
        )
    };
    match binding {
        AxisBinding::Keys { negative, positive } => {
            direction(input.key_pressed(negative), input.key_pressed(positive))
        }
        AxisBinding::GamepadButtons { negative, positive } => {
            strongest(&mut input.gamepads().map(|id| {
                direction(
                    input.gamepad_pressed(id, negative),
                    input.gamepad_pressed(id, positive),
                )
            }))
        }
        AxisBinding::GamepadAxis(axis) => {
            strongest(&mut input.gamepads().map(|id| input.gamepad_axis(id, axis)))
        }
    }
}

impl ActionMap {
    /// Creates an empty map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn action(&self, name: &str) -> Option<&Action> {
        self.actions.iter().find(|a| a.name == name)
    }

    fn action_mut(&mut self, name: &str) -> &mut Action {
        let index = self
            .actions
            .iter()
            .position(|a| a.name == name)
            .unwrap_or_else(|| {
                self.actions.push(Action {
                    name: name.to_owned(),
                    ..Action::default()
                });
                self.actions.len() - 1
            });
        &mut self.actions[index]
    }

    /// Binds a button (key, mouse button or gamepad button) to `action`.
    pub fn bind(&mut self, action: &str, binding: impl Into<Binding>) -> &mut Self {
        let binding = binding.into();
        let action = self.action_mut(action);
        if !action.buttons.contains(&binding) {
            action.buttons.push(binding);
        }
        self
    }

    /// Binds an axis source to `action`.
    pub fn bind_axis(&mut self, action: &str, binding: impl Into<AxisBinding>) -> &mut Self {
        let binding = binding.into();
        let action = self.action_mut(action);
        if !action.axes.contains(&binding) {
            action.axes.push(binding);
        }
        self
    }

    /// Removes every binding of `action`.
    pub fn clear(&mut self, action: &str) {
        self.actions.retain(|a| a.name != action);
    }

    /// The button bindings of `action`.
    #[must_use]
    pub fn bindings(&self, action: &str) -> &[Binding] {
        self.action(action).map_or(&[], |a| &a.buttons)
    }

    /// The axis bindings of `action`.
    #[must_use]
    pub fn axis_bindings(&self, action: &str) -> &[AxisBinding] {
        self.action(action).map_or(&[], |a| &a.axes)
    }

    /// Names of all actions, in the order they were first bound.
    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.actions.iter().map(|a| a.name.as_str())
    }

    /// Aggregates (any pressed, any held since before, any just pressed, any just released).
    fn flags(&self, action: &str, input: &InputState) -> (bool, bool, bool, bool) {
        let Some(action) = self.action(action) else {
            return (false, false, false, false);
        };
        action
            .buttons
            .iter()
            .fold((false, false, false, false), |acc, &b| {
                let (pressed, just_pressed, just_released) = binding_flags(b, input);
                (
                    acc.0 || pressed,
                    acc.1 || (pressed && !just_pressed),
                    acc.2 || just_pressed,
                    acc.3 || just_released,
                )
            })
    }

    /// Whether any binding of `action` is held.
    #[must_use]
    pub fn pressed(&self, action: &str, input: &InputState) -> bool {
        self.flags(action, input).0
    }

    /// Whether `action` went down: a binding was just pressed and none was already held.
    #[must_use]
    pub fn just_pressed(&self, action: &str, input: &InputState) -> bool {
        let (_, held_before, just_pressed, _) = self.flags(action, input);
        just_pressed && !held_before
    }

    /// Whether `action` went up: a binding was just released and none is still held.
    #[must_use]
    pub fn just_released(&self, action: &str, input: &InputState) -> bool {
        let (pressed, _, _, just_released) = self.flags(action, input);
        just_released && !pressed
    }

    /// The combined [`ButtonState`] of `action`.
    #[must_use]
    pub fn state(&self, action: &str, input: &InputState) -> ButtonState {
        if self.pressed(action, input) {
            if self.just_pressed(action, input) {
                ButtonState::JustPressed
            } else {
                ButtonState::Pressed
            }
        } else if self.just_released(action, input) {
            ButtonState::JustReleased
        } else {
            ButtonState::Released
        }
    }

    /// The value of axis `action` in `-1.0..=1.0`: the binding with the largest magnitude.
    #[must_use]
    pub fn axis(&self, action: &str, input: &InputState) -> f32 {
        self.action(action).map_or(0.0, |a| {
            a.axes
                .iter()
                .map(|&b| axis_value(b, input))
                .fold(0.0, |best, v| if v.abs() > best.abs() { v } else { best })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::GamepadId;

    fn map() -> ActionMap {
        let mut actions = ActionMap::new();
        actions
            .bind("Jump", KeyCode::Space)
            .bind("Jump", KeyCode::W)
            .bind("Jump", KeyCode::W) // Duplicate is ignored.
            .bind("Jump", GamepadButton::South)
            .bind("Fire", MouseButton::Left)
            .bind_axis(
                "Move",
                AxisBinding::Keys {
                    negative: KeyCode::A,
                    positive: KeyCode::D,
                },
            )
            .bind_axis(
                "Move",
                AxisBinding::GamepadButtons {
                    negative: GamepadButton::DPadLeft,
                    positive: GamepadButton::DPadRight,
                },
            )
            .bind_axis("Move", GamepadAxis::LeftStickX)
            .bind_axis("Move", GamepadAxis::LeftStickX);
        actions
    }

    #[test]
    fn bindings_are_recorded_once_in_order() {
        let actions = map();
        assert_eq!(
            actions.actions().collect::<Vec<_>>(),
            vec!["Jump", "Fire", "Move"]
        );
        assert_eq!(
            actions.bindings("Jump"),
            &[
                Binding::Key(KeyCode::Space),
                Binding::Key(KeyCode::W),
                Binding::Gamepad(GamepadButton::South)
            ]
        );
        assert_eq!(actions.axis_bindings("Move").len(), 3);
        assert!(actions.bindings("Nope").is_empty() && actions.axis_bindings("Nope").is_empty());
    }

    #[test]
    fn button_action_combines_bindings() {
        let actions = map();
        let mut input = InputState::new();
        assert_eq!(actions.state("Jump", &input), ButtonState::Released);

        input.press_key(KeyCode::Space);
        assert_eq!(actions.state("Jump", &input), ButtonState::JustPressed);
        input.end_frame();

        // A second binding going down while the first is held is not a new press.
        input.press_key(KeyCode::W);
        assert!(actions.pressed("Jump", &input));
        assert!(!actions.just_pressed("Jump", &input));
        assert_eq!(actions.state("Jump", &input), ButtonState::Pressed);
        input.end_frame();

        // Releasing one of two held bindings is not a release.
        input.release_key(KeyCode::Space);
        assert!(!actions.just_released("Jump", &input));
        input.end_frame();
        input.release_key(KeyCode::W);
        assert_eq!(actions.state("Jump", &input), ButtonState::JustReleased);
    }

    #[test]
    fn mouse_and_gamepad_bindings() {
        let actions = map();
        let mut input = InputState::new();
        input.press_mouse_button(MouseButton::Left);
        assert!(actions.just_pressed("Fire", &input));

        input.press_gamepad_button(GamepadId(3), GamepadButton::South);
        assert!(actions.just_pressed("Jump", &input));
        input.end_frame();
        input.release_gamepad_button(GamepadId(3), GamepadButton::South);
        assert!(actions.just_released("Jump", &input));
    }

    #[test]
    fn axis_takes_the_strongest_source() {
        let actions = map();
        let mut input = InputState::new();
        assert_eq!(actions.axis("Move", &input), 0.0);

        input.press_key(KeyCode::A);
        assert_eq!(actions.axis("Move", &input), -1.0);
        input.press_key(KeyCode::D);
        assert_eq!(actions.axis("Move", &input), 0.0, "opposite keys cancel");

        let pad = GamepadId(0);
        input.set_gamepad_axis(pad, GamepadAxis::LeftStickX, 0.575); // 0.5 after dead zone
        assert!((actions.axis("Move", &input) - 0.5).abs() < 1e-5);
        input.press_gamepad_button(pad, GamepadButton::DPadLeft);
        assert_eq!(actions.axis("Move", &input), -1.0);
    }

    #[test]
    fn unknown_and_cleared_actions_read_as_idle() {
        let mut actions = map();
        let mut input = InputState::new();
        input.press_key(KeyCode::Space);
        assert!(!actions.pressed("Nope", &input));
        assert_eq!(actions.axis("Nope", &input), 0.0);
        actions.clear("Jump");
        assert!(!actions.pressed("Jump", &input));
        assert_eq!(actions.state("Jump", &input), ButtonState::Released);
    }
}
