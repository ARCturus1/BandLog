//! Trainer screen: camera + pose skeleton + rep counter + calibration.
//!
//! Pipeline: getUserMedia → <video> → frame capture to JPEG (base64)
//! → IPC pose_frame → native MoveNet (ONNX Runtime, Rust) → 17 keypoints
//! → canvas skeleton overlay → RepDetector (bandlog-core) counts
//! reps. Orchestration (signals, callbacks, markup) lives here; camera/rendering,
//! the exercise catalog, the detection loop and the summary screen are sub-modules.

mod camera;
mod catalog;
mod components;
mod detection;
mod enums;
mod review;
mod share;

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement};

use bandlog_core::model::{PoseConfigArgs, PoseConfigView, SetDraftView, SettingArgs};
use bandlog_core::rep_counter::{
    CALIB_DEFAULT_MARGIN, CALIB_MARGIN_MAX, CALIB_MARGIN_MIN, CALIB_SANITY_DEG, Phase,
    calibrate_thresholds, clamp_calib_margin, robust_amplitude,
};

use camera::{ctx2d, el_by_id, run_countdown, scroll_camera_into_view, sleep_ms, stop_camera};
use catalog::{EXERCISES, ExerciseDef, exercise_def};
use components::{CalibIndicator, CamCountdown, RepFlash, ReviewScreen, StartModal};
use detection::{CALIB_REPS_NEEDED, LoopSignals, calibration_min_amplitude, run_detection_loop};
use enums::Status;
use review::{SetEdit, load_drafts};
use share::{ShareChannel, share_log_text};

use crate::ipc;

