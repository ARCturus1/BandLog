//! Calibration angle reading: per-frame extraction of the working side's angle
//! during guided calibration. Paired exercises pick the side by cumulative
//! motion dominance (`CalibSession::update_side`); non-paired exercises follow
//! the locked side. Also mirrors the truncation/close shares to the UI signals.
//! Extracted from the detection loop.

use leptos::prelude::*;

use bandlog_core::filters::Ema;
use bandlog_core::rep_counter::{ApproachGuard, CycleCounter, Side};

use super::reset::{CalibMirrors, reset_calibration_samples};
use super::support::{CalibSession, arm_dbg, side_label};
use crate::views::trainer::camera::KeyPoint;
use crate::views::trainer::catalog::{
    ExerciseDef, joint_angle_locked, joint_angles_both, side_out_of_frame, too_close,
};

/// Everything [`read_calibration_angle`] needs for one calibration frame: the
/// exercise, keypoints, the calibration session and its filters, and the UI
/// signals it mirrors. Built per frame at the single call site.
pub struct AngleReadCtx<'a> {
    pub def: &'a ExerciseDef,
    pub kps: &'a [KeyPoint],
    pub calib: &'a mut CalibSession,
    pub left_ema: &'a mut Ema,
    pub right_ema: &'a mut Ema,
    pub approach: &'a mut ApproachGuard,
    pub locked_side: &'a mut Option<Side>,
    pub cycle: &'a mut CycleCounter,
    pub mirrors: &'a CalibMirrors,
    pub miss_streak: &'a mut u32,
    pub dbg_pair: RwSignal<String>,
    pub calib_trunc_frac: RwSignal<f32>,
    pub calib_close_frac: RwSignal<f32>,
}

/// Read the working side's smoothed angle for this calibration frame, update
/// the session (side picking, sample accounting) and the UI mirrors. Returns
/// `(angle, body_scale)`; the caller collects the sample and counts reps.
pub fn read_calibration_angle(c: &mut AngleReadCtx<'_>) -> (Option<f32>, Option<f32>) {
    let (angle, calib_scale) = if c.def.pair {
        let (l_raw, r_raw) = joint_angles_both(c.def, c.kps);
        let prev_l = c.left_ema.value();
        let prev_r = c.right_ema.value();
        let l_sm = l_raw.map(|(a, _)| c.left_ema.update(a));
        let r_sm = r_raw.map(|(a, _)| c.right_ema.update(a));
        let l_move = match (l_sm, prev_l) {
            (Some(l), Some(p)) => (l - p).abs(),
            _ => 0.0,
        };
        let r_move = match (r_sm, prev_r) {
            (Some(r), Some(p)) => (r - p).abs(),
            _ => 0.0,
        };
        // Pick the working arm by CLEAR dominance of its
        // cumulative motion (inside `CalibSession`), not by a
        // bare majority: the resting arm's keypoint noise
        // would otherwise pick a side during the first frames
        // (before the press starts) and collect the wrong
        // arm's range. A near-tie keeps the current side
        // instead of flipping (a flip resets the collected
        // samples).
        let side_switched = c.calib.update_side(l_move, r_move);
        // The working side switched mid-calibration: the
        // samples of the other arm would pollute the
        // range — restart the collection on the new side.
        if side_switched {
            reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            c.left_ema.reset();
            c.right_ema.reset();
            c.approach.reset();
        }
        if let Some(s) = c.calib.side() {
            c.calib.note_frame(side_out_of_frame(c.def, c.kps, s));
        }
        let trunc_now = c.calib.trunc_frac();
        c.dbg_pair.set(format!(
            "Л {} | П {} | cum Л{:.0}/П{:.0} | выб: {} | обрез {:.0}%",
            arm_dbg(&l_raw, l_sm),
            arm_dbg(&r_raw, r_sm),
            c.calib.cum()[0],
            c.calib.cum()[1],
            side_label(c.calib.side()),
            trunc_now * 100.0
        ));
        match c.calib.side() {
            Some(Side::Left) => (l_sm, l_raw.map(|(_, s)| s)),
            Some(Side::Right) => (r_sm, r_raw.map(|(_, s)| s)),
            None => (None, None),
        }
    } else {
        let (reading, side) = joint_angle_locked(c.def, c.kps, *c.locked_side);
        *c.locked_side = side;
        if let Some(s) = side {
            c.calib.note_frame(side_out_of_frame(c.def, c.kps, s));
        }
        let scale = reading.map(|(_, s)| s);
        (reading.map(|(a, _)| a), scale)
    };
    c.calib_trunc_frac.set(c.calib.trunc_frac());
    if calib_scale.is_some_and(|sc| too_close(c.def, sc)) {
        c.calib.note_close();
    }
    c.calib_close_frac.set(c.calib.close_frac());
    (angle, calib_scale)
}
