//! Repetition counter by joint angle.
//!
//! Pure Rust with no browser dependencies: takes an angle (degrees)
//! and monotonic time; a hysteresis state machine counts repetitions.
//! Tested on desktop with synthetic trajectories.

use std::collections::VecDeque;

use crate::filters::{ConfirmFilter, DEFAULT_CONFIRM_FRAMES, Ema};

/// Angle (degrees) between rays b->a and b->c at point b (2D coordinates).
pub fn angle_deg(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let v1 = (a.0 - b.0, a.1 - b.1);
    let v2 = (c.0 - b.0, c.1 - b.1);
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let n1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
    let n2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
    if !n1.is_finite() || !n2.is_finite() || n1 <= 1e-6 || n2 <= 1e-6 {
        return f32::NAN;
    }
    let cos = dot / (n1 * n2);
    if !cos.is_finite() {
        return f32::NAN;
    }
    // cos clamped to [-1, 1] against floating point errors
    cos.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Keypoints outside the frame (plus a margin) are unreliable: the model
/// extrapolates truncated limbs and the angle computed from them is garbage.
/// A raised arm leaving the frame, for example, drags a calibration range far
/// below the exercise's real one and strands the counter — such keypoints
/// must not reach the angle math.
pub const FRAME_MARGIN: f32 = 0.05;

pub fn keypoint_in_frame(x: f32, y: f32) -> bool {
    // NaN fails every comparison — a NaN keypoint is rejected.
    (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&x)
        && (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&y)
}

/// Largest deviation of a calibrated threshold from the exercise's typical
/// one that is still accepted (degrees).
///
/// Far beyond it the calibration samples were garbage — the person was too
/// close to the camera and the working limb was truncated at the frame edge,
/// so the observed range sits far below the real movement range. Saving such
/// thresholds strands the counter (the bottom never reaches `down`), so they
/// are rejected and the previous thresholds are kept.
pub const CALIB_SANITY_DEG: f32 = 30.0;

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

/// Body anchor the working hand must travel toward for the repetition to
/// count — the auxiliary signature of a movement, next to the joint angle.
/// A curl and a row bend the elbow almost identically; what separates them
/// is where the hand ends up: at the hip (row) or at the shoulder (curl,
/// face pull).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GateAnchor {
    /// Travel toward the hip (rowing pulls: the hand ends at the waist).
    #[default]
    Hip,
    /// Travel toward the shoulder (curls, face pulls: the hand ends near
    /// the shoulder / face).
    Shoulder,
}

/// Shrink of the wrist-anchor distance, in body-scale units, that confirms
/// the travel. Body scale: torso (shoulder-hip) for [`GateAnchor::Hip`],
/// upper arm (shoulder-elbow) for [`GateAnchor::Shoulder`]. Normalizing by
/// the body makes the threshold invariant to camera distance and zoom.
///
/// A row travels ~0.4–0.6 torso toward the hip, a curl ~0.1 — 0.3 separates
/// them with margin; walking swings change the distance by ~0.
pub const GATE_RATIO_HIP: f32 = 0.30;

/// Same, for the shoulder anchor (upper-arm units).
pub const GATE_RATIO_SHOULDER: f32 = 0.35;

/// Default shrink ratio for an anchor.
pub fn gate_ratio(anchor: GateAnchor) -> f32 {
    match anchor {
        GateAnchor::Hip => GATE_RATIO_HIP,
        GateAnchor::Shoulder => GATE_RATIO_SHOULDER,
    }
}

/// Lower bound for the body scale fed to [`VectorGate::update`].
///
/// The scale comes from normalized keypoint coordinates (0..1), so a torso is
/// ~0.1–0.3 — the guard only has to keep a degenerate (~0) scale from
/// shrinking the required travel to zero; clamping it up to 1.0 would instead
/// demand a travel larger than any body part and no gated rep could ever
/// confirm (the regression this constant replaces demanded 0.30–0.35 of the
/// whole frame).
const GATE_MIN_SCALE: f32 = 1e-3;

/// Hard auxiliary gate: the repetition counts only if the working hand
/// travels toward the anchor by at least `ratio` body scales during the
/// counted phase, confirmed over `DEFAULT_CONFIRM_FRAMES` consecutive
/// samples (jitter cannot fake a travel).
///
/// Fed by the detection loop once per frame: while the joint is at the top
/// the gate is armed with the current distance, during the counted phase
/// each sample extends the shrink streak. Once confirmed it stays confirmed
/// until re-armed (one confirmation per repetition cycle).
///
/// If the measurement is unavailable (anchor or wrist out of frame) the loop
/// simply does not feed the gate — a hard gate then suppresses the rep, which
/// is what stops phantom reps when the person walks toward the phone.
#[derive(Debug, Clone)]
pub struct VectorGate {
    anchor: GateAnchor,
    ratio: f32,
    confirm: ConfirmFilter,
    /// Wrist-anchor distance at the top of the movement.
    start: Option<f32>,
    /// Sticky per-cycle confirmation.
    confirmed: bool,
}

impl VectorGate {
    pub fn new(anchor: GateAnchor, ratio: f32) -> Self {
        Self {
            anchor,
            ratio,
            confirm: ConfirmFilter::new_default(),
            start: None,
            confirmed: false,
        }
    }

    /// Arm the gate with the starting distance (joint at the top).
    pub fn arm(&mut self, distance: f32) {
        if !distance.is_finite() {
            self.reset();
            return;
        }
        self.start = Some(distance);
        self.confirmed = false;
        self.confirm.reset();
    }

    /// Feed one sample; returns whether the travel is confirmed (sticky).
    pub fn update(&mut self, distance: f32, scale: f32) -> bool {
        if !distance.is_finite() || !scale.is_finite() {
            self.break_confirmation();
            return self.confirmed;
        }
        if let Some(start) = self.start {
            // `scale.max(GATE_MIN_SCALE)`: a degenerate body scale must not
            // shrink the required travel to zero. The scale is in the same
            // units as the distance (normalized frame coordinates), so any
            // larger clamp would inflate the required travel beyond body size.
            let shrink = start - distance;
            if self
                .confirm
                .update(shrink >= self.ratio * scale.max(GATE_MIN_SCALE))
            {
                self.confirmed = true;
            }
        }
        self.confirmed
    }

    /// Whether the travel of the current cycle is confirmed.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// Forget the cycle (re-arms on the next `arm`).
    pub fn reset(&mut self) {
        self.start = None;
        self.confirmed = false;
        self.confirm.reset();
    }

    /// Break the current confirmation streak without forgetting a valid cycle.
    pub fn break_confirmation(&mut self) {
        self.confirm.reset();
    }

