//! The hysteresis state machine that counts repetitions from the stroke
//! coordinate: the shape-measurement signal replaces the old joint angle.
//!
//! Pure Rust with no browser dependencies: takes a stroke value (scale units)
//! and monotonic time; the confirmation filters and the hysteresis band keep
//! keypoint jitter from turning into a counted repetition.

use crate::filters::ConfirmFilter;

use super::spec::{CountAt, stroke_band_is_valid};

/// Repetition phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Initial (top) position — above the up threshold.
    Top,
    /// Bottom point of the movement — below the down threshold.
    Down,
}

/// Counter settings.
#[derive(Debug, Clone)]
pub struct StrokeConfig {
    /// Stroke below which the position counts as "down" (scale units).
    pub down_threshold: f32,
    /// Stroke above which the position counts as "up" (hysteresis).
    pub up_threshold: f32,
    /// If the stroke stays below `down_threshold` longer than this (ms) — the
    /// attempt is reset (twitching / resting at the bottom).
    pub bottom_timeout_ms: u64,
    /// Consecutive frames past a threshold before the phase changes or a rep
    /// counts (see `filters::ConfirmFilter`).
    pub confirm_frames: usize,
    /// Which stroke transition completes a repetition.
    pub count_at: CountAt,
}

impl Default for StrokeConfig {
    fn default() -> Self {
        Self {
            down_threshold: 0.1,
            up_threshold: 0.5,
            bottom_timeout_ms: 3_000,
            confirm_frames: crate::filters::DEFAULT_CONFIRM_FRAMES,
            count_at: CountAt::default(),
        }
    }
}

/// State machine for counting repetitions from the stroke stream.
///
/// Usage: call [`StrokeCounter::update`] per pose frame with the stroke value
/// and monotonic time; the counter reports completed repetitions.
#[derive(Debug)]
pub struct StrokeCounter {
    cfg: StrokeConfig,
    phase: Phase,
    reps: u32,
    /// Stroke must stay below `down_threshold` for `confirm_frames` frames
    /// before the phase goes Down.
    below: ConfirmFilter,
    /// When the stroke was last seen below `down_threshold` while the phase is
    /// Down (the continuous bottom-hold timer; `None` once it leaves).
    bottom_since: Option<u64>,
    /// Stroke must stay above `up_threshold` for `confirm_frames` frames
    /// before the phase re-arms (or a rep counts).
    above: ConfirmFilter,
}

impl StrokeCounter {
    pub fn new(cfg: StrokeConfig) -> Self {
        let mut cfg = cfg;
        if !stroke_band_is_valid(cfg.down_threshold, cfg.up_threshold) {
            // Invalid persisted/UI state must never reach the state machine.
            cfg.down_threshold = 0.1;
            cfg.up_threshold = 0.5;
        }
        let confirm = cfg.confirm_frames;
        Self {
            cfg,
            phase: Phase::Top,
            reps: 0,
            bottom_since: None,
            below: ConfirmFilter::new(confirm),
            above: ConfirmFilter::new(confirm),
        }
    }

    /// Total number of completed repetitions.
    pub fn reps(&self) -> u32 {
        self.reps
    }

    /// Current phase (for UI highlighting).
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Reset state (e.g. the person left the frame), keeping the count.
    pub fn reset(&mut self) {
        self.phase = Phase::Top;
        self.bottom_since = None;
        self.below.reset();
        self.above.reset();
    }

    /// Break confirmation streaks across a missing/invalid frame while keeping
    /// the current phase and rep count.
    pub fn break_confirmation(&mut self) {
        self.below.reset();
        self.above.reset();
    }

    /// Process a new stroke sample. The rep completes on the transition
    /// selected by [`CountAt`]: the ascent for `Up`, the descent for `Down`.
    pub fn update(&mut self, stroke: f32, now_ms: u64) -> bool {
        if !stroke.is_finite() {
            self.break_confirmation();
            return false;
        }
        match self.phase {
            Phase::Top => {
                // Confirmed depth only: a single frame below the threshold is
                // detector jitter, not the bottom of the movement.
                if self.below.update(stroke < self.cfg.down_threshold) {
                    self.phase = Phase::Down;
                    self.bottom_since = Some(now_ms);
                    if self.cfg.count_at == CountAt::Down {
                        // The drop itself is the rep; the return re-arms.
                        self.reps += 1;
                        return true;
                    }
                }
                false
            }
            Phase::Down => {
                // Twitching: held at the bottom too long — reset the attempt.
                // The timer measures CONTINUOUS time below `down_threshold`,
                // not the time since the phase started: a slow controlled rep
                // leaves the bottom and the timer stops.
                // Only for `CountAt::Up`: with `CountAt::Down` the rep is
                // already counted at the descent, and holding the squeeze at
                // the bottom is normal technique.
                if self.cfg.count_at == CountAt::Up {
                    let at_bottom = stroke < self.cfg.down_threshold;
                    match self.bottom_since {
                        Some(t0) if at_bottom => {
                            if now_ms.saturating_sub(t0) > self.cfg.bottom_timeout_ms {
                                self.reset();
                                return false;
                            }
                        }
                        _ => {
                            self.bottom_since = if at_bottom { Some(now_ms) } else { None };
                        }
                    }
                }
                if self.above.update(stroke > self.cfg.up_threshold) {
                    if self.cfg.count_at == CountAt::Up {
                        self.reps += 1;
                        self.reset();
                        return true;
                    }
                    // `CountAt::Down`: the ascent re-arms for the next pull;
                    // nothing is counted here.
                    self.reset();
                    return false;
                }
                false
            }
        }
    }

