//! Repetition counter by joint angle.
//!
//! Pure Rust with no browser dependencies: takes an angle (degrees)
//! and monotonic time; a hysteresis state machine counts repetitions.
//! Tested on desktop with synthetic trajectories.

use crate::filters::{ConfirmFilter, DEFAULT_CONFIRM_FRAMES};

/// Angle (degrees) between rays b->a and b->c at point b (2D coordinates).
pub fn angle_deg(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let v1 = (a.0 - b.0, a.1 - b.1);
    let v2 = (c.0 - b.0, c.1 - b.1);
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let n1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
    let n2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
    if n1 == 0.0 || n2 == 0.0 {
        return 0.0;
    }
    // cos clamped to [-1, 1] against floating point errors
    let cos = (dot / (n1 * n2)).clamp(-1.0, 1.0);
    cos.acos().to_degrees()
}

/// Which phase of the movement completes a repetition — the direction of
/// the load. Rows and curls are loaded in flexion (the pull), presses and
/// squats in extension (the push/stand-up).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CountAt {
    /// The rep completes when the angle comes back above `up_threshold`
    /// after the bottom (press, squat, push-up — the working phase is the
    /// ascent).
    #[default]
    Up,
    /// The rep completes when the angle drops below `down_threshold` after
    /// the top (row, curl, face pull — the working phase is the pull);
    /// the return above `up_threshold` only re-arms the detector.
    Down,
}

/// Repetition phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Initial (vertical) position.
    Top,
    /// Bottom point of the movement.
    Down,
}

/// Detector settings.
#[derive(Debug, Clone)]
pub struct RepConfig {
    /// Angle below which the position counts as "down" (e.g. 100° for a squat).
    pub down_threshold: f32,
    /// Angle above which it counts as "up" (hysteresis, e.g. 160°).
    pub up_threshold: f32,
    /// If the bottom point is held longer than this (ms) —
    /// the attempt is reset (twitching / resting).
    pub bottom_timeout_ms: u64,
    /// Consecutive frames past a threshold before the phase changes or a rep
    /// counts. Guards against single-frame detector jitter (see `filters`).
    pub confirm_frames: usize,
    /// Which phase completes a repetition (see [`CountAt`]).
    pub count_at: CountAt,
}

impl Default for RepConfig {
    fn default() -> Self {
        Self {
            down_threshold: 100.0,
            up_threshold: 160.0,
            bottom_timeout_ms: 3_000,
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            count_at: CountAt::default(),
        }
    }
}

/// State machine for counting repetitions.
///
/// Usage: call [`RepDetector::update`] per pose frame with the joint
/// angle and monotonic time; `true` means "one repetition completed".
#[derive(Debug)]
pub struct RepDetector {
    cfg: RepConfig,
    phase: Phase,
    reps: u32,
    /// When the bottom point was reached (used for the timeout).
    bottom_since: Option<u64>,
    /// Angle must stay below `down_threshold` for `confirm_frames` frames
    /// before the phase goes Down.
    below: ConfirmFilter,
    /// Angle must stay above `up_threshold` for `confirm_frames` frames
    /// before a repetition counts.
    above: ConfirmFilter,
}

