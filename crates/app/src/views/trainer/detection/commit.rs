//! One-shot finalization of a guided calibration: thresholds from the
//! collected stroke samples (percentiles + reachability guard), the calibrated
//! motion vector and static-zone band, the quality gates (truncation /
//! camera-too-close / minimum amplitude), and persistence.
//! Extracted from the detection loop — runs once per calibration, not per
//! frame; the loop resyncs its transition tracker from `calibrating` after.

use leptos::prelude::*;

use bandlog_core::model::{PoseConfigArgs, PoseConfigView};
use bandlog_core::shape::{
    CycleCounter, MotionAxis, Side, calibrate_thresholds, clamp_calib_margin, motion_vector,
    robust_amplitude,
};

use super::counting::CountState;

use super::support::{
    CALIB_MAX_CLOSE_FRAC, CALIB_MAX_TRUNC_FRAC, CalibSession, DiagLog, side_label,
};
use crate::views::trainer::camera::js_now;

use crate::ipc;

/// Everything [`commit_calibration`] needs: the finished calibration session,
/// the counters it resets, and the UI signals it updates. Built at the single
/// call site (when the guided calibration reaches `CALIB_REPS_NEEDED`).
pub struct CalibrationCommit<'a> {
    pub shape: &'a bandlog_core::shape::ExerciseShape,
    pub exercise_id: &'a str,
    pub calib: &'a CalibSession,
    pub locked_side: Option<Side>,
    pub cycle: &'a mut CycleCounter,
    pub state: &'a mut CountState,
    pub diag_log: &'a mut DiagLog,
    pub calib_finishing: RwSignal<bool>,
    pub calibrating: RwSignal<bool>,
    pub reps: RwSignal<u32>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    pub calib_margin: RwSignal<f32>,
    pub info: RwSignal<String>,
    pub error_msg: RwSignal<String>,
}

