//! Pure helpers of the detection loop: timing smoothing, debug formatting,
//! the calibration session (stroke samples, motion-vector extremes, static
//! deviations, quality shares) and the loop's tuning constants. Kept separate
//! from the loop itself (`super`) so the rules are testable without a camera.

use bandlog_core::shape::{Side, calibrated_static_band};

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
pub const MIN_INFER_INTERVAL_MS: f64 = 36.0;

/// After how many ms without new reps a set is auto-saved (as a draft).
pub const AUTO_SAVE_MS: f64 = 5000.0;

/// How long the stroke may stay at the bottom (below `down`) before the
/// attempt is reset as twitching/resting (ms). Measured as CONTINUOUS bottom
/// time, so a slow controlled rep is not killed (see `StrokeCounter`).
pub const BOTTOM_TIMEOUT_MS: u64 = 3_000;
pub const FRAME_LOG_INTERVAL_MS: f64 = 200.0;
pub const LOG_FLUSH_INTERVAL_MS: f64 = 1000.0;
pub const CALIB_MAX_SAMPLES: usize = 4096;
pub const CALIB_SAMPLE_DRAIN: usize = 256;

/// Maximum share of calibration frames (0..1) with the working limb truncated
/// at the frame edge. Above this the observed range is compressed and the
/// calibrated thresholds would strand the counter, so the calibration is
/// rejected. Shared by the auto-finish and the manual «Готово» path.
pub const CALIB_MAX_TRUNC_FRAC: f32 = 0.25;
/// Maximum share of calibration frames (0..1) with the person too close to the
/// camera. Above this the calibration is rejected. Shared by both finish paths.
pub const CALIB_MAX_CLOSE_FRAC: f32 = 0.25;

/// Decay of the per-side "recent motion level" EMA used for the paired side
/// readouts. The working side's level stays elevated through the brief pauses
/// at the movement extremes. ~0.95/frame ≈ a 0.7 s memory.
pub const SIDE_MOTION_DECAY: f32 = 0.95;

/// Consecutive frames without a usable stroke (person out of frame, keypoints
/// below MIN_SCORE) before the counter state is dropped. ~30 frames at the
/// throttled rate ≈ 1.1 s — long enough for a rep in progress to survive a
/// hand switch / brief loss of the working limb (the phase stays `Down`, so
/// the ascent still counts), still shorter than any real rest (auto-save
/// fires at 5 s). Resetting after ~350 ms swallowed reps whose ascent
/// happened while the person was momentarily out of frame.
pub const NO_POSE_GRACE_FRAMES: u32 = 30;

/// Calibration working-side selection: the challenger side's cumulative motion
/// must exceed the leader's by this factor PLUS an absolute margin before the
/// side switches. Damps flips caused by the resting side's keypoint noise.
pub const CALIB_SIDE_DOMINANCE: f32 = 1.3;
pub const CALIB_SIDE_MARGIN: f32 = 0.02;

