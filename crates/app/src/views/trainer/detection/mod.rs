//! Detection loop: frame capture → IPC `pose_frame` → skeleton + rep counter
//! + guided calibration + auto-save of draft sets.
//!
//! Extracted from `TrainerView` into a helper: the component only wires up signals and
//! spawns the task, while all the loop logic lives here. The pure helpers
//! (timing, debug formatting, calibration amplitude rules) live in `support`.

mod angle;
mod commit;
mod counting;
mod reset;
mod signals;
mod support;

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement, MediaStream};

use bandlog_core::filters::{DEFAULT_CONFIRM_FRAMES, Ema};
use bandlog_core::model::{SaveSetDraftArgs, SetDraftView};
use bandlog_core::rep_counter::{
    ApproachGuard, AxisViewGuard, CycleCounter, RepConfig, RepDetector, Side, VectorGate,
};

use super::camera::{
    KeyPoint, PoseFrameArgs, capture_jpeg_b64, ctx2d, draw_skeleton, js_now, next_frame,
    open_camera, wait_video_ready,
};
use super::catalog::{all_keypoints_visible, body_scale, exercise_def, torso_openness};
use super::enums::Status;
use crate::ipc;

// Pure helpers and tuning constants live in `support` (kept testable without a
// camera); the two items the TrainerView needs are re-exported.
use angle::{AngleReadCtx, read_calibration_angle};
use commit::{CalibrationCommit, commit_calibration};
use counting::{CountFrameCtx, count_frame};
use reset::{CalibMirrors, reset_calibration_session};
use support::{
    AUTO_SAVE_MS, CalibSession, DiagLog, MIN_INFER_INTERVAL_MS, approach_guard_enabled, timing_ema,
};
pub use support::{
    CALIB_MAX_CLOSE_FRAC, CALIB_MAX_TRUNC_FRAC, CALIB_REPS_NEEDED, calibration_min_amplitude,
};

pub use signals::LoopSignals;

/// Mirror a flushed diagnostic chunk into the console and the capped UI signal
/// (the backend IPC write stays with the caller).
fn mirror_log_chunk(chunk: &str, log_lines: RwSignal<Vec<String>>) {
    web_sys::console::log_1(&JsValue::from_str(&format!("[bandlog-trainer] {chunk}")));
    log_lines.update(|lines| {
        lines.extend(chunk.lines().map(String::from));
        const MAX_LOG_LINES: usize = 2000;
        if lines.len() > MAX_LOG_LINES {
            let excess = lines.len() - MAX_LOG_LINES;
            lines.drain(..excess);
        }
    });
}

