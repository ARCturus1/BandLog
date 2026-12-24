//! Rep counting: the per-frame state machine that feeds the rep detector and
//! updates the UI. Paired exercises pick the working side by sticky dominance
//! of decayed per-side motion; non-paired exercises follow the locked side.
//! Extracted from the detection loop; all state arrives via [`CountFrameCtx`].

use leptos::prelude::*;
use web_sys::HtmlCanvasElement;

use bandlog_core::filters::Ema;
use bandlog_core::rep_counter::{
    ApproachGuard, CycleCounter, Phase, RepDetector, Side, active_side_locked, stroke_offset_band,
};

use super::reset::{CalibMirrors, reset_calibration_samples};
use super::support::{
    CalibSession, DiagLog, NO_POSE_GRACE_FRAMES, SIDE_MOTION_DECAY, arm_dbg, side_label,
};
use crate::views::trainer::camera::{KeyPoint, ctx2d, js_now};
use crate::views::trainer::catalog::{
    ExerciseDef, MIN_MOTION, gate_measurement, joint_angle_locked, joint_angles_both,
    torso_openness,
};

/// Everything [`count_frame`] needs for one frame: the exercise, keypoints, the
/// mutable detection state, per-frame inputs computed earlier in the loop, and
/// the UI signals it updates. Built per frame at the single call site.
pub struct CountFrameCtx<'a> {
    pub def: &'a ExerciseDef,
    pub kps: &'a [KeyPoint],
    // mutable detection state
    pub detector: &'a mut RepDetector,
    pub angle_ema: &'a mut Ema,
    pub left_ema: &'a mut Ema,
    pub right_ema: &'a mut Ema,
    pub approach: &'a mut ApproachGuard,
    pub last_side: &'a mut Option<Side>,
    pub side_motion_l: &'a mut f32,
    pub side_motion_r: &'a mut f32,
    pub miss_streak: &'a mut u32,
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
    pub guard_scale_now: Option<f32>,
    pub gs_dbg: &'a str,
    pub cap_ms_ema: f64,
    pub ipc_ms_ema: f64,
    pub use_approach_guard: bool,
    // UI signals
    pub reps: RwSignal<u32>,
    pub phase: RwSignal<Phase>,
    pub live_angle: RwSignal<Option<f32>>,
    pub rep_pulse: RwSignal<u32>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    pub stroke_offset: RwSignal<f32>,
    pub dbg_pair: RwSignal<String>,
    pub calibrating: RwSignal<bool>,
    pub reset_seq: RwSignal<u32>,
}

