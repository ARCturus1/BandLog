//! Detection loop: frame capture → IPC `pose_frame` → skeleton + rep counter
//! + guided calibration + auto-save of draft sets.
//!
//! Extracted from `TrainerView` into a helper: the component only wires up signals and
//! spawns the task, while all the loop logic lives here.

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement, MediaStream};

use bandlog_core::filters::{DEFAULT_CONFIRM_FRAMES, Ema};
use bandlog_core::model::{PoseConfigArgs, PoseConfigView, SaveSetDraftArgs, SetDraftView};
use bandlog_core::rep_counter::{
    CycleCounter, Phase, RepConfig, RepDetector, Side, VectorGate, active_side,
    calibrate_thresholds, clamp_calib_margin, gate_ratio,
};

use super::camera::{
    KeyPoint, PoseFrameArgs, capture_jpeg_b64, ctx2d, draw_skeleton, js_now, next_frame,
    open_camera, wait_video_ready,
};
use super::catalog::{
    MIN_MOTION, exercise_def, gate_measurement, joint_angle_locked, joint_angles_both,
};
use super::enums::Status;
use crate::ipc;

/// How many repetitions we ask for during guided calibration.
pub const CALIB_REPS_NEEDED: u32 = 3;

/// Minimum interval between two inferences, ms (~28 FPS at most).
///
/// The camera produces frames faster than the pipeline can process them (capture →
/// encode → IPC → decode → inference → draw). Running every frame is pointless:
/// a rep always lasts 500 ms+, and extra frames cost
/// CPU and battery. Inference used to run on every frame, and the displayed FPS
/// was the loop iteration rate, not the real detection rate.
const MIN_INFER_INTERVAL_MS: f64 = 36.0;

/// After how many ms without new reps a set is auto-saved (as a draft).
const AUTO_SAVE_MS: f64 = 5000.0;

/// Consecutive frames without a usable joint angle (person out of frame, joint
/// keypoints below MIN_SCORE) before the detector state is dropped.
///
/// The pose model ALWAYS returns 17 keypoints (with scores), so the
/// "person left the frame" case is low scores, not an empty vec. Without a
/// drop, a stale phase/EMA/gate armed distance can complete a phantom rep
/// when the person returns (e.g. hand close to the anchor right away).
/// ~10 frames at the throttled rate ≈ 350 ms — far shorter than any rest.
const NO_POSE_GRACE_FRAMES: u32 = 10;

/// Signals read and written by the detection loop.
pub struct LoopSignals {
    pub running: RwSignal<bool>,
    pub stream_sig: RwSignal<Option<JsValue>>,
    pub status: RwSignal<Status>,
    pub error_msg: RwSignal<String>,
    pub reps: RwSignal<u32>,
    pub phase: RwSignal<Phase>,
    /// Smoothed angle of the side the detector currently watches (UI readout).
    pub live_angle: RwSignal<Option<f32>>,
    pub fps: RwSignal<u32>,
    pub calibrating: RwSignal<bool>,
    pub calib_reps: RwSignal<u32>,
    pub calib_range: RwSignal<Option<(f32, f32)>>,
    /// Raw smoothed angle samples of the current calibration session —
    /// mirrored to a signal so the manual "Готово" path can compute the
    /// thresholds from percentiles (same as the auto-finish).
    pub calib_samples: RwSignal<Vec<f32>>,
    pub calib_countdown: RwSignal<u8>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    /// Per-exercise calibration margin (degrees), persisted in pose_config.
    pub calib_margin: RwSignal<f32>,
    pub reset_seq: RwSignal<u32>,
    pub sets_saved: RwSignal<u32>,
    /// Incremented every time a rep is counted — drives the green-check overlay.
    pub rep_pulse: RwSignal<u32>,
    pub info: RwSignal<String>,
    pub facing_front: RwSignal<bool>,
    pub flip_seq: RwSignal<u32>,
}

