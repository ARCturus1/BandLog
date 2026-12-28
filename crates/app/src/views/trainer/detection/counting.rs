//! Rep counting: the per-frame state machine that feeds the rep counters and
//! updates the UI. A paired exercise counts each side INDEPENDENTLY — the side
//! whose stroke completes the hysteresis cycle scores the repetition and the
//! set total is the sum of both sides. No "active side" is picked, so changing
//! hands never resets a counter or swallows the rep in progress; the resting
//! side's stroke never travels through the band, so it fakes no rep either.
//! Non-paired exercises follow the locked side with a single counter.
//!
//! A repetition counts only when the shape's STATIC conditions hold (e.g. the
//! squat's hands at neck level) AND the stroke completes its hysteresis cycle —
//! a bent limb that never travels, or a hand that leaves the zone mid-rep,
//! breaks the confirmation and fakes no rep. Extracted from the detection
//! loop; all state arrives via [`CountFrameCtx`].

use leptos::prelude::*;
use web_sys::HtmlCanvasElement;

use bandlog_core::filters::{DEFAULT_CONFIRM_MS, Ema};
use bandlog_core::shape::{
    CycleCounter, ExerciseShape, Phase, Side, StrokeConfig, StrokeCounter, measure,
    stroke_offset_band,
};

use super::reset::{CalibMirrors, reset_calibration_samples};
use super::support::{
    CalibSession, DiagLog, NO_POSE_GRACE_MS, SIDE_MOTION_DECAY, arm_dbg, side_label,
};
use crate::views::trainer::camera::{KeyPoint, ctx2d, js_now};
use crate::views::trainer::catalog::{frame_quality, select_side};

/// The rep counters of one exercise. A non-paired shape counts with a single
/// counter; a paired shape counts each side with its OWN counter, so a
/// repetition is scored only by the limb that actually completed the movement
/// and the set total is the sum of both sides.
pub enum CountState {
    Single(StrokeCounter),
    Paired {
        left: StrokeCounter,
        right: StrokeCounter,
    },
}

impl CountState {
    /// Build the counters for a shape: one for a non-paired shape, one per side
    /// for a paired shape, both from the same settings.
    pub fn new(cfg: StrokeConfig, pair: bool) -> Self {
        if pair {
            CountState::Paired {
                left: StrokeCounter::new(cfg.clone()),
                right: StrokeCounter::new(cfg.clone()),
            }
        } else {
            CountState::Single(StrokeCounter::new(cfg))
        }
    }

    /// Total completed repetitions (the sum over sides for a paired shape).
    pub fn reps(&self) -> u32 {
        match self {
            CountState::Single(d) => d.reps(),
            CountState::Paired { left, right } => left.reps() + right.reps(),
        }
    }

    /// Reset phase and confirmation streaks, keeping the count.
    pub fn reset(&mut self) {
        match self {
            CountState::Single(d) => d.reset(),
            CountState::Paired { left, right } => {
                left.reset();
                right.reset();
            }
        }
    }

    /// Zero the count and phase (new set / exercise change / calibration).
    pub fn restart(&mut self) {
        match self {
            CountState::Single(d) => d.restart(),
            CountState::Paired { left, right } => {
                left.restart();
                right.restart();
            }
        }
    }

    /// Break confirmation streaks while keeping phase and count.
    pub fn break_confirmation(&mut self) {
        match self {
            CountState::Single(d) => d.break_confirmation(),
            CountState::Paired { left, right } => {
                left.break_confirmation();
                right.break_confirmation();
            }
        }
    }
}