    /// Update thresholds without resetting the counter — live slider tuning.
    ///
    /// An inverted or non-finite band would make the state machine flap and
    /// double-count, so it is ignored and the previous thresholds are kept.
    pub fn set_thresholds(&mut self, down: f32, up: f32) {
        if stroke_band_is_valid(down, up) {
            self.cfg.down_threshold = down;
            self.cfg.up_threshold = up;
        }
    }

    /// Zero the counter and phase (new set / exercise change).
    pub fn restart(&mut self) {
        self.reps = 0;
        self.reset();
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

    fn cfg() -> StrokeConfig {
        StrokeConfig {
            down_threshold: 0.1,
            up_threshold: 0.5,
            bottom_timeout_ms: 3_000,
            // Confirmation off: these tests drive the state machine frame by
            // frame and assert single-frame transitions.
            confirm_frames: 1,
            count_at: CountAt::Up,
        }
    }

    /// Same, but the rep completes on the descent (row / curl).
    fn cfg_counting_down() -> StrokeConfig {
        StrokeConfig {
            count_at: CountAt::Down,
            ..cfg()
        }
    }

    fn cfg_confirming() -> StrokeConfig {
        StrokeConfig {
            confirm_frames: crate::filters::DEFAULT_CONFIRM_FRAMES,
            ..cfg()
        }
    }

    /// Synthetic trajectory: N full cycles 0.9 → -0.2 → 0.9.
    #[test]
    fn counts_full_cycles() {
        let mut d = StrokeCounter::new(cfg());
        let mut now = 0;
        let mut completed = 0;
        for _ in 0..3 {
            for s in sweep(-0.2, 0.9, 11) {
                if d.update(s, now) {
                    completed += 1;
                }
                now += 50;
            }
            for s in sweep(-0.2, 0.9, 11).into_iter().rev() {
                if d.update(s, now) {
                    completed += 1;
                }
                now += 50;
            }
        }
        assert_eq!(d.reps(), completed);
        assert_eq!(d.reps(), 3, "ожидалось 3 повторения, получено {}", d.reps());
    }

    #[test]
    fn no_reps_without_full_cycle() {
        let mut d = StrokeCounter::new(cfg());
        // oscillation only near the top, never reaching the bottom
        for i in 0..20 {
            assert!(!d.update(0.6 + (i % 2) as f32 * 0.1, i * 50));
        }
        assert_eq!(d.reps(), 0);
    }

    #[test]
    fn hysteresis_between_thresholds() {
        let mut d = StrokeCounter::new(cfg());
        assert!(!d.update(0.3, 0)); // from the top, 0.3 > 0.1 — Top phase
        assert!(!d.update(0.05, 50)); // downward
        assert!(!d.update(0.3, 100)); // between the thresholds — not a completion
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Down);
        assert!(d.update(0.9, 150)); // return above up_threshold
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn bottom_timeout_resets_attempt() {
        let mut d = StrokeCounter::new(cfg());
        assert!(!d.update(0.0, 0)); // downward
        assert_eq!(d.phase(), Phase::Down);
        // hanging at the bottom longer than the timeout — the attempt is reset
        assert!(!d.update(0.0, 3_500));
        assert_eq!(d.phase(), Phase::Top);
        // the next full pass counts from scratch
        assert!(!d.update(0.9, 4_000));
        assert!(!d.update(0.0, 4_100));
        assert!(d.update(0.9, 4_200));
        assert_eq!(d.reps(), 1);
    }

    /// A slow rep must NOT be killed by the bottom timeout.
    #[test]
    fn slow_ascent_is_not_reset_by_bottom_timeout() {
        let mut d = StrokeCounter::new(cfg());
        assert!(!d.update(0.0, 0)); // phase Down at t=0
        assert!(!d.update(0.0, 500)); // brief hold at the bottom
        for t in [1_000, 2_000, 3_000, 4_000] {
            assert!(!d.update(0.3, t));
        }
        assert!(d.update(0.9, 4_500));
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn inverted_thresholds_are_ignored() {
        let mut d = StrokeCounter::new(cfg());
        d.set_thresholds(0.7, 0.2); // down >= up — ignored
        assert_eq!(d.cfg.down_threshold, 0.1);
        assert_eq!(d.cfg.up_threshold, 0.5);
        d.set_thresholds(f32::NAN, 0.5); // non-finite — ignored
        assert_eq!(d.cfg.down_threshold, 0.1);
        d.set_thresholds(0.2, 0.7); // valid — applied
        assert_eq!(d.cfg.down_threshold, 0.2);
        assert_eq!(d.cfg.up_threshold, 0.7);
    }

    #[test]
    fn non_finite_stroke_breaks_confirmation_without_counting() {
        let mut d = StrokeCounter::new(StrokeConfig {
            confirm_frames: crate::filters::DEFAULT_CONFIRM_FRAMES,
            ..cfg_counting_down()
        });
        assert!(!d.update(0.0, 0));
        assert!(!d.update(0.0, 50));
        assert!(!d.update(f32::NAN, 100));
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
        assert!(!d.update(0.0, 150));
        assert!(!d.update(0.0, 200));
        assert!(d.update(0.0, 250));
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn restart_zeroes_count() {
        let mut d = StrokeCounter::new(cfg());
        assert!(!d.update(0.0, 0));
        assert!(d.update(0.9, 100));
        assert_eq!(d.reps(), 1);
        d.restart();
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
    }

    /// CountAt::Down: the drop (pull) completes the rep, the return above the
    /// top threshold only re-arms the counter.
    #[test]
    fn count_at_down_counts_the_descent() {
        let mut d = StrokeCounter::new(cfg_counting_down());
        assert!(!d.update(0.9, 0));
        assert!(d.update(0.0, 50), "the descent must count");
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Down);
        assert!(!d.update(0.9, 100)); // re-arm, no count
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Top);
        assert!(d.update(0.0, 150));
        assert_eq!(d.reps(), 2);
    }

    /// CountAt::Down: holding the squeeze at the bottom past the timeout must
    /// NOT reset the attempt (the rep is already counted).
    #[test]
    fn count_at_down_bottom_hold_is_not_reset() {
        let mut d = StrokeCounter::new(cfg_counting_down());
        d.update(0.0, 0); // rep counted at the descent
        assert_eq!(d.reps(), 1);
        assert!(!d.update(0.0, 5_000));
        assert!(!d.update(0.9, 5_100)); // re-arm
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Top);
    }

