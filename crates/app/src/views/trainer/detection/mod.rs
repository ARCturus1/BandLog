//! Detection loop: frame capture → IPC `pose_frame` → skeleton + shape
//! measurement + rep counter + guided calibration + auto-save of draft sets.
//!
//! Extracted from `TrainerView` into a helper: the component only wires up
//! signals and spawns the task, while all the loop logic lives here. The pure
//! helpers (timing, debug formatting, calibration session) live in `support`.

mod calib;
mod commit;
mod counting;
mod reset;
mod signals;
mod support;

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement, MediaStream};

use bandlog_core::filters::{DEFAULT_CONFIRM_MS, Ema};
use bandlog_core::model::{SaveSetDraftArgs, SetDraftView, TrainerExerciseView};
use bandlog_core::shape::{AxisViewGuard, CycleConfig, CycleCounter, Side, StrokeConfig};

use super::camera::{
    KeyPoint, PoseFrameArgs, capture_jpeg_b64, ctx2d, draw_skeleton, js_now, next_frame,
    open_camera, wait_video_ready,
};
use super::catalog::{all_keypoints_visible, body_scale, torso_openness};
use super::enums::Status;
use crate::ipc;

// Pure helpers and tuning constants live in `support` (kept testable without a
// camera); the two items the TrainerView needs are re-exported.
use calib::{CalibReadCtx, read_calibration_frame};
use commit::{CalibrationCommit, commit_calibration};
use counting::{CountFrameCtx, CountState, count_frame};
use reset::{CalibMirrors, reset_calibration_session};
use support::{
    AUTO_SAVE_MS, BOTTOM_TIMEOUT_MS, CalibSession, DiagLog, MIN_INFER_INTERVAL_MS, timing_ema,
};
pub use support::{CALIB_MAX_CLOSE_FRAC, CALIB_MAX_TRUNC_FRAC, CALIB_REPS_NEEDED};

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
    exercise: TrainerExerciseView,
    task_alive: RwSignal<bool>,
) {
    let LoopSignals {
        running,
        stream_sig,
        status,
        error_msg,
        reps,
        phase,
        live_stroke,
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
        motion_axis,
        static_band,
        form_hint,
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

    let shape = &exercise.shape;
    // 3. Loop: frame capture → IPC pose_frame → skeleton + counter.
    let mut count_state = CountState::new(
        StrokeConfig {
            down_threshold: down_thr.get_untracked(),
            up_threshold: up_thr.get_untracked(),
            bottom_timeout_ms: BOTTOM_TIMEOUT_MS,
            // Single-frame detector jitter must not flip the phase (see filters).
            confirm_ms: DEFAULT_CONFIRM_MS,
            // Which stroke transition completes the rep — from the shape.
            count_at: shape.count_at,
        },
        shape.pair,
    );
    // A cycle only counts once the observed amplitude reaches the shape's
    // minimum: with the default 0.25, shallow/drift turns finished the
    // calibration early and the commit then rejected it for amplitude <
    // `min_amplitude`, leaving stale thresholds in place.
    let mut cycle = CycleCounter::with_config(CycleConfig {
        min_amplitude: shape.defaults.min_amplitude,
        ..CycleConfig::default()
    });
    // Guided-calibration session state (range, samples, extremes, deviations,
    // quality shares, working side) — lives in `CalibSession` (see support.rs).
    let mut calib = CalibSession::new(shape.statics.len());
    // Start of the current pose-loss streak (see NO_POSE_GRACE_MS).
    let mut miss_streak: Option<u64> = None;
    // Consecutive frames with a violated static condition — blocks the count
    // only once confirmed (see the counting `feed`).
    let mut statics_streak: Option<u64> = None;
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
    // Stroke smoothing lives in `filters::Ema`; one instance for the exercise
    // stroke (calibration and non-paired counting share it).
    let mut stroke_ema = Ema::new_default();
    // Set auto-save: the last rep count and the time it grew.
    let mut last_rep_count: u32 = 0;
    let mut last_rep_time = js_now();
    // Paired exercises: per-side smoothing + the decaying per-side motion
    // level that decides which limb the readouts follow.
    let mut left_ema = Ema::new_default();
    let mut right_ema = Ema::new_default();
    let mut side_motion_l = 0.0f32;
    let mut side_motion_r = 0.0f32;
    // Diagnostic log: per-frame signals + events, buffered and flushed to the
    // backend (trainer_log.txt) and the console about once a second.
    let mut diag_log = DiagLog::new(js_now());
    // Pipeline timings (ms) as EMAs: capture and the IPC round trip.
    let mut cap_ms_ema = 0.0f64;
    let mut ipc_ms_ema = 0.0f64;
    // Camera-on-body-axis guard: geometric detection of the head/feet-on view.
    let mut axis_view = AxisViewGuard::new();
    // Non-paired exercises: the side the stroke is tracked on. It stays locked
    // while visible so a confidence flip cannot make the measurement jump.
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
            count_state.reset();
            stroke_ema.reset();
            left_ema.reset();
            right_ema.reset();
            axis_view.reset();
            locked_side = None;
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
            stroke_ema.reset();
            left_ema.reset();
            right_ema.reset();
            axis_view.reset();
            view_warning.set(false);
            side_motion_l = 0.0;
            side_motion_r = 0.0;
            count_state.reset();
            locked_side = None;
            reset_calibration_session(&mut cycle, &mut calib, &mirrors, &mut miss_streak);
            continue;
        }

        let ct = video.current_time();
        if ct == last_video_time {
            continue; // no new frame
        }
        last_video_time = ct;

        // Throttle: capturing and encoding a frame costs more than the interval
        // to the next inference, so we skip the frame instead of processing it.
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
                // Body scale surfaced as `gs` in the state line (diagnostic).
                let gs_dbg = body_scale(&kps)
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_else(|| "—".to_string());
                if kps.is_empty() {
                    count_state.reset();
                    stroke_ema.reset();
                    left_ema.reset();
                    right_ema.reset();
                    axis_view.reset();
                    view_warning.set(false);
                    locked_side = None;
                    side_motion_l = 0.0;
                    side_motion_r = 0.0;
                    reset_calibration_session(&mut cycle, &mut calib, &mirrors, &mut miss_streak);
                    if let Some(ctx) = ctx2d(&canvas) {
                        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
                    }
                } else {
                    draw_skeleton(&canvas, &video, &kps);

                    // Camera-on-body-axis warning: feed the geometric guard with
                    // the torso openness every frame and mirror its state to
                    // the UI.
                    let warned = axis_view.update(torso_openness(&kps), js_now() as u64);
                    if warned != view_warning.get_untracked() {
                        view_warning.set(warned);
                        if warned {
                            diag_log.push(format!(
                                "t={:.1} VIEW warning: camera on body axis — measurement unreliable, move the camera to the side\n",
                                js_now() / 1000.0
                            ));
                        }
                    }

                    // Calibration transition: reset the counter when it starts.
                    let cal = calibrating.get_untracked();
                    if cal != was_calibrating {
                        if cal {
                            // Reps counted before the calibration must not be
                            // lost: persist them as a draft now.
                            let pending = count_state.reps();
                            if pending > 0 {
                                let ex = exercise.id.clone();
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
                            count_state.restart();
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
                        stroke_ema.reset();
                        left_ema.reset();
                        right_ema.reset();
                        was_calibrating = cal;
                    }

                    if calibrating.get_untracked() {
                        // Guided calibration: accumulate the stroke range of the
                        // WORKING side, the displacement extremes (motion
                        // vector) and the static deviations (zone band).
                        let cal_axis = motion_axis.get_untracked();
                        let cal_band = static_band.get_untracked();
                        let reading = read_calibration_frame(&mut CalibReadCtx {
                            shape,
                            kps: &kps,
                            calib: &mut calib,
                            left_ema: &mut left_ema,
                            right_ema: &mut right_ema,
                            locked_side: &mut locked_side,
                            cycle: &mut cycle,
                            mirrors: &mirrors,
                            miss_streak: &mut miss_streak,
                            calibrated_axis: cal_axis,
                            static_band: cal_band,
                            dbg_pair,
                            calib_trunc_frac,
                            calib_close_frac,
                        });
                        if let Some(raw) = reading.stroke {
                            miss_streak = None;
                            // Bad calibration sessions are rejected by the
                            // truncation/too-close gates at commit time.
                            {
                                // Non-paired readings are raw here; paired
                                // readings are already smoothed by the side
                                // filters.
                                let stroke = if shape.pair {
                                    raw
                                } else {
                                    stroke_ema.update(raw)
                                };
                                calib.push(stroke, reading.disp, &reading.devs, reading.scale);
                                calib_range.set(Some(calib.range()));
                                live_stroke.set(Some(stroke));
                                // The sample buffer is bounded inside
                                // `CalibSession` (drained in chunks); the UI
                                // mirror gets a snapshot.
                                calib_samples.set(calib.strokes().to_vec());
                                if cycle.update(stroke, js_now() as u64) {
                                    calib_reps.set(cycle.reps());
                                    if cycle.reps() >= CALIB_REPS_NEEDED {
                                        commit_calibration(&mut CalibrationCommit {
                                            shape,
                                            exercise_id: &exercise.id,
                                            calib: &calib,
                                            locked_side,
                                            cycle: &mut cycle,
                                            state: &mut count_state,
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
                                        // The commit ends the session on
                                        // success/reject and keeps it active on
                                        // an IPC error; resync the tracker.
                                        was_calibrating = calibrating.get_untracked();
                                    }
                                }
                            }
                        }
                    } else if calib_countdown.get_untracked() > 0
                        || countdown_active.get_untracked()
                    {
                        // Readiness/countdown active: the session has not
                        // started — no counting.
                    } else {
                        count_frame(
                            &mut CountFrameCtx {
                                shape,
                                kps: &kps,
                                stroke_ema: &mut stroke_ema,
                                left_ema: &mut left_ema,
                                right_ema: &mut right_ema,
                                side_motion_l: &mut side_motion_l,
                                side_motion_r: &mut side_motion_r,
                                miss_streak: &mut miss_streak,
                                statics_streak: &mut statics_streak,
                                locked_side: &mut locked_side,
                                last_reset: &mut last_reset,
                                last_rep_count: &mut last_rep_count,
                                last_rep_time: &mut last_rep_time,
                                cycle: &mut cycle,
                                calib: &mut calib,
                                diag_log: &mut diag_log,
                                canvas: &canvas,
                                mirrors: &mirrors,
                                gs_dbg: &gs_dbg,
                                cap_ms_ema,
                                ipc_ms_ema,
                                calibrated_axis: motion_axis.get_untracked(),
                                static_band: static_band.get_untracked(),
                                reps,
                                phase,
                                live_stroke,
                                rep_pulse,
                                down_thr,
                                up_thr,
                                stroke_offset,
                                dbg_pair,
                                form_hint,
                                calibrating,
                                reset_seq,
                            },
                            &mut count_state,
                        );
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                count_state.break_confirmation();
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

        // Set auto-save: 5 seconds without new reps → a draft set in the DB
        // and a new set starts (the count resets).
        if !calibrating.get_untracked()
            && calib_countdown.get_untracked() == 0
            && !countdown_active.get_untracked()
        {
            let cur = count_state.reps();
            let t = js_now();
            if cur > last_rep_count {
                last_rep_count = cur;
                last_rep_time = t;
            } else if cur > 0 && t - last_rep_time >= AUTO_SAVE_MS {
                let reps_to_save = cur as u16;
                // The count zeroing here is the set auto-save, NOT a lost
                // repetition — log it so the diagnostic line is not mistaken
                // for a silent counter reset.
                diag_log.push(format!(
                    "t={:.1} AUTO-SAVE {} reps — set draft saved, counter reset\n",
                    t / 1000.0,
                    reps_to_save
                ));
                let ex = exercise.id.clone();
                count_state.restart();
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
    // auto-save would otherwise be lost when the session ends.
    let pending = count_state.reps();
    if pending > 0 && !calibrating.get_untracked() && calib_countdown.get_untracked() == 0 {
        let ex = exercise.id.clone();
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
