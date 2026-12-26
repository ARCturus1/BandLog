//! Pure helpers of the detection loop: timing smoothing, debug formatting,
//! per-exercise calibration amplitude rules and the loop's tuning constants.
//! Kept separate from the loop itself (`super`) so the rules are testable
//! without a camera.

use bandlog_core::rep_counter::Side;

use super::super::catalog::ExerciseDef;
use super::super::enums::Joint;

#[cfg(test)]
use super::super::catalog::exercise_def;

/// How many repetitions we ask for during guided calibration.
pub const CALIB_REPS_NEEDED: u32 = 3;

/// Smoothing weight of the newest sample in [`timing_ema`]; the previous value
/// keeps `1 - alpha`. Matches the core `Ema` convention `alpha*sample + (1-alpha)*prev`.
const TIMING_EMA_ALPHA: f64 = 0.2;

/// EMA for pipeline timings: the first sample passes through so the log shows
/// a real value immediately; later ones blend [`TIMING_EMA_ALPHA`] of the new
/// sample in to stay stable.
pub fn timing_ema(prev: f64, sample: f64) -> f64 {
    if prev <= 0.0 {
        sample
    } else {
        TIMING_EMA_ALPHA * sample + (1.0 - TIMING_EMA_ALPHA) * prev
    }
}

/// Minimum interval between two inferences, ms (~28 FPS at most).
///
/// The camera produces frames faster than the pipeline can process them (capture →
/// encode → IPC → decode → inference → draw). Running every frame is pointless:
/// a rep always lasts 500 ms+, and extra frames cost
/// CPU and battery. Inference used to run on every frame, and the displayed FPS
/// was the loop iteration rate, not the real detection rate.
pub const MIN_INFER_INTERVAL_MS: f64 = 36.0;

/// After how many ms without new reps a set is auto-saved (as a draft).
pub const AUTO_SAVE_MS: f64 = 5000.0;
pub const FRAME_LOG_INTERVAL_MS: f64 = 200.0;
pub const LOG_FLUSH_INTERVAL_MS: f64 = 1000.0;
pub const CALIB_MAX_SAMPLES: usize = 4096;
pub const CALIB_SAMPLE_DRAIN: usize = 256;

/// Share of the exercise's default band width (`default_up - default_down`)
/// the calibration samples must span, or the calibration repetitions were too
/// shallow to characterise the movement. A shallow session yields a narrow
/// band that the stroke offset then squeezes below anything usable (observed:
/// a 32° sample span with a 10° margin produced a 12° band, ~1.5° after the
/// offset — reps stopped counting). Scaling by the exercise keeps the bar fair
/// across exercises with different ranges.
pub const CALIB_MIN_AMP_RATIO: f32 = 0.7;

/// Floor for the minimum calibration amplitude, in degrees — exercises with a
/// narrow default band still require at least this much observed movement.
pub const CALIB_MIN_AMP_FLOOR: f32 = 15.0;

/// Maximum share of calibration frames (0..1) with the working limb truncated
/// at the frame edge. Above this the observed range is compressed and the
/// calibrated thresholds would strand the counter, so the calibration is
/// rejected. Shared by the auto-finish (detection/commit.rs) and the manual
/// «Готово» path (trainer/mod.rs) so both gates stay identical.
pub const CALIB_MAX_TRUNC_FRAC: f32 = 0.25;
/// Maximum share of calibration frames (0..1) with the person too close to the
/// camera — the limb fills the frame and perspective distorts the angles. Above
/// this the calibration is rejected. Shared by both finish paths.
pub const CALIB_MAX_CLOSE_FRAC: f32 = 0.25;

/// The approach guard needs a scale that is invariant to the exercise itself.
/// Whole-body knee movements also move/foreshorten the torso, so their projected
/// body scale can change during a valid rep and must not discard the rep or the
/// calibration samples. Elbow exercises retain the guard.
pub fn approach_guard_enabled(def: &ExerciseDef) -> bool {
    // OHP one also rotates the torso between arms; its projected body scale
    // can drift during a valid rep and must not discard the attempt.
    !matches!(def.joint, Joint::Knee) && def.id != "ex-ohp-one"
}