/// Everything [`count_frame`] needs for one frame: the shape, keypoints, the
/// mutable detection state, per-frame inputs computed earlier in the loop, and
/// the UI signals it updates. Built per frame at the single call site. The rep
/// counters live in [`CountState`], passed separately to [`count_frame`].
pub struct CountFrameCtx<'a> {
    pub shape: &'a ExerciseShape,
    pub kps: &'a [KeyPoint],
    // mutable detection state
    pub stroke_ema: &'a mut Ema,
    pub left_ema: &'a mut Ema,
    pub right_ema: &'a mut Ema,
    pub side_motion_l: &'a mut f32,
    pub side_motion_r: &'a mut f32,
    pub miss_streak: &'a mut Option<u64>,
    /// Consecutive frames with a violated static condition — the violation
    /// blocks the count only once it reaches `DEFAULT_CONFIRM_MS` (a
    /// single jittery keypoint frame must not eat a repetition).
    pub statics_streak: &'a mut Option<u64>,
    pub locked_side: &'a mut Option<Side>,
    pub last_reset: &'a mut u32,
    pub last_rep_count: &'a mut u32,
    pub last_rep_time: &'a mut f64,
    pub cycle: &'a mut CycleCounter,
    pub calib: &'a mut CalibSession,
    pub diag_log: &'a mut DiagLog,
    pub canvas: &'a HtmlCanvasElement,
    pub mirrors: &'a CalibMirrors,
    // per-frame inputs computed earlier in the loop
    pub gs_dbg: &'a str,
    pub cap_ms_ema: f64,
    pub ipc_ms_ema: f64,
    /// Calibrated motion vector (used for `MotionAxis::Calibrated` shapes).
    pub calibrated_axis: Option<[f32; 2]>,
    /// Calibrated static-zone band (replaces the spec band while set).
    pub static_band: Option<f32>,
    // UI signals
    pub reps: RwSignal<u32>,
    pub phase: RwSignal<Phase>,
    /// Smoothed stroke of the limb the readouts follow (live camera readout).
    pub live_stroke: RwSignal<Option<f32>>,
    pub rep_pulse: RwSignal<u32>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    pub stroke_offset: RwSignal<f32>,
    pub dbg_pair: RwSignal<String>,
    /// Overlay hint while a static condition is violated (None = all hold).
    pub form_hint: RwSignal<Option<String>>,
    pub calibrating: RwSignal<bool>,
    pub reset_seq: RwSignal<u32>,
}

/// Count one frame: measure the shape, gate on the static conditions, feed the
/// counters, and update the rep/phase/stroke UI. Runs only when not
/// calibrating and not in the pre-calibration countdown.
pub fn count_frame(c: &mut CountFrameCtx<'_>, state: &mut CountState) {
    if c.shape.pair {
        count_paired(c, state);
    } else {
        count_locked(c, state);
    }
}

/// Apply the static gate and feed ONE counter with the smoothed stroke. Logs
/// and pulses when this feed completes a rep.
fn feed(
    c: &mut CountFrameCtx<'_>,
    det: &mut StrokeCounter,
    side: Side,
    stroke: f32,
    statics_ok: bool,
    hint: Option<&str>,
) {
    // Static gate WITH confirmation: a single jittery or dropped keypoint
    // frame must not eat a repetition — the violation blocks the count (and
    // shows the overlay hint) only after `DEFAULT_CONFIRM_MS` of continuous
    // violation. An unconfirmed dip is treated as jitter and fed normally.
    let now = js_now();
    if statics_ok {
        *c.statics_streak = None;
        c.form_hint.set(None);
    } else {
        let start = *c.statics_streak.get_or_insert(now as u64);
        if (now as u64).saturating_sub(start) < DEFAULT_CONFIRM_MS {
            // Unconfirmed dip — jitter: keep feeding, no hint.
            c.form_hint.set(None);
        } else {
            c.form_hint.set(hint.map(str::to_string));
            det.break_confirmation();
            return;
        }
    }
    let (down_eff, up_eff) = stroke_offset_band(
        c.down_thr.get_untracked(),
        c.up_thr.get_untracked(),
        c.stroke_offset.get_untracked(),
    );
    det.set_thresholds(down_eff, up_eff);
    let before = det.reps();
    det.update(stroke, now as u64);
    let after = det.reps();
    if after > before {
        c.diag_log.push(format!(
            "t={:.1} REP {} side {} stroke {:.2}\n",
            js_now() / 1000.0,
            after,
            side_label(Some(side)),
            stroke
        ));
        c.rep_pulse.update(|n| *n += 1);
    }
}

