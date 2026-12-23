//! Cycle counter for guided calibration: counts repetitions by confirmed
//! bottom→top turns of the angle, without preset thresholds.

/// Smallest observed range (degrees) that may produce counted reps.
/// Below it the signal is treated as noise — calibration counts nothing.
const CALIB_MIN_AMPLITUDE: f32 = 6.0;

/// Turn band as a fraction of the observed amplitude.
const CALIB_TURN_RATIO: f32 = 0.25;

/// Turn band bounds (degrees): a small movement needs a sensitive band,
/// a large one must not require a huge climb to register.
const CALIB_TURN_MIN: f32 = 3.0;

const CALIB_TURN_MAX: f32 = 12.0;

/// Consecutive frames above the bottom extremum + band that confirm the
/// ascent turn (a rep). A single-frame spike up from the bottom is jitter.
const CALIB_CONFIRM_SAMPLES: u8 = 2;

/// Cycle counter for guided calibration: counts repetitions by confirmed
/// bottom→top turns of the smoothed angle, without preset thresholds.
/// It tells us the user performed the required number of repetitions
/// while we accumulate the min/max range for calibration.
///
/// Noise resistance (calibration runs on a jittery pose signal):
/// - the turn band scales with the observed amplitude (see the constants):
///   a jittery wiggle cannot trigger a turn, and a full-range movement
///   registers without crawling through a fixed narrow band — the old fixed
///   4° band let bottom jitter re-arm the direction and swallow a rep
///   (two reps counted as one);
/// - the ascent turn must hold for `CALIB_CONFIRM_SAMPLES` consecutive
///   frames — a single spike up from the bottom does not count;
/// - nothing counts until the observed amplitude reaches
///   `CALIB_MIN_AMPLITUDE`.
#[derive(Debug, Clone)]
pub struct CycleCounter {
    reps: u32,
    init: bool,
    /// Local minimum of the current descent (candidate for the "bottom")
    extremum: f32,
    /// -1 = going down, +1 = going up
    direction: i8,
    /// Highest and lowest angle observed since init — their difference is
    /// the amplitude that scales the turn band.
    high: f32,
    low: f32,
    /// Consecutive frames above the bottom extremum + band (ascent confirmation).
    above_streak: u8,
}

impl Default for CycleCounter {
    fn default() -> Self {
        Self {
            reps: 0,
            init: false,
            extremum: 0.0,
            direction: 0,
            high: 0.0,
            low: 0.0,
            above_streak: 0,
        }
    }
}

impl CycleCounter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reps(&self) -> u32 {
        self.reps
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Return true when one cycle is complete (a turn from the bottom confirmed).
    pub fn update(&mut self, angle: f32) -> bool {
        if !angle.is_finite() {
            self.reset();
            return false;
        }
        if !self.init {
            self.init = true;
            self.extremum = angle;
            self.high = angle;
            self.low = angle;
            return false;
        }
        // Observed range so far — it decides the turn band.
        if angle > self.high {
            self.high = angle;
        }
        if angle < self.low {
            self.low = angle;
        }
        let amplitude = self.high - self.low;
        if amplitude < CALIB_MIN_AMPLITUDE {
            return false; // movement too small — noise, not a rep
        }
        let turn = (CALIB_TURN_RATIO * amplitude).clamp(CALIB_TURN_MIN, CALIB_TURN_MAX);

        if angle < self.extremum - turn {
            // The bottom goes lower — still descending.
            self.extremum = angle;
            self.direction = -1;
            self.above_streak = 0;
            return false;
        }
        if self.direction == -1 {
            // Possible ascent from the bottom: confirm it over consecutive
            // frames; a single spike above the band is jitter.
            if angle > self.extremum + turn {
                self.above_streak += 1;
                if self.above_streak >= CALIB_CONFIRM_SAMPLES {
                    self.reps += 1;
                    self.direction = 1;
                    self.above_streak = 0;
                    self.extremum = angle;
                    return true;
                }
            } else {
                self.above_streak = 0; // back into the band — not a confirmed ascent
            }
            return false;
        }
        // Ascending: track the top.
        if angle > self.extremum + turn {
            self.extremum = angle;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycle_counter_counts_three_reps() {
        let mut c = CycleCounter::new();
        let mut completed = 0;
        for _ in 0..3 {
            for a in (90..=160).rev().step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
            for a in (90..=160).step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
        }
        assert_eq!(c.reps(), 3, "reps={}", c.reps());
        assert_eq!(completed, 3);
    }

    #[test]
    fn cycle_counter_ignores_noise() {
        let mut c = CycleCounter::new();
        // small noise around 150° (amplitude 2° < TURN) is not a repetition
        for i in 0..40 {
            let a = 150.0 + ((i % 2) as f32) * 2.0;
            assert!(!c.update(a));
        }
        assert_eq!(c.reps(), 0);
    }

    #[test]
    fn cycle_counter_counts_consecutive_reps() {
        // The reported bug: two full reps in a row must count as two — the
        // adaptive band + confirmed ascent must not swallow a rep.
        let mut c = CycleCounter::new();
        let mut completed = 0;
        for _ in 0..2 {
            for a in (90..=160).rev().step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
            for a in (90..=160).step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
        }
        assert_eq!(c.reps(), 2, "reps={}", c.reps());
        assert_eq!(completed, 2);
    }

    #[test]
    fn cycle_counter_bottom_spike_does_not_count() {
        let mut c = CycleCounter::new();
        // descend to the bottom (the range is established by the descent)
        for a in (90..=160).rev().step_by(5) {
            c.update(a as f32);
        }
        // a single-frame spike up from the bottom, then back down: not a rep
        assert!(!c.update(110.0)); // above bottom+band — streak 1
        assert!(!c.update(92.0)); // back into the band — streak reset
        // a real, sustained ascent counts exactly one rep
        let mut completed = 0;
        for a in (95..=160).step_by(5) {
            if c.update(a as f32) {
                completed += 1;
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(c.reps(), 1);
    }

    #[test]
    fn cycle_counter_ignores_small_amplitude() {
        // 4° swings around 120° — amplitude below CALIB_MIN_AMPLITUDE:
        // nothing counts until the movement is meaningful.
        let mut c = CycleCounter::new();
        for i in 0..40 {
            let a = 120.0 + ((i % 2) as f32) * 4.0;
            assert!(!c.update(a));
        }
        assert_eq!(c.reps(), 0);
    }
}
