#![forbid(unsafe_code)]
//! Input state tracking and action mapping for Strata Engine (SRS §3.3).
//!
//! - [`InputState`]: keyboard keys, mouse buttons, cursor, scroll wheel and gamepads, with
//!   `JustPressed`/`Pressed`/`JustReleased`/`Released` transitions tracked separately for
//!   per-frame and fixed-tick code (FR-3.4).
//! - [`ActionMap`]: logical actions bound to any number of physical inputs (FR-3.5).
//! - [`GamepadId`]: stable ids for gamepads connected at runtime (FR-3.6).
//!
//! The crate has no windowing dependency: it defines its own [`KeyCode`], [`MouseButton`],
//! [`GamepadButton`] and [`GamepadAxis`] enums, and `strata_app` translates `winit` and
//! `gilrs` events into them. It can therefore be tested headless.

mod action;
mod button;
mod devices;
mod state;

pub use action::{ActionMap, AxisBinding, Binding};
pub use button::{ButtonState, InputButton, InputPhase};
pub use devices::{GamepadAxis, GamepadButton, GamepadId, KeyCode, MouseButton};
pub use state::{DEFAULT_DEAD_ZONE, InputState};