/// Minimum robust amplitude for calibration. Knee exercises use the absolute
/// floor: their default band is not a reliable measure of the projected angle
/// range, and a genuine deep squat may produce a smaller 2D range.
pub fn calibration_min_amplitude(def: &ExerciseDef) -> f32 {
    match def.joint {
        Joint::Knee => CALIB_MIN_AMP_FLOOR,
        Joint::Elbow => {
            let expected_width = (def.default_up - def.default_down).abs();
            CALIB_MIN_AMP_FLOOR.max(expected_width * CALIB_MIN_AMP_RATIO)
        }
    }
}

/// Consecutive frames without a usable joint angle (person out of frame, joint
/// keypoints below MIN_SCORE) before the detector state is dropped.
///
/// The pose model ALWAYS returns 17 keypoints (with scores), so the
/// "person left the frame" case is low scores, not an empty vec. Without a
/// drop, a stale phase/EMA/gate armed distance can complete a phantom rep
/// when the person returns (e.g. hand close to the anchor right away).
/// ~10 frames at the throttled rate ≈ 350 ms — far shorter than any rest.
pub const NO_POSE_GRACE_FRAMES: u32 = 10;

/// Calibration working-arm selection: the challenger side's cumulative motion
/// must exceed the leader's by this factor PLUS an absolute margin before the
/// side switches. Damps flips caused by the resting arm's keypoint noise.
pub const CALIB_SIDE_DOMINANCE: f32 = 1.3;
pub const CALIB_SIDE_MARGIN: f32 = 2.0;

/// Decay of the per-side "recent motion level" EMA used for the paired sticky
/// side lock. The working arm's level stays elevated through the brief pauses
/// at the movement extremes, so the resting arm's keypoint jitter cannot
/// out-dominate it and flip the side mid-rep (each flip resets the detector and
/// swallows the rep). ~0.95/frame ≈ a 0.7 s memory at the throttled rate.
pub const SIDE_MOTION_DECAY: f32 = 0.95;

/// One arm's debug fragment: raw→smoothed angle (degrees) and body scale.
/// `—` when the side has no usable keypoints.
pub fn arm_dbg(raw: &Option<(f32, f32)>, sm: Option<f32>) -> String {
    match (raw, sm) {
        (Some((a, s)), Some(sm_v)) => format!("{:.0}→{:.0}° sc{:.3}", a, sm_v, s),
        _ => "—".to_string(),
    }
}

pub fn side_label(side: Option<Side>) -> &'static str {
    match side {
        Some(Side::Left) => "Л",
        Some(Side::Right) => "П",
        None => "—",
    }
}

/// Guided-calibration session state: the observed angle range of the working
/// side and the quality shares accumulated per frame (limb out of frame, body
/// too close to the camera). Extracted from the detection loop so the
/// accumulation rules live in one place and are testable without a camera.
#[derive(Debug, Clone)]
pub struct CalibSession {
    /// Widest observed angle range (raw min/max of the smoothed samples).
    min: f32,
    max: f32,
    /// Cumulative per-side motion (index 0 = left, 1 = right) — picks the
    /// working arm for paired exercises; a stationary arm must not pollute
    /// the range.
    cum: [f32; 2],
    /// The side currently tracked during paired calibration.
    side: Option<Side>,
    /// Raw smoothed angle samples of the session (bounded, drained in chunks).
    angles: Vec<f32>,
    /// Frames with a working side, and of those: limb out of frame, body too
    /// close to the camera.
    frames: u32,
    oof: u32,
    close: u32,
}

impl CalibSession {
    pub fn new() -> Self {
        Self {
            min: f32::MAX,
            max: f32::MIN,
            cum: [0.0; 2],
            side: None,
            angles: Vec::new(),
            frames: 0,
            oof: 0,
            close: 0,
        }
    }

    /// Clear the collected samples/range/quality counters; the working side
    /// is kept. Used when the side switches mid-session — the other arm's
    /// samples would pollute the range.
    pub fn reset_samples(&mut self) {
        self.min = f32::MAX;
        self.max = f32::MIN;
        self.cum = [0.0; 2];
        self.angles.clear();
        self.frames = 0;
        self.oof = 0;
        self.close = 0;
    }

    /// Full session reset, including the working side.
    pub fn reset_session(&mut self) {
        self.reset_samples();
        self.side = None;
    }