/// One side's debug fragment: raw→smoothed stroke and body scale.
/// `—` when the side has no usable keypoints.
pub fn arm_dbg(raw: Option<f32>, sm: Option<f32>, scale: Option<f32>) -> String {
    match (raw, sm, scale) {
        (Some(a), Some(sm_v), Some(s)) => {
            format!("{:.2}→{:.2} sc{:.3}", a, sm_v, s)
        }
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

/// Guided-calibration session state: the observed stroke range of the working
/// side, the displacement extremes for the motion-vector estimate, the static
/// deviations for the zone band, and the quality shares accumulated per frame.
#[derive(Debug, Clone)]
pub struct CalibSession {
    /// Widest observed stroke range (raw min/max of the smoothed samples).
    min: f32,
    max: f32,
    /// Cumulative per-side motion (index 0 = left, 1 = right) — picks the
    /// working side for paired exercises.
    cum: [f32; 2],
    /// The side currently tracked during paired calibration.
    side: Option<Side>,
    /// Raw smoothed stroke samples of the session (bounded, drained in chunks).
    strokes: Vec<f32>,
    /// Displacement (tracked − reference, frame units) at the stroke's bottom
    /// and top extremes, and the scale at the top — feeds the calibrated
    /// motion vector (`motion_vector`).
    disp_low: Option<[f32; 2]>,
    disp_high: Option<[f32; 2]>,
    scale_high: Option<f32>,
    /// Per-anchor static deviations in scale units (parallel to the shape's
    /// statics), bounded like the stroke samples — feeds the zone band.
    static_devs: Vec<Vec<f32>>,
    /// Frames with a working side, and of those: limb out of frame, body too
    /// close to the camera.
    frames: u32,
    oof: u32,
    close: u32,
}

impl CalibSession {
    /// `n_statics` — the shape's static-anchor count (deviation buffers).
    pub fn new(n_statics: usize) -> Self {
        Self {
            min: f32::MAX,
            max: f32::MIN,
            cum: [0.0; 2],
            side: None,
            strokes: Vec::new(),
            disp_low: None,
            disp_high: None,
            scale_high: None,
            static_devs: vec![Vec::new(); n_statics],
            frames: 0,
            oof: 0,
            close: 0,
        }
    }

    /// Clear the collected samples/range/extremes/deviations/quality counters;
    /// the working side is kept. Used when the side switches mid-session.
    pub fn reset_samples(&mut self) {
        self.min = f32::MAX;
        self.max = f32::MIN;
        self.cum = [0.0; 2];
        self.strokes.clear();
        self.disp_low = None;
        self.disp_high = None;
        self.scale_high = None;
        for d in &mut self.static_devs {
            d.clear();
        }
        self.frames = 0;
        self.oof = 0;
        self.close = 0;
    }

    /// Full session reset, including the working side.
    pub fn reset_session(&mut self) {
        self.reset_samples();
        self.side = None;
    }

    /// Add one smoothed sample with its displacement and per-anchor static
    /// deviations: extends the observed range, records the displacement at new
    /// stroke extremes (motion-vector estimate), appends the deviations, and
    /// grows the bounded sample buffer.
    pub fn push(
        &mut self,
        stroke: f32,
        disp: Option<[f32; 2]>,
        devs: &[Option<f32>],
        scale: Option<f32>,
    ) {
        let new_low = stroke < self.min;
        let new_high = stroke > self.max;
        self.min = self.min.min(stroke);
        self.max = self.max.max(stroke);
        if new_low && disp.is_some() {
            self.disp_low = disp;
        }
        if new_high {
            if disp.is_some() {
                self.disp_high = disp;
            }
            if scale.is_some() {
                self.scale_high = scale;
            }
        }
        if self.strokes.len() >= CALIB_MAX_SAMPLES {
            self.strokes.drain(..CALIB_SAMPLE_DRAIN);
        }
        self.strokes.push(stroke);
        for (buf, dev) in self.static_devs.iter_mut().zip(devs) {
            if let Some(d) = dev {
                if buf.len() >= CALIB_MAX_SAMPLES {
                    buf.drain(..CALIB_SAMPLE_DRAIN);
                }
                buf.push(*d);
            }
        }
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
    /// working side by CLEAR dominance of cumulative motion. A near-tie keeps
    /// the current side. Returns true when the side switched to a new `Some`.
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

    /// Observed stroke range (min, max).
    pub fn range(&self) -> (f32, f32) {
        (self.min, self.max)
    }

    /// The collected smoothed stroke samples.
    pub fn strokes(&self) -> &[f32] {
        &self.strokes
    }

    /// Displacement at the stroke's bottom and top extremes (frame units).
    pub fn disp_extremes(&self) -> (Option<[f32; 2]>, Option<[f32; 2]>) {
        (self.disp_low, self.disp_high)
    }

    /// Body scale recorded at the top extremum (normalizes the motion vector).
    pub fn scale_high(&self) -> Option<f32> {
        self.scale_high
    }

    /// Calibrated static-zone band from the collected deviations, or `None`
    /// when no deviations were collected (the spec band stays in use).
    pub fn static_band(&self) -> Option<f32> {
        let all: Vec<f32> = self.static_devs.iter().flatten().copied().collect();
        calibrated_static_band(&all)
    }
}

/// Rolling diagnostic log of the detection loop: buffers per-frame signals and
/// events and gates the periodic backend flush and the per-frame line rate.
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
    fn calib_session_range_samples_and_extremes() {
        let mut s = CalibSession::new(1);
        // Stroke 0.2 (disp down-right), then 0.9 (disp up-left): the extremes
        // record the displacement at each new range bound.
        s.push(0.2, Some([0.05, -0.03]), &[Some(0.1)], Some(0.3));
        s.push(0.5, None, &[None], None);
        s.push(0.9, Some([-0.04, 0.06]), &[Some(0.2)], Some(0.31));
        assert_eq!(s.range(), (0.2, 0.9));
        let (low, high) = s.disp_extremes();
        assert_eq!(low, Some([0.05, -0.03]));
        assert_eq!(high, Some([-0.04, 0.06]));
        assert_eq!(s.scale_high(), Some(0.31));
        assert_eq!(s.strokes().len(), 3);
        // The buffer stays bounded: drained in chunks past the cap.
        for i in 0..(CALIB_MAX_SAMPLES + 100) {
            s.push(i as f32 * 0.001, None, &[], None);
        }
        assert!(s.strokes().len() <= CALIB_MAX_SAMPLES);
    }

    #[test]
    fn calib_session_static_band_and_quality() {
        let mut s = CalibSession::new(2);
        s.push(0.5, None, &[Some(0.1), Some(0.12)], None);
        s.push(0.5, None, &[Some(0.11), Some(0.13)], None);
        let band = s.static_band().unwrap();
        assert!(band >= 0.13, "band {band} must cover the deviations");
        s.note_frame(true);
        s.note_frame(false);
        s.note_frame(false);
        s.note_close();
        assert!((s.trunc_frac() - 1.0 / 3.0).abs() < 1e-6);
        assert!((s.close_frac() - (1.0 / 3.0)).abs() < 1e-6);
        s.reset_samples();
        assert_eq!(s.range(), (f32::MAX, f32::MIN));
        assert!(s.static_band().is_none());
    }

    #[test]
    fn calib_session_side_picking() {
        let mut s = CalibSession::new(0);
        // A near-tie keeps no side (the resting side's noise must not pick).
        assert!(!s.update_side(0.01, 0.01));
        assert_eq!(s.side(), None);
        // Clear left dominance picks Left and reports the switch.
        assert!(s.update_side(0.1, 0.0));
        assert_eq!(s.side(), Some(Side::Left));
        assert!(!s.update_side(0.1, 0.0));
        // Clear right dominance switches to Right.
        assert!(s.update_side(0.0, 0.3));
        assert_eq!(s.side(), Some(Side::Right));
        s.reset_session();
        assert_eq!(s.side(), None);
    }

    #[test]
    fn diag_log_frame_log_rate_gating() {
        let mut log = DiagLog::new(0.0);
        assert!(!log.frame_log_due(100.0));
        assert!(log.frame_log_due(FRAME_LOG_INTERVAL_MS));
        assert!(!log.frame_log_due(FRAME_LOG_INTERVAL_MS + 1.0));
        assert!(log.frame_log_due(2.0 * FRAME_LOG_INTERVAL_MS));
    }

    #[test]
    fn diag_log_flush_cycle() {
        let mut log = DiagLog::new(0.0);
        log.push("a\n".into());
        assert!(!log.flush_due(100.0));
        assert!(log.flush_due(LOG_FLUSH_INTERVAL_MS));
        let chunk = log.drain_chunk(LOG_FLUSH_INTERVAL_MS);
        assert_eq!(chunk, "a\n");
        assert!(log.buf.is_empty());
        log.push("b".into());
        assert!(log.flush_due(2.0 * LOG_FLUSH_INTERVAL_MS));
        let chunk = log.drain_final().unwrap();
        assert_eq!(chunk, "b");
        assert!(log.drain_final().is_none());
    }
}
