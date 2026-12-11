use std::marker::PhantomData;

/// Frame-accurate state of a digital button (FR-3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ButtonState {
    /// Went down since the last observation (first frame, or first fixed tick, held).
    JustPressed,
    /// Held down.
    Pressed,
    /// Went up since the last observation.
    JustReleased,
    /// Up.
    Released,
}

impl ButtonState {
    /// `JustPressed` or `Pressed`.
    #[must_use]
    pub const fn is_down(self) -> bool {
        matches!(self, Self::JustPressed | Self::Pressed)
    }
}

/// Which consumer is reading transitions.
///
/// Per-frame systems and fixed-tick systems observe `JustPressed` / `JustReleased`
/// independently, so a fixed-update system sees each transition exactly once, even when zero
/// or several fixed ticks run in one frame (FR-3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InputPhase {
    /// Variable-rate code (`First`, `Update`, `Render`, `Last`). Cleared every frame.
    #[default]
    Frame,
    /// Fixed-timestep code (`FixedUpdate`). Cleared after every fixed tick.
    Fixed,
}

/// A device button that maps to a small dense index.
pub trait InputButton: Copy + 'static {
    /// Number of distinct buttons of this type.
    const COUNT: usize;

    /// Dense index in `0..COUNT`.
    fn index(self) -> usize;
}

/// Fixed-size bitset: no heap allocation, deterministic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BitSet([u64; 4]);

impl BitSet {
    pub(crate) const CAPACITY: usize = 256;

    pub(crate) const fn get(self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }

    pub(crate) const fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub(crate) const fn clear(&mut self, i: usize) {
        self.0[i / 64] &= !(1 << (i % 64));
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.0[0] == 0 && self.0[1] == 0 && self.0[2] == 0 && self.0[3] == 0
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Transitions {
    just_pressed: BitSet,
    just_released: BitSet,
}

impl Transitions {
    const EMPTY: Self = Self {
        just_pressed: BitSet([0; 4]),
        just_released: BitSet([0; 4]),
    };
}

/// Pressed state and per-phase transitions for one kind of button.
#[derive(Debug, Clone)]
pub(crate) struct ButtonInput<T> {
    pressed: BitSet,
    frame: Transitions,
    fixed: Transitions,
    _button: PhantomData<T>,
}

impl<T> Default for ButtonInput<T> {
    fn default() -> Self {
        Self::new_const()
    }
}

impl<T> ButtonInput<T> {
    pub(crate) const fn new_const() -> Self {
        Self {
            pressed: BitSet([0; 4]),
            frame: Transitions::EMPTY,
            fixed: Transitions::EMPTY,
            _button: PhantomData,
        }
    }
}

impl<T: InputButton> ButtonInput<T> {
    const fn transitions(&self, phase: InputPhase) -> &Transitions {
        match phase {
            InputPhase::Frame => &self.frame,
            InputPhase::Fixed => &self.fixed,
        }
    }

    /// Marks `button` down. Repeated presses while held (key repeat) are ignored.
    pub(crate) fn press(&mut self, button: T) {
        let i = button.index();
        if !self.pressed.get(i) {
            self.pressed.set(i);
            self.frame.just_pressed.set(i);
            self.fixed.just_pressed.set(i);
        }
    }

    /// Marks `button` up. Releasing a button that is not down is ignored.
    pub(crate) fn release(&mut self, button: T) {
        let i = button.index();
        if self.pressed.get(i) {
            self.pressed.clear(i);
            self.frame.just_released.set(i);
            self.fixed.just_released.set(i);
        }
    }

    /// Releases every held button (e.g. when the window loses focus).
    pub(crate) fn release_all(&mut self) {
        for i in 0..T::COUNT.min(BitSet::CAPACITY) {
            if self.pressed.get(i) {
                self.pressed.clear(i);
                self.frame.just_released.set(i);
                self.fixed.just_released.set(i);
            }
        }
    }

    pub(crate) fn pressed(&self, button: T) -> bool {
        self.pressed.get(button.index())
    }

    pub(crate) fn just_pressed(&self, button: T, phase: InputPhase) -> bool {
        self.transitions(phase).just_pressed.get(button.index())
    }

    pub(crate) fn just_released(&self, button: T, phase: InputPhase) -> bool {
        self.transitions(phase).just_released.get(button.index())
    }

    pub(crate) fn state(&self, button: T, phase: InputPhase) -> ButtonState {
        if self.pressed(button) {
            if self.just_pressed(button, phase) {
                ButtonState::JustPressed
            } else {
                ButtonState::Pressed
            }
        } else if self.just_released(button, phase) {
            ButtonState::JustReleased
        } else {
            ButtonState::Released
        }
    }

    pub(crate) const fn any_pressed(&self) -> bool {
        !self.pressed.is_empty()
    }

    /// Forgets `phase`'s transitions (they have been observed).
    pub(crate) fn clear_transitions(&mut self, phase: InputPhase) {
        match phase {
            InputPhase::Frame => self.frame = Transitions::EMPTY,
            InputPhase::Fixed => self.fixed = Transitions::EMPTY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct B(usize);
    impl InputButton for B {
        const COUNT: usize = 200;
        fn index(self) -> usize {
            self.0
        }
    }

    #[test]
    fn bitset_spans_all_words() {
        let mut bits = BitSet::default();
        assert!(bits.is_empty());
        for i in [0, 63, 64, 130, 255] {
            bits.set(i);
            assert!(bits.get(i));
        }
        assert!(!bits.get(1));
        for i in [0, 63, 64, 130, 255] {
            bits.clear(i);
        }
        assert!(bits.is_empty());
    }

    #[test]
    fn press_release_cycle_and_repeat_suppression() {
        let mut input = ButtonInput::<B>::default();
        let f = InputPhase::Frame;
        assert_eq!(input.state(B(150), f), ButtonState::Released);

        input.press(B(150));
        input.press(B(150)); // OS key repeat
        assert_eq!(input.state(B(150), f), ButtonState::JustPressed);
        assert!(input.state(B(150), f).is_down());
        input.clear_transitions(f);
        assert_eq!(input.state(B(150), f), ButtonState::Pressed);
        assert!(input.any_pressed());

        input.release(B(150));
        input.release(B(150));
        assert_eq!(input.state(B(150), f), ButtonState::JustReleased);
        input.clear_transitions(f);
        assert_eq!(input.state(B(150), f), ButtonState::Released);
        assert!(!input.state(B(150), f).is_down());
    }

    #[test]
    fn phases_clear_independently() {
        let mut input = ButtonInput::<B>::default();
        input.press(B(3));
        input.clear_transitions(InputPhase::Frame);
        assert!(!input.just_pressed(B(3), InputPhase::Frame));
        assert!(input.just_pressed(B(3), InputPhase::Fixed));
        input.clear_transitions(InputPhase::Fixed);
        assert!(!input.just_pressed(B(3), InputPhase::Fixed));
    }

    #[test]
    fn press_and_release_within_one_frame_reports_both() {
        let mut input = ButtonInput::<B>::default();
        input.press(B(1));
        input.release(B(1));
        assert!(input.just_pressed(B(1), InputPhase::Fixed));
        assert!(input.just_released(B(1), InputPhase::Fixed));
        assert_eq!(
            input.state(B(1), InputPhase::Fixed),
            ButtonState::JustReleased
        );
    }

    #[test]
    fn release_all_emits_releases() {
        let mut input = ButtonInput::<B>::default();
        input.press(B(0));
        input.press(B(199));
        input.clear_transitions(InputPhase::Frame);
        input.release_all();
        assert!(!input.any_pressed());
        assert!(input.just_released(B(199), InputPhase::Frame));
    }
}