    /// Add one smoothed sample: extend the observed range and append to the
    /// bounded sample buffer (drained in chunks past `CALIB_MAX_SAMPLES`;
    /// thresholds remain percentile-based).
    pub fn push_angle(&mut self, angle: f32) {
        self.min = self.min.min(angle);
        self.max = self.max.max(angle);
        if self.angles.len() >= CALIB_MAX_SAMPLES {
            self.angles.drain(..CALIB_SAMPLE_DRAIN);
        }
        self.angles.push(angle);
    }

    /// Working-side bookkeeping for one frame: counts the frame and its
    /// out-of-frame flag.
    pub fn note_frame(&mut self, out_of_frame: bool) {
        self.frames += 1;
        if out_of_frame {
            self.oof += 1;
        }
    }

    /// Count one too-close frame (body scale marked the person as too close).
    pub fn note_close(&mut self) {
        self.close += 1;
    }

    /// Share of frames whose working limb was out of frame (0..1).
    pub fn trunc_frac(&self) -> f32 {
        if self.frames > 0 {
            self.oof as f32 / self.frames as f32
        } else {
            0.0
        }
    }

    /// Share of frames marked too close (0..1).
    pub fn close_frac(&self) -> f32 {
        if self.frames > 0 {
            self.close as f32 / self.frames as f32
        } else {
            0.0
        }
    }

    /// Add one frame's smoothed motion deltas (paired exercises) and pick the
    /// working side by CLEAR dominance of cumulative motion: the resting
    /// arm's keypoint noise would otherwise pick a side during the first
    /// frames and collect the wrong arm's range. A near-tie keeps the current
    /// side. Returns true when the side switched to a new `Some` — the caller
    /// restarts the collection.
    pub fn update_side(&mut self, l_move: f32, r_move: f32) -> bool {
        self.cum[0] += l_move;
        self.cum[1] += r_move;
        let prev = self.side;
        if self.cum[0] > self.cum[1] * CALIB_SIDE_DOMINANCE + CALIB_SIDE_MARGIN {
            self.side = Some(Side::Left);
        } else if self.cum[1] > self.cum[0] * CALIB_SIDE_DOMINANCE + CALIB_SIDE_MARGIN {
            self.side = Some(Side::Right);
        }
        self.side != prev && self.side.is_some()
    }

    pub fn side(&self) -> Option<Side> {
        self.side
    }

    /// Cumulative per-side motion (0 = left, 1 = right) for the debug readout.
    pub fn cum(&self) -> [f32; 2] {
        self.cum
    }

    /// Observed angle range (min, max).
    pub fn range(&self) -> (f32, f32) {
        (self.min, self.max)
    }

    /// The collected smoothed samples.
    pub fn samples(&self) -> &[f32] {
        &self.angles
    }
}

/// Rolling diagnostic log of the detection loop: buffers per-frame signals and
/// events and gates the periodic backend flush and the per-frame line rate.
/// Extracted from the loop so the buffering and timing rules live in one place
/// (and are testable without a camera); mirroring a flushed chunk into the UI
/// signal and the backend IPC stays with the caller.
#[derive(Debug)]
pub struct DiagLog {
    buf: Vec<String>,
    last_flush: f64,
    last_frame_log: f64,
}

impl DiagLog {
    pub fn new(now: f64) -> Self {
        Self {
            buf: Vec::new(),
            last_flush: now,
            last_frame_log: 0.0,
        }
    }

    pub fn push(&mut self, line: String) {
        self.buf.push(line);
    }

    /// True when a per-frame diagnostic line is due at `now` (stamps the time).
    pub fn frame_log_due(&mut self, now: f64) -> bool {
        if now - self.last_frame_log >= FRAME_LOG_INTERVAL_MS {
            self.last_frame_log = now;
            true
        } else {
            false
        }
    }

    /// True when the periodic flush is due at `now` (buffer non-empty and the
    /// interval elapsed).
    pub fn flush_due(&mut self, now: f64) -> bool {
        !self.buf.is_empty() && now - self.last_flush >= LOG_FLUSH_INTERVAL_MS
    }

    /// Drain the buffer into one chunk and stamp the flush time.
    pub fn drain_chunk(&mut self, now: f64) -> String {
        self.last_flush = now;
        self.buf.drain(..).collect()
    }