/// Count one frame: pick/lock the working side, feed the detector (gated by the
/// approach guard), and update the rep/phase/angle UI. Runs only when not
/// calibrating and not in the pre-calibration countdown.
pub fn count_frame(c: &mut CountFrameCtx<'_>) {
    if c.def.pair {
        // Paired: sticky side lock, the count accumulates.
        let (l_raw, r_raw) = joint_angles_both(c.def, c.kps);
        // Previous smoothed values feed the motion comparison, so
        // read them before the filters advance.
        let prev_l = c.left_ema.value();
        let prev_r = c.right_ema.value();
        // A side with no keypoints stays None — the filter only
        // advances when there is data.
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
        // Decay the per-side motion levels: the working arm's
        // level stays elevated through the pauses at the movement
        // extremes, so the resting arm's jitter cannot out-dominate
        // it and flip the side mid-rep.
        *c.side_motion_l =
            SIDE_MOTION_DECAY * *c.side_motion_l + (1.0 - SIDE_MOTION_DECAY) * l_move;
        *c.side_motion_r =
            SIDE_MOTION_DECAY * *c.side_motion_r + (1.0 - SIDE_MOTION_DECAY) * r_move;
        // Sticky lock: the chosen side is kept while visible and
        // fed EVERY frame — the confirmation filters complete on
        // the still frames at the movement extremes, which a
        // per-frame motion gate would starve (missed reps). A
        // switch requires clear dominance of the DECAYED motion
        // levels, so neither an arm change nor the resting arm's
        // jitter flips the side back and forth.
        let active = active_side_locked(
            *c.last_side,
            l_sm.is_some(),
            r_sm.is_some(),
            *c.side_motion_l,
            *c.side_motion_r,
            MIN_MOTION,
        );
        c.dbg_pair.set(format!(
            "Л {} | П {} | акт: {} (locked {})",
            arm_dbg(&l_raw, l_sm),
            arm_dbg(&r_raw, r_sm),
            side_label(active),
            side_label(*c.last_side)
        ));
        // Diagnostic: throttled (~5 Hz) per-frame state line.
        let t_log = js_now();
        if c.diag_log.frame_log_due(t_log) {
            let (eff_d, eff_u) = stroke_offset_band(
                c.down_thr.get_untracked(),
                c.up_thr.get_untracked(),
                c.stroke_offset.get_untracked(),
            );
            let openness = torso_openness(c.kps)
                .map(|o| format!("{:.2}", o))
                .unwrap_or_else(|| "—".to_string());
            c.diag_log.push(format!(
                "t={:.1} L {} m{:.2} | P {} m{:.2} | act {} lock {} | ph {} reps {} | thr {}/{} eff {}/{} torso {} gs{} cap{:.0} ipc{:.0}\n",
                t_log / 1000.0,
                arm_dbg(&l_raw, l_sm),
                *c.side_motion_l,
                arm_dbg(&r_raw, r_sm),
                *c.side_motion_r,
                side_label(active),
                side_label(*c.last_side),
                match c.detector.phase() {
                    Phase::Top => "Top",
                    Phase::Down => "Down",
                },
                c.detector.reps(),
                c.down_thr.get_untracked() as i32,
                c.up_thr.get_untracked() as i32,
                eff_d as i32,
                eff_u as i32,
                openness,
                c.gs_dbg,
                c.cap_ms_ema,
                c.ipc_ms_ema,
            ));
        }
        // A missing active side breaks confirmation immediately;
        // after a short grace also drop stale detector/EMA state.
        // If no side is active, require both sides to be missing.
        let missing_active = match active {
            Some(Side::Left) => l_sm.is_none(),
            Some(Side::Right) => r_sm.is_none(),
            None => l_sm.is_none() && r_sm.is_none(),
        };
        if missing_active {
            c.detector.break_confirmation();
            c.detector.invalidate_gate();
            *c.miss_streak += 1;
            if *c.miss_streak >= NO_POSE_GRACE_FRAMES {
                c.detector.reset();
                c.left_ema.reset();
                c.right_ema.reset();
                c.approach.reset();
                if c.calibrating.get_untracked() {
                    reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
                }
                *c.last_side = None;
                *c.side_motion_l = 0.0;
                *c.side_motion_r = 0.0;
                if let Some(ctx) = ctx2d(c.canvas) {
                    ctx.clear_rect(0.0, 0.0, c.canvas.width() as f64, c.canvas.height() as f64);
                }
            }
        } else {
            *c.miss_streak = 0;
        }
        // Feed the approach guard every frame so its drift window
        // stays continuous — a frozen window could false-flag on
        // resumption. Torso length preferred (see below), the
        // active side's bone length as fallback.
        // Invariant body scale first (see `body_scale`): the guard
        // sees only camera-distance changes, never the exercise
        // itself (a frontal-view limb foreshortens WITH the rep).
        let guard_scale = c.guard_scale_now.or_else(|| {
            active
                .and_then(|side| match side {
                    Side::Left => l_raw.map(|(_, s)| s),
                    Side::Right => r_raw.map(|(_, s)| s),
                })
                .or_else(|| l_raw.map(|(_, s)| s).or_else(|| r_raw.map(|(_, s)| s)))
        });
        let stable = if c.use_approach_guard {
            guard_scale.is_some_and(|s| c.approach.update(s))
        } else {
            true
        };
        if let Some(side) = active {
            if Some(side) != *c.last_side {
                c.diag_log.push(format!(
                    "t={:.1} SIDE {}→{}\n",
                    js_now() / 1000.0,
                    side_label(*c.last_side),
                    side_label(Some(side))
                ));
                c.detector.reset(); // other arm: reset the phase, the count keeps accumulating
                c.approach.reset(); // new arm: fresh scale window
                c.left_ema.reset();
                c.right_ema.reset();
                *c.side_motion_l = 0.0;
                *c.side_motion_r = 0.0;
                *c.last_side = Some(side);
            }
            // Per-frame signal reads are untracked only: no subscription is
            // needed here (the loop polls them anyway),
            // and get() pays for the reactive machinery on every frame.
            let rs = c.reset_seq.get_untracked();
            if rs != *c.last_reset {
                c.detector.restart();
                *c.last_reset = rs;
                // The stale auto-save timer must not fire on the
                // new set (see the AUTO_SAVE_MS block below).
                *c.last_rep_count = 0;
                *c.last_rep_time = js_now();
            }
            // Feed the detector only when the active side actually
            // has an angle: a keypoint dropout (the locked arm's
            // wrist left the frame for a frame or two mid-rep) must
            // not feed 0°, which reads as a false "bottom" and
            // corrupts the cycle. Skip the frame instead — the
            // detector holds its state and resumes when the angle
            // returns.
            let angle = if side == Side::Left { l_sm } else { r_sm };
            if let Some(angle) = angle {
                c.live_angle.set(Some(angle));
                // Approach guard: walking toward/away from the camera
                // changes the apparent bone length while a repetition
                // does not; during the drift the angle is perspective
                // garbage (phantom reps when approaching the phone with
                // bent arms) — do not feed. The guard is NOT reset on
                // sustained drift: it must stay unstable until the
                // scale actually stabilizes, otherwise the feed would
                // resume mid-walk. Only the detector/EMA state is
                // dropped so a half-finished rep cannot complete.
                if !stable {
                    c.detector.break_confirmation();
                    c.detector.invalidate_gate();
                    if c.approach.resetting() {
                        if c.detector.phase() == Phase::Down {
                            c.diag_log.push(format!(
                                "t={:.1} RESET approach side {} (scale drift, attempt discarded)\n",
                                js_now() / 1000.0,
                                side_label(active)
                            ));
                        }
                        c.detector.reset();
                        c.left_ema.reset();
                        c.right_ema.reset();
                    }
                } else {
                    let (down_eff, up_eff) = stroke_offset_band(
                        c.down_thr.get_untracked(),
                        c.up_thr.get_untracked(),
                        c.stroke_offset.get_untracked(),
                    );
                    c.detector.set_thresholds(down_eff, up_eff);
                    if let Some((dist, gscale)) = gate_measurement(c.def, c.kps, side) {
                        c.detector.feed_gate(dist, gscale, angle);
                    } else {
                        c.detector.invalidate_gate();
                    }
                    let now = js_now();
                    let phase_before = c.detector.phase();
                    let before = c.detector.reps();
                    c.detector.update(angle, now as u64);
                    let after = c.detector.reps();
                    if after > before {
                        c.diag_log.push(format!(
                            "t={:.1} REP {} side {}\n",
                            js_now() / 1000.0,
                            after,
                            side_label(Some(side))
                        ));
                        c.rep_pulse.update(|c| *c += 1);
                    } else if phase_before == Phase::Down && c.detector.phase() == Phase::Top {
                        // An attempt was discarded without counting (bottom
                        // timeout or a gated ascent) — log it so missed reps
                        // are diagnosable.
                        c.diag_log.push(format!(
                            "t={:.1} LOST side {} (Down→Top, no rep)\n",
                            js_now() / 1000.0,
                            side_label(Some(side))
                        ));
                    }
                    c.reps.set(after);
                    c.phase.set(c.detector.phase());
                }
            } else {
                // Dropout: no angle to feed this frame. Keep the UI
                // consistent; the detector holds its phase/count,
                // but a skipped frame breaks any pending confirmation.
                c.detector.break_confirmation();
                c.detector.invalidate_gate();
                c.live_angle.set(None);
                c.reps.set(c.detector.reps());
                c.phase.set(c.detector.phase());
            }
        }
    } else {
        // Non-paired: angle of the locked side.
        let previous_side = *c.locked_side;
        let (reading, side) = joint_angle_locked(c.def, c.kps, *c.locked_side);
        if side != previous_side {
            // Keep phase/reps on a non-paired side switch, but
            // do not carry confirmation across different legs.
            c.detector.break_confirmation();
            c.detector.invalidate_gate();
            c.angle_ema.reset();
            c.approach.reset();
        }
        *c.locked_side = side;
        if let Some((angle, scale)) = reading {
            *c.miss_streak = 0;
            let smooth = c.angle_ema.update(angle);
            c.live_angle.set(Some(smooth));
            // Diagnostic: throttled (~5 Hz) per-frame state line.
            let t_log = js_now();
            if c.diag_log.frame_log_due(t_log) {
                let (eff_d, eff_u) = stroke_offset_band(
                    c.down_thr.get_untracked(),
                    c.up_thr.get_untracked(),
                    c.stroke_offset.get_untracked(),
                );
                c.diag_log.push(format!(
                    "t={:.1} side {} {:.0}→{:.0}° sc{:.3} | ph {} reps {} | thr {}/{} eff {}/{} gs{} cap{:.0} ipc{:.0}\n",
                    t_log / 1000.0,
                    side_label(side),
                    angle,
                    smooth,
                    scale,
                    match c.detector.phase() {
                        Phase::Top => "Top",
                        Phase::Down => "Down",
                    },
                    c.detector.reps(),
                    c.down_thr.get_untracked() as i32,
                    c.up_thr.get_untracked() as i32,
                    eff_d as i32,
                    eff_u as i32,
                    c.gs_dbg,
                    c.cap_ms_ema,
                    c.ipc_ms_ema,
                ));
            }
            let rs = c.reset_seq.get_untracked();
            if rs != *c.last_reset {
                c.detector.restart();
                *c.last_reset = rs;
                *c.last_rep_count = 0;
                *c.last_rep_time = js_now();
            }
            // Approach guard (see the paired branch): not reset on
            // sustained drift — it must stay unstable until the
            // scale stabilizes, otherwise the feed resumes
            // mid-walk.
            // Invariant body scale first (see `body_scale`); the
            // limb's own scale foreshortens with a frontal-view
            // rep and would read as camera drift.
            let stable = if c.use_approach_guard {
                c.approach.update(c.guard_scale_now.unwrap_or(scale))
            } else {
                true
            };
            if !stable {
                c.detector.break_confirmation();
                c.detector.invalidate_gate();
                if c.approach.resetting() {
                    c.detector.reset();
                    c.angle_ema.reset();
                }
            } else {
                let (down_eff, up_eff) = stroke_offset_band(
                    c.down_thr.get_untracked(),
                    c.up_thr.get_untracked(),
                    c.stroke_offset.get_untracked(),
                );
                c.detector.set_thresholds(down_eff, up_eff);
                if let Some(s) = side
                    && let Some((dist, gscale)) = gate_measurement(c.def, c.kps, s)
                {
                    c.detector.feed_gate(dist, gscale, smooth);
                } else {
                    c.detector.invalidate_gate();
                }
                let now = js_now();
                let before = c.detector.reps();
                c.detector.update(smooth, now as u64);
                let after = c.detector.reps();
                if after > before {
                    c.rep_pulse.update(|c| *c += 1);
                }
                c.reps.set(after);
                c.phase.set(c.detector.phase());
            }
        } else {
            // Joint keypoints lost (person out of frame): break
            // confirmation now and drop stale state after grace.
            c.detector.break_confirmation();
            c.detector.invalidate_gate();
            *c.miss_streak += 1;
            if *c.miss_streak >= NO_POSE_GRACE_FRAMES {
                c.detector.reset();
                c.angle_ema.reset();
                c.approach.reset();
                if c.calibrating.get_untracked() {
                    reset_calibration_samples(c.cycle, c.calib, c.mirrors, c.miss_streak);
                }
                *c.locked_side = None;
                if let Some(ctx) = ctx2d(c.canvas) {
                    ctx.clear_rect(0.0, 0.0, c.canvas.width() as f64, c.canvas.height() as f64);
                }
            }
        }
    }
}