/// Paired exercise: each side has its own counter; a repetition is scored by
/// the side whose stroke completes the cycle. The readouts follow whichever
/// limb is moving more.
fn count_paired(c: &mut CountFrameCtx<'_>, state: &mut CountState) {
    let CountState::Paired { left, right } = state else {
        return; // a paired shape always builds the Paired variant
    };
    let lf = measure(
        c.shape,
        c.kps,
        Some(Side::Left),
        c.calibrated_axis,
        c.static_band,
    );
    let rf = measure(
        c.shape,
        c.kps,
        Some(Side::Right),
        c.calibrated_axis,
        c.static_band,
    );
    // Previous smoothed values feed the motion comparison, so read them
    // before the filters advance.
    let prev_l = c.left_ema.value();
    let prev_r = c.right_ema.value();
    let l_sm = lf.stroke.map(|s| c.left_ema.update(s));
    let r_sm = rf.stroke.map(|s| c.right_ema.update(s));
    let l_move = match (l_sm, prev_l) {
        (Some(l), Some(p)) => (l - p).abs(),
        _ => 0.0,
    };
    let r_move = match (r_sm, prev_r) {
        (Some(r), Some(p)) => (r - p).abs(),
        _ => 0.0,
    };
    // Decaying per-side motion level — decides which limb the readouts follow.
    *c.side_motion_l = SIDE_MOTION_DECAY * *c.side_motion_l + (1.0 - SIDE_MOTION_DECAY) * l_move;
    *c.side_motion_r = SIDE_MOTION_DECAY * *c.side_motion_r + (1.0 - SIDE_MOTION_DECAY) * r_move;
    let active = if *c.side_motion_l >= *c.side_motion_r {
        Side::Left
    } else {
        Side::Right
    };
    let disp_phase = match active {
        Side::Left => left.phase(),
        Side::Right => right.phase(),
    };
    c.dbg_pair.set(format!(
        "Л {} | П {} | след: {}",
        arm_dbg(lf.stroke, l_sm, lf.scale),
        arm_dbg(rf.stroke, r_sm, rf.scale),
        side_label(Some(active))
    ));
    // Throttled (~5 Hz) per-frame state line.
    let t_log = js_now();
    if c.diag_log.frame_log_due(t_log) {
        let (eff_d, eff_u) = stroke_offset_band(
            c.down_thr.get_untracked(),
            c.up_thr.get_untracked(),
            c.stroke_offset.get_untracked(),
        );
        c.diag_log.push(format!(
            "t={:.1} L {} m{:.3} | P {} m{:.3} | ph {} reps {} (Л{}+П{}) | thr {}/{} eff {:.2}/{:.2} gs{} cap{:.0} ipc{:.0}\n",
            t_log / 1000.0,
            arm_dbg(lf.stroke, l_sm, lf.scale),
            *c.side_motion_l,
            arm_dbg(rf.stroke, r_sm, rf.scale),
            *c.side_motion_r,
            match disp_phase {
                Phase::Top => "Top",
                Phase::Down => "Down",
            },
            left.reps() + right.reps(),
            left.reps(),
            right.reps(),
            c.down_thr.get_untracked(),
            c.up_thr.get_untracked(),
            eff_d,
            eff_u,
            c.gs_dbg,
            c.cap_ms_ema,
            c.ipc_ms_ema,
        ));
    }
    // Pose loss: BOTH sides missing → break confirmation now, drop the
    // smoothing state after a grace. The per-side PHASE is kept across the
    // loss: it is bound to that leg only, so a rep that dipped before the
    // pose was lost (hand switch, moving closer to the camera) still counts
    // when the leg reappears above `up`. A stale phase is cleared by the
    // auto-save restart after 5 s without reps, not by the grace.
    // One side missing only breaks that side's streak.
    if l_sm.is_none() && r_sm.is_none() {
        left.break_confirmation();
        right.break_confirmation();
        let now = js_now() as u64;
        let start = *c.miss_streak.get_or_insert(now);
        if now.saturating_sub(start) >= NO_POSE_GRACE_MS {
            c.left_ema.reset();
            c.right_ema.reset();
            if c.calibrating.get_untracked() {
                reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            }
            *c.side_motion_l = 0.0;
            *c.side_motion_r = 0.0;
            if let Some(ctx) = ctx2d(c.canvas) {
                ctx.clear_rect(0.0, 0.0, c.canvas.width() as f64, c.canvas.height() as f64);
            }
        }
    } else {
        *c.miss_streak = None;
    }
    // Manual reset (new set).
    let rs = c.reset_seq.get_untracked();
    if rs != *c.last_reset {
        left.restart();
        right.restart();
        *c.last_reset = rs;
        *c.last_rep_count = 0;
        *c.last_rep_time = js_now();
    }
    // Feed each side that actually has a stroke; a dropout breaks only that
    // side's confirmation, never the other side's count. A side too close
    // to the camera (scale fills the frame) is treated like a dropout:
    // its stroke collapses and must not enter the counter.
    let l_close = l_sm.is_some() && frame_quality(c.shape, c.kps, Some(Side::Left)).1;
    let r_close = r_sm.is_some() && frame_quality(c.shape, c.kps, Some(Side::Right)).1;
    if let Some(sm) = l_sm.filter(|_| !l_close) {
        feed(c, left, Side::Left, sm, lf.statics_ok, lf.violated_hint);
    } else {
        left.break_confirmation();
    }
    if let Some(sm) = r_sm.filter(|_| !r_close) {
        feed(c, right, Side::Right, sm, rf.statics_ok, rf.violated_hint);
    } else {
        right.break_confirmation();
    }
    // UI: the total is the sum; the readouts follow the active limb.
    c.reps.set(left.reps() + right.reps());
    c.phase.set(disp_phase);
    c.live_stroke.set(match active {
        Side::Left => l_sm,
        Side::Right => r_sm,
    });
}

