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
    ApproachGuard, AxisViewGuard, CycleCounter, Phase, RepConfig, RepDetector, Side, VectorGate,
    active_side_locked, calibrate_thresholds, clamp_calib_margin, gate_ratio, robust_amplitude,
    stroke_offset_band,
};

use super::camera::{
    KeyPoint, PoseFrameArgs, capture_jpeg_b64, ctx2d, draw_skeleton, js_now, next_frame,
    open_camera, wait_video_ready,
};
use super::catalog::{
    ExerciseDef, MIN_MOTION, body_scale, exercise_def, gate_measurement, joint_angle_locked,
    joint_angles_both, side_out_of_frame, too_close, torso_openness,
};
use super::enums::{Joint, Status};
use crate::ipc;

/// How many repetitions we ask for during guided calibration.
pub const CALIB_REPS_NEEDED: u32 = 3;

/// EMA for pipeline timings: the first sample passes through so the log shows
/// a real value immediately; later ones blend 80/20 to stay stable.
fn timing_ema(prev: f64, sample: f64) -> f64 {
    if prev <= 0.0 {
        sample
    } else {
        0.8 * prev + 0.2 * sample
    }
}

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
const FRAME_LOG_INTERVAL_MS: f64 = 200.0;
const LOG_FLUSH_INTERVAL_MS: f64 = 1000.0;
const CALIB_MAX_SAMPLES: usize = 4096;
const CALIB_SAMPLE_DRAIN: usize = 256;

/// Share of the exercise's default band width (`default_up - default_down`)
/// the calibration samples must span, or the calibration repetitions were too
/// shallow to characterise the movement. A shallow session yields a narrow
/// band that the stroke offset then squeezes below anything usable (observed:
/// a 32° sample span with a 10° margin produced a 12° band, ~1.5° after the
/// offset — reps stopped counting). Scaling by the exercise keeps the bar fair
/// across exercises with different ranges.
pub const CALIB_MIN_AMP_RATIO: f32 = 0.7;

/// Floor for the minimum calibration amplitude, in degrees — exercises with a
/// narrow default band still require at least this much observed movement.
pub const CALIB_MIN_AMP_FLOOR: f32 = 15.0;

/// The approach guard needs a scale that is invariant to the exercise itself.
/// Whole-body knee movements also move/foreshorten the torso, so their projected
/// body scale can change during a valid rep and must not discard the rep or the
/// calibration samples. Elbow exercises retain the guard.
pub fn approach_guard_enabled(def: &ExerciseDef) -> bool {
    // OHP one also rotates the torso between arms; its projected body scale
    // can drift during a valid rep and must not discard the attempt.
    !matches!(def.joint, Joint::Knee) && def.id != "ex-ohp-one"
}

/// Minimum robust amplitude for calibration. Knee exercises use the absolute
/// floor: their default band is not a reliable measure of the projected angle
/// range, and a genuine deep squat may produce a smaller 2D range.
pub fn calibration_min_amplitude(def: &ExerciseDef) -> f32 {
    match def.joint {
        Joint::Knee => CALIB_MIN_AMP_FLOOR,
        Joint::Elbow => {
            let expected_width = (def.default_up - def.default_down).abs();
            CALIB_MIN_AMP_FLOOR.max(expected_width * CALIB_MIN_AMP_RATIO)
        }
    }
}

/// Consecutive frames without a usable joint angle (person out of frame, joint
/// keypoints below MIN_SCORE) before the detector state is dropped.
///
/// The pose model ALWAYS returns 17 keypoints (with scores), so the
/// "person left the frame" case is low scores, not an empty vec. Without a
/// drop, a stale phase/EMA/gate armed distance can complete a phantom rep
/// when the person returns (e.g. hand close to the anchor right away).
/// ~10 frames at the throttled rate ≈ 350 ms — far shorter than any rest.
const NO_POSE_GRACE_FRAMES: u32 = 10;

/// Calibration working-arm selection: the challenger side's cumulative motion
/// must exceed the leader's by this factor PLUS an absolute margin before the
/// side switches. Damps flips caused by the resting arm's keypoint noise.
const CALIB_SIDE_DOMINANCE: f32 = 1.3;
const CALIB_SIDE_MARGIN: f32 = 2.0;

