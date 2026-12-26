//! One-shot finalization of a guided calibration: thresholds from the
//! collected samples (percentiles + reachability guard), the quality gates
//! (truncation / camera-too-close / minimum amplitude), and persistence.
//! Extracted from the detection loop — runs once per calibration, not per
//! frame; the loop resyncs its transition tracker from `calibrating` after.

use leptos::prelude::*;

use bandlog_core::model::{PoseConfigArgs, PoseConfigView};
use bandlog_core::rep_counter::{
    CycleCounter, RepDetector, Side, calibrate_thresholds, clamp_calib_margin, robust_amplitude,
};

use super::support::{
    CALIB_MAX_CLOSE_FRAC, CALIB_MAX_TRUNC_FRAC, CalibSession, DiagLog, calibration_min_amplitude,
    side_label,
};
use crate::views::trainer::camera::js_now;
use crate::views::trainer::catalog::ExerciseDef;

use crate::ipc;

/// Everything [`commit_calibration`] needs: the finished calibration session,
/// the detectors it resets, and the UI signals it updates. Built at the single
/// call site (when the guided calibration reaches `CALIB_REPS_NEEDED`).
pub struct CalibrationCommit<'a> {
    pub def: &'a ExerciseDef,
    pub exercise_id: &'a str,
    pub calib: &'a CalibSession,
    pub locked_side: Option<Side>,
    pub cycle: &'a mut CycleCounter,
    pub detector: &'a mut RepDetector,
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
/// samples, apply the quality gates, and persist them on success. The caller
/// resyncs its calibration-transition tracker from `calibrating` afterwards
/// (the session ends on success/reject and stays active on an IPC error).
pub async fn commit_calibration(c: &mut CalibrationCommit<'_>) {
    let margin = clamp_calib_margin(c.calib_margin.get_untracked());
    // Percentiles + reachability guard: transient
    // keypoint dips must not strand the thresholds
    // in unreachable gaps.
    let (down, up) = calibrate_thresholds(c.calib.samples(), margin);
    let mut sorted_calib = c.calib.samples().to_vec();
    sorted_calib.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let cn = sorted_calib.len();
    let p5 = sorted_calib[(cn - 1) * 5 / 100];
    let p95 = sorted_calib[(cn - 1) * 95 / 100];
    let (cmin, cmax) = c.calib.range();
    c.diag_log.push(format!(
        "t={:.1} CALIB side {} n={} range [{:.0}°…{:.0}°] p5/p95 [{:.0}°/{:.0}°] amp {:.0}° → thr {:.0}/{:.0} margin {:.0}\n",
        js_now() / 1000.0,
        side_label(c.locked_side),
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
    // Truncation gate: if the working limb was
    // outside the frame in a significant share of
    // frames, the observed range is compressed (the
    // top of the movement is cut off) and these
    // thresholds would strand the counter — reject.
    // This is a reliable garbage signal, unlike
    // comparing the band against the exercise
    // defaults, which false-rejects a genuine
    // shallow/deep form.
    let trunc_frac = c.calib.trunc_frac();
    let close_frac = c.calib.close_frac();
    // Robust (p5/p95) amplitude, not raw min/max:
    // transient keypoint strays inflate the raw range
    // and let a session that never held its full range
    // pass (observed in the field: raw 97° from stray
    // 70° dips over a sustained 135–164° band — robust
    // 29°). The thresholds are placed from these same
    // percentiles, so the guard now judges the range
    // the thresholds are actually built from.
    let observed_amp = robust_amplitude(c.calib.samples()).unwrap_or(cmax - cmin);
    let min_amp = calibration_min_amplitude(c.def);
    let amplitude_ok = observed_amp >= min_amp;
    if amplitude_ok && trunc_frac <= CALIB_MAX_TRUNC_FRAC && close_frac <= CALIB_MAX_CLOSE_FRAC {
        c.calib_finishing.set(true);
        c.cycle.reset();
        c.detector.restart();
        c.reps.set(0);
        let saved = ipc::call::<_, PoseConfigView>(
            "save_pose_config",
            &serde_json::json!({
                "args": PoseConfigArgs {
                    exercise_id: c.exercise_id.to_string(),
                    down_threshold: down,
                    up_threshold: up,
                    calib_margin: margin,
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
                    "Калибровка сохранена: диапазон [{:.0}°…{:.0}°] → пороги {:.0}°/{:.0}°",
                    cmin, cmax, down, up
                ));
            }
            Err(e) => {
                c.error_msg.set(format!("сохранение калибровки: {e}"));
                // Keep the session active, but require
                // fresh reps before another save attempt.
                c.cycle.reset();
                c.detector.restart();
                c.reps.set(0);
            }
        }
    } else {
        if !amplitude_ok {
            c.info.set(format!(
                "Калибровка не сохранена: амплитуда {:.0}° меньше требуемой {:.0}° — выполняйте повторения с полной амплитудой, до верхнего и нижнего конца.",
                observed_amp, min_amp
            ));
        } else if close_frac > CALIB_MAX_CLOSE_FRAC {
            c.info.set(format!(
                "Калибровка не сохранена: вы слишком близко к камере ({:.0}% кадров) — рука заполняет кадр, углы искажены перспективой. Отойдите на 2–3 метра, чтобы тело целиком помещалось в кадр.",
                close_frac * 100.0
            ));
        } else {
            c.info.set(format!(
                "Калибровка не сохранена: рабочая рука выходит за кадр в {:.0}% кадров — амплитуда обрезана. Отойдите на 2–3 метра от камеры, чтобы вся амплитуда движения помещалась в кадр с запасом.",
                trunc_frac * 100.0
            ));
        }
        c.calibrating.set(false);
        c.cycle.reset();
        c.detector.restart();
        c.reps.set(0);
    }
}