impl RepDetector {
    pub fn new(cfg: RepConfig) -> Self {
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

    /// Reset state (e.g. the person left the frame).
    pub fn reset(&mut self) {
        self.phase = Phase::Top;
        self.bottom_since = None;
        self.below.reset();
        self.above.reset();
    }

    /// Process a new angle sample. Returns `true` if one repetition
    /// was completed — on the working phase selected by [`CountAt`]:
    /// the ascent for `CountAt::Up`, the descent for `CountAt::Down`.
    pub fn update(&mut self, angle: f32, now_ms: u64) -> bool {
        match self.phase {
            Phase::Top => {
                // Confirmed depth only: a single frame below the threshold is
                // detector jitter, not the bottom of the movement.
                if self.below.update(angle < self.cfg.down_threshold) {
                    self.phase = Phase::Down;
                    self.bottom_since = Some(now_ms);
                    if self.cfg.count_at == CountAt::Down {
                        // The pull itself is the rep; the return re-arms.
                        self.reps += 1;
                        return true;
                    }
                }
                false
            }
            Phase::Down => {
                // Twitching: held at the bottom too long — reset the attempt.
                // Only for `CountAt::Up`: with `CountAt::Down` the rep is
                // already counted at the descent, and holding the squeeze at
                // the bottom is normal technique, not a resting attempt.
                if self.cfg.count_at == CountAt::Up
                    && let Some(t0) = self.bottom_since
                    && now_ms.saturating_sub(t0) > self.cfg.bottom_timeout_ms
                {
                    self.reset();
                    return false;
                }
                if self.above.update(angle > self.cfg.up_threshold) {
                    if self.cfg.count_at == CountAt::Up {
                        self.reps += 1;
                        self.reset();
                        return true;
                    }
                    // `CountAt::Down`: the ascent re-arms the detector for
                    // the next pull; nothing is counted here.
                    self.reset();
                    return false;
                }
                false
            }
        }
    }

    /// Update thresholds without resetting the counter — live slider tuning.
    pub fn set_thresholds(&mut self, down: f32, up: f32) {
        self.cfg.down_threshold = down;
        self.cfg.up_threshold = up;
    }

    /// Zero the counter and phase (new set / exercise change).
    pub fn restart(&mut self) {
        self.reps = 0;
        self.reset();
    }
}

/// Default guided-calibration margin, degrees. Used when nothing is stored yet.
///
/// The margin pulls both thresholds inside the observed range: the user has to
/// go a bit deeper than their minimum and a bit higher than their maximum for
/// a repetition to count. A bigger margin = stricter counting, a smaller one =
/// closer to the raw extremes.
pub const CALIB_DEFAULT_MARGIN: f32 = 10.0;

/// Bounds of the calibration-margin slider (degrees).
pub const CALIB_MARGIN_MIN: f32 = 0.0;
pub const CALIB_MARGIN_MAX: f32 = 20.0;

/// Narrowest hysteresis band we will ever produce, degrees.
/// A wide margin on a small observed range would otherwise push `up` below
/// `down` and invert the state machine.
const CALIB_MIN_BAND: f32 = 5.0;

/// Clamp a calibration margin into the slider range.
///
/// Negative and NaN would silently break the thresholds, so they are folded
/// back into the allowed range.
pub fn clamp_calib_margin(margin: f32) -> f32 {
    if margin.is_nan() {
        return CALIB_DEFAULT_MARGIN;
    }
    margin.clamp(CALIB_MARGIN_MIN, CALIB_MARGIN_MAX)
}

/// Thresholds from the observed angle range [min; max] (guided calibration).
///
/// down = min + margin, up = max − margin; guarantees down < up.
///
/// `margin` is the per-exercise calibration margin from `pose_config`
/// (see `CALIB_DEFAULT_MARGIN`); pass `clamp_calib_margin`'s result.
/// The margin never shrinks the band below `CALIB_MIN_BAND`.
pub fn thresholds_from_range(min: f32, max: f32, margin: f32) -> (f32, f32) {
    let margin = clamp_calib_margin(margin);
    let down = min + margin;
    let up = (max - margin).max(down + CALIB_MIN_BAND);
    (down, up)
}

/// Minimal share of the calibration samples that must cross each threshold.
/// Below it the threshold sits in a gap of the observed distribution the user
/// cannot reproduce (e.g. a noisy press bottom swings far below its stable
/// hold), so it gets moved inward until it is attainable.
const CALIB_REACH_MIN_FRAC: f32 = 0.10;

/// Robust calibration thresholds from the raw angle samples of a calibration
/// session.
///
/// Percentiles (p5/p95) discard single-frame keypoint dips and spikes that
/// would otherwise drag the range to extremes the user never holds; the
/// `margin` then insets both thresholds as in [`thresholds_from_range`].
/// A reachability guard follows: if fewer than ~10% of the samples sat past
/// a threshold, it is moved inward (down up, down up toward the bulk for
/// `down`, down toward the bulk for `up`) until it is attainable, bounded
/// by `CALIB_MIN_BAND`.
pub fn calibrate_thresholds(samples: &[f32], margin: f32) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut s: Vec<f32> = samples.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let hi = s[(n - 1) * 95 / 100];
    let (mut down, mut up) = thresholds_from_range(lo, hi, margin);
    let need = ((n as f32) * CALIB_REACH_MIN_FRAC).ceil() as usize;
    // down must be reachable: enough samples actually went below it.
    while down + CALIB_MIN_BAND < up && s.iter().filter(|&&a| a < down).count() < need.max(1) {
        down += 2.0;
    }
    // up must be reachable: enough samples actually went above it. The step
    // is allowed to cross down + band; the reconcile below restores order.
    while up > down && s.iter().filter(|&&a| a > up).count() < need.max(1) {
        up -= 2.0;
    }
    // The guards can move past each other on lumpy distributions — keep the
    // band ordered by pulling `down` back under `up` (still reachable, since
    // `down` only ever moves up toward the bulk of the samples).
    if up < down + CALIB_MIN_BAND {
        down = (up - CALIB_MIN_BAND).max(lo);
    }
    (down, up)
}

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