/// Decay of the per-side "recent motion level" EMA used for the paired sticky
/// side lock. The working arm's level stays elevated through the brief pauses
/// at the movement extremes, so the resting arm's keypoint jitter cannot
/// out-dominate it and flip the side mid-rep (each flip resets the detector and
/// swallows the rep). ~0.95/frame ≈ a 0.7 s memory at the throttled rate.
const SIDE_MOTION_DECAY: f32 = 0.95;

/// One arm's debug fragment: raw→smoothed angle (degrees) and body scale.
/// `—` when the side has no usable keypoints.
fn arm_dbg(raw: &Option<(f32, f32)>, sm: Option<f32>) -> String {
    match (raw, sm) {
        (Some((a, s)), Some(sm_v)) => format!("{:.0}→{:.0}° sc{:.3}", a, sm_v, s),
        _ => "—".to_string(),
    }
}

fn side_label(side: Option<Side>) -> &'static str {
    match side {
        Some(Side::Left) => "Л",
        Some(Side::Right) => "П",
        None => "—",
    }
}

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
    /// True while a manual/auto calibration save is in flight. The detection
    /// loop pauses collection so samples cannot change under the save.
    pub calib_finishing: RwSignal<bool>,
    pub calib_reps: RwSignal<u32>,
    pub calib_range: RwSignal<Option<(f32, f32)>>,
    /// Raw smoothed angle samples of the current calibration session —
    /// mirrored to a signal so the manual "Готово" path can compute the
    /// thresholds from percentiles (same as the auto-finish).
    pub calib_samples: RwSignal<Vec<f32>>,
    /// Share of calibration frames whose working limb was truncated at the
    /// frame edge (0..1) — mirrored to a signal so the manual "Готово" path
    /// can reject a garbage calibration the same way the auto-finish does.
    pub calib_trunc_frac: RwSignal<f32>,
    /// Share of calibration frames whose body scale marked the person as too
    /// close to the camera (0..1) — mirrored to a signal for the manual path.
    pub calib_close_frac: RwSignal<f32>,
    /// Debug readout for paired exercises: both arms' raw→smoothed angle and
    /// body scale, the side the detector/calibration currently follows, and
    /// (during calibration) the per-side cumulative motion and truncation
    /// share. Surfaced in the UI to inspect which arm is being picked and
    /// whether its pose signal is sane.
    pub dbg_pair: RwSignal<String>,
    /// Rolling diagnostic log (capped) surfaced in the UI so a session can be
    /// reviewed/photographed after the fact; also written to the backend file.
    pub log_lines: RwSignal<Vec<String>>,
    pub calib_countdown: RwSignal<u8>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    /// Per-exercise calibration margin (degrees), persisted in pose_config.
    pub calib_margin: RwSignal<f32>,
    /// Manual runtime offset (fraction of the calibrated band): shifts the
    /// effective `down` threshold toward `up` so short-amplitude reps still
    /// count. Applied on top of the saved thresholds, persisted per exercise.
    pub stroke_offset: RwSignal<f32>,
    pub reset_seq: RwSignal<u32>,
    pub sets_saved: RwSignal<u32>,
    /// Incremented every time a rep is counted — drives the green-check overlay.
    pub rep_pulse: RwSignal<u32>,
    pub info: RwSignal<String>,
    pub facing_front: RwSignal<bool>,
    pub flip_seq: RwSignal<u32>,
    /// True while the camera sits on the body's long axis (head/feet-on view),
    /// where the joint angle is measured parallel to the limb's swing and stops
    /// reflecting the movement — drives the over-camera warning banner.
    pub view_warning: RwSignal<bool>,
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
    // Truncation accounting for the calibration session: how many frames had a
    // working side, and how many of those had the limb outside the frame. A
    // high out-of-frame share means the observed range is compressed (the top
    // of the movement is cut off), so the calibration must be rejected.
    let mut calib_frames = 0u32;
    let mut calib_oof = 0u32;
    // Frames whose body scale marked the person as too close to the camera
    // (the limb fills the frame → perspective-garbage angles). A high share
    // rejects the calibration the same way truncation does.
    let mut calib_close = 0u32;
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
    // Decaying "recent motion level" per side (EMA of the per-frame smoothed
    // angle change) — feeds the paired sticky side lock so a working arm's
    // brief pauses do not let the resting arm's jitter flip the side.
    let mut side_motion_l = 0.0f32;
    let mut side_motion_r = 0.0f32;
    // Diagnostic log: per-frame signals + events, buffered and flushed to the
    // backend (trainer_log.txt) and the console about once a second. Lets a
    // whole session (e.g. 10 reps one arm then 10 the other) be analysed
    // afterwards without photographing the screen mid-rep.
    let mut log_buf: Vec<String> = Vec::new();
    let mut last_flush = js_now();
    let mut last_frame_log = 0.0f64;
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

    macro_rules! reset_calibration_samples {
        () => {{
            cycle.reset();
            calib_min = f32::MAX;
            calib_max = f32::MIN;
            calib_cum = [0.0; 2];
            calib_angles.clear();
            calib_samples.set(Vec::new());
            calib_range.set(None);
            calib_frames = 0;
            calib_oof = 0;
            calib_close = 0;
            calib_reps.set(0);
            calib_trunc_frac.set(0.0);
            calib_close_frac.set(0.0);
            miss_streak = 0;
        }};
    }

    macro_rules! reset_calibration_session {
        () => {{
            reset_calibration_samples!();
            calib_side = None;
        }};
    }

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
            reset_calibration_session!();
            last_rep_count = 0;
            last_rep_time = js_now();
        }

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
            approach.reset();
            axis_view.reset();
            view_warning.set(false);
            last_side = None;
            side_motion_l = 0.0;
            side_motion_r = 0.0;
            // The gate's armed distance is in old camera geometry — re-arm.
            detector.reset();
            locked_side = None;
            reset_calibration_session!();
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
                    reset_calibration_session!();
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
                            log_buf.push(format!(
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
                            reset_calibration_session!();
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
                        let (angle, calib_scale) = if def.pair {
                            let prev_calib_side = calib_side;
                            let (l_raw, r_raw) = joint_angles_both(def, &kps);
                            let prev_l = left_ema.value();
                            let prev_r = right_ema.value();
                            let l_sm = l_raw.map(|(a, _)| left_ema.update(a));
                            let r_sm = r_raw.map(|(a, _)| right_ema.update(a));
                            if let (Some(l), Some(p)) = (l_sm, prev_l) {
                                calib_cum[0] += (l - p).abs();
                            }
                            if let (Some(r), Some(p)) = (r_sm, prev_r) {
                                calib_cum[1] += (r - p).abs();
                            }
                            // Pick the working arm by CLEAR dominance of its
                            // cumulative motion, not by a bare majority: the
                            // resting arm's keypoint noise would otherwise pick a
                            // side during the first frames (before the press
                            // starts) and collect the wrong arm's range. A near-
                            // tie keeps the current side instead of flipping (a
                            // flip resets the collected samples). The working arm
                            // sweeps a large range and quickly dominates the
                            // resting arm's noise.
                            if calib_cum[0]
                                > calib_cum[1] * CALIB_SIDE_DOMINANCE + CALIB_SIDE_MARGIN
                            {
                                calib_side = Some(Side::Left);
                            } else if calib_cum[1]
                                > calib_cum[0] * CALIB_SIDE_DOMINANCE + CALIB_SIDE_MARGIN
                            {
                                calib_side = Some(Side::Right);
                            }
                            // The working side switched mid-calibration: the
                            // samples of the other arm would pollute the
                            // range — restart the collection on the new side.
                            if calib_side != prev_calib_side && calib_side.is_some() {
                                reset_calibration_samples!();
                                left_ema.reset();
                                right_ema.reset();
                                approach.reset();
                            }
                            if let Some(s) = calib_side {
                                calib_frames += 1;
                                if side_out_of_frame(def, &kps, s) {
                                    calib_oof += 1;
                                }
                            }
                            let trunc_now = if calib_frames > 0 {
                                calib_oof as f32 / calib_frames as f32
                            } else {
                                0.0
                            };
                            dbg_pair.set(format!(
                                "Л {} | П {} | cum Л{:.0}/П{:.0} | выб: {} | обрез {:.0}%",
                                arm_dbg(&l_raw, l_sm),
                                arm_dbg(&r_raw, r_sm),
                                calib_cum[0],
                                calib_cum[1],
                                side_label(calib_side),
                                trunc_now * 100.0
                            ));
                            match calib_side {
                                Some(Side::Left) => (l_sm, l_raw.map(|(_, s)| s)),
                                Some(Side::Right) => (r_sm, r_raw.map(|(_, s)| s)),
                                None => (None, None),
                            }
                        } else {
                            let (reading, side) = joint_angle_locked(def, &kps, locked_side);
                            locked_side = side;
                            if let Some(s) = side {
                                calib_frames += 1;
                                if side_out_of_frame(def, &kps, s) {
                                    calib_oof += 1;
                                }
                            }
                            let scale = reading.map(|(_, s)| s);
                            (reading.map(|(a, _)| a), scale)
                        };
                        calib_trunc_frac.set(if calib_frames > 0 {
                            calib_oof as f32 / calib_frames as f32
                        } else {
                            0.0
                        });
                        if calib_scale.is_some_and(|sc| too_close(def, sc)) {
                            calib_close += 1;
                        }
                        calib_close_frac.set(if calib_frames > 0 {
                            calib_close as f32 / calib_frames as f32
                        } else {
                            0.0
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
                                calib_min = calib_min.min(angle);
                                calib_max = calib_max.max(angle);
                                calib_range.set(Some((calib_min, calib_max)));
                                live_angle.set(Some(angle));
                                // Bound the retained sample set. Drain in
                                // chunks rather than removing one element per
                                // frame; thresholds remain percentile-based.
                                if calib_angles.len() >= CALIB_MAX_SAMPLES {
                                    calib_angles.drain(..CALIB_SAMPLE_DRAIN);
                                }
                                calib_angles.push(angle);
                                calib_samples.set(calib_angles.clone());
                                if cycle.update(angle) {
                                    calib_reps.set(cycle.reps());
                                    if cycle.reps() >= CALIB_REPS_NEEDED {
                                        let margin =
                                            clamp_calib_margin(calib_margin.get_untracked());
                                        // Percentiles + reachability guard: transient
                                        // keypoint dips must not strand the thresholds
                                        // in unreachable gaps.
                                        let (down, up) =
                                            calibrate_thresholds(&calib_angles, margin);
                                        let mut sorted_calib = calib_angles.clone();
                                        sorted_calib.sort_by(|a, b| {
                                            a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
                                        });
                                        let cn = sorted_calib.len();
                                        let p5 = sorted_calib[(cn - 1) * 5 / 100];
                                        let p95 = sorted_calib[(cn - 1) * 95 / 100];
                                        log_buf.push(format!(
                                            "t={:.1} CALIB side {} n={} range [{:.0}°…{:.0}°] p5/p95 [{:.0}°/{:.0}°] amp {:.0}° → thr {:.0}/{:.0} margin {:.0}\n",
                                            js_now() / 1000.0,
                                            side_label(locked_side),
                                            cn,
                                            calib_min,
                                            calib_max,
                                            p5,
                                            p95,
                                            calib_max - calib_min,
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
                                        let trunc_frac = if calib_frames > 0 {
                                            calib_oof as f32 / calib_frames as f32
                                        } else {
                                            0.0
                                        };
                                        let close_frac = if calib_frames > 0 {
                                            calib_close as f32 / calib_frames as f32
                                        } else {
                                            0.0
                                        };
                                        // Robust (p5/p95) amplitude, not raw min/max:
                                        // transient keypoint strays inflate the raw range
                                        // and let a session that never held its full range
                                        // pass (observed in the field: raw 97° from stray
                                        // 70° dips over a sustained 135–164° band — robust
                                        // 29°). The thresholds are placed from these same
                                        // percentiles, so the guard now judges the range
                                        // the thresholds are actually built from.
                                        let observed_amp = robust_amplitude(&calib_angles)
                                            .unwrap_or(calib_max - calib_min);
                                        let min_amp = calibration_min_amplitude(def);
                                        let amplitude_ok = observed_amp >= min_amp;
                                        if amplitude_ok && trunc_frac <= 0.25 && close_frac <= 0.25
                                        {
                                            calib_finishing.set(true);
                                            cycle.reset();
                                            detector.restart();
                                            reps.set(0);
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
                                            calib_finishing.set(false);
                                            match saved {
                                                Ok(_) => {
                                                    down_thr.set(down);
                                                    up_thr.set(up);
                                                    calib_margin.set(margin);
                                                    calibrating.set(false);
                                                    was_calibrating = false;
                                                    info.set(format!(
                                                        "Калибровка сохранена: диапазон [{:.0}°…{:.0}°] → пороги {:.0}°/{:.0}°",
                                                        calib_min, calib_max, down, up
                                                    ));
                                                }
                                                Err(e) => {
                                                    error_msg
                                                        .set(format!("сохранение калибровки: {e}"));
                                                    // Keep the session active, but require
                                                    // fresh reps before another save attempt.
                                                    cycle.reset();
                                                    detector.restart();
                                                    reps.set(0);
                                                }
                                            }
                                        } else {
                                            if !amplitude_ok {
                                                info.set(format!(
                                                    "Калибровка не сохранена: амплитуда {:.0}° меньше требуемой {:.0}° — выполняйте повторения с полной амплитудой, до верхнего и нижнего конца.",
                                                    observed_amp, min_amp
                                                ));
                                            } else if close_frac > 0.25 {
                                                info.set(format!(
                                                    "Калибровка не сохранена: вы слишком близко к камере ({:.0}% кадров) — рука заполняет кадр, углы искажены перспективой. Отойдите на 2–3 метра, чтобы тело целиком помещалось в кадр.",
                                                    close_frac * 100.0
                                                ));
                                            } else {
                                                info.set(format!(
                                                    "Калибровка не сохранена: рабочая рука выходит за кадр в {:.0}% кадров — амплитуда обрезана. Отойдите на 2–3 метра от камеры, чтобы вся амплитуда движения помещалась в кадр с запасом.",
                                                    trunc_frac * 100.0
                                                ));
                                            }
                                            calibrating.set(false);
                                            was_calibrating = false;
                                            cycle.reset();
                                            detector.restart();
                                            reps.set(0);
                                        }
                                    }
                                }
                            }
                        }
                    } else if calib_countdown.get_untracked() > 0 {
                        // Countdown before calibration: the user is getting ready, no counting.
                    } else if def.pair {
                        // Paired: sticky side lock, the count accumulates.
                        let (l_raw, r_raw) = joint_angles_both(def, &kps);
                        // Previous smoothed values feed the motion comparison, so
                        // read them before the filters advance.
                        let prev_l = left_ema.value();
                        let prev_r = right_ema.value();
                        // A side with no keypoints stays None — the filter only
                        // advances when there is data.
                        let l_sm = l_raw.map(|(a, _)| left_ema.update(a));
                        let r_sm = r_raw.map(|(a, _)| right_ema.update(a));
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
                        side_motion_l =
                            SIDE_MOTION_DECAY * side_motion_l + (1.0 - SIDE_MOTION_DECAY) * l_move;
                        side_motion_r =
                            SIDE_MOTION_DECAY * side_motion_r + (1.0 - SIDE_MOTION_DECAY) * r_move;
                        // Sticky lock: the chosen side is kept while visible and
                        // fed EVERY frame — the confirmation filters complete on
                        // the still frames at the movement extremes, which a
                        // per-frame motion gate would starve (missed reps). A
                        // switch requires clear dominance of the DECAYED motion
                        // levels, so neither an arm change nor the resting arm's
                        // jitter flips the side back and forth.
                        let active = active_side_locked(
                            last_side,
                            l_sm.is_some(),
                            r_sm.is_some(),
                            side_motion_l,
                            side_motion_r,
                            MIN_MOTION,
                        );
                        dbg_pair.set(format!(
                            "Л {} | П {} | акт: {} (locked {})",
                            arm_dbg(&l_raw, l_sm),
                            arm_dbg(&r_raw, r_sm),
                            side_label(active),
                            side_label(last_side)
                        ));
                        // Diagnostic: throttled (~5 Hz) per-frame state line.
                        let t_log = js_now();
                        if t_log - last_frame_log >= FRAME_LOG_INTERVAL_MS {
                            last_frame_log = t_log;
                            let (eff_d, eff_u) = stroke_offset_band(
                                down_thr.get_untracked(),
                                up_thr.get_untracked(),
                                stroke_offset.get_untracked(),
                            );
                            let openness = torso_openness(&kps)
                                .map(|o| format!("{:.2}", o))
                                .unwrap_or_else(|| "—".to_string());
                            log_buf.push(format!(
                                "t={:.1} L {} m{:.2} | P {} m{:.2} | act {} lock {} | ph {} reps {} | thr {}/{} eff {}/{} torso {} gs{} cap{:.0} ipc{:.0}\n",
                                t_log / 1000.0,
                                arm_dbg(&l_raw, l_sm),
                                side_motion_l,
                                arm_dbg(&r_raw, r_sm),
                                side_motion_r,
                                side_label(active),
                                side_label(last_side),
                                match detector.phase() {
                                    Phase::Top => "Top",
                                    Phase::Down => "Down",
                                },
                                detector.reps(),
                                down_thr.get_untracked() as i32,
                                up_thr.get_untracked() as i32,
                                eff_d as i32,
                                eff_u as i32,
                                openness,
                                gs_dbg,
                                cap_ms_ema,
                                ipc_ms_ema,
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
                            detector.break_confirmation();
                            detector.invalidate_gate();
                            miss_streak += 1;
                            if miss_streak >= NO_POSE_GRACE_FRAMES {
                                detector.reset();
                                left_ema.reset();
                                right_ema.reset();
                                approach.reset();
                                if calibrating.get_untracked() {
                                    reset_calibration_samples!();
                                }
                                last_side = None;
                                side_motion_l = 0.0;
                                side_motion_r = 0.0;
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
                        // Feed the approach guard every frame so its drift window
                        // stays continuous — a frozen window could false-flag on
                        // resumption. Torso length preferred (see below), the
                        // active side's bone length as fallback.
                        // Invariant body scale first (see `body_scale`): the guard
                        // sees only camera-distance changes, never the exercise
                        // itself (a frontal-view limb foreshortens WITH the rep).
                        let guard_scale = guard_scale_now.or_else(|| {
                            active
                                .and_then(|side| match side {
                                    Side::Left => l_raw.map(|(_, s)| s),
                                    Side::Right => r_raw.map(|(_, s)| s),
                                })
                                .or_else(|| l_raw.map(|(_, s)| s).or_else(|| r_raw.map(|(_, s)| s)))
                        });
                        let stable = if use_approach_guard {
                            guard_scale.is_some_and(|s| approach.update(s))
                        } else {
                            true
                        };
                        if let Some(side) = active {
                            if Some(side) != last_side {
                                log_buf.push(format!(
                                    "t={:.1} SIDE {}→{}\n",
                                    js_now() / 1000.0,
                                    side_label(last_side),
                                    side_label(Some(side))
                                ));
                                detector.reset(); // other arm: reset the phase, the count keeps accumulating
                                approach.reset(); // new arm: fresh scale window
                                left_ema.reset();
                                right_ema.reset();
                                side_motion_l = 0.0;
                                side_motion_r = 0.0;
                                last_side = Some(side);
                            }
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
                            // Feed the detector only when the active side actually
                            // has an angle: a keypoint dropout (the locked arm's
                            // wrist left the frame for a frame or two mid-rep) must
                            // not feed 0°, which reads as a false "bottom" and
                            // corrupts the cycle. Skip the frame instead — the
                            // detector holds its state and resumes when the angle
                            // returns.
                            let angle = if side == Side::Left { l_sm } else { r_sm };
                            if let Some(angle) = angle {
                                live_angle.set(Some(angle));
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
                                    detector.break_confirmation();
                                    detector.invalidate_gate();
                                    if approach.resetting() {
                                        if detector.phase() == Phase::Down {
                                            log_buf.push(format!(
                                                "t={:.1} RESET approach side {} (scale drift, attempt discarded)\n",
                                                js_now() / 1000.0,
                                                side_label(active)
                                            ));
                                        }
                                        detector.reset();
                                        left_ema.reset();
                                        right_ema.reset();
                                    }
                                } else {
                                    let (down_eff, up_eff) = stroke_offset_band(
                                        down_thr.get_untracked(),
                                        up_thr.get_untracked(),
                                        stroke_offset.get_untracked(),
                                    );
                                    detector.set_thresholds(down_eff, up_eff);
                                    if let Some((dist, gscale)) = gate_measurement(def, &kps, side)
                                    {
                                        detector.feed_gate(dist, gscale, angle);
                                    } else {
                                        detector.invalidate_gate();
                                    }
                                    let now = js_now();
                                    let phase_before = detector.phase();
                                    let before = detector.reps();
                                    detector.update(angle, now as u64);
                                    let after = detector.reps();
                                    if after > before {
                                        log_buf.push(format!(
                                            "t={:.1} REP {} side {}\n",
                                            js_now() / 1000.0,
                                            after,
                                            side_label(Some(side))
                                        ));
                                        rep_pulse.update(|c| *c += 1);
                                    } else if phase_before == Phase::Down
                                        && detector.phase() == Phase::Top
                                    {
                                        // An attempt was discarded without counting (bottom
                                        // timeout or a gated ascent) — log it so missed reps
                                        // are diagnosable.
                                        log_buf.push(format!(
                                            "t={:.1} LOST side {} (Down→Top, no rep)\n",
                                            js_now() / 1000.0,
                                            side_label(Some(side))
                                        ));
                                    }
                                    reps.set(after);
                                    phase.set(detector.phase());
                                }
                            } else {
                                // Dropout: no angle to feed this frame. Keep the UI
                                // consistent; the detector holds its phase/count,
                                // but a skipped frame breaks any pending confirmation.
                                detector.break_confirmation();
                                detector.invalidate_gate();
                                live_angle.set(None);
                                reps.set(detector.reps());
                                phase.set(detector.phase());
                            }
                        }
                    } else {
                        // Non-paired: angle of the locked side.
                        let previous_side = locked_side;
                        let (reading, side) = joint_angle_locked(def, &kps, locked_side);
                        if side != previous_side {
                            // Keep phase/reps on a non-paired side switch, but
                            // do not carry confirmation across different legs.
                            detector.break_confirmation();
                            detector.invalidate_gate();
                            angle_ema.reset();
                            approach.reset();
                        }
                        locked_side = side;
                        if let Some((angle, scale)) = reading {
                            miss_streak = 0;
                            let smooth = angle_ema.update(angle);
                            live_angle.set(Some(smooth));
                            // Diagnostic: throttled (~5 Hz) per-frame state line.
                            let t_log = js_now();
                            if t_log - last_frame_log >= FRAME_LOG_INTERVAL_MS {
                                last_frame_log = t_log;
                                let (eff_d, eff_u) = stroke_offset_band(
                                    down_thr.get_untracked(),
                                    up_thr.get_untracked(),
                                    stroke_offset.get_untracked(),
                                );
                                log_buf.push(format!(
                                    "t={:.1} side {} {:.0}→{:.0}° sc{:.3} | ph {} reps {} | thr {}/{} eff {}/{} gs{} cap{:.0} ipc{:.0}\n",
                                    t_log / 1000.0,
                                    side_label(side),
                                    angle,
                                    smooth,
                                    scale,
                                    match detector.phase() {
                                        Phase::Top => "Top",
                                        Phase::Down => "Down",
                                    },
                                    detector.reps(),
                                    down_thr.get_untracked() as i32,
                                    up_thr.get_untracked() as i32,
                                    eff_d as i32,
                                    eff_u as i32,
                                    gs_dbg,
                                    cap_ms_ema,
                                    ipc_ms_ema,
                                ));
                            }
                            let rs = reset_seq.get_untracked();
                            if rs != last_reset {
                                detector.restart();
                                last_reset = rs;
                                last_rep_count = 0;
                                last_rep_time = js_now();
                            }
                            // Approach guard (see the paired branch): not reset on
                            // sustained drift — it must stay unstable until the
                            // scale stabilizes, otherwise the feed resumes
                            // mid-walk.
                            // Invariant body scale first (see `body_scale`); the
                            // limb's own scale foreshortens with a frontal-view
                            // rep and would read as camera drift.
                            let stable = if use_approach_guard {
                                approach.update(guard_scale_now.unwrap_or(scale))
                            } else {
                                true
                            };
                            if !stable {
                                detector.break_confirmation();
                                detector.invalidate_gate();
                                if approach.resetting() {
                                    detector.reset();
                                    angle_ema.reset();
                                }
                            } else {
                                let (down_eff, up_eff) = stroke_offset_band(
                                    down_thr.get_untracked(),
                                    up_thr.get_untracked(),
                                    stroke_offset.get_untracked(),
                                );
                                detector.set_thresholds(down_eff, up_eff);
                                if let Some(s) = side
                                    && let Some((dist, gscale)) = gate_measurement(def, &kps, s)
                                {
                                    detector.feed_gate(dist, gscale, smooth);
                                } else {
                                    detector.invalidate_gate();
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
                            }
                        } else {
                            // Joint keypoints lost (person out of frame): break
                            // confirmation now and drop stale state after grace.
                            detector.break_confirmation();
                            detector.invalidate_gate();
                            miss_streak += 1;
                            if miss_streak >= NO_POSE_GRACE_FRAMES {
                                detector.reset();
                                angle_ema.reset();
                                approach.reset();
                                if calibrating.get_untracked() {
                                    reset_calibration_samples!();
                                }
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
                detector.break_confirmation();
                detector.invalidate_gate();
                web_sys::console::error_1(&JsValue::from_str(&format!("pose_frame: {e}")));
                // short failures are tolerated, but we give up on a persistent error
                if err_count >= 20 {
                    status.set(Status::Error);
                    error_msg.set(e);
                    break;
                }
            }
        }
        ipc_ms_ema = timing_ema(ipc_ms_ema, js_now() - t_ipc0);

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

        // Flush the diagnostic log about once a second (backend file + console).
        let t_flush = js_now();
        if !log_buf.is_empty() && t_flush - last_flush >= LOG_FLUSH_INTERVAL_MS {
            let chunk: String = log_buf.drain(..).collect();
            last_flush = t_flush;
            web_sys::console::log_1(&JsValue::from_str(&format!("[bandlog-trainer] {chunk}")));
            log_lines.update(|lines| {
                lines.extend(chunk.lines().map(String::from));
                const MAX_LOG_LINES: usize = 2000;
                if lines.len() > MAX_LOG_LINES {
                    let excess = lines.len() - MAX_LOG_LINES;
                    lines.drain(..excess);
                }
            });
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
    if !log_buf.is_empty() {
        let chunk: String = log_buf.drain(..).collect();
        web_sys::console::log_1(&JsValue::from_str(&format!("[bandlog-trainer] {chunk}")));
        log_lines.update(|lines| {
            lines.extend(chunk.lines().map(String::from));
            const MAX_LOG_LINES: usize = 2000;
            if lines.len() > MAX_LOG_LINES {
                let excess = lines.len() - MAX_LOG_LINES;
                lines.drain(..excess);
            }
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knee_disables_approach_guard_and_uses_absolute_amplitude_floor() {
        for id in ["ex-squat", "ex-lunge", "ex-band-squat", "ex-rdl"] {
            let def = exercise_def(id);
            assert!(!approach_guard_enabled(def), "{id}");
            assert_eq!(calibration_min_amplitude(def), CALIB_MIN_AMP_FLOOR, "{id}");
        }
    }

    #[test]
    fn ohp_one_disables_guard_without_affecting_other_elbows() {
        assert!(!approach_guard_enabled(exercise_def("ex-ohp-one")));
        assert!(approach_guard_enabled(exercise_def("ex-press")));
    }

    #[test]
    fn elbow_retains_approach_guard_and_default_band_ratio() {
        for id in ["ex-pushup", "ex-curl", "ex-row"] {
            let def = exercise_def(id);
            assert!(approach_guard_enabled(def), "{id}");
            let expected = CALIB_MIN_AMP_FLOOR
                .max((def.default_up - def.default_down).abs() * CALIB_MIN_AMP_RATIO);
            assert_eq!(calibration_min_amplitude(def), expected, "{id}");
        }
    }
}
