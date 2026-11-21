/// A fixed simulation tick. The unit of time for the game.
///
/// Everything that happens per-tick reads this, never wall-clock time.
/// This is what makes effects, animations, and network prediction
/// deterministic across machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Tick(pub u64);

impl Tick {
    pub const ZERO: Tick = Tick(0);
    pub fn next(self) -> Self { Tick(self.0 + 1) }
}

/// Sub-tick resolution. One tick = 1_000_000 sub-ticks.
///
/// Chosen so that `real_dt * tick_rate * 1_000_000` rounds to an
/// integer without losing meaningful precision for common tick rates
/// (30, 60, 120, 144, 240).
const SUB_TICKS_PER_TICK: u64 = 1_000_000;

/// The simulation clock. Advances at a fixed rate, independent of
/// the renderer's frame rate.
pub struct TimeBase {
    tick_rate: u32,
    tick: Tick,
    accumulated_sub_ticks: u64,
}

impl TimeBase {
    pub fn new(tick_rate: u32) -> Self {
        assert!(tick_rate > 0, "tick rate must be positive");
        Self { tick_rate, tick: Tick::ZERO, accumulated_sub_ticks: 0 }
    }

    pub fn tick_rate(&self) -> u32 { self.tick_rate }
    pub fn tick(&self) -> Tick { self.tick }

    pub fn tick_duration(&self) -> f64 {
        1.0 / self.tick_rate as f64
    }

    /// Advance by `real_dt` seconds of wall-clock time.
    /// Returns how many ticks to run this frame.
    pub fn advance(&mut self, real_dt: f64) -> u32 {
        if real_dt <= 0.0 {
            return 0;
        }
        let sub_ticks_per_second = self.tick_rate as f64 * SUB_TICKS_PER_TICK as f64;
        let dt_sub_ticks = (real_dt * sub_ticks_per_second).round() as u64;
        self.accumulated_sub_ticks += dt_sub_ticks;
        let ticks = self.accumulated_sub_ticks / SUB_TICKS_PER_TICK;
        self.accumulated_sub_ticks -= ticks * SUB_TICKS_PER_TICK;
        self.tick = Tick(self.tick.0 + ticks);
        ticks as u32
    }

    /// Fractional position between the previous tick and the current
    /// one, in `[0, 1)`. The renderer interpolates by this.
    pub fn interpolation(&self) -> f32 {
        self.accumulated_sub_ticks as f32 / SUB_TICKS_PER_TICK as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_advances_at_fixed_rate() {
        let mut t = TimeBase::new(60);
        assert_eq!(t.tick(), Tick::ZERO);
        // 1 second of real time = 60 ticks at 60 Hz.
        let ticks = t.advance(1.0);
        assert_eq!(ticks, 60);
        assert_eq!(t.tick(), Tick(60));
    }

    #[test]
    fn accumulator_carries_fractional_time() {
        let mut t = TimeBase::new(60);
        let dur = t.tick_duration();
        // Advance by half a tick: no ticks yet.
        assert_eq!(t.advance(dur * 0.5), 0);
        assert_eq!(t.tick(), Tick::ZERO);
        // Advance by another half: exactly one tick.
        assert_eq!(t.advance(dur * 0.5), 1);
        assert_eq!(t.tick(), Tick(1));
    }

    #[test]
    fn interpolation_is_zero_right_after_tick() {
        let mut t = TimeBase::new(60);
        t.advance(t.tick_duration());
        assert!(t.interpolation() < 1e-5);
    }
}