/// Body side — for paired (one-sided) exercises: press/row/curl performed
/// with one arm, then the other; the set records the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Active side by motion: which side's angle changed more within the frame.
/// Returns `None` when there is no data or both sides are nearly still
/// (change smaller than `min_motion` degrees) — in that case
/// the repetition counter is left alone.
///
/// `left`/`right` are the sides' current angles, `prev_left`/`prev_right` the
/// angles from the previous frame. Angles must be smoothed (EMA) so that
/// detection noise does not create a false "movement".
pub fn active_side(
    left: Option<f32>,
    right: Option<f32>,
    prev_left: Option<f32>,
    prev_right: Option<f32>,
    min_motion: f32,
) -> Option<Side> {
    let l_move = match (left, prev_left) {
        (Some(l), Some(p)) => (l - p).abs(),
        _ => 0.0,
    };
    let r_move = match (right, prev_right) {
        (Some(r), Some(p)) => (r - p).abs(),
        _ => 0.0,
    };
    match (left.is_some(), right.is_some()) {
        (true, true) => {
            if l_move < min_motion && r_move < min_motion {
                None // both sides standing still — do not count
            } else if l_move >= r_move {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
        (true, false) => Some(Side::Left),
        (false, true) => Some(Side::Right),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RepConfig {
        RepConfig {
            down_threshold: 100.0,
            up_threshold: 160.0,
            bottom_timeout_ms: 3_000,
            // Confirmation off: these tests drive the state machine frame by
            // frame and assert single-frame transitions. The confirmation
            // behaviour has its own tests below (and `RepConfig::default`
            // keeps it on).
            confirm_frames: 1,
            count_at: CountAt::Up,
        }
    }

    /// Same, but the rep completes on the descent (row / curl).
    fn cfg_counting_down() -> RepConfig {
        RepConfig {
            count_at: CountAt::Down,
            ..cfg()
        }
    }

    /// Same thresholds, but with the confirmation filter enabled.
    fn cfg_confirming() -> RepConfig {
        RepConfig {
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            ..cfg()
        }
    }

    /// Synthetic trajectory: N full cycles 170° -> 90° -> 170°.
    #[test]
    fn counts_full_cycles() {
        let mut d = RepDetector::new(cfg());
        let mut now = 0;
        let mut completed = 0;
        // 3 reps: down by 10°, up by 10°, 50 ms step
        for _ in 0..3 {
            for angle in (90..=170).step_by(10) {
                if d.update(angle as f32, now) {
                    completed += 1;
                }
                now += 50;
            }
            // the trajectory is symmetric: 170..90 is the top->bottom phase
            for angle in (90..=170).rev().step_by(10) {
                if d.update(angle as f32, now) {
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
        let mut d = RepDetector::new(cfg());
        // oscillation only near the top, never reaching the bottom point
        for i in 0..20 {
            assert!(!d.update(150.0 + (i % 2) as f32 * 20.0, i * 50));
        }
        assert_eq!(d.reps(), 0);
    }

    #[test]
    fn hysteresis_between_thresholds() {
        let mut d = RepDetector::new(cfg());
        // an angle between the thresholds does not complete a cycle by itself
        assert!(!d.update(130.0, 0)); // from the top, 130 > 100 — Top phase
        assert!(!d.update(95.0, 50)); // downward
        assert!(!d.update(130.0, 100)); // between the thresholds — not a completion
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Down);
        assert!(d.update(170.0, 150)); // return above up_threshold
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn bottom_timeout_resets_attempt() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0)); // downward
        assert_eq!(d.phase(), Phase::Down);
        // hanging at the bottom longer than the timeout — the attempt is reset
        assert!(!d.update(90.0, 3_500));
        assert_eq!(d.phase(), Phase::Top);
        // the next full pass counts from scratch
        assert!(!d.update(170.0, 4_000)); // Top: 170 is not downward
        assert!(!d.update(90.0, 4_100));
        assert!(d.update(170.0, 4_200));
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn angle_deg_straight_and_right() {
        let straight = angle_deg((0.0, 0.0), (1.0, 0.0), (2.0, 0.0));
        assert!((straight - 180.0).abs() < 1e-4);
        let right = angle_deg((0.0, 1.0), (0.0, 0.0), (1.0, 0.0));
        assert!((right - 90.0).abs() < 1e-4);
    }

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

    #[test]
    fn thresholds_from_range_insets_and_orders() {
        let (down, up) = thresholds_from_range(85.0, 170.0, CALIB_DEFAULT_MARGIN);
        assert!((down - 95.0).abs() < 1e-3);
        assert!((up - 160.0).abs() < 1e-3);
        assert!(down < up);
    }

    #[test]
    fn thresholds_from_range_narrow_keeps_order() {
        let (down, up) = thresholds_from_range(150.0, 160.0, CALIB_DEFAULT_MARGIN);
        assert!(down < up, "down={down} up={up}");
    }

    #[test]
    fn thresholds_follow_the_margin() {
        // A bigger margin sits deeper inside the observed range.
        let (down_big, up_big) = thresholds_from_range(85.0, 170.0, 18.0);
        let (down_small, up_small) = thresholds_from_range(85.0, 170.0, 2.0);
        assert!(down_big > down_small, "down {down_big} vs {down_small}");
        assert!(up_big < up_small, "up {up_big} vs {up_small}");
        // zero margin = the raw extremes
        let (down_zero, up_zero) = thresholds_from_range(85.0, 170.0, 0.0);
        assert!((down_zero - 85.0).abs() < 1e-3);
        assert!((up_zero - 170.0).abs() < 1e-3);
    }

    #[test]
    fn wide_margin_on_small_range_keeps_order() {
        // 12° range with a 20° margin would invert the band without the clamp.
        let (down, up) = thresholds_from_range(150.0, 162.0, 20.0);
        assert!(down < up, "down={down} up={up}");
        assert!(
            (up - down) >= CALIB_MIN_BAND - 1e-3,
            "band too narrow: down={down} up={up}"
        );
    }

    #[test]
    fn margin_is_clamped() {
        assert_eq!(clamp_calib_margin(-5.0), CALIB_MARGIN_MIN);
        assert_eq!(clamp_calib_margin(99.0), CALIB_MARGIN_MAX);
        assert_eq!(clamp_calib_margin(7.5), 7.5);
        // NaN must not leak into the thresholds
        assert_eq!(clamp_calib_margin(f32::NAN), CALIB_DEFAULT_MARGIN);
    }

    /// One-frame keypoint dip far below the stable bottom hold, plus a normal
    /// bottom band (60–90) and a top band (125–140): the dip must not drag
    /// the range, and `down` must land inside the reachable bottom band.
    #[test]
    fn calibrate_thresholds_ignore_transient_dips() {
        let mut s: Vec<f32> = vec![45.0]; // transient dip
        for a in [60.0, 65.0, 70.0, 75.0, 80.0, 85.0, 90.0, 70.0, 65.0, 60.0] {
            s.push(a);
        }
        for a in [125.0, 130.0, 135.0, 140.0, 130.0, 128.0, 132.0, 138.0] {
            s.push(a);
        }
        let (down, up) = calibrate_thresholds(&s, CALIB_DEFAULT_MARGIN);
        assert!(down > 55.0, "down={down} dragged by the dip");
        assert!(down < 90.0, "down={down} unreachable from the bottom band");
        assert!(up > 120.0 && up < 140.0, "up={up}");
        assert!(down < up);
    }

    /// A threshold sitting in an empty gap of the distribution is moved
    /// inward until enough samples cross it.
    #[test]
    fn calibrate_thresholds_reachability_guard() {
        // 20 samples at 60–80 (bottom) and 2 at 150 (spiky top): with a big
        // margin `up` would sit above almost nothing and must come down.
        let mut s: Vec<f32> = Vec::new();
        for a in [60.0, 65.0, 70.0, 75.0, 80.0, 62.0, 68.0, 74.0, 78.0, 66.0] {
            s.push(a);
            s.push(a);
        }
        s.push(150.0);
        s.push(150.0);
        let (down, up) = calibrate_thresholds(&s, 20.0);
        let above = s.iter().filter(|&&a| a > up).count();
        assert!(
            above >= (s.len() as f32 * CALIB_REACH_MIN_FRAC).ceil() as usize,
            "up={up} unreachable: only {above} samples above"
        );
        assert!(down < up);
    }

    #[test]
    fn calibrate_thresholds_empty_samples() {
        assert_eq!(calibrate_thresholds(&[], 10.0), (0.0, 0.0));
    }

    #[test]
    fn restart_zeroes_count() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0));
        assert!(d.update(170.0, 100));
        assert_eq!(d.reps(), 1);
        d.restart();
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
    }

    /// CountAt::Down: the pull (descent) completes the rep, the return
    /// above the top threshold only re-arms the detector.
    #[test]
    fn count_at_down_counts_the_descent() {
        let mut d = RepDetector::new(cfg_counting_down());
        // top → bottom: the confirmed descent counts the rep
        assert!(!d.update(170.0, 0));
        assert!(d.update(90.0, 50), "the descent must count");
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Down);
        // bottom → top: re-arm, no count
        assert!(!d.update(170.0, 100));
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Top);
        // next pull counts again
        assert!(d.update(90.0, 150));
        assert_eq!(d.reps(), 2);
    }

    /// CountAt::Down: holding the squeeze at the bottom past the timeout
    /// must NOT reset the attempt (the rep is already counted) — the old
    /// behaviour ate row reps held for a pause.
    #[test]
    fn count_at_down_bottom_hold_is_not_reset() {
        let mut d = RepDetector::new(cfg_counting_down());
        d.update(90.0, 0); // rep counted at the descent
        assert_eq!(d.reps(), 1);
        // hold at the bottom well past the timeout, then return: still 1 rep
        assert!(!d.update(90.0, 5_000));
        assert!(!d.update(170.0, 5_100)); // re-arm
        assert_eq!(d.reps(), 1);
        assert_eq!(d.phase(), Phase::Top);
    }

    /// CountAt::Down with confirmation: a single-frame dip must not count
    /// a phantom rep; a sustained pull counts exactly one.
    #[test]
    fn count_at_down_single_frame_dip_does_not_count() {
        let mut d = RepDetector::new(RepConfig {
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            ..cfg_counting_down()
        });
        assert!(!d.update(95.0, 0)); // streak 1
        assert!(!d.update(95.0, 50)); // streak 2
        assert!(!d.update(170.0, 100)); // back up — streak broken
        assert_eq!(d.reps(), 0);
        // a real, sustained pull counts
        assert!(!d.update(95.0, 150));
        assert!(!d.update(95.0, 200));
        assert!(d.update(95.0, 250));
        assert_eq!(d.reps(), 1);
    }

    /// A full rep with the confirmation filter on: the angle has to stay past
    /// each threshold for `DEFAULT_CONFIRM_FRAMES` frames on both ends.
    /// The 3rd consecutive frame past a threshold is the one that acts.
    #[test]
    fn confirming_config_counts_a_full_rep() {
        let mut d = RepDetector::new(cfg_confirming());
        let mut now = 0;

        // top → bottom: frames 1-2 are not enough, frame 3 switches the phase
        d.update(95.0, now); // streak 1
        now += 50;
        d.update(92.0, now); // streak 2
        assert_eq!(d.phase(), Phase::Top, "two frames are not confirmed");
        now += 50;
        d.update(92.0, now); // streak 3 → confirmed, phase becomes Down
        assert_eq!(d.phase(), Phase::Down);

        // hold the bottom, then come up: frames 1-2 are not enough
        now += 50;
        d.update(165.0, now); // streak 1
        now += 50;
        assert!(!d.update(165.0, now)); // streak 2 — not yet a rep
        assert_eq!(d.reps(), 0);
        now += 50;
        assert!(
            d.update(165.0, now),
            "the 3rd frame past up_threshold counts"
        );
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn single_frame_dip_does_not_count() {
        // The gap this closes: one frame below down_threshold used to switch
        // the phase, so a detector dip could later be completed into a rep.
        let mut d = RepDetector::new(cfg_confirming());
        assert!(!d.update(90.0, 0)); // single frame past the threshold
        assert_eq!(d.phase(), Phase::Top, "the dip must not enter Down");
        assert!(!d.update(90.0, 50)); // streak 2
        assert!(!d.update(170.0, 100)); // back up — streak broken
        assert_eq!(d.reps(), 0, "the dip must not become a rep");
        assert_eq!(d.phase(), Phase::Top);
    }

    #[test]
    fn single_frame_spike_does_not_complete_a_rep() {
        let mut d = RepDetector::new(cfg_confirming());
        for f in [92.0, 92.0, 92.0] {
            d.update(f, 0);
        }
        assert_eq!(d.phase(), Phase::Down);
        // one frame above up_threshold is jitter, not the top of the rep
        assert!(!d.update(170.0, 100)); // streak 1
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Down, "still in the bottom phase");
        assert!(!d.update(170.0, 150)); // streak 2
        assert_eq!(d.reps(), 0);
        assert!(d.update(170.0, 200)); // streak 3 — confirmed
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn reset_clears_the_confirmation_streaks() {
        let mut d = RepDetector::new(cfg_confirming());
        d.update(90.0, 0);
        d.update(90.0, 50); // streak 2, not confirmed
        d.reset(); // person left the frame
        // after the reset the streak starts from scratch
        assert!(!d.update(90.0, 100));
        assert_eq!(d.phase(), Phase::Top);
    }

    #[test]
    fn active_side_picks_more_moving() {
        // left moves strongly, right stands still
        assert_eq!(
            active_side(Some(100.0), Some(170.0), Some(80.0), Some(170.0), 3.0),
            Some(Side::Left)
        );
        // right moves, left stands still
        assert_eq!(
            active_side(Some(100.0), Some(150.0), Some(100.0), Some(170.0), 3.0),
            Some(Side::Right)
        );
    }

    #[test]
    fn active_side_none_when_both_still() {
        // both sides nearly still (noise < min_motion)
        assert_eq!(
            active_side(Some(100.0), Some(170.0), Some(101.0), Some(171.0), 3.0),
            None
        );
        // no data
        assert_eq!(active_side(None, None, None, None, 3.0), None);
    }

    #[test]
    fn active_side_single_visible() {
        // only one side visible
        assert_eq!(
            active_side(Some(100.0), None, None, None, 3.0),
            Some(Side::Left)
        );
        assert_eq!(
            active_side(None, Some(100.0), None, None, 3.0),
            Some(Side::Right)
        );
    }

    /// One full rep: 170° → 90° → 170° (down and back up).
    fn feed_rep(det: &mut RepDetector) {
        for a in (90..=170).rev().step_by(10) {
            det.update(a as f32, 0);
        }
        for a in (90..=170).step_by(10) {
            det.update(a as f32, 0);
        }
    }

    #[test]
    fn pair_reps_sum_across_two_arms() {
        // Left arm: 2 reps, then right arm: 2 reps.
        // One detector; on a side change the phase resets, the count accumulates.
        let mut det = RepDetector::new(cfg());
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 2, "левая рука: 2");
        // side change: phase reset (count kept)
        det.reset();
        assert_eq!(det.reps(), 2, "счёт копится между руками");
        // right arm: two more reps
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 4, "сумма за обе руки = 4");
    }
}