    /// Drain whatever is left (loop end), without the interval gate.
    pub fn drain_final(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            None
        } else {
            Some(self.buf.drain(..).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knee_disables_approach_guard_and_uses_absolute_amplitude_floor() {
        for id in ["ex-squat", "ex-lunge", "ex-band-squat", "ex-rdl"] {
            let def = exercise_def(id);
            assert!(!approach_guard_enabled(def), "{id}");
            assert_eq!(calibration_min_amplitude(def), CALIB_MIN_AMP_FLOOR, "{id}");
        }
    }

    #[test]
    fn ohp_one_disables_guard_without_affecting_other_elbows() {
        assert!(!approach_guard_enabled(exercise_def("ex-ohp-one")));
        assert!(approach_guard_enabled(exercise_def("ex-press")));
    }

    #[test]
    fn elbow_retains_approach_guard_and_default_band_ratio() {
        for id in ["ex-pushup", "ex-curl", "ex-row"] {
            let def = exercise_def(id);
            assert!(approach_guard_enabled(def), "{id}");
            let expected = CALIB_MIN_AMP_FLOOR
                .max((def.default_up - def.default_down).abs() * CALIB_MIN_AMP_RATIO);
            assert_eq!(calibration_min_amplitude(def), expected, "{id}");
        }
    }

    #[test]
    fn calib_session_range_and_sample_bounds() {
        let mut s = CalibSession::new();
        s.push_angle(120.0);
        s.push_angle(90.0);
        s.push_angle(150.0);
        assert_eq!(s.range(), (90.0, 150.0));
        // The buffer stays bounded: drained in chunks past the cap.
        for i in 0..(CALIB_MAX_SAMPLES + 100) {
            s.push_angle(i as f32);
        }
        assert!(s.samples().len() <= CALIB_MAX_SAMPLES);
    }

    #[test]
    fn calib_session_quality_fractions_and_reset() {
        let mut s = CalibSession::new();
        assert_eq!(s.trunc_frac(), 0.0);
        assert_eq!(s.close_frac(), 0.0);
        s.note_frame(true); // out of frame
        s.note_frame(false);
        s.note_frame(false);
        s.note_close();
        assert!((s.trunc_frac() - 1.0 / 3.0).abs() < 1e-6);
        assert!((s.close_frac() - 1.0 / 3.0).abs() < 1e-6);
        s.reset_samples();
        assert_eq!(s.trunc_frac(), 0.0);
        assert_eq!(s.close_frac(), 0.0);
        assert_eq!(s.range(), (f32::MAX, f32::MIN));
    }

    #[test]
    fn calib_session_side_picking() {
        let mut s = CalibSession::new();
        // A near-tie keeps no side (the resting arm's noise must not pick).
        assert!(!s.update_side(1.0, 1.0));
        assert_eq!(s.side(), None);
        // Clear left dominance picks Left and reports the switch.
        assert!(s.update_side(10.0, 0.0));
        assert_eq!(s.side(), Some(Side::Left));
        // Keeping the same side: no switch reported.
        assert!(!s.update_side(10.0, 0.0));
        assert_eq!(s.side(), Some(Side::Left));
        // Clear right dominance switches to Right.
        assert!(s.update_side(0.0, 30.0));
        assert_eq!(s.side(), Some(Side::Right));
        s.reset_session();
        assert_eq!(s.side(), None);
    }

    #[test]
    fn diag_log_frame_log_rate_gating() {
        let mut log = DiagLog::new(0.0);
        assert!(!log.frame_log_due(100.0)); // below the interval
        assert!(log.frame_log_due(FRAME_LOG_INTERVAL_MS)); // due, stamps
        assert!(!log.frame_log_due(FRAME_LOG_INTERVAL_MS + 10.0)); // since stamped
        assert!(log.frame_log_due(2.0 * FRAME_LOG_INTERVAL_MS));
    }

    #[test]
    fn diag_log_flush_cycle() {
        let mut log = DiagLog::new(0.0);
        log.push("a\n".into());
        assert!(!log.flush_due(100.0)); // interval not elapsed
        assert!(log.flush_due(LOG_FLUSH_INTERVAL_MS));
        let chunk = log.drain_chunk(LOG_FLUSH_INTERVAL_MS);
        assert_eq!(chunk, "a\n");
        assert!(!log.flush_due(LOG_FLUSH_INTERVAL_MS + 1.0)); // empty again
        log.push("b".into());
        assert_eq!(log.drain_final(), Some("b".into()));
        assert_eq!(log.drain_final(), None);
    }
}
