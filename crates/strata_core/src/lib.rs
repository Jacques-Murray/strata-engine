#![forbid(unsafe_code)]

use std::fmt;
use std::time::{Duration, Instant};

mod transform;
mod transform3d;

pub use transform::Transform2D;
pub use transform3d::Transform3D;

/// Re-exported linear algebra primitives for engine-wide consistency.
pub mod math {
    pub use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
}

/// Errors returned when configuring a [`FixedTimestep`].
#[derive(Debug, Clone, PartialEq)]
pub enum TimestepError {
    /// Tick frequency must be finite and strictly greater than `0.0`.
    InvalidFrequency(f64),
}

impl fmt::Display for TimestepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrequency(hz) => {
                write!(
                    f,
                    "invalid tick frequency ({hz} Hz): must be finite and > 0.0"
                )
            }
        }
    }
}

impl std::error::Error for TimestepError {}

/// Trait implemented by game applications to hook into the engine lifecycle.
///
/// Generic over `R` (the renderer frontend) so games can load textures, drive the camera and
/// submit sprites, while `strata_core` stays free of any `wgpu`/`winit` dependency.
pub trait GameLogic<R = ()> {
    /// Called once when the engine finishes initializing.
    fn on_init(&mut self, _renderer: &mut R) {}

    /// Called when the OS window is resized (physical pixels).
    fn on_resize(&mut self, _width: u32, _height: u32) {}

    /// Called at a deterministic, fixed interval (e.g., 60 times per second).
    /// Place physics, AI, and deterministic simulation state updates here.
    fn on_fixed_update(&mut self, fixed_dt: Duration);

    /// Called once per rendered frame with the variable frame delta time.
    /// Place input polling, camera smoothing, and UI state updates here.
    fn on_update(&mut self, dt: Duration);

    /// Called during the render phase to submit draw commands. `alpha` is the fixed-timestep
    /// interpolation factor in `[0.0, 1.0)`.
    fn on_render(&mut self, _renderer: &mut R, _alpha: f64) {}

    /// Returns the background clear color as normalized RGBA values (`0.0..=1.0`).
    fn clear_color(&self) -> [f64; 4] {
        [0.08, 0.10, 0.14, 1.0]
    }
}

/// High-precision monotonic frame timer with spiral-of-death delta clamping.
pub struct Clock {
    last_tick: Instant,
    max_frame_delta: Duration,
}

impl Clock {
    /// Creates a new clock with a maximum allowed frame delta.
    #[must_use]
    pub fn new(max_frame_delta: Duration) -> Self {
        Self {
            last_tick: Instant::now(),
            max_frame_delta,
        }
    }

    /// Advances the clock and returns the clamped elapsed time since the last call.
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let raw_delta = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        raw_delta.min(self.max_frame_delta)
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new(Duration::from_millis(250))
    }
}

/// Deterministic fixed-timestep accumulator.
#[derive(Debug)]
pub struct FixedTimestep {
    step_duration: Duration,
    accumulator: Duration,
    total_ticks: u64,
}

impl FixedTimestep {
    /// Creates a fixed timestep runner targeting the given tick rate in Hertz (e.g., `60.0`).
    ///
    /// # Errors
    /// Returns [`TimestepError::InvalidFrequency`] if `hz` is `NaN`, infinite, zero, or negative.
    pub fn from_hz(hz: f64) -> Result<Self, TimestepError> {
        if !hz.is_finite() || hz <= 0.0 {
            return Err(TimestepError::InvalidFrequency(hz));
        }

        Ok(Self {
            step_duration: Duration::from_secs_f64(1.0 / hz),
            accumulator: Duration::ZERO,
            total_ticks: 0,
        })
    }

    /// Feeds elapsed frame time into the accumulator and executes `step_fn`
    /// as many times as needed to catch up.
    ///
    /// Returns the interpolation factor `alpha` in `[0.0, 1.0)` representing leftover time
    /// toward the next fixed tick.
    pub fn accumulate_and_step<F>(&mut self, frame_delta: Duration, mut step_fn: F) -> f64
    where
        F: FnMut(Duration),
    {
        self.accumulator += frame_delta;

        while self.accumulator >= self.step_duration {
            step_fn(self.step_duration);
            self.accumulator -= self.step_duration;
            self.total_ticks += 1;
        }

        self.accumulator.as_secs_f64() / self.step_duration.as_secs_f64()
    }

