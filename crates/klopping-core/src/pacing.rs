//! Frame scheduling for constant-frame-rate capture.

use std::time::{Duration, Instant};

/// Hands out evenly spaced frame ticks. When the caller falls behind, the ticks it can no
/// longer make are skipped one by one and the rest stay on the same grid, so an overload costs
/// single frames spread over time instead of a burst of late frames followed by a long gap.
#[derive(Debug)]
pub struct FramePacer {
    interval: Duration,
    next: Instant,
}

impl FramePacer {
    pub fn new(fps: u32, start: Instant) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / fps.max(1) as f64),
            next: start,
        }
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// When the next frame is due.
    pub fn next_tick(&self) -> Instant {
        self.next
    }

    /// Take the due tick and schedule the following one, skipping ticks that are already a
    /// full interval or more in the past at `now`.
    pub fn advance(&mut self, now: Instant) -> Instant {
        let tick = self.next;
        self.next += self.interval;
        let late = now.saturating_duration_since(self.next);
        let missed = (late.as_nanos() / self.interval.as_nanos()).min(u32::MAX as u128) as u32;
        self.next += self.interval * missed;
        tick
    }

    /// Restart the grid at `at` (after a deliberate pause).
    pub fn restart_at(&mut self, at: Instant) {
        self.next = at;
    }
}

/// Share of the target framerate below which a second counts as overloaded.
const OVERLOAD_FRACTION: f32 = 0.95;
/// Consecutive seconds needed to raise or clear the overload state, so a loading screen or a
/// single hitch does not flash a warning.
const OVERLOAD_SECONDS: u32 = 3;

/// Decides from per-second framerates whether recording keeps up with the target.
#[derive(Debug, Default)]
pub struct OverloadDetector {
    overloaded: bool,
    streak: u32,
}

impl OverloadDetector {
    /// Feed one second's framerate; returns whether recording is overloaded.
    pub fn observe(&mut self, measured_fps: f32, target_fps: u32) -> bool {
        let slow = measured_fps < target_fps as f32 * OVERLOAD_FRACTION;
        if slow == self.overloaded {
            self.streak = 0;
        } else {
            self.streak += 1;
            if self.streak >= OVERLOAD_SECONDS {
                self.overloaded = slow;
                self.streak = 0;
            }
        }
        self.overloaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate a loop whose every frame takes `work`; returns the gaps between captured
    /// ticks, in whole frames.
    fn simulate(fps: u32, work: Duration, frames: usize) -> Vec<u32> {
        let start = Instant::now();
        let mut pacer = FramePacer::new(fps, start);
        let interval = pacer.interval().as_secs_f64();
        let mut now = start;
        let mut ticks = Vec::new();
        for _ in 0..frames {
            now = now.max(pacer.next_tick());
            ticks.push(pacer.advance(now));
            now += work;
        }
        ticks
            .windows(2)
            .map(|w| ((w[1] - w[0]).as_secs_f64() / interval).round() as u32)
            .collect()
    }

    #[test]
    fn keeps_every_tick_when_work_fits_the_budget() {
        assert!(simulate(144, Duration::from_millis(6), 500).iter().all(|g| *g == 1));
    }

    #[test]
    fn overload_skips_single_frames_instead_of_long_gaps() {
        // 9.3 ms per frame at 144 fps (6.9 ms budget): about 107 fps are possible.
        let gaps = simulate(144, Duration::from_micros(9_300), 1_000);
        assert!(gaps.iter().all(|g| *g <= 2), "gaps {gaps:?}");
        let fps = 144.0 * gaps.len() as f64 / gaps.iter().sum::<u32>() as f64;
        assert!((105.0..110.0).contains(&fps), "{fps} fps");
    }

    #[test]
    fn stall_is_skipped_and_ticks_stay_on_the_grid() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(100, start);
        pacer.advance(start);
        assert_eq!(pacer.advance(start + Duration::from_millis(505)), start + Duration::from_millis(10));
        assert_eq!(pacer.next_tick(), start + Duration::from_millis(500));
    }

    #[test]
    fn overload_needs_a_few_seconds_to_raise_and_clear() {
        let mut d = OverloadDetector::default();
        assert!(!d.observe(100.0, 144));
        assert!(!d.observe(143.5, 144));
        assert!(!d.observe(100.0, 144));
        assert!(!d.observe(100.0, 144));
        assert!(d.observe(100.0, 144));
        assert!(d.observe(144.0, 144));
        assert!(d.observe(144.0, 144));
        assert!(!d.observe(144.0, 144));
    }
}
