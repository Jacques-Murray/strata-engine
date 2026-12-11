#![forbid(unsafe_code)]

use std::time::Duration;
use strata_app::{EngineApp, EngineConfig, Renderer2D};
use strata_core::GameLogic;

struct Phase1Demo {
    elapsed_secs: f64,
    tick_count: u64,
}

impl Phase1Demo {
    const fn new() -> Self {
        Self {
            elapsed_secs: 0.0,
            tick_count: 0,
        }
    }
}

impl GameLogic<Renderer2D<'_>> for Phase1Demo {
    fn on_init(&mut self, _renderer: &mut Renderer2D<'_>) {
        log::info!("Phase 1 Demo initialized.");
    }

    fn on_fixed_update(&mut self, fixed_dt: Duration) {
        self.elapsed_secs += fixed_dt.as_secs_f64();
        self.tick_count += 1;

        if self.tick_count.is_multiple_of(60) {
            log::info!("1 second elapsed ({} fixed ticks)", self.tick_count);
        }
    }

    fn on_update(&mut self, _dt: Duration) {}

    fn clear_color(&self) -> [f64; 4] {
        let r = 0.08 + 0.04 * self.elapsed_secs.sin();
        let g = 0.12 + 0.05 * (self.elapsed_secs * 0.7).cos();
        let b = 0.20 + 0.06 * (self.elapsed_secs * 0.5).sin();
        [r, g, b, 1.0]
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let config = EngineConfig {
        title: "Strata Engine - Phase 1 (Fixed Timestep)".to_string(),
        fixed_tick_hz: 60.0,
    };

    let app = EngineApp::new(config, Phase1Demo::new())?;
    app.run()
}