    /// Returns the configured fixed step duration.
    #[must_use]
    pub const fn step_duration(&self) -> Duration {
        self.step_duration
    }

    /// Returns the total number of fixed ticks executed since startup.
    #[must_use]
    pub const fn total_ticks(&self) -> u64 {
        self.total_ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockGame {
        fixed_updates: u32,
        frame_updates: u32,
        simulated_time: Duration,
    }

    impl MockGame {
        const fn new() -> Self {
            Self {
                fixed_updates: 0,
                frame_updates: 0,
                simulated_time: Duration::ZERO,
            }
        }
    }

    impl GameLogic<()> for MockGame {
        fn on_fixed_update(&mut self, fixed_dt: Duration) {
            self.fixed_updates += 1;
            self.simulated_time += fixed_dt;
        }

        fn on_update(&mut self, _dt: Duration) {
            self.frame_updates += 1;
        }
    }

    #[test]
    fn fixed_timestep_accumulates_sub_step_deltas() {
        let mut timestep = FixedTimestep::from_hz(50.0).expect("50 Hz is valid");
        let mut game = MockGame::new();

        let alpha1 = timestep.accumulate_and_step(Duration::from_millis(10), |dt| {
            game.on_fixed_update(dt);
        });
        assert_eq!(game.fixed_updates, 0);
        assert!((alpha1 - 0.5).abs() < 1e-6);

        let alpha2 = timestep.accumulate_and_step(Duration::from_millis(15), |dt| {
            game.on_fixed_update(dt);
        });
        assert_eq!(game.fixed_updates, 1);
        assert_eq!(timestep.total_ticks(), 1);
        assert!((alpha2 - 0.25).abs() < 1e-9);
    }

    #[test]
    fn fixed_timestep_catches_up_on_slow_frames() {
        let mut timestep = FixedTimestep::from_hz(60.0).expect("60 Hz is valid");
        let mut game = MockGame::new();

        let _alpha = timestep.accumulate_and_step(Duration::from_millis(105), |dt| {
            game.on_fixed_update(dt);
        });

        assert_eq!(game.fixed_updates, 6);
        assert_eq!(timestep.total_ticks(), 6);
    }

    #[test]
    fn invalid_frequencies_return_error() {
        assert_eq!(
            FixedTimestep::from_hz(0.0).unwrap_err(),
            TimestepError::InvalidFrequency(0.0)
        );
        assert_eq!(
            FixedTimestep::from_hz(-30.0).unwrap_err(),
            TimestepError::InvalidFrequency(-30.0)
        );
        assert!(FixedTimestep::from_hz(f64::NAN).is_err());
        assert!(FixedTimestep::from_hz(f64::INFINITY).is_err());
    }

    #[test]
    fn timestep_error_explains_the_frequency() {
        let message = TimestepError::InvalidFrequency(-30.0).to_string();
        assert_eq!(
            message,
            "invalid tick frequency (-30 Hz): must be finite and > 0.0"
        );
    }

    #[test]
    fn step_duration_is_the_reciprocal_of_the_frequency() {
        let timestep = FixedTimestep::from_hz(50.0).expect("50 Hz is valid");
        assert_eq!(timestep.step_duration(), Duration::from_millis(20));
    }

    #[test]
    fn clock_clamps_long_frames() {
        let mut clamped = Clock::new(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(clamped.tick(), Duration::ZERO);

        let mut clock = Clock::default();
        std::thread::sleep(Duration::from_millis(2));
        let delta = clock.tick();
        assert!(delta >= Duration::from_millis(2), "{delta:?}");
        assert!(delta <= Duration::from_millis(250), "{delta:?}");
    }

    #[test]
    fn game_logic_hooks_default_to_doing_nothing() {
        let mut game = MockGame::new();
        game.on_init(&mut ());
        game.on_resize(1280, 720);
        game.on_update(Duration::from_millis(16));
        game.on_render(&mut (), 0.5);
        assert_eq!(game.frame_updates, 1);
        assert_eq!(game.fixed_updates, 0);
        assert_eq!(game.clear_color(), [0.08, 0.10, 0.14, 1.0]);
    }
}
