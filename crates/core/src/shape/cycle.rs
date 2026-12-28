//! Cycle counter for guided calibration: counts repetitions by confirmed
//! bottom→top turns of the stroke signal, without preset thresholds.

/// Settings of the calibration cycle counter, in stroke units.
#[derive(Debug, Clone)]
pub struct CycleConfig {
    /// Smallest observed range (stroke units) that may produce counted reps.
    /// Below it the signal is treated as noise — calibration counts nothing.
    pub min_amplitude: f32,
    /// Turn band as a fraction of the observed amplitude.
    pub turn_ratio: f32,
    /// Turn band bounds (stroke units): a small movement needs a sensitive
    /// band, a large one must not require a huge climb to register.
    pub turn_min: f32,
    pub turn_max: f32,
    /// How long (ms) the stroke must stay above the bottom extremum + band
    /// to confirm the ascent turn (a rep). A single-frame spike up from the
    /// bottom is jitter. Time-based, not frame-based.
    pub confirm_ms: u64,
}

impl Default for CycleConfig {
    fn default() -> Self {
        Self {
            min_amplitude: 0.25,
            turn_ratio: 0.25,
            turn_min: 0.05,
            turn_max: 0.25,
            confirm_ms: 70,
        }
    }
}

/// Cycle counter for guided calibration: counts repetitions by confirmed
/// bottom→top turns of the smoothed stroke, without preset thresholds.
///
/// Noise resistance: the turn band scales with the observed amplitude, the
/// ascent turn must hold for `confirm_ms`, and nothing counts until the
/// observed amplitude reaches `min_amplitude`.
#[derive(Debug, Clone)]
pub struct CycleCounter {
    cfg: CycleConfig,
    reps: u32,
    init: bool,
    /// Local minimum of the current descent (candidate for the "bottom")
    extremum: f32,
    /// -1 = going down, +1 = going up
    direction: i8,
    /// Highest and lowest stroke observed since init — their difference is
    /// the amplitude that scales the turn band.
    high: f32,
    low: f32,
    /// Start of the current ascent confirmation (monotonic ms), if any.
    above_since: Option<u64>,
}

impl Default for CycleCounter {
    fn default() -> Self {
        Self {
            cfg: CycleConfig::default(),
            reps: 0,
            init: false,
            extremum: 0.0,
            direction: 0,
            high: f32::MIN,
            low: f32::MAX,
            above_since: None,
        }
    }
}

