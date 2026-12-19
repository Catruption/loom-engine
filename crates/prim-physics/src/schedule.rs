//! Caller-owned rest state for fixed-step physics.
//!
//! Sleep is data, not a hidden subsystem: the caller keeps a `SleepTracker`
//! between ticks and passes it to `step_world_scheduled`. Nothing here holds
//! bodies, constraints, or a clock. A body that has been still for long enough
//! stops being integrated and its constraint bindings stop being solved until
//! something wakes it.
//!
//! Wake events are explicit. Gameplay that removes support, changes a drive,
//! or teleports a body should call `wake` (or `wake_all`); contacts with a
//! moving body wake the whole constraint assembly automatically.

/// Per-body stillness counters. Indexed by the same body slots passed to the
/// solver; no entity handles are stored.
#[derive(Clone, Debug, PartialEq)]
pub struct SleepTracker {
    still_ticks: Vec<u32>,
    asleep: Vec<bool>,
    speed_squared: f32,
    required_ticks: u32,
}

/// Default speed below which a body counts as still, in units per second.
pub const DEFAULT_SLEEP_SPEED: f32 = 0.01;
/// Default number of consecutive still steps before a body sleeps.
pub const DEFAULT_SLEEP_TICKS: u32 = 30;

impl SleepTracker {
    pub fn new(body_count: usize) -> Self {
        Self::with_thresholds(body_count, DEFAULT_SLEEP_SPEED, DEFAULT_SLEEP_TICKS)
    }

    /// `speed` is compared as squared magnitude, so it must be non-negative;
    /// `ticks` is clamped to at least one.
    pub fn with_thresholds(body_count: usize, speed: f32, ticks: u32) -> Self {
        Self {
            still_ticks: vec![0; body_count],
            asleep: vec![false; body_count],
            speed_squared: speed.max(0.0) * speed.max(0.0),
            required_ticks: ticks.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.asleep.len()
    }

    pub fn is_empty(&self) -> bool {
        self.asleep.is_empty()
    }

    pub fn is_asleep(&self, body: usize) -> bool {
        self.asleep.get(body).copied().unwrap_or(false)
    }

    pub fn sleeping_count(&self) -> usize {
        self.asleep.iter().filter(|&&asleep| asleep).count()
    }

    pub fn speed_squared(&self) -> f32 {
        self.speed_squared
    }

    /// Grow or shrink to match a body slice. New slots start awake.
    pub fn resize(&mut self, body_count: usize) {
        self.still_ticks.resize(body_count, 0);
        self.asleep.resize(body_count, false);
    }

    pub fn wake(&mut self, body: usize) {
        if body < self.asleep.len() {
            self.asleep[body] = false;
            self.still_ticks[body] = 0;
        }
    }

    pub fn wake_all(&mut self) {
        for (asleep, still) in self.asleep.iter_mut().zip(self.still_ticks.iter_mut()) {
            *asleep = false;
            *still = 0;
        }
    }

    /// Record one step of motion. Moving bodies wake immediately; still bodies
    /// accumulate an age and sleep once it reaches the configured tick count.
    pub fn observe(&mut self, body: usize, moving: bool) {
        if body >= self.asleep.len() {
            return;
        }
        if moving {
            self.wake(body);
            return;
        }
        self.still_ticks[body] += 1;
        if self.still_ticks[body] >= self.required_ticks {
            self.asleep[body] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_sleep_after_the_configured_number_of_still_steps() {
        let mut tracker = SleepTracker::with_thresholds(2, 0.5, 3);
        assert!(!tracker.is_asleep(0));
        tracker.observe(0, false);
        tracker.observe(0, false);
        assert!(!tracker.is_asleep(0));
        tracker.observe(0, false);
        assert!(tracker.is_asleep(0));
        assert_eq!(tracker.sleeping_count(), 1);
    }

    #[test]
    fn motion_and_explicit_wakes_clear_sleep() {
        let mut tracker = SleepTracker::with_thresholds(1, 0.5, 1);
        tracker.observe(0, false);
        assert!(tracker.is_asleep(0));
        tracker.observe(0, true);
        assert!(!tracker.is_asleep(0));
        tracker.observe(0, false);
        tracker.wake(0);
        assert!(!tracker.is_asleep(0));
        tracker.wake_all();
        assert_eq!(tracker.sleeping_count(), 0);
    }

    #[test]
    fn resize_keeps_existing_slots_and_starts_new_ones_awake() {
        let mut tracker = SleepTracker::with_thresholds(1, 0.5, 1);
        tracker.observe(0, false);
        tracker.resize(3);
        assert!(tracker.is_asleep(0));
        assert!(!tracker.is_asleep(1));
        assert_eq!(tracker.len(), 3);
        tracker.resize(1);
        assert_eq!(tracker.len(), 1);
    }

    #[test]
    fn invalid_still_observations_are_ignored() {
        let mut tracker = SleepTracker::new(1);
        tracker.observe(9, false);
        tracker.wake(9);
        assert_eq!(tracker.sleeping_count(), 0);
    }
}
