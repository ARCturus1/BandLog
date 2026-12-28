//! Calibration stroke reading: per-frame extraction of the working side's
//! stroke during guided calibration. Paired exercises pick the side by
//! cumulative motion dominance (`CalibSession::update_side`); non-paired
//! exercises follow the locked side. Also mirrors the truncation/close shares
//! to the UI signals.
//!
//! Unlike counting, calibration does NOT gate on the static anchors — it
//! collects the stroke and the static deviations even when the condition is
//! violated, because those deviations are exactly what sizes the calibrated
//! static zone band.

use leptos::prelude::*;

use bandlog_core::filters::Ema;
use bandlog_core::shape::{ExerciseShape, Side, measure};

use super::reset::{CalibMirrors, reset_calibration_samples};
use super::support::{CalibSession, arm_dbg, side_label};
use crate::views::trainer::camera::KeyPoint;
use crate::views::trainer::catalog::{frame_quality, select_side};

/// Everything [`read_calibration_frame`] needs for one calibration frame.
pub struct CalibReadCtx<'a> {
    pub shape: &'a ExerciseShape,
    pub kps: &'a [KeyPoint],
    pub calib: &'a mut CalibSession,
    pub left_ema: &'a mut Ema,
    pub right_ema: &'a mut Ema,
    pub locked_side: &'a mut Option<Side>,
    pub cycle: &'a mut bandlog_core::shape::CycleCounter,
    pub mirrors: &'a CalibMirrors,
    pub miss_streak: &'a mut Option<u64>,
    /// Calibrated motion vector (used for `MotionAxis::Calibrated` shapes).
    pub calibrated_axis: Option<[f32; 2]>,
    /// Calibrated static-zone band (replaces the spec band while set).
    pub static_band: Option<f32>,
    pub dbg_pair: RwSignal<String>,
    pub calib_trunc_frac: RwSignal<f32>,
    pub calib_close_frac: RwSignal<f32>,
}

/// One calibration frame's reading of the working side.
pub struct CalibReading {
    /// RAW stroke of the working side (the caller smooths non-paired readings
    /// after the approach-drift check; paired readings are already smoothed).
    pub stroke: Option<f32>,
    /// Raw displacement (tracked − reference), frame units — motion-vector
    /// estimate material.
    pub disp: Option<[f32; 2]>,
    /// Per-anchor static deviations in scale units.
    pub devs: Vec<Option<f32>>,
    /// Body scale of the working side.
    pub scale: Option<f32>,
}

/// Read the working side's stroke for this calibration frame, update the
/// session (side picking, quality accounting) and the UI mirrors.
pub fn read_calibration_frame(c: &mut CalibReadCtx<'_>) -> CalibReading {
    let reading = if c.shape.pair {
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
        // Pick the working side by CLEAR dominance of its cumulative motion.
        let side_switched = c.calib.update_side(l_move, r_move);
        if side_switched {
            // The other side's samples would pollute the range — restart.
            reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
            c.left_ema.reset();
            c.right_ema.reset();
        }
        if let Some(s) = c.calib.side() {
            let (oof, close) = frame_quality(c.shape, c.kps, Some(s));
            c.calib.note_frame(oof);
            if close {
                c.calib.note_close();
            }
        }
        let trunc_now = c.calib.trunc_frac();
        c.dbg_pair.set(format!(
            "Л {} | П {} | cum Л{:.2}/П{:.2} | выб: {} | обрез {:.0}%",
            arm_dbg(lf.stroke, l_sm, lf.scale),
            arm_dbg(rf.stroke, r_sm, rf.scale),
            c.calib.cum()[0],
            c.calib.cum()[1],
            side_label(c.calib.side()),
            trunc_now * 100.0
        ));
        match c.calib.side() {
            Some(Side::Left) => CalibReading {
                stroke: l_sm,
                disp: lf.disp,
                devs: lf.static_devs,
                scale: lf.scale,
            },
            Some(Side::Right) => CalibReading {
                stroke: r_sm,
                disp: rf.disp,
                devs: rf.static_devs,
                scale: rf.scale,
            },
            None => CalibReading {
                stroke: None,
                disp: None,
                devs: vec![],
                scale: None,
            },
        }
    } else {
        let side = select_side(c.shape, c.kps, *c.locked_side);
        *c.locked_side = side;
        let f = measure(c.shape, c.kps, side, c.calibrated_axis, c.static_band);
        if let Some(s) = side {
            let (oof, close) = frame_quality(c.shape, c.kps, Some(s));
            c.calib.note_frame(oof);
            if close {
                c.calib.note_close();
            }
        }
        CalibReading {
            stroke: f.stroke,
            disp: f.disp,
            devs: f.static_devs,
            scale: f.scale,
        }
    };
    // Mirror the quality shares to the UI signals — the manual «Готово»
    // path rejects a garbage calibration from them (same gates as the
    // auto-finish).
    c.calib_trunc_frac.set(c.calib.trunc_frac());
    c.calib_close_frac.set(c.calib.close_frac());
    reading
}