    pub fn anchor(&self) -> GateAnchor {
        self.anchor
    }
}

/// Whether a threshold band is finite, physically bounded and ordered.
pub fn thresholds_are_valid(down: f32, up: f32) -> bool {
    down.is_finite()
        && up.is_finite()
        && (0.0..=180.0).contains(&down)
        && (0.0..=180.0).contains(&up)
        && down < up
}

/// Detector settings.
#[derive(Debug, Clone)]
pub struct RepConfig {
    /// Angle below which the position counts as "down" (e.g. 100° for a squat).
    pub down_threshold: f32,
    /// Angle above which it counts as "up" (hysteresis, e.g. 160°).
    pub up_threshold: f32,
    /// If the angle stays below `down_threshold` (the bottom of the movement)
    /// longer than this (ms) — the attempt is reset (twitching / resting).
    /// The timer measures continuous time at the bottom, not the whole rep
    /// duration, so slow controlled repetitions are not killed.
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
    /// Angle must stay below `down_threshold` for `confirm_frames` frames
    /// before the phase goes Down.
    below: ConfirmFilter,
    /// When the angle was last seen below `down_threshold` while the phase is
    /// Down (the continuous bottom-hold timer; `None` once the angle leaves
    /// the bottom).
    bottom_since: Option<u64>,
    /// Angle must stay above `up_threshold` for `confirm_frames` frames
    /// before a repetition counts.
    above: ConfirmFilter,
    /// Auxiliary vector gate (see [`VectorGate`]); `None` = no gate.
    gate: Option<VectorGate>,
    /// The repetition of the current cycle is already counted (a gated
    /// `CountAt::Down` counts when the gate confirms mid-descent).
    counted: bool,
}