impl CycleCounter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(cfg: CycleConfig) -> Self {
        Self {
            cfg,
            ..Self::default()
        }
    }

    pub fn reps(&self) -> u32 {
        self.reps
    }

    pub fn reset(&mut self) {
        *self = Self::with_config(self.cfg.clone());
    }

    /// Return true when one cycle is complete (a turn from the bottom confirmed).
    pub fn update(&mut self, stroke: f32, now_ms: u64) -> bool {
        if !stroke.is_finite() {
            self.reset();
            return false;
        }
        if !self.init {
            self.init = true;
            self.extremum = stroke;
            self.high = stroke;
            self.low = stroke;
            return false;
        }
        if stroke > self.high {
            self.high = stroke;
        }
        if stroke < self.low {
            self.low = stroke;
        }
        let amplitude = self.high - self.low;
        if amplitude < self.cfg.min_amplitude {
            return false; // movement too small — noise, not a rep
        }
        let turn = (self.cfg.turn_ratio * amplitude).clamp(self.cfg.turn_min, self.cfg.turn_max);

        if stroke < self.extremum - turn {
            // The bottom goes lower — still descending.
            self.extremum = stroke;
            self.direction = -1;
            self.above_since = None;
            return false;
        }
        if self.direction == -1 {
            // Possible ascent from the bottom: confirm it over time; a
            // single spike above the band is jitter.
            if stroke > self.extremum + turn {
                let start = *self.above_since.get_or_insert(now_ms);
                if now_ms.saturating_sub(start) >= self.cfg.confirm_ms {
                    self.reps += 1;
                    self.direction = 1;
                    self.above_since = None;
                    self.extremum = stroke;
                    return true;
                }
            } else {
                self.above_since = None;
            }
            return false;
        }
        // Ascending: track the top.
        if stroke > self.extremum + turn {
            self.extremum = stroke;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inclusive sweep from `from` to `to` in `steps` equal intervals — float
    /// ranges do not implement `Step`/`DoubleEndedIterator`.
    fn sweep(from: f32, to: f32, steps: usize) -> Vec<f32> {
        (0..=steps)
            .map(|i| from + (to - from) * i as f32 / steps as f32)
            .collect()
    }

    #[test]
    fn cycle_counter_counts_three_reps() {
        let mut c = CycleCounter::new();
        let mut now = 0u64;
        let mut completed = 0;
        for _ in 0..3 {
            for s in sweep(-0.2, 0.9, 22).into_iter().rev() {
                let counted_now = c.update(s, now);
                now += 50;
                if counted_now {
                    completed += 1;
                }
            }
            for s in sweep(-0.2, 0.9, 22) {
                let counted_now = c.update(s, now);
                now += 50;
                if counted_now {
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
        let mut now = 0u64;
        // small noise around 0.6 (amplitude 0.02 < min_amplitude) is not a rep
        for i in 0..40 {
            let s = 0.6 + ((i % 2) as f32) * 0.01;
            assert!(!c.update(s, now));
            now += 50;
        }
        assert_eq!(c.reps(), 0);
    }

    #[test]
    fn cycle_counter_counts_consecutive_reps() {
        let mut c = CycleCounter::new();
        let mut now = 0u64;
        for _ in 0..2 {
            for s in sweep(-0.2, 0.9, 22).into_iter().rev() {
                c.update(s, now);
                now += 50;
            }
            for s in sweep(-0.2, 0.9, 22) {
                c.update(s, now);
                now += 50;
            }
        }
        assert_eq!(c.reps(), 2, "two full reps must count as two");
    }

    #[test]
    fn cycle_counter_bottom_spike_does_not_count() {
        let mut c = CycleCounter::new();
        let mut now = 0u64;
        for s in sweep(-0.2, 0.9, 22).into_iter().rev() {
            c.update(s, now);
            now += 50;
        }
        // a single-frame spike up from the bottom, then back down: not a rep
        assert!(!c.update(0.0, now)); // above bottom+band — streak starts
        now += 50;
        assert!(!c.update(-0.15, now)); // back into the band — streak reset
        now += 50;
        let mut completed = 0;
        for s in sweep(-0.1, 0.9, 20) {
            let counted_now = c.update(s, now);
            now += 50;
            if counted_now {
                completed += 1;
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(c.reps(), 1);
    }

    #[test]
    fn cycle_counter_ignores_small_amplitude() {
        let mut c = CycleCounter::new();
        let mut now = 0u64;
        // 0.04 swings around 0.5 — amplitude below min_amplitude.
        for i in 0..40 {
            let s = 0.5 + ((i % 2) as f32) * 0.04;
            assert!(!c.update(s, now));
            now += 50;
        }
        assert_eq!(c.reps(), 0);
    }

    /// A configured (shape) minimum amplitude, not the 0.25 default: a
    /// shallow 0.75…1.00 turn must not finish calibration, but a deep
    /// 0.4…1.00 turn must.
    #[test]
    fn cycle_counter_respects_configured_min_amplitude() {
        let mut c = CycleCounter::with_config(CycleConfig {
            min_amplitude: 0.35,
            ..CycleConfig::default()
        });
        let mut now = 0u64;
        for s in sweep(0.75, 1.0, 22).into_iter().rev() {
            assert!(!c.update(s, now));
            now += 50;
        }
        for s in sweep(0.75, 1.0, 22) {
            assert!(!c.update(s, now));
            now += 50;
        }
        assert_eq!(c.reps(), 0, "shallow turn (amp 0.25) must not count");
        for s in sweep(0.4, 1.0, 22).into_iter().rev() {
            c.update(s, now);
            now += 50;
        }
        let mut completed = 0;
        for s in sweep(0.4, 1.0, 22) {
            let counted_now = c.update(s, now);
            now += 50;
            if counted_now {
                completed += 1;
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(c.reps(), 1);
    }
}
