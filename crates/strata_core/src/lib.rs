use std::time::{Duration, Instant};

/// Trait implemented by game applications to hook into the engine lifecycle.
/// Decoupled from windowing and rendering backends for headless unit testing.
pub trait GameLogic {
    /// Called once when the engine finishes initializing.
    fn on_init(&mut self) {}

    /// Called at a deterministic, fixed interval (e.g., 60 times per second).
    /// Place physics, AI, and deterministic simulation state updates here.
    fn on_fixed_update(&mut self, fixed_dt: Duration);

    /// Called once per rendered frame with the variable frame delta time.
    /// Place input polling, camera smoothing, and UI state updates here.
    fn on_update(&mut self, dt: Duration);

    /// Returns the background clear color as normalized RGBA values (0.0 to 1.0).
    fn clear_color(&self) -> [f64; 4] {
        [0.08, 0.10, 0.14, 1.0]
    }
}

/// High-precision frame timer with spiral-of-death delta clamping.
pub struct Clock {
    last_tick: Instant,
    max_frame_delta: Duration,
}

impl Clock {
    /// Creates a new clock with a maximum allowed frame delta (default: 250ms).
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
pub struct FixedTimestep {
    step_duration: Duration,
    accumulator: Duration,
    total_ticks: u64,
}

impl FixedTimestep {
    /// Creates a fixed timestep runner targeting the given tick rate in Hertz (e.g., 60).
    ///
    /// # Panics
    /// Panics if `hz` is zero.
    pub fn from_hz(hz: u32) -> Self {
        assert!(hz > 0, "Tick rate must be greater than 0 Hz");
        Self {
            // Integer division floors to whole nanoseconds. Going through `f64`
            // rounds 1/60 s *up* to 16_666_667ns, so 60 ticks overshoot one
            // second and the accumulator drops a tick on exact-multiple frames.
            step_duration: Duration::from_secs(1) / hz,
            accumulator: Duration::ZERO,
            total_ticks: 0,
        }
    }

    /// Feeds elapsed frame time into the accumulator and executes `step_fn`
    /// as many times as needed to catch up.
    ///
    /// Returns the interpolation factor (`0.0..1.0`) representing leftover time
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
    pub fn step_duration(&self) -> Duration {
        self.step_duration
    }

    /// Returns the total number of fixed ticks executed since startup.
    pub fn total_ticks(&self) -> u64 {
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
        fn new() -> Self {
            Self {
                fixed_updates: 0,
                frame_updates: 0,
                simulated_time: Duration::ZERO,
            }
        }
    }

    impl GameLogic for MockGame {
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
        let mut timestep = FixedTimestep::from_hz(50);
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
        assert!((alpha2 - 0.25).abs() < 1e-6);
    }

    #[test]
    fn fixed_timestep_catches_up_on_slow_frames() {
        let mut timestep = FixedTimestep::from_hz(60);
        let mut game = MockGame::new();

        let _alpha = timestep.accumulate_and_step(Duration::from_millis(100), |dt| {
            game.on_fixed_update(dt);
        });

        assert_eq!(game.fixed_updates, 6);
        assert_eq!(timestep.total_ticks(), 6);
    }

    #[test]
    #[should_panic(expected = "Tick rate must be greater than 0 Hz")]
    fn zero_hz_panics() {
        let _ = FixedTimestep::from_hz(0);
    }
}
