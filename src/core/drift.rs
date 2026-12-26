//! Slow PI loop that turns buffer-level error into a playback speed correction.
//!
//! The buffer is an integrator: a speed mismatch of 1 ppm moves it by 1 us every second. With
//! KI = KP^2 / 4 the closed loop is critically damped with a time constant of 2 / KP = 67 s.
//!
//! Some sound devices, virtual ones above all, ask for audio at irregular moments, so the
//! measured level jumps by a whole 10 ms block without anything having drifted. Three things keep
//! such jumps out of the pitch: the level is averaged over several seconds, a large error counts
//! as only 2.5 ms, and the correction itself can only creep. An error too large for that is a job
//! for a clean resync, see `out_of_bounds`.

/// Correction per second of buffer error (1 ms of error gives 30 ppm).
const KP: f64 = 0.03;
const KI: f64 = KP * KP / 4.0;
/// Averaging of the measured level, in seconds.
const SMOOTH_S: f64 = 5.0;
/// Larger errors are treated as this large, which limits the proportional part to 75 ppm.
const MAX_ERR_S: f64 = 0.0025;
/// How fast the correction may change, in ppm per second.
pub const MAX_SLEW_PPM: f64 = 5.0;
/// Hard limit. Real sound cards are normally within 100 ppm of each other.
pub const MAX_PPM: f64 = 300.0;

#[derive(Default)]
pub struct DriftController {
    smoothed_err: f64,
    /// Learned speed difference, as a fraction.
    integral: f64,
    /// Correction in use, in ppm.
    ppm: f64,
}

impl DriftController {
    /// `err_s` is buffer level minus target in seconds, `dt_s` the time since the last call.
    /// Returns the correction in ppm; positive means play faster.
    pub fn update(&mut self, err_s: f64, dt_s: f64) -> f64 {
        const MAX: f64 = MAX_PPM * 1e-6;
        let dt = dt_s.clamp(0.0, 0.1);
        self.smoothed_err += (err_s - self.smoothed_err) * (dt / (SMOOTH_S + dt));
        let err = self.smoothed_err.clamp(-MAX_ERR_S, MAX_ERR_S);
        self.integral = (self.integral + KI * err * dt).clamp(-MAX, MAX);
        let wanted = (KP * err + self.integral).clamp(-MAX, MAX) * 1e6;
        let step = MAX_SLEW_PPM * dt;
        self.ppm += (wanted - self.ppm).clamp(-step, step);
        self.ppm
    }

    /// True when the averaged level is so far from `target_s` that skipping or refilling once is
    /// better than minutes of wrong pitch.
    pub fn out_of_bounds(&self, target_s: f64) -> bool {
        let err = self.smoothed_err;
        err > target_s.max(0.03) * 0.75 || err < -target_s * 0.6
    }

    /// The buffer was re-aligned to its target: forget the error, keep the learned drift.
    pub fn realigned(&mut self) {
        self.smoothed_err = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_sized_jumps_hardly_move_the_pitch() {
        // The level sequence seen on a virtual sound device, in ms around a 40 ms target,
        // each held for a while. They average to zero, as they do when nothing has drifted.
        let jumps = [-9.0, 11.0, -19.0, 18.0, 0.0, 10.0, -10.0, 9.0, -10.0, 0.0];
        for hold_s in [0.01, 0.5, 2.0, 5.0] {
            let mut c = DriftController::default();
            let mut worst = 0f64;
            let mut last = 0.0;
            for i in 0..60_000u32 {
                let jump = jumps[(i as f64 * 0.01 / hold_s) as usize % jumps.len()];
                let ppm = c.update(jump * 1e-3, 0.01);
                assert!((ppm - last).abs() <= MAX_SLEW_PPM * 0.01 + 1e-9);
                assert!(!c.out_of_bounds(0.04));
                last = ppm;
                worst = worst.max(ppm.abs());
            }
            assert!(worst < 70.0, "jumps every {hold_s} s moved the speed by {worst:.0} ppm");
        }
    }

    #[test]
    fn a_far_off_level_asks_for_a_resync() {
        for (err, expect) in [(0.05, true), (-0.035, true), (0.012, false), (-0.012, false)] {
            let mut c = DriftController::default();
            (0..3000).for_each(|_| { c.update(err, 0.01); });
            assert_eq!(c.out_of_bounds(0.04), expect, "{err}");
        }
    }
}