/// Start the camera and run the detection loop until it is stopped.
#[allow(clippy::too_many_arguments)]
pub async fn run_detection_loop(
    sig: LoopSignals,
    video: HtmlVideoElement,
    canvas: HtmlCanvasElement,
    capture: HtmlCanvasElement,
    exercise_id: String,
    task_alive: RwSignal<bool>,
) {
    let LoopSignals {
        running,
        stream_sig,
        status,
        error_msg,
        reps,
        phase,
        live_angle,
        fps,
        calibrating,
        calib_reps,
        calib_range,
        calib_samples,
        calib_countdown,
        down_thr,
        up_thr,
        calib_margin,
        reset_seq,
        sets_saved,
        rep_pulse,
        info,
        facing_front,
        flip_seq,
    } = sig;

    // 1. Camera (front or rear, per the signal).
    let stream = match open_camera(facing_front.get()).await {
        Ok(s) => s,
        Err(e) => {
            status.set(Status::Error);
            error_msg.set(e);
            task_alive.set(false);
            return;
        }
    };

    // 2. Video right away (preview is independent of detection).
    video.set_src_object(Some(&stream));
    if let Err(e) = video.play() {
        status.set(Status::Error);
        error_msg.set(format!("play(): {e:?}"));
        task_alive.set(false);
        return;
    }
    stream_sig.set(Some(stream.unchecked_ref::<JsValue>().clone()));
    running.set(true); // the button becomes "Finish exercise" — stopping is possible from now on

    if !wait_video_ready(&video, running).await {
        task_alive.set(false);
        return;
    }
    status.set(Status::Running);

    let def = exercise_def(&exercise_id);
    // 3. Loop: frame capture → IPC pose_frame → skeleton + counter.
    let mut detector = RepDetector::new(RepConfig {
        down_threshold: down_thr.get_untracked(),
        up_threshold: up_thr.get_untracked(),
        bottom_timeout_ms: 3_000,
        // Single-frame detector jitter must not flip the phase (see filters).
        confirm_frames: DEFAULT_CONFIRM_FRAMES,
        // Rows/curls complete the rep on the pull, presses/squats on the
        // push — taken from the exercise definition.
        count_at: def.count_at,
    });
    // Hard auxiliary gate: the rep counts only when the working hand travels
    // toward the exercise's body anchor (hip / shoulder).
    if let Some(anchor) = def.gate {
        detector.set_gate(VectorGate::new(anchor, gate_ratio(anchor)));
    }
    let mut cycle = CycleCounter::new();
    let mut calib_min = f32::MAX;
    let mut calib_max = f32::MIN;
    // Paired calibration: cumulative motion per side (index 0 = left, 1 = right)
    // picks the working arm — a stationary arm must not pollute the range.
    let mut calib_cum = [0.0f32; 2];
    let mut calib_side: Option<Side> = None;
    // Raw smoothed angles of the calibration session — the thresholds are
    // computed from percentiles + a reachability guard over these.
    let mut calib_angles: Vec<f32> = Vec::new();
    // Consecutive frames without a usable angle (see NO_POSE_GRACE_FRAMES).
    let mut miss_streak = 0u32;
    let mut was_calibrating = calibrating.get();
    let mut last_reset = reset_seq.get();
    let mut last_video_time = -1.0f64;
    // Angle smoothing lives in `filters::Ema`; one instance for the joint angle
    // of the exercise (calibration and non-paired counting share it).
    let mut angle_ema = Ema::new_default();
    // Set auto-save: the last rep count and the time it grew.
    let mut last_rep_count: u32 = 0;
    let mut last_rep_time = js_now();
    // Paired exercises: per-side smoothing + the active side.
    let mut left_ema = Ema::new_default();
    let mut right_ema = Ema::new_default();
    let mut last_side: Option<Side> = None;
    // Non-paired exercises: the side the angle is tracked on. It stays
    // locked while visible so a confidence flip between the two sides
    // cannot make the angle jump (which the counter reads as movement).
    let mut locked_side: Option<Side> = None;
    // Inference count (not loop iterations) — that is what actually reflects
    // detection speed. Plus the last inference time for the throttle.
    let mut inferences = 0u32;
    let mut fps_ts = js_now();
    let mut last_infer_ts = fps_ts;
    let mut err_count = 0u32;
    let mut last_flip = flip_seq.get();

    loop {
        if !running.get_untracked() {
            break;
        }
        next_frame().await;

        // Camera switch: rebuild the stream when facing changes.
        if flip_seq.get_untracked() != last_flip {
            last_flip = flip_seq.get_untracked();
            if let Some(v) = stream_sig.get()
                && let Ok(old) = v.dyn_into::<MediaStream>()
            {
                let tracks = old.get_tracks();
                for i in 0..tracks.length() {
                    if let Some(t) = tracks.get(i).dyn_ref::<web_sys::MediaStreamTrack>() {
                        t.stop();
                    }
                }
            }
            stream_sig.set(None);
            let new_stream = match open_camera(facing_front.get()).await {
                Ok(s) => s,
                Err(e) => {
                    error_msg.set(format!("камера: {e}"));
                    continue;
                }
            };
            video.set_src_object(Some(&new_stream));
            if let Err(e) = video.play() {
                error_msg.set(format!("play(): {e:?}"));
            }
            stream_sig.set(Some(new_stream.unchecked_ref::<JsValue>().clone()));
            wait_video_ready(&video, running).await;
            last_video_time = -1.0;
            angle_ema.reset();
            left_ema.reset();
            right_ema.reset();
            // The gate's armed distance is in old camera geometry — re-arm.
            detector.reset();
            continue;
        }

        let ct = video.current_time();
        if ct == last_video_time {
            continue; // no new frame
        }
        last_video_time = ct;

        // Throttle: capturing and encoding a frame costs more than the interval to
        // the next inference, so we skip the frame instead of processing it.
        let now = js_now();
        if now - last_infer_ts < MIN_INFER_INTERVAL_MS {
            continue;
        }
        last_infer_ts = now;

        let Some(b64) = capture_jpeg_b64(&video, &capture) else {
            continue;
        };
        match ipc::call::<PoseFrameArgs, Vec<KeyPoint>>("pose_frame", &PoseFrameArgs { image: b64 })
            .await
        {
            Ok(kps) => {
                err_count = 0;
                if kps.is_empty() {
                    detector.reset();
                    angle_ema.reset();
                    locked_side = None;
                    if let Some(ctx) = ctx2d(&canvas) {
                        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
                    }
                } else {
                    draw_skeleton(&canvas, &video, &kps);

                    // Calibration transition: reset the counter when it starts.
                    let cal = calibrating.get_untracked();
                    if cal != was_calibrating {
                        if cal {
                            // Reps counted before the calibration must not be
                            // lost: the 5-second auto-save is disabled while
                            // calibrating, so persist them as a draft now.
                            let pending = detector.reps();
                            if pending > 0 {
                                let ex = exercise_id.clone();
                                spawn_local(async move {
                                    if let Err(e) = ipc::call::<_, SetDraftView>(
                                        "save_set_draft",
                                        &serde_json::json!({
                                            "args": SaveSetDraftArgs {
                                                exercise_id: ex,
                                                reps: pending as u16,
                                            }
                                        }),
                                    )
                                    .await
                                    {
                                        web_sys::console::error_1(
                                            &format!("save_set_draft (pre-calib): {e}").into(),
                                        );
                                    }
                                });
                            }
                            detector.restart();
                            last_rep_count = 0;
                            last_rep_time = js_now();
                            reps.set(0);
                            cycle.reset();
                            calib_min = f32::MAX;
                            calib_max = f32::MIN;
                            calib_cum = [0.0; 2];
                            calib_side = None;
                            calib_angles.clear();
                            calib_samples.set(Vec::new());
                            calib_reps.set(0);
                        }
                        was_calibrating = cal;
                    }

                    if calibrating.get_untracked() {
                        // Guided calibration: accumulate the range of the WORKING side.
                        // For paired exercises joint_angle may lock onto the stationary
                        // arm (higher keypoint confidence), which yields a garbage
                        // narrow range; instead follow the side with more cumulative
                        // motion — the same idea the paired counting uses.
                        let angle = if def.pair {
                            let prev_calib_side = calib_side;
                            let (l_raw, r_raw) = joint_angles_both(def, &kps);
                            let prev_l = left_ema.value();
                            let prev_r = right_ema.value();
                            let l_sm = l_raw.map(|a| left_ema.update(a));
                            let r_sm = r_raw.map(|a| right_ema.update(a));
                            if let (Some(l), Some(p)) = (l_sm, prev_l) {
                                calib_cum[0] += (l - p).abs();
                            }
                            if let (Some(r), Some(p)) = (r_sm, prev_r) {
                                calib_cum[1] += (r - p).abs();
                            }
                            if calib_cum[0] > calib_cum[1] {
                                calib_side = Some(Side::Left);
                            } else if calib_cum[1] > calib_cum[0] {
                                calib_side = Some(Side::Right);
                            }
                            // The working side switched mid-calibration: the
                            // samples of the other arm would pollute the
                            // range — restart the collection on the new side.
                            if calib_side != prev_calib_side && calib_side.is_some() {
                                calib_min = f32::MAX;
                                calib_max = f32::MIN;
                                calib_cum = [0.0; 2];
                                calib_angles.clear();
                                calib_samples.set(Vec::new());
                                cycle.reset();
                                calib_reps.set(0);
                            }
                            match calib_side {
                                Some(Side::Left) => l_sm,
                                Some(Side::Right) => r_sm,
                                None => None,
                            }
                        } else {
                            let (angle, side) = joint_angle_locked(def, &kps, locked_side);
                            locked_side = side;
                            angle.map(|a| angle_ema.update(a))
                        };
                        if let Some(angle) = angle {
                            miss_streak = 0;
                            calib_min = calib_min.min(angle);
                            calib_max = calib_max.max(angle);
                            calib_range.set(Some((calib_min, calib_max)));
                            live_angle.set(Some(angle));
                            calib_angles.push(angle);
                            calib_samples.set(calib_angles.clone());
                            if cycle.update(angle) {
                                calib_reps.set(cycle.reps());
                                if cycle.reps() >= CALIB_REPS_NEEDED {
                                    let margin = clamp_calib_margin(calib_margin.get_untracked());
                                    // Percentiles + reachability guard: transient
                                    // keypoint dips must not strand the thresholds
                                    // in unreachable gaps.
                                    let (down, up) = calibrate_thresholds(&calib_angles, margin);
                                    down_thr.set(down);
                                    up_thr.set(up);
                                    calib_margin.set(margin);
                                    let saved = ipc::call::<_, PoseConfigView>(
                                        "save_pose_config",
                                        &serde_json::json!({
                                            "args": PoseConfigArgs {
                                                exercise_id: exercise_id.clone(),
                                                down_threshold: down,
                                                up_threshold: up,
                                                calib_margin: margin,
                                            }
                                        }),
                                    )
                                    .await;
                                    match saved {
                                        Ok(_) => {
                                            info.set("Калибровка сохранена (3 повторения)".into())
                                        }
                                        Err(e) => {
                                            error_msg.set(format!("сохранение калибровки: {e}"))
                                        }
                                    }
                                    calibrating.set(false);
                                    was_calibrating = false;
                                    cycle.reset();
                                    detector.restart();
                                    reps.set(0);
                                }
                            }
                        }
                    } else if calib_countdown.get_untracked() > 0 {
                        // Countdown before calibration: the user is getting ready, no counting.
                    } else if def.pair {
                        // Paired: the active side by motion, the count accumulates.
                        let (l_raw, r_raw) = joint_angles_both(def, &kps);
                        // Previous smoothed values feed the motion comparison, so
                        // read them before the filters advance.
                        let prev_l = left_ema.value();
                        let prev_r = right_ema.value();
                        // A side with no keypoints stays None — the filter only
                        // advances when there is data.
                        let l_sm = l_raw.map(|a| left_ema.update(a));
                        let r_sm = r_raw.map(|a| right_ema.update(a));
                        let active = active_side(l_sm, r_sm, prev_l, prev_r, MIN_MOTION);
                        // Person out of frame (both sides' keypoints lost):
                        // drop the stale detector/EMA state after a short grace
                        // so it cannot complete a phantom rep on return.
                        // Note: "both arms still" keeps the smoothed values
                        // (Some) and does NOT trip the miss counter.
                        if l_sm.is_none() && r_sm.is_none() {
                            miss_streak += 1;
                            if miss_streak >= NO_POSE_GRACE_FRAMES {
                                detector.reset();
                                left_ema.reset();
                                right_ema.reset();
                                last_side = None;
                                if let Some(ctx) = ctx2d(&canvas) {
                                    ctx.clear_rect(
                                        0.0,
                                        0.0,
                                        canvas.width() as f64,
                                        canvas.height() as f64,
                                    );
                                }
                            }
                        } else {
                            miss_streak = 0;
                        }
                        if let Some(side) = active {
                            if Some(side) != last_side {
                                detector.reset(); // other arm: reset the phase, the count keeps accumulating
                                last_side = Some(side);
                            }
                            let angle = if side == Side::Left {
                                l_sm.unwrap_or(0.0)
                            } else {
                                r_sm.unwrap_or(0.0)
                            };
                            live_angle.set(Some(angle));
                            // Per-frame signal reads are untracked only: no subscription is
                            // needed here (the loop polls them anyway),
                            // and get() pays for the reactive machinery on every frame.
                            let rs = reset_seq.get_untracked();
                            if rs != last_reset {
                                detector.restart();
                                last_reset = rs;
                                // The stale auto-save timer must not fire on the
                                // new set (see the AUTO_SAVE_MS block below).
                                last_rep_count = 0;
                                last_rep_time = js_now();
                            }
                            detector
                                .set_thresholds(down_thr.get_untracked(), up_thr.get_untracked());
                            if let Some((dist, scale)) = gate_measurement(def, &kps, side) {
                                detector.feed_gate(dist, scale);
                            }
                            let now = js_now();
                            let before = detector.reps();
                            detector.update(angle, now as u64);
                            let after = detector.reps();
                            if after > before {
                                rep_pulse.update(|c| *c += 1);
                            }
                            reps.set(after);
                            phase.set(detector.phase());
                        }
                    } else {
                        // Non-paired: angle of the locked side.
                        let (angle, side) = joint_angle_locked(def, &kps, locked_side);
                        locked_side = side;
                        if let Some(angle) = angle {
                            miss_streak = 0;
                            let smooth = angle_ema.update(angle);
                            live_angle.set(Some(smooth));
                            let rs = reset_seq.get_untracked();
                            if rs != last_reset {
                                detector.restart();
                                last_reset = rs;
                                last_rep_count = 0;
                                last_rep_time = js_now();
                            }
                            detector
                                .set_thresholds(down_thr.get_untracked(), up_thr.get_untracked());
                            if let Some(s) = side
                                && let Some((dist, scale)) = gate_measurement(def, &kps, s)
                            {
                                detector.feed_gate(dist, scale);
                            }
                            let now = js_now();
                            let before = detector.reps();
                            detector.update(smooth, now as u64);
                            let after = detector.reps();
                            if after > before {
                                rep_pulse.update(|c| *c += 1);
                            }
                            reps.set(after);
                            phase.set(detector.phase());
                        } else {
                            // Joint keypoints lost (person out of frame): drop
                            // the stale state after a short grace — otherwise a
                            // stale phase/EMA/gate distance can complete a
                            // phantom rep when the person returns.
                            miss_streak += 1;
                            if miss_streak >= NO_POSE_GRACE_FRAMES {
                                detector.reset();
                                angle_ema.reset();
                                locked_side = None;
                                if let Some(ctx) = ctx2d(&canvas) {
                                    ctx.clear_rect(
                                        0.0,
                                        0.0,
                                        canvas.width() as f64,
                                        canvas.height() as f64,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                web_sys::console::error_1(&JsValue::from_str(&format!("pose_frame: {e}")));
                // short failures are tolerated, but we give up on a persistent error
                if err_count >= 20 {
                    status.set(Status::Error);
                    error_msg.set(e);
                    break;
                }
            }
        }

        // Set auto-save: 5 seconds without new reps →
        // a draft set in the DB and a new set starts (the count resets).
        if !calibrating.get_untracked() && calib_countdown.get_untracked() == 0 {
            let cur = detector.reps();
            let t = js_now();
            if cur > last_rep_count {
                last_rep_count = cur;
                last_rep_time = t;
            } else if cur > 0 && t - last_rep_time >= AUTO_SAVE_MS {
                let reps_to_save = cur as u16;
                let ex = exercise_id.clone();
                detector.restart();
                last_rep_count = 0;
                last_rep_time = t;
                reps.set(0);
                sets_saved.update(|c| *c += 1);
                spawn_local(async move {
                    if let Err(e) = ipc::call::<_, SetDraftView>(
                        "save_set_draft",
                        &serde_json::json!({
                            "args": SaveSetDraftArgs {
                                exercise_id: ex,
                                reps: reps_to_save,
                            }
                        }),
                    )
                    .await
                    {
                        web_sys::console::error_1(&format!("save_set_draft: {e}").into());
                    }
                });
            }
        }

        inferences += 1;
        let now = js_now();
        if now - fps_ts >= 1000.0 {
            fps.set(inferences);
            inferences = 0;
            fps_ts = now;
        }
    }

    // Persist the set that was still in progress: reps counted since the last
    // auto-save would otherwise be lost when the session ends (the user can
    // press "Закончить упражнение" right after the last rep, before the
    // 5-second auto-save fires).
    let pending = detector.reps();
    if pending > 0 && !calibrating.get_untracked() && calib_countdown.get_untracked() == 0 {
        let ex = exercise_id.clone();
        if let Err(e) = ipc::call::<_, SetDraftView>(
            "save_set_draft",
            &serde_json::json!({
                "args": SaveSetDraftArgs {
                    exercise_id: ex,
                    reps: pending as u16,
                },
            }),
        )
        .await
        {
            web_sys::console::error_1(&format!("save_set_draft (final): {e}").into());
        }
    }

    // Do not overwrite the error: the user must see it.
    if status.get() != Status::Error {
        status.set(Status::Idle);
    }
    running.set(false);
    calibrating.set(false);
    task_alive.set(false);
}