/// Non-paired exercise: a single counter on the locked side's stroke.
fn count_locked(c: &mut CountFrameCtx<'_>, state: &mut CountState) {
    let CountState::Single(det) = state else {
        return; // a non-paired shape always builds the Single variant
    };
    let previous_side = *c.locked_side;
    let side = select_side(c.shape, c.kps, previous_side);
    if side != previous_side {
        // Keep phase/reps on a side switch, but do not carry confirmation
        // across different limbs.
        det.break_confirmation();
        c.stroke_ema.reset();
        *c.statics_streak = None;
    }
    *c.locked_side = side;
    let Some(side) = side else {
        // Joint keypoints lost (person out of frame): break confirmation now
        // and drop stale state after grace.
        det.break_confirmation();
        let now = js_now() as u64;
        let start = *c.miss_streak.get_or_insert(now);
        if now.saturating_sub(start) >= NO_POSE_GRACE_MS {
            det.reset();
            c.stroke_ema.reset();
            if c.calibrating.get_untracked() {
                reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            }
            *c.locked_side = None;
            if let Some(ctx) = ctx2d(c.canvas) {
                ctx.clear_rect(0.0, 0.0, c.canvas.width() as f64, c.canvas.height() as f64);
            }
        }
        c.live_stroke.set(None);
        return;
    };
    *c.miss_streak = None;
    let frame = measure(c.shape, c.kps, Some(side), c.calibrated_axis, c.static_band);
    let Some(raw) = frame.stroke else {
        det.break_confirmation();
        let now = js_now() as u64;
        let start = *c.miss_streak.get_or_insert(now);
        if now.saturating_sub(start) >= NO_POSE_GRACE_MS {
            det.reset();
            c.stroke_ema.reset();
            if c.calibrating.get_untracked() {
                reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            }
            *c.locked_side = None;
        }
        c.live_stroke.set(None);
        return;
    };
    // Too close to the camera: the scale fills the frame, so the stroke
    // collapses (hip/ankle keypoints distort) and a dip here is not a rep.
    // Treat it like a missing pose — break confirmation, keep the phase
    // until the grace expires, rather than feeding garbage into the counter.
    if frame_quality(c.shape, c.kps, Some(side)).1 {
        det.break_confirmation();
        let now = js_now() as u64;
        let start = *c.miss_streak.get_or_insert(now);
        if now.saturating_sub(start) >= NO_POSE_GRACE_MS {
            det.reset();
            c.stroke_ema.reset();
            if c.calibrating.get_untracked() {
                reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            }
            *c.locked_side = None;
        }
        c.live_stroke.set(None);
        return;
    }
    let smooth = c.stroke_ema.update(raw);
    // Throttled (~5 Hz) per-frame state line.
    let t_log = js_now();
    if c.diag_log.frame_log_due(t_log) {
        let (eff_d, eff_u) = stroke_offset_band(
            c.down_thr.get_untracked(),
            c.up_thr.get_untracked(),
            c.stroke_offset.get_untracked(),
        );
        c.diag_log.push(format!(
            "t={:.1} side {} {:.2}→{:.2} sc{:.3} | ph {} reps {} | thr {:.2}/{:.2} eff {:.2}/{:.2} gs{} cap{:.0} ipc{:.0}\n",
            t_log / 1000.0,
            side_label(Some(side)),
            raw,
            smooth,
            frame.scale.unwrap_or(f32::NAN),
            match det.phase() {
                Phase::Top => "Top",
                Phase::Down => "Down",
            },
            det.reps(),
            c.down_thr.get_untracked(),
            c.up_thr.get_untracked(),
            eff_d,
            eff_u,
            c.gs_dbg,
            c.cap_ms_ema,
            c.ipc_ms_ema,
        ));
    }
    let rs = c.reset_seq.get_untracked();
    if rs != *c.last_reset {
        det.restart();
        *c.last_reset = rs;
        *c.last_rep_count = 0;
        *c.last_rep_time = js_now();
    }
    feed(c, det, side, smooth, frame.statics_ok, frame.violated_hint);
    c.reps.set(det.reps());
    c.phase.set(det.phase());
    c.live_stroke.set(Some(smooth));
}