/// Finalize a guided calibration: compute thresholds from the collected
/// samples, the motion vector and the static band, apply the quality gates,
/// and persist them on success. The caller resyncs its calibration-transition
/// tracker from `calibrating` afterwards.
pub async fn commit_calibration(c: &mut CalibrationCommit<'_>) {
    let margin = clamp_calib_margin(c.calib_margin.get_untracked());
    // Percentiles + reachability guard: transient keypoint dips must not
    // strand the thresholds in unreachable gaps.
    let (down, up) = calibrate_thresholds(c.calib.strokes(), margin);
    let mut sorted = c.calib.strokes().to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let cn = sorted.len();
    let p5 = sorted[(cn - 1) * 5 / 100];
    let p95 = sorted[(cn - 1) * 95 / 100];
    let (cmin, cmax) = c.calib.range();
    // Paired calibration picks its side by motion dominance
    // (`CalibSession::side`), not by `locked_side` (unused for paired),
    // so fall back to it only for non-paired exercises.
    c.diag_log.push(format!(
        "t={:.1} CALIB side {} n={} range [{:.2}…{:.2}] p5/p95 [{:.2}/{:.2}] amp {:.2} → thr {:.2}/{:.2} margin {:.2}\n",
        js_now() / 1000.0,
        side_label(c.calib.side().or(c.locked_side)),
        cn,
        cmin,
        cmax,
        p5,
        p95,
        cmax - cmin,
        down,
        up,
        margin,
    ));
    let trunc_frac = c.calib.trunc_frac();
    let close_frac = c.calib.close_frac();
    // Robust (p5/p95) amplitude, not raw min/max: transient strays inflate
    // the raw range and let a session that never held its full range pass.
    let observed_amp = robust_amplitude(c.calib.strokes()).unwrap_or(cmax - cmin);
    let min_amp = c.shape.defaults.min_amplitude;
    let amplitude_ok = observed_amp >= min_amp;
    if amplitude_ok && trunc_frac <= CALIB_MAX_TRUNC_FRAC && close_frac <= CALIB_MAX_CLOSE_FRAC {
        // Calibrated motion vector: only for shapes whose axis is learned;
        // fixed-axis exercises (radial/vertical) keep None (the stored vector
        // is preserved by the COALESCE upsert).
        let motion = if matches!(c.shape.tracked.axis, MotionAxis::Calibrated { .. }) {
            let (low, high) = c.calib.disp_extremes();
            match (low, high, c.calib.scale_high()) {
                (Some(l), Some(h), Some(sc)) => motion_vector(l, h, sc),
                _ => None,
            }
        } else {
            None
        };
        // Calibrated static-zone band: sizes the "hands at neck level" zone
        // to the user's actual hand level.
        let static_band = if c.shape.statics.is_empty() {
            None
        } else {
            c.calib.static_band()
        };
        c.diag_log.push(format!(
            "t={:.1} CALIB vector {:?} band {:?}\n",
            js_now() / 1000.0,
            motion,
            static_band
        ));
        c.calib_finishing.set(true);
        c.cycle.reset();
        c.state.restart();
        c.reps.set(0);
        let saved = ipc::call::<_, PoseConfigView>(
            "save_pose_config",
            &serde_json::json!({
                "args": PoseConfigArgs {
                    exercise_id: c.exercise_id.to_string(),
                    down_threshold: down,
                    up_threshold: up,
                    calib_margin: margin,
                    motion_x: motion.map(|m| m[0]),
                    motion_y: motion.map(|m| m[1]),
                    static_band,
                }
            }),
        )
        .await;
        c.calib_finishing.set(false);
        match saved {
            Ok(_) => {
                c.down_thr.set(down);
                c.up_thr.set(up);
                c.calib_margin.set(margin);
                c.calibrating.set(false);
                c.info.set(format!(
                    "Калибровка сохранена: диапазон [{:.2}…{:.2}] → пороги {:.2}/{:.2}",
                    cmin, cmax, down, up
                ));
            }
            Err(e) => {
                c.error_msg.set(format!("сохранение калибровки: {e}"));
                // Keep the session active, but require fresh reps before
                // another save attempt.
                c.cycle.reset();
                c.state.restart();
                c.reps.set(0);
            }
        }
    } else {
        // The UI `info` message alone is invisible in the diagnostic log,
        // so a rejected calibration looked like a silently ignored one.
        c.diag_log.push(format!(
            "t={:.1} CALIB rejected: amp {:.2} < {:.2} (min) | trunc {:.0}% > {:.0}% | close {:.0}% > {:.0}%\n",
            js_now() / 1000.0,
            observed_amp,
            min_amp,
            trunc_frac * 100.0,
            CALIB_MAX_TRUNC_FRAC * 100.0,
            close_frac * 100.0,
            CALIB_MAX_CLOSE_FRAC * 100.0,
        ));
        if !amplitude_ok {
            c.info.set(format!(
                "Калибровка не сохранена: амплитуда {:.2} меньше требуемой {:.2} — выполняйте повторения с полной амплитудой, до верхнего и нижнего конца.",
                observed_amp, min_amp
            ));
        } else if close_frac > CALIB_MAX_CLOSE_FRAC {
            c.info.set(format!(
                "Калибровка не сохранена: вы слишком близко к камере ({:.0}% кадров) — тело заполняет кадр, измерение искажено перспективой. Отойдите на 2–3 метра, чтобы тело целиком помещалось в кадр.",
                close_frac * 100.0
            ));
        } else {
            c.info.set(format!(
                "Калибровка не сохранена: рабочая конечность выходит за кадр в {:.0}% кадров — амплитуда обрезана. Отойдите на 2–3 метра от камеры, чтобы вся амплитуда движения помещалась в кадр с запасом.",
                trunc_frac * 100.0
            ));
        }
        c.calibrating.set(false);
        c.cycle.reset();
        c.state.restart();
        c.reps.set(0);
    }
}