impl RepDetector {
    pub fn new(cfg: RepConfig) -> Self {
        let mut cfg = cfg;
        if !thresholds_are_valid(cfg.down_threshold, cfg.up_threshold) {
            // Invalid persisted/UI state must never reach the state machine.
            cfg.down_threshold = 100.0;
            cfg.up_threshold = 160.0;
        }
        let confirm = cfg.confirm_frames;
        Self {
            cfg,
            phase: Phase::Top,
            reps: 0,
            bottom_since: None,
            below: ConfirmFilter::new(confirm),
            above: ConfirmFilter::new(confirm),
            gate: None,
            counted: false,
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
        self.counted = false;
        if let Some(g) = &mut self.gate {
            g.reset();
        }
    }

    /// Break confirmation streaks across a missing/invalid frame while keeping
    /// the current phase and rep count.
    pub fn break_confirmation(&mut self) {
        self.below.reset();
        self.above.reset();
        if let Some(g) = &mut self.gate {
            g.break_confirmation();
        }
    }

    /// Invalidate the auxiliary gate when its measurement is unavailable.
    pub fn invalidate_gate(&mut self) {
        if let Some(g) = &mut self.gate {
            g.reset();
        }
    }

    /// Attach the auxiliary vector gate (hard: reps count only when the
    /// hand travel toward the anchor is confirmed).
    pub fn set_gate(&mut self, gate: VectorGate) {
        self.gate = Some(gate);
    }

    /// Feed one gate sample with the current joint angle. The start distance
    /// is latched at the top and is not re-armed during an unconfirmed descent.
    pub fn feed_gate(&mut self, distance: f32, scale: f32, angle: f32) {
        if !distance.is_finite() || !scale.is_finite() || !angle.is_finite() {
            self.invalidate_gate();
            return;
        }
        let at_top = angle >= self.cfg.up_threshold;
        let descent_confirmed = self.below.streak() > 0;
        if let Some(g) = &mut self.gate {
            match self.phase {
                Phase::Top => {
                    if !descent_confirmed
                        && (at_top || (g.start.is_none() && angle >= self.cfg.down_threshold))
                    {
                        g.arm(distance);
                    }
                }
                Phase::Down => {
                    g.update(distance, scale);
                }
            }
        }
    }

    /// Whether the attached gate allows counting the current cycle.
    fn gate_ok(&self) -> bool {
        self.gate.as_ref().is_none_or(|g| g.confirmed())
    }

    /// Process a new angle sample. Returns `true` if one repetition
    /// was completed — on the working phase selected by [`CountAt`]:
    /// the ascent for `CountAt::Up`, the descent for `CountAt::Down`.
    pub fn update(&mut self, angle: f32, now_ms: u64) -> bool {
        if !angle.is_finite() {
            self.break_confirmation();
            return false;
        }
        match self.phase {
            Phase::Top => {
                // Confirmed depth only: a single frame below the threshold is
                // detector jitter, not the bottom of the movement.
                if self.below.update(angle < self.cfg.down_threshold) {
                    self.phase = Phase::Down;
                    self.bottom_since = Some(now_ms);
                    if self.cfg.count_at == CountAt::Down {
                        if self.gate_ok() {
                            // The pull itself is the rep; the return re-arms.
                            self.reps += 1;
                            self.counted = true;
                            return true;
                        }
                        // Angle alone is not enough: the hand travel must
                        // confirm the movement (hard gate). The phase still
                        // goes Down; the rep counts later, when the gate
                        // confirms mid-descent.
                        return false;
                    }
                }
                false
            }
            Phase::Down => {
                // Twitching: held at the bottom too long — reset the attempt.
                // The timer measures CONTINUOUS time below `down_threshold`,
                // not the time since the phase started: a slow controlled rep
                // (long eccentric, pause higher in the range) leaves the bottom
                // and the timer stops, so only an actual rest at the bottom
                // trips it.
                // Only for `CountAt::Up`: with `CountAt::Down` the rep is
                // already counted at the descent, and holding the squeeze at
                // the bottom is normal technique, not a resting attempt.
                if self.cfg.count_at == CountAt::Up {
                    let at_bottom = angle < self.cfg.down_threshold;
                    match self.bottom_since {
                        Some(t0) if at_bottom => {
                            if now_ms.saturating_sub(t0) > self.cfg.bottom_timeout_ms {
                                self.reset();
                                return false;
                            }
                        }
                        // Left the bottom (ascent into the hysteresis band) —
                        // stop the timer; back at the bottom — start over.
                        _ => {
                            self.bottom_since = if at_bottom { Some(now_ms) } else { None };
                        }
                    }
                }
                if self.gate.is_some()
                    && self.cfg.count_at == CountAt::Down
                    && !self.counted
                    && self.gate_ok()
                    && angle < self.cfg.down_threshold
                {
                    // The travel confirmed while the hand is still at the
                    // bottom: the rep counts here.
                    self.reps += 1;
                    self.counted = true;
                    return true;
                }
                if self.above.update(angle > self.cfg.up_threshold) {
                    if self.cfg.count_at == CountAt::Up {
                        if self.gate_ok() {
                            self.reps += 1;
                            self.reset();
                            return true;
                        }
                        // Gated ascent without a confirmed travel: the
                        // attempt is wasted, re-arm.
                        self.reset();
                        return false;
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
    ///
    /// An inverted or non-finite band (down >= up) would make the state
    /// machine flap and double-count, so it is ignored and the previous
    /// thresholds are kept.
    pub fn set_thresholds(&mut self, down: f32, up: f32) {
        if thresholds_are_valid(down, up) {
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
fn fallback_threshold_band(lo: f32) -> (f32, f32) {
    let lo = lo.clamp(0.0, 180.0);
    if lo + CALIB_MIN_BAND <= 180.0 {
        (lo, lo + CALIB_MIN_BAND)
    } else {
        ((lo - CALIB_MIN_BAND).max(0.0), lo)
    }
}

pub fn thresholds_from_range(min: f32, max: f32, margin: f32) -> (f32, f32) {
    if !min.is_finite() || !max.is_finite() || min > max {
        return (0.0, 0.0);
    }
    let margin = clamp_calib_margin(margin);
    let down = min + margin;
    let up = (max - margin).max(down + CALIB_MIN_BAND);
    if thresholds_are_valid(down, up) && up - down >= CALIB_MIN_BAND {
        (down, up)
    } else {
        fallback_threshold_band(min)
    }
}

/// Minimal share of the calibration samples that must cross each threshold.
/// Below it the threshold sits in a gap of the observed distribution the user
/// cannot reproduce (e.g. a noisy press bottom swings far below its stable
/// hold), so it gets moved inward until it is attainable.
const CALIB_REACH_MIN_FRAC: f32 = 0.10;

/// Stricter share required specifically for the `up` threshold. The rep
/// completes when the angle climbs back above `up` for `confirm_frames`
/// consecutive frames, so `up` must sit at the SUSTAINED top of the movement,
/// not at a brief peak. A threshold placed at the p95 peak is reachable only
/// for slow, full calibration reps: faster working reps produce shorter peaks
/// (and the smoothing EMA lags them), so the angle never holds above `up` and
/// no repetition ever counts. Requiring a larger fraction of samples above
/// `up` pulls it down into the range the working reps actually sustain.
const CALIB_UP_REACH_FRAC: f32 = 0.30;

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
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && (0.0..=180.0).contains(v))
        .collect();
    if s.is_empty() {
        return (0.0, 0.0);
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let hi = s[(n - 1) * 95 / 100];
    let (mut down, mut up) = thresholds_from_range(lo, hi, margin);
    let need = ((n as f32) * CALIB_REACH_MIN_FRAC).ceil() as usize;
    let need_up = ((n as f32) * CALIB_UP_REACH_FRAC).ceil() as usize;
    // down must be reachable: enough samples actually went below it.
    while down + CALIB_MIN_BAND < up && s.iter().filter(|&&a| a < down).count() < need.max(1) {
        down += 2.0;
    }
    // up must be reachable by the sustained top, not a brief peak: require a
    // larger share of samples above it (see `CALIB_UP_REACH_FRAC`). The step
    // is allowed to cross down + band; the reconcile below restores order.
    while up > down && s.iter().filter(|&&a| a > up).count() < need_up.max(1) {
        up -= 2.0;
    }
    // The guards can move past each other on lumpy distributions — keep the
    // band ordered by pulling `down` back under `up` (still reachable, since
    // `down` only ever moves up toward the bulk of the samples).
    if up < down + CALIB_MIN_BAND {
        down = (up - CALIB_MIN_BAND).max(lo);
    }
    if up < down + CALIB_MIN_BAND || !thresholds_are_valid(down, up) {
        return fallback_threshold_band(lo);
    }
    (down, up)
}

/// Robust observed amplitude of a calibration sample set: `p95 - p5`.
///
/// The amplitude guard must judge the SUSTAINED movement range, not the raw
/// `max - min`: a single transient keypoint dip or spike (a garbage frame from
/// a truncated limb or a perspective glitch) inflates the raw range and lets a
/// session that never actually moved through its full range pass as adequate.
/// Observed in the field (axial camera view): samples hovered at 135–164° with
/// stray dips to 70° — raw amp 97° (would pass the guard) but p5/p95 amp 29°
/// (far too shallow to calibrate against). Percentiles discard the strays and
/// measure what the person actually held; [`calibrate_thresholds`] already
/// places the thresholds from these same percentiles, so the guard and the
/// thresholds now judge the same range.
///
/// Returns `None` for an empty sample set.
pub fn robust_amplitude(samples: &[f32]) -> Option<f32> {
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && (0.0..=180.0).contains(v))
        .collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let hi = s[(n - 1) * 95 / 100];
    Some(hi - lo)
}

/// Fraction of the stroke offset applied to the `up` side. The `down` side
/// takes the FULL fraction — that is the behaviour the manual offset was tuned
/// with, so keeping it whole means existing tuning never regresses — while
/// `up` takes half of it, tolerating a top that falls short of the calibrated
/// `up` as well.
const STROKE_OFFSET_UP_FRAC: f32 = 0.5;

/// Safety factor for the `up` shift: it may use at most this share of the room
/// left between the raised `down` and the original `up`. Keeps the band width
/// strictly positive even at `frac = 0.9`, so the band can never invert (an
/// inverted `down >= up` band would be rejected by `set_thresholds`).
const STROKE_OFFSET_UP_ROOM: f32 = 0.85;

/// Two-sided stroke offset: narrows the counting band from BOTH ends so
/// short-amplitude repetitions count whether the limb stops short at the
/// bottom OR falls short at the top.
///
/// - `down` rises toward `up` by the full `frac` (tolerates a shallow bottom —
///   the original one-sided behaviour, preserved).
/// - `up` falls toward `down` by `frac * STROKE_OFFSET_UP_FRAC`, capped to
///   `STROKE_OFFSET_UP_ROOM` of the room left under `up`.
///
/// A manual runtime offset applied on top of the calibrated thresholds.
/// Returns `(down_eff, up_eff)`; `frac` is clamped to [0, 0.9] so an
/// out-of-range slider value cannot strand the band.
pub fn stroke_offset_band(down: f32, up: f32, frac: f32) -> (f32, f32) {
    if !thresholds_are_valid(down, up) || !frac.is_finite() {
        return (down, up);
    }
    let frac = frac.clamp(0.0, 0.9);
    let width = up - down;
    // Raise `down` toward `up`: a shallow bottom still confirms the phase.
    let down_eff = down + frac * width;
    // Lower `up` toward `down`: a top short of the calibrated `up` still
    // confirms the rep. Capped so the band keeps a positive width.
    let room = (up - down_eff) * STROKE_OFFSET_UP_ROOM;
    let up_shift = (frac * width * STROKE_OFFSET_UP_FRAC).min(room);
    let result = (down_eff, up - up_shift);
    if thresholds_are_valid(result.0, result.1) {
        result
    } else {
        (down, up)
    }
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

/// Body side — for paired (one-sided) exercises: press/row/curl performed
/// with one arm, then the other; the set records the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Motion dominance ratio for the sticky side lock: the challenger side must
/// move at least this many times more than the locked side (plus a `min_motion`
/// floor) to take over. Damps frame-by-frame flapping during an arm change —
/// every flip resets the detector and swallows the rep in progress.
pub const SIDE_SWITCH_RATIO: f32 = 1.5;

/// Which side the paired detector should watch this frame — a sticky lock.
///
/// The locked side is KEPT while it is visible and fed every frame, even when
/// it stands still: the confirmation filters inside `RepDetector` need
/// consecutive frames at the extremes of the movement, and the extremes are
/// exactly the still frames. Gating the feed by per-frame motion (the old
/// `active_side`) starved those frames — slow reps never completed and the
/// top/bottom confirmations were silently lost.
///
/// A switch happens only on clear dominance: the challenger must be visible
/// and move at least `min_motion` AND at least `SIDE_SWITCH_RATIO` times the
/// locked side's motion (plus the floor again). With no lock, the side with
/// real motion is picked; a fully still frame picks nobody.
pub fn active_side_locked(
    locked: Option<Side>,
    left_visible: bool,
    right_visible: bool,
    left_move: f32,
    right_move: f32,
    min_motion: f32,
) -> Option<Side> {
    let dominates = |challenger: f32, held: f32| {
        challenger >= min_motion && challenger >= held * SIDE_SWITCH_RATIO + min_motion
    };
    // A side stays "in play" while it is visible OR its decayed motion is still
    // elevated. A momentary keypoint dropout (the wrist leaves the frame for a
    // frame or two mid-rep) must not read as "arm gone": otherwise the lock
    // flips to the resting arm and back on every dropout, and each flip resets
    // the detector, so no repetition ever completes.
    let l_in_play = left_visible || left_move >= min_motion;
    let r_in_play = right_visible || right_move >= min_motion;
    match locked {
        Some(Side::Left) if l_in_play => {
            if r_in_play && dominates(right_move, left_move) {
                Some(Side::Right)
            } else {
                Some(Side::Left)
            }
        }
        Some(Side::Right) if r_in_play => {
            if l_in_play && dominates(left_move, right_move) {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
        // No usable lock (None, or the locked side neither visible nor moving):
        // pick by motion; a single in-play side is used even when still, so its
        // frames keep feeding the detector.
        _ => match (l_in_play, r_in_play) {
            (true, true) => {
                if left_move >= min_motion && left_move >= right_move {
                    Some(Side::Left)
                } else if right_move >= min_motion {
                    Some(Side::Right)
                } else {
                    None
                }
            }
            (true, false) => Some(Side::Left),
            (false, true) => Some(Side::Right),
            (false, false) => None,
        },
    }
}

/// Length of the smoothed-scale drift window, frames (~0.9 s at the throttled
/// detection rate).
const APPROACH_WINDOW: usize = 25;

/// Relative trend of the smoothed bone length over the window that counts as
/// "walking toward/away from the camera". The metric is the difference of the
/// window halves' means: random keypoint jitter cancels in both means (~1% on
/// the difference), while a steady approach/retreat shows up as a systematic
/// difference (~12% of the slope per frame over the window). A max-min spread
/// would false-flag on jittery bone-length readings instead.
const APPROACH_DRIFT: f32 = 0.05;

/// Consecutive drifting frames before the caller should drop the stale
/// detector/EMA state (a half-finished rep cannot be completed later).
const APPROACH_RESET_FRAMES: u32 = 10;

/// Detects the person walking toward/away from the camera by the apparent body
/// scale — a bone length (shoulder–elbow, hip–knee) in normalized frame units.
///
/// The scale is invariant to the joint angle (a repetition does NOT change it)
/// but grows as the person approaches, so a drifting scale means the joint
/// angle is perspective garbage (truncated limbs, foreshortening) and must not
/// feed the counter. This is what stops phantom reps when the person walks up
/// to the phone with bent arms: the bent-arm angle sits below the bottom
/// threshold, and any perspective drift across the top threshold used to
/// complete a phantom repetition.
pub struct ApproachGuard {
    ema: Ema,
    window: VecDeque<f32>,
    streak: u32,
}

impl Default for ApproachGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ApproachGuard {
    pub fn new() -> Self {
        Self {
            ema: Ema::new(0.3),
            window: VecDeque::new(),
            streak: 0,
        }
    }

    /// Feed one scale sample. Returns `true` while the scale is stable (the
    /// counter may be fed); `false` while the person is approaching/leaving.
    pub fn update(&mut self, scale: f32) -> bool {
        if !scale.is_finite() {
            self.reset();
            return false;
        }
        let smoothed = self.ema.update(scale);
        self.window.push_back(smoothed);
        if self.window.len() > APPROACH_WINDOW {
            self.window.pop_front();
        }
        let n = self.window.len();
        if n < 4 {
            // Not enough history to judge a trend yet.
            self.streak = 0;
            return true;
        }
        let half = n / 2;
        let first: f32 = self.window.iter().take(half).sum::<f32>() / half as f32;
        let second: f32 = self.window.iter().skip(half).sum::<f32>() / (n - half) as f32;
        let mean = (first + second) / 2.0;
        // Trend robust to keypoint noise: jitter cancels in both half-means;
        // a steady approach/retreat shows up as a systematic difference.
        let drifting = mean > 0.0 && (second - first).abs() / mean > APPROACH_DRIFT;
        if drifting {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.streak = 0;
        }
        !drifting
    }

    /// True while the drift is sustained — the caller should drop the stale
    /// detector/EMA state and re-arm the guard.
    pub fn resetting(&self) -> bool {
        self.streak >= APPROACH_RESET_FRAMES
    }

    /// Forget the history (side switch / camera flip / pose loss).
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// Torso-openness values bounding the "camera on the body axis" warning.
///
/// `torso_openness` is the shoulder-line width divided by the torso length
/// (shoulder midpoint → hip midpoint), in normalized frame units. For an
/// UPRIGHT person facing the camera — the frontal view recommended for curls /
/// face pulls — both segments lie in the image plane and the ratio sits near
/// the body's real shoulder-to-torso proportion (~0.8–1.0). When the camera
/// sits on the body's LONG axis — the head- or feet-on view of a prone
/// exerciser — the torso foreshortens toward the camera while the shoulder line
/// spans the frame, pushing the ratio well above 1. That geometry is exactly
/// where the working joint's swing plane runs parallel to the optical axis: the
/// 2D joint angle stops reflecting the movement and reps cannot be counted.
/// The limits are deliberately generous so a legitimate frontal exercise never
/// trips them.
pub const AXIS_VIEW_WARN_OPENNESS: f32 = 1.5;
pub const AXIS_VIEW_CLEAR_OPENNESS: f32 = 1.2;

/// Consecutive frames above [`AXIS_VIEW_WARN_OPENNESS`] before warning, so the
/// banner does not flicker on a single keypoint glitch (~1 s at the throttled
/// detection rate).
const AXIS_VIEW_WARN_FRAMES: u32 = 25;

/// Non-blocking warning that the camera sits on the body's long axis (the
/// head- or feet-on view) instead of the side. In that geometry the joint angle
/// is measured in a plane parallel to the limb's swing and no longer reflects
/// the movement, so counting is unreliable no matter the thresholds.
///
/// Fed once per frame with the `torso_openness` reading. Hysteresis: warns
/// after [`AXIS_VIEW_WARN_FRAMES`] consecutive frames above
/// [`AXIS_VIEW_WARN_OPENNESS`], clears below [`AXIS_VIEW_CLEAR_OPENNESS`]; a
/// reading in the gap (or `None` when the pose is missing) holds the state.
#[derive(Debug, Clone)]
pub struct AxisViewGuard {
    streak: u32,
    warned: bool,
}

impl Default for AxisViewGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl AxisViewGuard {
    pub fn new() -> Self {
        Self {
            streak: 0,
            warned: false,
        }
    }

    /// Feed one frame's torso openness; returns whether the warning is active.
    pub fn update(&mut self, openness: Option<f32>) -> bool {
        match openness {
            Some(o) if o > AXIS_VIEW_WARN_OPENNESS => {
                self.streak = self.streak.saturating_add(1);
                if self.streak >= AXIS_VIEW_WARN_FRAMES {
                    self.warned = true;
                }
            }
            Some(o) if o < AXIS_VIEW_CLEAR_OPENNESS => {
                self.streak = 0;
                self.warned = false;
            }
            // In the hysteresis gap, or no pose this frame: hold the state.
            _ => {}
        }
        self.warned
    }

    /// Forget the history (camera flip / exercise change / pose loss).
    pub fn reset(&mut self) {
        self.streak = 0;
        self.warned = false;
    }

    /// Whether the warning is currently active.
    pub fn warned(&self) -> bool {
        self.warned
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

    /// A slow rep must NOT be killed by the bottom timeout: the timer measures
    /// continuous time at the bottom, and stops as soon as the angle leaves
    /// it — even when the whole rep takes longer than the timeout.
    #[test]
    fn slow_ascent_is_not_reset_by_bottom_timeout() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0)); // phase Down at t=0
        assert!(!d.update(90.0, 500)); // brief hold at the bottom
        // Slow ascent through the hysteresis band: the bottom-hold timer is
        // cleared once the angle leaves the bottom.
        for t in [1_000, 2_000, 3_000, 4_000] {
            assert!(!d.update(130.0, t));
        }
        // The whole rep took > 4s since the phase started, but the bottom was
        // held < 1s — the rep still counts.
        assert!(d.update(170.0, 4_500));
        assert_eq!(d.reps(), 1);
    }

    /// Continuous rest at the bottom still trips the timeout.
    #[test]
    fn bottom_hold_timeout_counts_continuous_time() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0));
        // Leaves the bottom briefly (timer restarts), then rests again.
        assert!(!d.update(130.0, 1_000));
        assert!(!d.update(90.0, 2_000)); // timer restarts at t=2000
        assert!(!d.update(90.0, 4_000)); // 2s at the bottom — not yet
        assert!(!d.update(90.0, 5_500)); // > 3s continuous — attempt reset
        assert_eq!(d.phase(), Phase::Top);
    }

    /// An inverted threshold band must not corrupt the state machine.
    #[test]
    fn inverted_thresholds_are_ignored() {
        let mut d = RepDetector::new(cfg());
        d.set_thresholds(170.0, 60.0); // down >= up — ignored
        assert_eq!(d.cfg.down_threshold, 100.0);
        assert_eq!(d.cfg.up_threshold, 160.0);
        d.set_thresholds(f32::NAN, 160.0); // non-finite — ignored
        assert_eq!(d.cfg.down_threshold, 100.0);
        d.set_thresholds(120.0, 170.0); // valid — applied
        assert_eq!(d.cfg.down_threshold, 120.0);
        assert_eq!(d.cfg.up_threshold, 170.0);
    }

    #[test]
    fn invalid_initial_thresholds_fall_back() {
        let d = RepDetector::new(RepConfig {
            down_threshold: 170.0,
            up_threshold: 60.0,
            ..cfg()
        });
        assert!(thresholds_are_valid(
            d.cfg.down_threshold,
            d.cfg.up_threshold
        ));
    }

    #[test]
    fn non_finite_angle_breaks_confirmation_without_counting() {
        let mut d = RepDetector::new(RepConfig {
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            ..cfg_counting_down()
        });
        assert!(!d.update(90.0, 0));
        assert!(!d.update(90.0, 50));
        assert!(!d.update(f32::NAN, 100));
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
        // A fresh valid streak can still complete exactly one rep.
        assert!(!d.update(90.0, 150));
        assert!(!d.update(90.0, 200));
        assert!(d.update(90.0, 250));
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn calibration_never_returns_an_inverted_band() {
        let mut samples = vec![137.72; 10];
        samples.extend([147.84, 148.09, 189.11, 199.77]);
        let (down, up) = calibrate_thresholds(&samples, 0.5);
        assert!(thresholds_are_valid(down, up));
        assert!(up - down >= CALIB_MIN_BAND);
    }

    #[test]
    fn keypoint_in_frame_bounds() {
        assert!(keypoint_in_frame(0.0, 0.0));
        assert!(keypoint_in_frame(1.0, 1.0));
        // Slight overshoot is tolerated (keypoints can land a hair outside).
        assert!(keypoint_in_frame(0.5, -0.03));
        // Clearly outside: a truncated limb.
        assert!(!keypoint_in_frame(1.2, 0.5));
        assert!(!keypoint_in_frame(-0.3, 0.5));
        // NaN fails every comparison — rejected.
        assert!(!keypoint_in_frame(f32::NAN, 0.5));
    }

    #[test]
    fn angle_deg_straight_and_right() {
        let straight = angle_deg((0.0, 0.0), (1.0, 0.0), (2.0, 0.0));
        assert!((straight - 180.0).abs() < 1e-4);
        let right = angle_deg((0.0, 1.0), (0.0, 0.0), (1.0, 0.0));
        assert!((right - 90.0).abs() < 1e-4);
    }

    #[test]
    fn angle_deg_degenerate_is_not_a_valid_zero() {
        assert!(angle_deg((0.0, 0.0), (0.0, 0.0), (1.0, 0.0)).is_nan());
        assert!(angle_deg((0.0, 0.0), (1.0, 0.0), (1.0, 0.0)).is_nan());
        assert!(angle_deg((f32::NAN, 0.0), (1.0, 0.0), (2.0, 0.0)).is_nan());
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

    /// The `up` threshold must sit at the sustained top, not at a brief peak:
    /// faster working reps produce shorter peaks (and the smoothing EMA lags
    /// them), so a threshold parked at the spike is never reached and no rep
    /// counts. A larger reachability share for `up` pulls it into the range the
    /// working reps actually sustain.
    #[test]
    fn calibrate_up_threshold_avoids_a_brief_peak() {
        let mut s: Vec<f32> = Vec::new();
        // Bottom band.
        for a in [70.0, 75.0, 80.0, 85.0, 90.0] {
            s.push(a);
            s.push(a);
            s.push(a);
            s.push(a);
        }
        // Sustained top band (~150-160): where the working reps actually hold.
        for a in [150.0, 155.0, 158.0, 160.0] {
            s.push(a);
            s.push(a);
            s.push(a);
        }
        // A brief cluster at full extension: more than the old 10% reach floor
        // (so the old rule would park `up` here) but below the sustained top.
        for a in [176.0, 179.0] {
            s.push(a);
            s.push(a);
            s.push(a);
            s.push(a);
        }
        let (down, up) = calibrate_thresholds(&s, CALIB_DEFAULT_MARGIN);
        // `up` must drop to the sustained top (~150-160), not sit at the
        // 176-179 cluster; otherwise faster reps never climb above it.
        assert!(up < 165.0, "up={up} parked at the brief peak");
        assert!(up >= 145.0, "up={up} fell below the sustained top");
        assert!(down < up);
    }

    #[test]
    fn calibrate_thresholds_empty_samples() {
        assert_eq!(calibrate_thresholds(&[], 10.0), (0.0, 0.0));
    }

    /// The amplitude guard must judge the sustained range, not stray frames:
    /// a session hovering at 135–164° with a few garbage dips to 70° has a raw
    /// amp of ~97° but a robust (p5/p95) amp of ~29° — the guard must see the
    /// latter and reject it as too shallow.
    #[test]
    fn robust_amplitude_ignores_transient_strays() {
        let mut s: Vec<f32> = Vec::new();
        // Sustained hover band.
        for a in [135.0, 140.0, 145.0, 150.0, 155.0, 160.0, 164.0] {
            for _ in 0..12 {
                s.push(a);
            }
        }
        // A handful of garbage frames far below the band.
        for a in [70.0, 74.0, 68.0] {
            s.push(a);
        }
        let robust = robust_amplitude(&s).unwrap();
        let raw =
            s.iter().cloned().fold(f32::MIN, f32::max) - s.iter().cloned().fold(f32::MAX, f32::min);
        assert!(
            robust < 35.0,
            "robust amp {robust} should reflect the sustained band"
        );
        assert!(raw > 90.0, "raw amp {raw} is inflated by the strays");
        assert!(robust < raw);
    }

    #[test]
    fn robust_amplitude_empty_and_single() {
        assert_eq!(robust_amplitude(&[]), None);
        assert_eq!(robust_amplitude(&[120.0]), Some(0.0));
    }

    /// The axis-view guard warns only on SUSTAINED high openness (camera on the
    /// body axis) and clears on sustained low openness (side view); a brief
    /// glitch or a reading in the hysteresis gap must not flip it.
    #[test]
    fn axis_view_guard_hysteresis() {
        let mut g = AxisViewGuard::new();
        // Side view (low openness): never warns.
        for _ in 0..50 {
            assert!(!g.update(Some(0.3)));
        }
        // Upright frontal (openness ~0.9, below the clear limit): no warning.
        for _ in 0..50 {
            assert!(!g.update(Some(0.9)));
        }
        // Axial view: warns only after the sustained streak, not on one frame.
        // The streak limit is frame #WARN_FRAMES: frames 1..24 stay silent, the
        // 25th consecutive frame trips the warning.
        for i in 0..AXIS_VIEW_WARN_FRAMES as usize {
            let warned = g.update(Some(2.5));
            if i + 1 < AXIS_VIEW_WARN_FRAMES as usize {
                assert!(!warned, "frame {} must not warn yet", i + 1);
            } else {
                assert!(warned, "frame {} (streak limit) must warn", i + 1);
            }
        }
        assert!(g.warned());
        // A single dip into the gap holds the warning (no flicker).
        assert!(g.update(Some(1.35)));
        // Sustained side view clears it.
        for _ in 0..5 {
            assert!(!g.update(Some(0.4)));
        }
        assert!(!g.warned());
    }

    #[test]
    fn axis_view_guard_reset_and_none() {
        let mut g = AxisViewGuard::new();
        for _ in 0..(AXIS_VIEW_WARN_FRAMES as usize + 5) {
            g.update(Some(2.5));
        }
        assert!(g.warned());
        // None (pose missing) holds the state.
        assert!(g.update(None));
        g.reset();
        assert!(!g.warned());
        assert!(!g.update(None));
    }

    #[test]
    fn stroke_offset_band_shortens_the_stroke_from_both_ends() {
        // frac 0 keeps the calibrated band untouched.
        let (d0, u0) = stroke_offset_band(90.0, 160.0, 0.0);
        assert!((d0 - 90.0).abs() < 1e-4);
        assert!((u0 - 160.0).abs() < 1e-4);
        // frac 0.5: down rises by the full half-band (90 + 35 = 125) ...
        let (d1, u1) = stroke_offset_band(90.0, 160.0, 0.5);
        assert!((d1 - 125.0).abs() < 1e-4);
        // ... and up falls by half of that (160 - 17.5 = 142.5): two-sided.
        assert!((u1 - 142.5).abs() < 1e-4);
        // The band always narrows (both thresholds move toward each other).
        assert!(d1 > d0);
        assert!(u1 < u0);
    }

    #[test]
    fn stroke_offset_band_never_inverts_the_band() {
        // Even at the clamp ceiling (frac 0.9) and on a narrow band the result
        // stays ordered (down_eff < up_eff) with a positive width.
        for &(down, up) in &[(90.0, 95.0), (53.0, 84.0), (0.0, 10.0), (90.0, 160.0)] {
            let (d, u) = stroke_offset_band(down, up, 0.9);
            assert!(d < u, "band inverted for ({down}, {up}): ({d}, {u})");
            assert!(d.is_finite() && u.is_finite());
        }
        // Clamped fractions: out-of-range values cannot push past the bounds.
        let (d_hi, u_hi) = stroke_offset_band(90.0, 160.0, 5.0);
        assert!(d_hi <= 160.0);
        assert!(u_hi >= d_hi);
        let (d_lo, u_lo) = stroke_offset_band(90.0, 160.0, -1.0);
        assert!(d_lo >= 90.0);
        assert!(u_lo <= 160.0);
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

    /// A gated `CountAt::Down` detector (hip anchor, shrink ratio 0.3).
    fn gated_down() -> RepDetector {
        let mut d = RepDetector::new(cfg_counting_down());
        d.set_gate(VectorGate::new(GateAnchor::Hip, 0.3));
        d
    }

    /// The curl-that-is-not-a-row: the elbow bends below the threshold, but
    /// the hand never travels toward the hip — the hard gate must swallow it.
    #[test]
    fn gated_down_curl_without_travel_is_not_counted() {
        let mut d = gated_down();
        // top: hand at 1.0 torso from the hip
        d.feed_gate(1.0, 1.0, 170.0);
        assert!(!d.update(90.0, 0)); // phase goes Down, gate unconfirmed
        // bottom hold: distance never shrinks (a curl keeps the hand at the hip)
        for t in 50..=500 {
            d.feed_gate(1.0, 1.0, 90.0);
            assert!(!d.update(90.0, t));
        }
        assert_eq!(d.reps(), 0);
        // return re-arms, still nothing
        d.feed_gate(1.0, 1.0, 170.0);
        assert!(!d.update(170.0, 600));
        assert_eq!(d.reps(), 0);
    }

    /// The real row: the hand travels from 1.2 to 0.6 torso (shrink 0.6 ≥
    /// 0.3) — the rep counts exactly once per pull. The gate confirms over
    /// `DEFAULT_CONFIRM_FRAMES` consecutive shrink samples.
    #[test]
    fn gated_down_row_travel_counts_once() {
        let mut d = gated_down();
        d.feed_gate(1.2, 1.0, 170.0); // arm at the top
        assert!(!d.update(90.0, 0)); // phase Down, gate not yet confirmed
        // three consecutive shrink samples confirm the travel; the third
        // one also completes the rep (it is still at the bottom)
        d.feed_gate(0.8, 1.0, 90.0);
        assert!(!d.update(90.0, 50)); // streak 1
        d.feed_gate(0.8, 1.0, 90.0);
        assert!(!d.update(90.0, 100)); // streak 2
        d.feed_gate(0.8, 1.0, 90.0);
        assert!(d.update(90.0, 150), "the confirmed pull counts");
        assert_eq!(d.reps(), 1);
        // extra frames at the bottom must not double-count
        for t in 200..=500 {
            d.feed_gate(0.6, 1.0, 90.0);
            assert!(!d.update(90.0, t));
        }
        assert_eq!(d.reps(), 1);
        // the return re-arms; the next pull counts
        d.feed_gate(1.2, 1.0, 170.0);
        assert!(!d.update(170.0, 600));
        d.feed_gate(1.2, 1.0, 170.0);
        assert!(!d.update(90.0, 700));
        d.feed_gate(0.7, 1.0, 90.0);
        assert!(!d.update(90.0, 750));
        d.feed_gate(0.7, 1.0, 90.0);
        assert!(!d.update(90.0, 800));
        d.feed_gate(0.7, 1.0, 90.0);
        assert!(d.update(90.0, 850));
        assert_eq!(d.reps(), 2);
    }

    /// Regression: the gate must work in PRODUCTION units. Keypoints are
    /// normalized to the frame (0..1), so the torso is ~0.15 and a row travel
    /// is ~0.3 of it. The old `scale.max(1.0)` demanded a travel of 0.30 of
    /// the whole frame — larger than any body part — and no gated rep could
    /// ever confirm.
    #[test]
    fn gated_down_row_counts_in_normalized_frame_units() {
        let mut d = gated_down();
        // Person fills ~0.6 of the frame: torso (shoulder-hip) ~0.15.
        // Arm extended: wrist 0.45 from the hip.
        d.feed_gate(0.45, 0.15, 170.0);
        assert!(!d.update(90.0, 0)); // phase Down, gate not yet confirmed
        // Pull: the wrist travels to 0.15 from the hip (shrink 0.30 in frame
        // units = 2 torso — far above the 0.30·torso = 0.045 requirement)
        // and holds there; the 3rd consecutive shrink sample confirms.
        let mut counted = 0;
        for (i, dist) in [0.30, 0.20, 0.15, 0.15, 0.15].into_iter().enumerate() {
            d.feed_gate(dist, 0.15, 90.0);
            if d.update(90.0, 50 * (i as u64 + 1)) {
                counted += 1;
            }
        }
        assert_eq!(counted, 1);
        assert_eq!(d.reps(), 1, "the row must count in normalized units");
    }

    /// Same regression for the shoulder anchor (curl): upper arm ~0.12 of the
    /// frame, hand travels 0.30 → 0.05 (shrink 0.25 ≥ 0.35·0.12 = 0.042).
    #[test]
    fn gated_curl_counts_with_shoulder_anchor_normalized() {
        let mut d = RepDetector::new(cfg_counting_down());
        d.set_gate(VectorGate::new(
            GateAnchor::Shoulder,
            gate_ratio(GateAnchor::Shoulder),
        ));
        d.feed_gate(0.30, 0.12, 170.0); // arm extended: wrist 0.30 from the shoulder
        assert!(!d.update(90.0, 0)); // phase Down
        let mut counted = 0;
        for (i, dist) in [0.20, 0.10, 0.05, 0.05, 0.05].into_iter().enumerate() {
            d.feed_gate(dist, 0.12, 90.0);
            if d.update(90.0, 50 * (i as u64 + 1)) {
                counted += 1;
            }
        }
        assert_eq!(counted, 1);
        assert_eq!(d.reps(), 1, "the curl must count in normalized units");
    }

    /// Hard gate without measurement (person walked out of frame): the loop
    /// feeds nothing, so no rep can complete — the phantom-rep case.
    #[test]
    fn gated_down_without_measurements_counts_nothing() {
        let mut d = gated_down();
        for t in 0..10 {
            assert!(!d.update(90.0, t * 50));
        }
        assert_eq!(d.reps(), 0);
        // and a gated ascent never counts either
        let mut u = RepDetector::new(cfg());
        u.set_gate(VectorGate::new(GateAnchor::Hip, 0.3));
        assert!(!u.update(90.0, 0));
        assert!(!u.update(170.0, 50));
        assert_eq!(u.reps(), 0);
    }

    #[test]
    fn non_finite_gate_measurement_invalidates_the_start() {
        let mut d = gated_down();
        d.feed_gate(1.2, 1.0, 170.0);
        d.feed_gate(f32::NAN, 1.0, 170.0);
        assert!(!d.update(90.0, 0));
        d.feed_gate(0.8, 1.0, 90.0);
        assert!(!d.update(90.0, 50));
        assert_eq!(d.reps(), 0);
    }

    /// A full rep with the confirmation filter on: the angle has to stay past
    /// each threshold for `DEFAULT_CONFIRM_FRAMES` frames on both ends.
    /// The 3rd consecutive frame past a threshold is the one that acts.
    #[test]
    fn gated_down_preserves_top_start_during_confirmed_descent() {
        let mut d = RepDetector::new(RepConfig {
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            ..cfg_counting_down()
        });
        d.set_gate(VectorGate::new(GateAnchor::Hip, 0.3));
        d.feed_gate(1.2, 1.0, 170.0);
        assert!(!d.update(170.0, 0));
        d.feed_gate(0.8, 1.0, 90.0);
        assert!(!d.update(90.0, 50));
        d.feed_gate(0.6, 1.0, 90.0);
        assert!(!d.update(90.0, 100));
        d.feed_gate(0.6, 1.0, 90.0);
        assert!(!d.update(90.0, 150));
        for t in [200, 250, 300] {
            d.feed_gate(0.6, 1.0, 90.0);
            let counted = d.update(90.0, t);
            if t == 300 {
                assert!(counted);
            } else {
                assert!(!counted);
            }
        }
        assert_eq!(d.reps(), 1);
    }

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
    fn sticky_lock_keeps_the_side_while_still() {
        // The locked side is kept even when both sides stand still — the feed
        // must continue so the confirmation filters can complete at the
        // movement extremes.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 0.1, 1.0),
            Some(Side::Left)
        );
        assert_eq!(
            active_side_locked(Some(Side::Right), true, true, 0.1, 0.1, 1.0),
            Some(Side::Right)
        );
    }

    #[test]
    fn sticky_lock_switches_on_clear_dominance() {
        // Right moves strongly, Left stands still: switch.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 2.0, 1.0),
            Some(Side::Right)
        );
        // Left locked, Right moves but not dominantly (below the floor and
        // below the ratio): keep Left — an arm-change jitter must not flip.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 2.0, 2.5, 1.0),
            Some(Side::Left)
        );
        // Challenger below the motion floor: keep the locked side.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 0.9, 1.0),
            Some(Side::Left)
        );
    }

    #[test]
    fn sticky_lock_falls_through_when_locked_side_is_lost() {
        // Locked Left disappeared: pick the visible Right even when still.
        assert_eq!(
            active_side_locked(Some(Side::Left), false, true, 0.0, 0.0, 1.0),
            Some(Side::Right)
        );
        // No lock, both visible and still: nobody is picked.
        assert_eq!(active_side_locked(None, true, true, 0.2, 0.2, 1.0), None);
        // No lock, Left moves: picked by motion.
        assert_eq!(
            active_side_locked(None, true, true, 1.5, 0.2, 1.0),
            Some(Side::Left)
        );
    }

    #[test]
    fn sticky_lock_holds_through_a_keypoint_dropout() {
        // The locked Right wrist leaves the frame for a moment (not visible) but
        // its decayed motion is still high: the lock must HOLD Right, not flip to
        // the resting Left. Flipping on every dropout would reset the detector
        // mid-rep so no repetition ever completes.
        assert_eq!(
            active_side_locked(Some(Side::Right), true, false, 0.5, 6.0, 1.0),
            Some(Side::Right)
        );
        // Once the locked side is neither visible nor moving (motion decayed
        // below the floor), the lock is released and the visible side is picked
        // — a genuine arm change still switches.
        assert_eq!(
            active_side_locked(Some(Side::Right), true, false, 1.5, 0.5, 1.0),
            Some(Side::Left)
        );
    }

    /// A steady approach (bone length growing ~1% per frame) must be flagged
    /// as unstable, and sustained drift must request a state reset.
    #[test]
    fn approach_guard_flags_steady_approach() {
        let mut g = ApproachGuard::new();
        let mut unstable_frames = 0;
        let mut reset_requested = false;
        for i in 0..40 {
            let scale = 0.10 * 1.01f32.powi(i);
            if !g.update(scale) {
                unstable_frames += 1;
            }
            if g.resetting() {
                reset_requested = true;
            }
        }
        assert!(
            unstable_frames >= 10,
            "approach not flagged: {unstable_frames}"
        );
        assert!(reset_requested, "sustained drift must request a reset");
    }

    /// A steady retreat must be flagged too (the trend is symmetric).
    #[test]
    fn approach_guard_flags_steady_retreat() {
        let mut g = ApproachGuard::new();
        let mut flagged = 0;
        for i in 0..40 {
            let scale = 0.20 * 0.99f32.powi(i);
            if !g.update(scale) {
                flagged += 1;
            }
        }
        assert!(flagged >= 10, "retreat not flagged: {flagged}");
    }

    /// A constant bone length (a real repetition does not change it) must stay
    /// stable even with realistic keypoint-level jitter.
    #[test]
    fn approach_guard_stays_stable_on_jitter() {
        let mut g = ApproachGuard::new();
        // ±4% pseudo-random jitter around a constant scale — larger than the
        // noise a real approach produces per frame; the half-means cancel it.
        for i in 0..80 {
            let phase = (i as f32 * 0.7).sin();
            let scale = 0.12 * (1.0 + 0.04 * phase);
            assert!(g.update(scale), "jitter must not flag an approach (i={i})");
            assert!(!g.resetting());
        }
    }

    #[test]
    fn approach_guard_rejects_non_finite_scale() {
        let mut g = ApproachGuard::new();
        assert!(!g.update(f32::NAN));
        assert!(!g.update(f32::INFINITY));
        assert!(g.update(0.1));
    }

    #[test]
    fn approach_guard_reset_clears_history() {
        let mut g = ApproachGuard::new();
        for i in 0..30 {
            g.update(0.10 * 1.01f32.powi(i));
        }
        assert!(g.resetting());
        g.reset();
        assert!(g.update(0.10));
        assert!(!g.resetting());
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