/// Tear down the current camera stream and open a new one for `facing_front`.
/// Returns `Err` (having set `error_msg`) when the camera cannot be opened;
/// the caller then skips the frame. On success the caller owns resetting the
/// detection state (EMAs, guards, calibration) before the next frame.
async fn rebuild_camera_stream(
    stream_sig: RwSignal<Option<JsValue>>,
    video: &HtmlVideoElement,
    error_msg: RwSignal<String>,
    running: RwSignal<bool>,
    facing_front: RwSignal<bool>,
) -> Result<(), String> {
    // Stop the old stream's tracks so the device is released.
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
            return Err("камера недоступна".into());
        }
    };
    video.set_src_object(Some(&new_stream));
    if let Err(e) = video.play() {
        error_msg.set(format!("play(): {e:?}"));
    }
    stream_sig.set(Some(new_stream.unchecked_ref::<JsValue>().clone()));
    wait_video_ready(video, running).await;
    Ok(())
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
        calib_finishing,
        calib_reps,
        calib_range,
        calib_samples,
        calib_trunc_frac,
        calib_close_frac,
        dbg_pair,
        log_lines,
        calib_countdown,
        pose_ready,
        countdown_active,
        down_thr,
        up_thr,
        calib_margin,
        stroke_offset,
        reset_seq,
        sets_saved,
        rep_pulse,
        info,
        facing_front,
        flip_seq,
        view_warning,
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
    let use_approach_guard = approach_guard_enabled(def);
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
    if let Some(gate) = def.gate {
        detector.set_gate(VectorGate::new(gate.anchor, gate.ratio));
    }
    let mut cycle = CycleCounter::new();
    // Guided-calibration session state (range, samples, quality shares,
    // working side) — lives in `CalibSession` (see support.rs).
    let mut calib = CalibSession::new();
    // Consecutive frames without a usable angle (see NO_POSE_GRACE_FRAMES).
    let mut miss_streak = 0u32;
    let mirrors = CalibMirrors {
        samples: calib_samples,
        range: calib_range,
        reps: calib_reps,
        trunc_frac: calib_trunc_frac,
        close_frac: calib_close_frac,
    };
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
    // Decaying "recent motion level" per side (EMA of the per-frame smoothed
    // angle change) — feeds the paired sticky side lock so a working arm's
    // brief pauses do not let the resting arm's jitter flip the side.
    let mut side_motion_l = 0.0f32;
    let mut side_motion_r = 0.0f32;
    // Diagnostic log: per-frame signals + events, buffered and flushed to the
    // backend (trainer_log.txt) and the console about once a second. Lets a
    // whole session (e.g. 10 reps one arm then 10 the other) be analysed
    // afterwards without photographing the screen mid-rep. Buffering and
    // flush timing live in `DiagLog` (see support.rs).
    let mut diag_log = DiagLog::new(js_now());
    // Pipeline timings (ms) as EMAs: capture (canvas draw + JPEG encode) and
    // the IPC round trip (base64 in, backend decode + inference out). Shows on
    // a slow device which stage owns the frame budget before we optimise it.
    let mut cap_ms_ema = 0.0f64;
    let mut ipc_ms_ema = 0.0f64;
    // Approach guard: bone-length stability decides whether the angle is
    // usable — a repetition does not change the apparent bone length, walking
    // toward/away from the camera does (see `ApproachGuard`).
    let mut approach = ApproachGuard::new();
    // Camera-on-body-axis guard: geometric detection of the head/feet-on view,
    // where the joint angle is measured parallel to the limb's swing and no
    // longer reflects the movement (see `AxisViewGuard`).
    let mut axis_view = AxisViewGuard::new();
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

        // A save in flight owns the sample set: do not let the loop mutate it
        // underneath the manual callback or the auto-save IPC request.
        if calib_finishing.get_untracked() {
            continue;
        }

        // Reset/model/exercise changes invalidate all geometry and calibration
        // state in one place, including the calibration-only paths.
        let rs = reset_seq.get_untracked();
        if rs != last_reset {
            last_reset = rs;
            detector.reset();
            angle_ema.reset();
            left_ema.reset();
            right_ema.reset();
            approach.reset();
            axis_view.reset();
            locked_side = None;
            last_side = None;
            side_motion_l = 0.0;
            side_motion_r = 0.0;
            reset_calibration_session(&mut cycle, &mut calib, &mirrors, &mut miss_streak);
            last_rep_count = 0;
            last_rep_time = js_now();
        }

        // Camera switch: rebuild the stream when facing changes.
        if flip_seq.get_untracked() != last_flip {
            last_flip = flip_seq.get_untracked();
            if rebuild_camera_stream(stream_sig, &video, error_msg, running, facing_front)
                .await
                .is_err()
            {
                continue;
            }
            last_video_time = -1.0;
            angle_ema.reset();
            left_ema.reset();
            right_ema.reset();
            approach.reset();
            axis_view.reset();
            view_warning.set(false);
            last_side = None;
            side_motion_l = 0.0;
            side_motion_r = 0.0;
            // The gate's armed distance is in old camera geometry — re-arm.
            detector.reset();
            locked_side = None;
            reset_calibration_session(&mut cycle, &mut calib, &mirrors, &mut miss_streak);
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

        let t_cap0 = js_now();
        let Some(b64) = capture_jpeg_b64(&video, &capture) else {
            continue;
        };
        cap_ms_ema = timing_ema(cap_ms_ema, js_now() - t_cap0);
        let t_ipc0 = js_now();
        match ipc::call::<PoseFrameArgs, Vec<KeyPoint>>("pose_frame", &PoseFrameArgs { image: b64 })
            .await
        {
            Ok(kps) => {
                err_count = 0;
                // Readiness gate for the pre-session countdown: all 17 keypoints
                // visible means the user is far enough back for the whole body.
                pose_ready.set(all_keypoints_visible(&kps));
                // Invariant body scale for the approach guard (see `body_scale`);
                // also surfaced as `gs` in the state line to verify stability.
                let guard_scale_now = body_scale(&kps);
                let gs_dbg = guard_scale_now
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_else(|| "—".to_string());
                if kps.is_empty() {
                    detector.reset();
                    angle_ema.reset();
                    left_ema.reset();
                    right_ema.reset();
                    approach.reset();
                    axis_view.reset();
                    view_warning.set(false);
                    locked_side = None;
                    last_side = None;
                    side_motion_l = 0.0;
                    side_motion_r = 0.0;
                    reset_calibration_session(&mut cycle, &mut calib, &mirrors, &mut miss_streak);
                    if let Some(ctx) = ctx2d(&canvas) {
                        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
                    }
                } else {
                    draw_skeleton(&canvas, &video, &kps);

                    // Camera-on-body-axis warning: feed the geometric guard with
                    // the torso openness every frame and mirror its state to the
                    // UI. In the head/feet-on view the torso foreshortens toward
                    // the camera while the shoulder line spans the frame, so the
                    // 2D joint angle stops reflecting the movement.
                    let warned = axis_view.update(torso_openness(&kps));
                    if warned != view_warning.get_untracked() {
                        view_warning.set(warned);
                        if warned {
                            diag_log.push(format!(
                                "t={:.1} VIEW warning: camera on body axis — joint angle unreliable, move the camera to the side\n",
                                js_now() / 1000.0
                            ));
                        }
                    }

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
                            reset_calibration_session(
                                &mut cycle,
                                &mut calib,
                                &mirrors,
                                &mut miss_streak,
                            );
                        }
                        angle_ema.reset();
                        left_ema.reset();
                        right_ema.reset();
                        approach.reset();
                        was_calibrating = cal;
                    }

                    if calibrating.get_untracked() {
                        // Guided calibration: accumulate the range of the WORKING side.
                        // For paired exercises joint_angle may lock onto the stationary
                        // arm (higher keypoint confidence), which yields a garbage
                        // narrow range; instead follow the side with more cumulative
                        // motion — the same idea the paired counting uses.
                        let (angle, calib_scale) = read_calibration_angle(&mut AngleReadCtx {
                            def,
                            kps: &kps,
                            calib: &mut calib,
                            left_ema: &mut left_ema,
                            right_ema: &mut right_ema,
                            approach: &mut approach,
                            locked_side: &mut locked_side,
                            cycle: &mut cycle,
                            mirrors: &mirrors,
                            miss_streak: &mut miss_streak,
                            dbg_pair,
                            calib_trunc_frac,
                            calib_close_frac,
                        });
                        if let Some(angle) = angle {
                            miss_streak = 0;
                            // For knee exercises the body scale changes with the
                            // movement itself, so it cannot decide whether this is
                            // a valid sample. Collect every valid angle; the
                            // truncation/too-close gates still reject bad sessions.
                            // Elbow calibration retains the approach guard.
                            let stable = if use_approach_guard {
                                calib_scale.is_some_and(|s| approach.update(s))
                            } else {
                                true
                            };
                            if stable {
                                // Non-paired readings are raw here; smooth only
                                // after the drift check. Paired readings are
                                // already smoothed by the side filters.
                                let angle = if def.pair {
                                    angle
                                } else {
                                    angle_ema.update(angle)
                                };
                                calib.push_angle(angle);
                                calib_range.set(Some(calib.range()));
                                live_angle.set(Some(angle));
                                // The sample buffer is bounded inside
                                // `CalibSession` (drained in chunks); the UI
                                // mirror gets a snapshot.
                                calib_samples.set(calib.samples().to_vec());
                                if cycle.update(angle) {
                                    calib_reps.set(cycle.reps());
                                    if cycle.reps() >= CALIB_REPS_NEEDED {
                                        commit_calibration(&mut CalibrationCommit {
                                            def,
                                            exercise_id: &exercise_id,
                                            calib: &calib,
                                            locked_side,
                                            cycle: &mut cycle,
                                            detector: &mut detector,
                                            diag_log: &mut diag_log,
                                            calib_finishing,
                                            calibrating,
                                            reps,
                                            down_thr,
                                            up_thr,
                                            calib_margin,
                                            info,
                                            error_msg,
                                        })
                                        .await;
                                        // The commit ends the session on success/reject and
                                        // keeps it active on an IPC error; resync the
                                        // transition tracker from the actual state.
                                        was_calibrating = calibrating.get_untracked();
                                    }
                                }
                            }
                        }
                    } else if calib_countdown.get_untracked() > 0
                        || countdown_active.get_untracked()
                    {
                        // Readiness/countdown active: the user is getting ready,
                        // the session has not started — no counting.
                    } else {
                        count_frame(&mut CountFrameCtx {
                            def,
                            kps: &kps,
                            detector: &mut detector,
                            angle_ema: &mut angle_ema,
                            left_ema: &mut left_ema,
                            right_ema: &mut right_ema,
                            approach: &mut approach,
                            last_side: &mut last_side,
                            side_motion_l: &mut side_motion_l,
                            side_motion_r: &mut side_motion_r,
                            miss_streak: &mut miss_streak,
                            locked_side: &mut locked_side,
                            last_reset: &mut last_reset,
                            last_rep_count: &mut last_rep_count,
                            last_rep_time: &mut last_rep_time,
                            cycle: &mut cycle,
                            calib: &mut calib,
                            diag_log: &mut diag_log,
                            canvas: &canvas,
                            mirrors: &mirrors,
                            guard_scale_now,
                            gs_dbg: &gs_dbg,
                            cap_ms_ema,
                            ipc_ms_ema,
                            use_approach_guard,
                            reps,
                            phase,
                            live_angle,
                            rep_pulse,
                            down_thr,
                            up_thr,
                            stroke_offset,
                            dbg_pair,
                            calibrating,
                            reset_seq,
                        });
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                detector.break_confirmation();
                detector.invalidate_gate();
                web_sys::console::error_1(&JsValue::from_str(&format!("pose_frame: {e}")));
                // short failures are tolerated, but we give up on a persistent error
                if err_count >= 20 {
                    status.set(Status::Error);
                    error_msg.set(e.to_string());
                    break;
                }
            }
        }
        ipc_ms_ema = timing_ema(ipc_ms_ema, js_now() - t_ipc0);

        // Set auto-save: 5 seconds without new reps →
        // a draft set in the DB and a new set starts (the count resets).
        if !calibrating.get_untracked()
            && calib_countdown.get_untracked() == 0
            && !countdown_active.get_untracked()
        {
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

        // Flush the diagnostic log about once a second (backend file + console).
        let t_flush = js_now();
        if diag_log.flush_due(t_flush) {
            let chunk = diag_log.drain_chunk(t_flush);
            mirror_log_chunk(&chunk, log_lines);
            // Best-effort: diagnostics must never break the detection loop.
            let _ = ipc::call::<_, ()>("trainer_log", &serde_json::json!({ "text": chunk })).await;
        }

        inferences += 1;
        let now = js_now();
        if now - fps_ts >= 1000.0 {
            fps.set(inferences);
            inferences = 0;
            fps_ts = now;
        }
    }

    // Final diagnostic-log flush (the loop has ended).
    if let Some(chunk) = diag_log.drain_final() {
        mirror_log_chunk(&chunk, log_lines);
        // Best-effort: diagnostics must never break the detection loop.
        let _ = ipc::call::<_, ()>("trainer_log", &serde_json::json!({ "text": chunk })).await;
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