    /// A single-frame dip must not count a phantom rep; a sustained pull
    /// counts exactly one.
    #[test]
    fn count_at_down_single_frame_dip_does_not_count() {
        let mut d = StrokeCounter::new(StrokeConfig {
            confirm_frames: crate::filters::DEFAULT_CONFIRM_FRAMES,
            ..cfg_counting_down()
        });
        assert!(!d.update(0.05, 0)); // streak 1
        assert!(!d.update(0.05, 50)); // streak 2
        assert!(!d.update(0.9, 100)); // back up — streak broken
        assert_eq!(d.reps(), 0);
        assert!(!d.update(0.05, 150));
        assert!(!d.update(0.05, 200));
        assert!(d.update(0.05, 250));
        assert_eq!(d.reps(), 1);
    }

    /// A full rep with the confirmation filter on: the stroke has to stay past
    /// each threshold for `DEFAULT_CONFIRM_FRAMES` frames on both ends.
    #[test]
    fn confirming_config_counts_a_full_rep() {
        let mut d = StrokeCounter::new(cfg_confirming());
        let mut now = 0;
        d.update(0.05, now);
        now += 50;
        d.update(0.02, now);
        now += 50;
        assert_eq!(d.phase(), Phase::Top, "two frames are not confirmed");
        d.update(0.02, now); // streak 3 → confirmed, phase becomes Down
        assert_eq!(d.phase(), Phase::Down);
        now += 50;
        d.update(0.8, now); // streak 1
        now += 50;
        assert!(!d.update(0.8, now)); // streak 2 — not yet a rep
        assert_eq!(d.reps(), 0);
        now += 50;
        assert!(d.update(0.8, now), "the 3rd frame past up_threshold counts");
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn single_frame_dip_does_not_count() {
        let mut d = StrokeCounter::new(cfg_confirming());
        assert!(!d.update(0.0, 0));
        assert_eq!(d.phase(), Phase::Top, "the dip must not enter Down");
        assert!(!d.update(0.0, 50));
        assert!(!d.update(0.9, 100)); // back up — streak broken
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
    }

    #[test]
    fn reset_clears_the_confirmation_streaks() {
        let mut d = StrokeCounter::new(cfg_confirming());
        d.update(0.0, 0);
        d.update(0.0, 50); // streak 2, not confirmed
        d.reset();
        assert!(!d.update(0.0, 100));
        assert_eq!(d.phase(), Phase::Top);
    }

    /// One full rep: 0.9 → 0.0 → 0.9.
    fn feed_rep(det: &mut StrokeCounter) {
        for s in sweep(-0.2, 0.9, 11).into_iter().rev() {
            det.update(s, 0);
        }
        for s in sweep(-0.2, 0.9, 11) {
            det.update(s, 0);
        }
    }

    #[test]
    fn pair_reps_sum_across_two_sides() {
        let mut det = StrokeCounter::new(cfg());
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 2, "левая сторона: 2");
        det.reset(); // side change: phase reset, count kept
        assert_eq!(det.reps(), 2, "счёт копится между сторонами");
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 4, "сумма за обе стороны = 4");
    }
}