#[component]
pub fn TrainerView() -> impl IntoView {
    let status = RwSignal::new(Status::Idle);
    let error_msg = RwSignal::new(String::new());
    let stage = RwSignal::new(String::new());
    let info = RwSignal::new(String::new());
    let reps = RwSignal::new(0u32);
    let fps = RwSignal::new(0u32);
    let phase = RwSignal::new(Phase::Top);
    // Smoothed angle of the side the detector watches — live readout over the camera.
    let live_angle = RwSignal::new(Option::<f32>::None);
    let running = RwSignal::new(false);
    let sets_saved = RwSignal::new(0u32);
    // The selected exercise and its angle thresholds (loaded from the DB).
    let exercise = RwSignal::new("ex-squat".to_string());
    let down_thr = RwSignal::new(100.0f32);
    let up_thr = RwSignal::new(160.0f32);
    // Calibration margin: how far inside the observed angle range the
    // thresholds land after guided calibration (per exercise, stored in the DB).
    let calib_margin = RwSignal::new(CALIB_DEFAULT_MARGIN);
    // Manual runtime stroke offset (fraction of the calibrated band): shifts the
    // effective down threshold toward up so short-amplitude reps still count.
    // Applied on top of the saved thresholds; persisted per exercise.
    let stroke_offset = RwSignal::new(0.0f32);
    // Calibration.
    let calibrating = RwSignal::new(false);
    let calib_finishing = RwSignal::new(false);
    let calib_reps = RwSignal::new(0u32);
    let calib_range = RwSignal::new(Option::<(f32, f32)>::None);
    // Raw smoothed angle samples of the calibration session (written by the
    // detection loop) — the manual "Готово" computes the thresholds from them
    // with the same percentiles + reachability guard as the auto-finish.
    let calib_samples: RwSignal<Vec<f32>> = RwSignal::new(Vec::new());
    // Share of calibration frames with the working limb truncated at the frame
    // edge (written by the detection loop) — the manual "Готово" rejects a
    // garbage calibration the same way the auto-finish does.
    let calib_trunc_frac: RwSignal<f32> = RwSignal::new(0.0);
    // Share of calibration frames with the person too close to the camera
    // (written by the detection loop) — the manual "Готово" rejects it too.
    let calib_close_frac: RwSignal<f32> = RwSignal::new(0.0);
    // Debug readout for paired exercises (both arms' signals + the picked side),
    // written by the detection loop and shown over the camera.
    let dbg_pair: RwSignal<String> = RwSignal::new(String::new());
    // Rolling diagnostic log (written by the detection loop) — shown in a panel
    // so a session can be reviewed/photographed after the fact.
    let log_lines: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    // Countdown before calibration/start: 5…1 seconds of "get ready", shown as a
    // large translucent overlay over the camera; counting is paused while it ticks.
    let calib_countdown = RwSignal::new(0u8);
    // Confirmation modal before the session: recording starts 5 seconds after «ОК».
    let confirm_start = RwSignal::new(false);
    // The running task (camera+loop) and the stream.
    let task_alive = RwSignal::new(false);
    let stream_sig: RwSignal<Option<JsValue>> = RwSignal::new(None);
    // Rep counter reset (incremented when a set is saved).
    let reset_seq = RwSignal::new(0u32);
    // Incremented on every counted rep — drives the green-check camera overlay.
    let rep_pulse = RwSignal::new(0u32);
    // Set by the modal's «Калибровать»: calibration starts right after the
    // 5-second countdown instead of plain recording.
    let start_with_calib = RwSignal::new(false);
    let saving_set = RwSignal::new(false);
    // Camera mode: true — front, false — rear (persisted in the DB).
    let facing_front = RwSignal::new(false);
    let flip_seq = RwSignal::new(0u32);
    // Camera-on-body-axis warning (head/feet-on view): the joint angle is
    // measured parallel to the limb's swing there and stops reflecting the
    // movement, so counting is unreliable. Mirrored from the detection loop's
    // AxisViewGuard; rendered as a non-blocking warning banner.
    let view_warning = RwSignal::new(false);
    // NNAPI (NPU/GPU) inference toggle, persisted in the DB. Off by default:
    // some device NNAPI drivers crash natively during graph compilation, so
    // the accelerated path is opt-in per device.
    let nnapi_on = RwSignal::new(false);
    // Inference thread pool: 0 = ORT default (all cores), 2/4 = small pool;
    // on big.LITTLE phones a small pool is often steadier than all cores.
    let pose_threads = RwSignal::new(0u8);
    // Model choice: false = 192×192 Lightning (INT32), true = 256×256 Thunder
    // (INT8). Persisted; the pose slot rebuilds on change.
    let pose_thunder = RwSignal::new(false);

    // "Exercise summary" screen: the editable list of draft sets.
    let reviewing = RwSignal::new(false);
    let edits_sig: RwSignal<Vec<SetEdit>> = RwSignal::new(Vec::new());

    // WebView version — context for diagnosing screenshots.
    let webview_info = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .map(|ua| webview_version_from(&ua))
        .unwrap_or_else(|| "WebView: неизвестен".to_string());

    // Load the exercise thresholds (from the DB, or defaults) when the selection changes.
    Effect::new(move |_| {
        let ex = exercise.get();
        spawn_local(async move {
            // Manual stroke offset (per-exercise setting); format! borrows ex.
            match ipc::call::<_, Option<String>>(
                "get_setting",
                &serde_json::json!({ "key": format!("stroke_offset_{ex}") }),
            )
            .await
            {
                Ok(Some(v)) => {
                    if let Ok(f) = v.parse::<f32>() {
                        stroke_offset.set(f.clamp(0.0, 0.6));
                    }
                }
                _ => stroke_offset.set(0.0),
            }
            let def = exercise_def(&ex);
            match ipc::call::<_, Option<PoseConfigView>>(
                "get_pose_config",
                &serde_json::json!({ "exerciseId": ex }),
            )
            .await
            {
                Ok(Some(cfg)) => {
                    // Stranding-only guard (see detection.rs): replace stored
                    // thresholds only when they would strand the counter —
                    // `down` below the typical bottom (the Down phase never
                    // triggers) or `up` above the typical top. A legitimate
                    // shallow/deep calibration (up below the default) is kept.
                    if cfg.down_threshold < def.default_down - CALIB_SANITY_DEG
                        || cfg.up_threshold > def.default_up + CALIB_SANITY_DEG
                    {
                        down_thr.set(def.default_down);
                        up_thr.set(def.default_up);
                    } else {
                        down_thr.set(cfg.down_threshold);
                        up_thr.set(cfg.up_threshold);
                    }
                    calib_margin.set(cfg.calib_margin);
                }
                _ => {
                    down_thr.set(def.default_down);
                    up_thr.set(def.default_up);
                    calib_margin.set(CALIB_DEFAULT_MARGIN);
                }
            }
        });
    });

    // Load the saved camera mode when entering the screen.
    Effect::new(move |_| {
        spawn_local(async move {
            if let Ok(Some(v)) = ipc::call::<_, Option<String>>(
                "get_setting",
                &serde_json::json!({ "key": "camera_facing" }),
            )
            .await
            {
                facing_front.set(v == "front");
            }
            // Show the EFFECTIVE NNAPI state (backend decision), not the raw
            // persisted toggle: a stale "on" must not claim NPU while the
            // crash guard or missing consent keeps inference on CPU.
            if let Ok(on) = ipc::call::<_, bool>("nnapi_state", &serde_json::json!({})).await {
                nnapi_on.set(on);
            }
            if let Ok(Some(v)) = ipc::call::<_, Option<String>>(
                "get_setting",
                &serde_json::json!({ "key": "pose_threads" }),
            )
            .await
            {
                pose_threads.set(v.trim().parse().unwrap_or(0));
            }
            if let Ok(Some(v)) = ipc::call::<_, Option<String>>(
                "get_setting",
                &serde_json::json!({ "key": "pose_model" }),
            )
            .await
            {
                pose_thunder.set(v == "thunder");
            }
        });
    });

    // Stop the camera when leaving the screen.
    Effect::new(move |_| {
        on_cleanup(move || {
            stop_camera(running, stream_sig, status, reps, fps, calibrating);
        });
    });

    // Save the current thresholds to the DB (called when the slider is released).
    let persist_thresholds = Callback::new(move |_: ()| {
        let ex = exercise.get_untracked();
        let down = down_thr.get_untracked();
        let up = up_thr.get_untracked();
        let margin = clamp_calib_margin(calib_margin.get_untracked());
        spawn_local(async move {
            if let Err(e) = ipc::call::<_, PoseConfigView>(
                "save_pose_config",
                &serde_json::json!({
                    "args": PoseConfigArgs {
                        exercise_id: ex,
                        down_threshold: down,
                        up_threshold: up,
                        calib_margin: margin,
                    }
                }),
            )
            .await
            {
                web_sys::console::error_1(&format!("save_pose_config: {e}").into());
            }
        });
    });

    // Save the manual stroke offset (a per-exercise setting).
    let persist_stroke_offset = Callback::new(move |_: ()| {
        let ex = exercise.get_untracked();
        let frac = stroke_offset.get_untracked();
        spawn_local(async move {
            if ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: format!("stroke_offset_{ex}"),
                        value: frac.to_string(),
                    }
                }),
            )
            .await
            .is_err()
            {
                error_msg.set("Смещение штриха: настройка не сохранена".to_string());
            }
        });
    });

    // Finish guided calibration: thresholds from the observed range → DB.
    // Uses the SAME percentile + reachability path as the auto-finish after
    // CALIB_REPS_NEEDED reps, so a manual early finish does not fall back to
    // raw min/max (a single transient keypoint dip would strand the band).
    let finish_calibration = Callback::new(move |_: ()| {
        if !calibrating.get_untracked() || calib_finishing.get_untracked() {
            return;
        }
        let samples = calib_samples.get_untracked();
        let Some((min, max)) = calib_range.get_untracked() else {
            info.set("Калибровка не сохранена: нет данных для расчёта порогов.".into());
            calibrating.set(false);
            return;
        };
        let ex = exercise.get_untracked();
        // Same robust-amplitude gate as the auto-finish (see detection.rs):
        // judge the sustained (p5/p95) range, not the raw min/max that
        // transient keypoint strays inflate — otherwise a session that never
        // held its full range saves a band stranded in the hover zone.
        let def = exercise_def(&ex);
        let min_amp = calibration_min_amplitude(def);
        let amp = robust_amplitude(&samples).unwrap_or(max - min);
        if samples.len() < 10 || amp < min_amp {
            info.set(format!(
                "Амплитуда слишком мала ({:.0}° < {:.0}°) — калибровка не сохранена; выполняйте повторения с достаточной амплитудой.",
                amp, min_amp
            ));
            calibrating.set(false);
            return;
        }
        let margin = clamp_calib_margin(calib_margin.get_untracked());
        let (down, up) = calibrate_thresholds(&samples, margin);
        // Truncation gate (same as the auto-finish, see detection.rs): if the
        // working limb was outside the frame in a significant share of frames,
        // the observed range is compressed and the thresholds would strand the
        // counter — reject. A reliable garbage signal, unlike comparing against
        // the exercise defaults (which false-rejects a genuine shallow/deep form).
        let trunc_frac = calib_trunc_frac.get_untracked();
        if trunc_frac > 0.25 {
            info.set(format!(
                "Калибровка не сохранена: рабочая рука выходит за кадр в {:.0}% кадров — амплитуда обрезана. Отойдите на 2–3 метра от камеры, чтобы вся амплитуда движения помещалась в кадр с запасом.",
                trunc_frac * 100.0
            ));
            calibrating.set(false);
            return;
        }
        let close_frac = calib_close_frac.get_untracked();
        if close_frac > 0.25 {
            info.set(format!(
                "Калибровка не сохранена: вы слишком близко к камере ({:.0}% кадров) — рука заполняет кадр, углы искажены перспективой. Отойдите на 2–3 метра, чтобы тело целиком помещалось в кадр.",
                close_frac * 100.0
            ));
            calibrating.set(false);
            return;
        }
        calib_finishing.set(true);
        spawn_local(async move {
            match ipc::call::<_, PoseConfigView>(
                "save_pose_config",
                &serde_json::json!({
                    "args": PoseConfigArgs {
                        exercise_id: ex,
                        down_threshold: down,
                        up_threshold: up,
                        calib_margin: margin,
                    }
                }),
            )
            .await
            {
                Ok(_) => {
                    down_thr.set(down);
                    up_thr.set(up);
                    calib_margin.set(margin);
                    calibrating.set(false);
                    calib_finishing.set(false);
                    info.set("Калибровка сохранена".into());
                }
                Err(e) => {
                    calib_finishing.set(false);
                    error_msg.set(format!("сохранение калибровки: {e}"));
                }
            }
        });
    });

    // Start guided calibration: a 5-second countdown first ("get ready"),
    // then range collection by reps. The camera must be running.
    let start_calibration = move |_| {
        if running.get() && !calibrating.get() && calib_countdown.get() == 0 {
            calib_reps.set(0);
            calib_range.set(None);
            calib_countdown.set(5);
            // Bring the camera back on screen: the calibration card sits below it.
            scroll_camera_into_view();
            info.set("Приготовьтесь…".into());
            spawn_local(async move {
                // Once the countdown ends, switch on the calibration collection.
                if run_countdown(running, status, calib_countdown).await && running.get() {
                    calibrating.set(true);
                    info.set(format!(
                        "Сделайте {} медленных повторений…",
                        CALIB_REPS_NEEDED
                    ));
                }
            });
        }
    };

    // "Finish exercise": stop the camera and show the list of draft sets.
    let finish_exercise = Callback::new(move |_: ()| {
        calib_countdown.set(0);
        stop_camera(running, stream_sig, status, reps, fps, calibrating);
        let ex = exercise.get_untracked();
        spawn_local(async move {
            // Wait for the detection loop to finish: its tail persists the set
            // that was still in progress (reps since the last auto-save), so
            // the draft list must be read only after that.
            for _ in 0..100 {
                if !task_alive.get() {
                    break;
                }
                sleep_ms(50).await;
            }
            match ipc::call::<_, Vec<SetDraftView>>(
                "list_set_drafts",
                &serde_json::json!({ "exerciseId": ex }),
            )
            .await
            {
                Ok(list) => {
                    edits_sig.set(load_drafts(list));
                    reviewing.set(true);
                }
                Err(e) => error_msg.set(format!("подходы: {e}")),
            }
        });
    });

    // "Done": write the exercise's draft sets into the workout and clear them.
    let finish_review = Callback::new(move |_: ()| {
        review::finish_review(
            exercise.get_untracked(),
            edits_sig.get_untracked(),
            reviewing,
            saving_set,
            reps,
            sets_saved,
            reset_seq,
            info,
            error_msg,
        );
    });

    // Switch between front/rear camera and save the choice in the DB.
    let flip_camera = Callback::new(move |_: ()| {
        facing_front.update(|f| *f = !*f);
        flip_seq.update(|s| *s += 1);
        let value = if facing_front.get() { "front" } else { "back" };
        spawn_local(async move {
            if ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: "camera_facing".to_string(),
                        value: value.to_string(),
                    }
                }),
            )
            .await
            .is_err()
            {
                // The camera already switched; only the persistence failed.
                error_msg.set("Камера: направление не сохранено".to_string());
            }
        });
    });

    // Toggle NNAPI (NPU/GPU) inference and persist the choice. The pose slot
    // rebuilds the detector when the flag changes, so it applies from the next
    // session without an app restart.
    let toggle_nnapi = Callback::new(move |_: ()| {
        nnapi_on.update(|v| *v = !*v);
        let value = if nnapi_on.get() { "1" } else { "0" };
        spawn_local(async move {
            let mut failed = false;
            // Re-enabling: clear the crash-guard marker so the device gets a
            // fresh NNAPI attempt instead of being forced back to CPU.
            if value == "1"
                && ipc::call::<_, ()>("clear_nnapi_crash_guard", &serde_json::json!({}))
                    .await
                    .is_err()
            {
                failed = true;
            }
            if ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: "nnapi_enabled".to_string(),
                        value: value.to_string(),
                    }
                }),
            )
            .await
            .is_err()
            {
                failed = true;
            }
            if failed {
                // The toggle did not persist: put the UI back where it was so
                // it never claims NPU while the detector runs on CPU.
                nnapi_on.update(|v| *v = !*v);
                error_msg.set("NNAPI: настройка не сохранена".to_string());
            }
        });
    });

    // Cycle the inference thread pool (auto → 2 → 4) and persist the choice;
    // the pose slot rebuilds when it changes, so it applies live.
    let cycle_threads = Callback::new(move |_: ()| {
        let prev = pose_threads.get();
        pose_threads.update(|v| {
            *v = match *v {
                0 => 2,
                2 => 4,
                _ => 0,
            }
        });
        let value = pose_threads.get().to_string();
        spawn_local(async move {
            if ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: "pose_threads".to_string(),
                        value,
                    }
                }),
            )
            .await
            .is_err()
            {
                // Not persisted: keep the UI on the previous pool size.
                pose_threads.set(prev);
                error_msg.set("Пулы потоков: настройка не сохранена".to_string());
            }
        });
    });

    // Toggle the pose model (Lightning 192 ↔ Thunder 256 INT8) and persist the
    // choice; the pose slot rebuilds when it changes, so it applies live.
    let cycle_model = Callback::new(move |_: ()| {
        let prev = pose_thunder.get();
        pose_thunder.update(|v| *v = !*v);
        // The new model has a different keypoint geometry: invalidate the
        // detector, EMA and calibration samples on the next detection frame.
        reset_seq.update(|s| *s += 1);
        let value = if pose_thunder.get() {
            "thunder"
        } else {
            "lightning"
        };
        spawn_local(async move {
            if ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: "pose_model".to_string(),
                        value: value.to_string(),
                    }
                }),
            )
            .await
            .is_err()
            {
                // Not persisted: revert the model choice (the reset_seq bump
                // rebuilds the detector with the restored value).
                pose_thunder.set(prev);
                reset_seq.update(|s| *s += 1);
                error_msg.set("Модель позы: настройка не сохранена".to_string());
            }
        });
    });

    // "Поделиться логом": hand the diagnostic log out of the WebView
    // (share sheet → clipboard → legacy copy); the fallback chain itself
    // lives in `share.rs`.
    let share_log = Callback::new(move |_: ()| {
        let text = log_lines.get_untracked().join("\n");
        if text.is_empty() {
            info.set("Лог пуст — сначала проведи сессию детекции".into());
            return;
        }
        spawn_local(async move {
            match share_log_text(&text).await {
                // The share sheet already showed the text to the user.
                Some(ShareChannel::Shared) => {}
                Some(ShareChannel::Copied) => {
                    info.set("Лог скопирован в буфер обмена — вставь его в мессенджер".into());
                }
                None => error_msg.set(
                    "Не удалось скопировать лог: меню «поделиться» и буфер обмена недоступны"
                        .into(),
                ),
            }
        });
    });

    // "Начать": show the confirmation modal instead of starting immediately —
    // the recording begins 5 seconds after the «ОК» press.
    let start = move |_| {
        if running.get() {
            calib_countdown.set(0);
            stop_camera(running, stream_sig, status, reps, fps, calibrating);
            return;
        }
        if task_alive.get() {
            return; // the task is already running — do not spawn parallel ones
        }
        confirm_start.set(true);
    };

    // Start the session: camera + detection loop, plus the 5-second countdown —
    // rep counting is paused while the countdown ticks, so the recording of the
    // exercise begins only after it ends.
    let begin_session = Callback::new(move |_: ()| {
        task_alive.set(true);
        status.set(Status::Loading);
        error_msg.set(String::new());
        info.set(String::new());
        sets_saved.set(0);
        // A fresh exercise session — drop the draft sets from previous measurements.
        // Best-effort: if this fails the stale drafts simply reappear on the
        // review screen, where they can be removed; erroring out at session
        // start would be more confusing than the stale list.
        {
            let ex_clear = exercise.get();
            spawn_local(async move {
                if let Err(e) = ipc::call::<_, ()>(
                    "clear_set_drafts",
                    &serde_json::json!({ "exerciseId": ex_clear }),
                )
                .await
                {
                    web_sys::console::error_1(&format!("clear_set_drafts: {e}").into());
                }
            });
        }
        stage.set("Запрос камеры…".to_string());

        let Some(video) = el_by_id::<HtmlVideoElement>("trainer-video") else {
            status.set(Status::Error);
            error_msg.set("video-элемент не найден".into());
            task_alive.set(false);
            return;
        };
        let Some(canvas) = el_by_id::<HtmlCanvasElement>("trainer-canvas") else {
            task_alive.set(false);
            return;
        };
        let Some(capture) = el_by_id::<HtmlCanvasElement>("trainer-capture") else {
            status.set(Status::Error);
            error_msg.set("capture-элемент не найден".into());
            task_alive.set(false);
            return;
        };
        if let Some(ctx) = ctx2d(&canvas) {
            ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
        }

        let exercise_id = exercise.get();
        let sig = LoopSignals {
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
        };
        spawn_local(async move {
            run_detection_loop(sig, video, canvas, capture, exercise_id, task_alive).await;
        });
        // "Get ready" countdown over the camera: recording starts when it ends;
        // if the modal's «Калибровать» was pressed, calibration starts instead.
        calib_countdown.set(5);
        info.set("Приготовьтесь…".into());
        spawn_local(async move {
            if run_countdown(running, status, calib_countdown).await {
                if start_with_calib.get() {
                    start_with_calib.set(false);
                    calib_reps.set(0);
                    calib_range.set(None);
                    calibrating.set(true);
                    info.set(format!(
                        "Сделайте {} медленных повторений…",
                        CALIB_REPS_NEEDED
                    ));
                } else {
                    info.set(String::new());
                }
            }
        });
    });

    // Modal «ОК»: close the modal and start the session with the countdown.
    let confirm_start_cb = Callback::new(move |_: ()| {
        confirm_start.set(false);
        begin_session.run(());
    });

    // Modal «Калибровать»: same start, but calibration begins right after the
    // 5-second countdown.
    let confirm_calibrate_cb = Callback::new(move |_: ()| {
        confirm_start.set(false);
        start_with_calib.set(true);
        begin_session.run(());
    });

    view! {
        <div class="view">
            <Show when=move || !running.get() && !reviewing.get()>
            <div class="card">
                <div class="row spread">
                    <div>
                        <div class="muted">"Тренер по камере"</div>
                        <div class="muted small">
                            {move || {
                                let d = exercise_def(&exercise.get());
                                format!(
                                    "{}: угол {}{}",
                                    d.name,
                                    d.joint_label(),
                                    if d.pair { " · по руке" } else { "" }
                                )
                            }}
                        </div>
                        <div class="muted small">{webview_info.clone()}</div>
                    </div>
                    <span class="badge">
                        {move || match status.get() {
                            Status::Idle => "Готов",
                            Status::Loading => "Загрузка…",
                            Status::Running => "Съёмка",
                            Status::Error => "Ошибка",
                        }}
                    </span>
                </div>
                <Show when=move || !running.get()>
                    <label class="field" style="margin-top:8px">
                        <span class="muted">"Упражнение"</span>
                        <select
                            prop:value=move || exercise.get()
                            on:change=move |ev| {
                                exercise.set(event_target_value(&ev));
                                reps.set(0);
                                sets_saved.set(0);
                                reset_seq.update(|s| *s += 1);
                            }
                        >
                            <For
                                each=move || EXERCISES.to_vec()
                                key=|e: &ExerciseDef| e.id.to_string()
                                let:ex
                            >
                                <option value=ex.id>{ex.name}</option>
                            </For>
                        </select>
                    </label>
                </Show>
                <Show when=move || !running.get()>
                    <button
                        class="btn btn-primary btn-big"
                        style="margin-top:10px;width:100%"
                        on:click=start
                    >
                        "Начать"
                    </button>
                </Show>
                <Show when=move || status.get() == Status::Loading && !stage.get().is_empty()>
                    <div class="muted small" style="margin-top:6px">{move || stage.get()}</div>
                </Show>
                <Show when=move || status.get() == Status::Error>
                    <div class="error-text" style="margin-top:8px">{move || error_msg.get()}</div>
                </Show>
            </div>
            </Show>

            <div
                id="trainer-cam"
                class="cam-wrap card"
                style=move || if status.get() == Status::Idle { "display:none" } else { "" }
            >
                <video id="trainer-video" playsinline=true muted=true autoplay=true></video>
                <canvas id="trainer-canvas"></canvas>
                <canvas id="trainer-capture" style="display:none"></canvas>
                // Large translucent countdown over the camera (before the exercise
                // and before calibration); the counter disappears when it ends.
                <CamCountdown countdown=calib_countdown />
                // Blinking "К" while the guided calibration is running.
                <CalibIndicator active=calibrating />
                // Green check flashed over the camera on every counted rep.
                <RepFlash pulse=rep_pulse />
                <Show when=move || running.get()>
                    <button class="cam-flip" on:click=move |_| flip_camera.run(())>
                        {move || if facing_front.get() { "Фронтальная" } else { "Задняя" }}
                    </button>
                    <button class="cam-npu" on:click=move |_| toggle_nnapi.run(())>
                        {move || if nnapi_on.get() { "NPU/GPU: вкл" } else { "NPU/GPU: выкл" }}
                    </button>
                    <button class="cam-threads" on:click=move |_| cycle_threads.run(())>
                        {move || match pose_threads.get() {
                            0 => "потоки: авто".to_string(),
                            n => format!("потоки: {n}"),
                        }}
                    </button>
                    <button class="cam-model" on:click=move |_| cycle_model.run(())>
                        {move || if pose_thunder.get() { "модель: 256" } else { "модель: 192" }}
                    </button>
                    <div class="cam-stats">
                        <span class="cs"><b>{move || reps.get()}</b> повт</span>
                        <span class="cs">
                            <b>{move || match phase.get() { Phase::Top => "—", Phase::Down => "▼" }}</b> фаза
                        </span>
                        <span class="cs"><b>{move || sets_saved.get()}</b> подх</span>
                        <span class="cs">
                            "угол "
                            <b>
                                {move || {
                                    live_angle
                                        .get()
                                        .map(|a| format!("{:.0}°", a))
                                        .unwrap_or_else(|| "—".to_string())
                                }}
                            </b>
                        </span>
                        <span class="cs cs-right"><b>{move || fps.get()}</b> FPS</span>
                    </div>
                </Show>
            </div>

            <Show when=move || running.get()>
                <Show when=move || view_warning.get()>
                    <div class="view-warning">
                        "⚠ Камера стоит на оси тела — угол сгибания искажён, счёт ненадёжен. Разверните камеру сбоку (перпендикулярно телу), отойдите на 2–3 метра и откалибруйте упражнение заново."
                    </div>
                </Show>
                <button
                    class="btn btn-primary btn-big"
                    style="width:100%"
                    on:click=move |_| finish_exercise.run(())
                >
                    "■ Закончить упражнение"
                </button>
                <Show when=move || !info.get().is_empty()>
                    <div class="muted small" style="margin-top:8px">{move || info.get()}</div>
                </Show>
                // Debug readout for paired exercises: both arms' raw→smoothed
                // angle and body scale, the side being followed, and (during
                // calibration) the per-side cumulative motion + truncation share.
                <Show when=move || exercise_def(&exercise.get()).pair>
                    <div
                        class="muted small"
                        style="margin-top:6px;font-family:monospace;font-size:11px;word-break:break-word"
                    >
                        {move || dbg_pair.get()}
                    </div>
                </Show>
                // Diagnostic log panel: the detection loop's per-frame signals and
                // events. Reviewable/photographable after the session (the file is
                // also written to app_data_dir/trainer_log.txt).
                <Show when=move || !log_lines.get().is_empty()>
                    <div class="card" style="margin-top:8px">
                        <div class="muted small">Лог детекции</div>
                        <div
                            style="max-height:220px;overflow-y:scroll;font-family:monospace;font-size:10px;white-space:pre-wrap;word-break:break-all;margin-top:4px"
                        >
                            {move || log_lines.get().join("\n")}
                        </div>
                        <button
                            class="btn"
                            style="margin-top:6px;width:100%"
                            on:click=move |_| share_log.run(())
                        >
                            "📤 Поделиться логом"
                        </button>
                    </div>
                </Show>

            <div class="card">
                <div class="row spread">
                    <div class="muted">"Калибровка углов"</div>
                    <span class="muted small">
                        {move || format!("{}° / {}°", down_thr.get() as i32, up_thr.get() as i32)}
                    </span>
                </div>
                <Show when=move || !calibrating.get() && calib_countdown.get() == 0>
                    <button
                        class="btn"
                        style="margin-top:8px;width:100%"
                        disabled=move || !running.get()
                        on:click=start_calibration
                    >
                        "🎯 Калибровать (3 повторения)"
                    </button>
                </Show>
                <Show when=move || calibrating.get()>
                    <div class="muted small" style="margin-top:8px">
                        "Повторений: " {move || calib_reps.get()} "/3"
                    </div>
                    <button
                        class="btn btn-primary"
                        style="margin-top:8px;width:100%"
                        on:click=move |_| finish_calibration.run(())
                    >
                        "Готово"
                    </button>
                </Show>
                <div style="margin-top:12px">
                    <div class="muted small">
                        "Низ: угол < " {move || down_thr.get() as i32} "°"
                    </div>
                    <input
                        type="range"
                        min="60"
                        max="175"
                        step="1"
                        style="width:100%"
                        prop:value=move || down_thr.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                down_thr.set(v);
                                // Keep the band ordered (down < up): an inverted
                                // hysteresis would make the counter flap —
                                // push the up threshold away instead.
                                if v >= up_thr.get_untracked() {
                                    up_thr.set(v + 1.0);
                                }
                            }
                        }
                        on:change=move |_| persist_thresholds.run(())
                    />
                    <div class="muted small">
                        "Верх: угол > " {move || up_thr.get() as i32} "°"
                    </div>
                    <input
                        type="range"
                        min="60"
                        max="180"
                        step="1"
                        style="width:100%"
                        prop:value=move || up_thr.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                up_thr.set(v);
                                // Keep the band ordered (down < up).
                                if v <= down_thr.get_untracked() {
                                    down_thr.set(v - 1.0);
                                }
                            }
                        }
                        on:change=move |_| persist_thresholds.run(())
                    />
                    // Calibration margin: it decides how far inside the observed
                    // range the next guided calibration puts the two thresholds.
                    // Larger = stricter counting, smaller = closer to the raw
                    // extremes. Persisted per exercise, so it survives restarts.
                    <div class="muted small">
                        "Отступ калибровки: " {move || calib_margin.get() as i32} "°"
                    </div>
                    <input
                        type="range"
                        min={CALIB_MARGIN_MIN.to_string()}
                        max={CALIB_MARGIN_MAX.to_string()}
                        step="1"
                        style="width:100%"
                        prop:value=move || calib_margin.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                calib_margin.set(v);
                            }
                        }
                        on:change=move |_| persist_thresholds.run(())
                    />
                    <div class="muted small">
                        "Действует на следующую калибровку: пороги ставятся на \
                         отступ внутрь наблюдаемого диапазона (по устойчивым \
                         перцентилям, одиночные провалы кейпоинтов отбрасываются)."
                    </div>
                    // Manual stroke offset: shifts the effective down threshold
                    // toward up so short-amplitude (marginal) reps still count.
                    // Applied immediately on top of the saved thresholds — no
                    // recalibration needed. Persisted per exercise.
                    <div class="muted small">
                        "Отступ повтора: " {move || (stroke_offset.get() * 100.0).round() as i32} "%"
                    </div>
                    <input
                        type="range"
                        min="0"
                        max="60"
                        step="1"
                        style="width:100%"
                        prop:value=move || stroke_offset.get() * 100.0
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                stroke_offset.set(v / 100.0);
                            }
                        }
                        on:change=move |_| persist_stroke_offset.run(())
                    />
                    <div class="muted small">
                        "Уменьшает требуемую амплитуду: чем больше отступ, тем \
                         легче засчитывается повторение. Сжимает полосу с двух \
                         сторон — засчитывает недобор амплитуды и внизу, и \
                         вверху. Действует сразу, без перекалибровки."
                    </div>
                </div>
            </div>

            <Show when=move || exercise_def(&exercise.get()).pair>
                <div class="muted small" style="margin-top:8px">
                    "Парное: работайте поочерёдно каждой рукой — в подход запишется сумма повторений."
                </div>
            </Show>
            </Show>

            <Show when=move || reviewing.get()>
                <ReviewScreen
                    exercise=exercise
                    edits=edits_sig
                    saving=saving_set
                    on_done=finish_review
                />
            </Show>

            // Pre-start confirmation: recording begins 5 seconds after «ОК».
            <Show when=move || confirm_start.get()>
                <StartModal
                    on_ok=confirm_start_cb
                    on_calibrate=confirm_calibrate_cb
                    hint=exercise_def(&exercise.get()).hint.to_string()
                />
            </Show>
        </div>
    }
}

/// WebView version string for diagnostics, parsed from the user agent.
fn webview_version_from(ua: &str) -> String {
    match ua.find("Chrome/") {
        Some(i) => {
            let digits: String = ua[i + 7..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            format!("WebView: Chrome {digits}")
        }
        None => "WebView: неизвестен".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::webview_version_from;

    #[test]
    fn webview_version_parses_chrome() {
        let ua = "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126.0.6612.141 Mobile Safari/537.36";
        assert_eq!(webview_version_from(ua), "WebView: Chrome 126");
    }

    #[test]
    fn webview_version_unknown_ua() {
        assert_eq!(webview_version_from("wv"), "WebView: неизвестен");
    }
}
