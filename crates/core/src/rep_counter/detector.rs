//! The hysteresis state machine that counts repetitions from a joint-angle
//! stream, with the optional hard vector gate attached.

use crate::filters::ConfirmFilter;

use super::gate::VectorGate;
use super::types::{CountAt, Phase, RepConfig, thresholds_are_valid};

// Test-only imports (the state machine itself never names them).
#[cfg(test)]
use super::gate::gate_ratio;
#[cfg(test)]
use super::types::GateAnchor;
#[cfg(test)]
use crate::filters::DEFAULT_CONFIRM_FRAMES;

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
                        && (at_top || (!g.is_armed() && angle >= self.cfg.down_threshold))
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
