//! Trainer screen: camera + pose skeleton + rep counter + calibration.
//!
//! Pipeline: getUserMedia → <video> → frame capture to JPEG (base64)
//! → IPC pose_frame → native MoveNet (ONNX Runtime, Rust) → 17 keypoints
//! → canvas skeleton overlay → shape measurement (bandlog-core) counts
//! reps by the exercise's shape description (tracked motion + static
//! conditions). The exercise catalog lives in the DB (`list_trainer_exercises`).
//! Orchestration (signals, callbacks, markup) lives here; camera/rendering,
//! the catalog helpers, the detection loop and the summary screen are
//! sub-modules.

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

use bandlog_core::model::{
    PoseConfigArgs, PoseConfigView, SetDraftView, SettingArgs, TrainerExerciseView,
};
use bandlog_core::shape::{
    CALIB_DEFAULT_MARGIN, CALIB_SANITY, Phase, calibrate_thresholds, clamp_calib_margin,
    robust_amplitude,
};

use camera::{ctx2d, el_by_id, run_countdown, scroll_camera_into_view, sleep_ms, stop_camera};
use components::{CalibrationPanel, CameraPanel, ReviewScreen, StartModal};
use detection::{
    CALIB_MAX_CLOSE_FRAC, CALIB_MAX_TRUNC_FRAC, CALIB_REPS_NEEDED, LoopSignals, run_detection_loop,
};
use enums::Status;
use review::{SetEdit, load_drafts};
use share::{ShareChannel, share_log_text};

use crate::ipc;

/// Drain wait when finishing a set: poll the task-alive flag this many times
/// (× [`DRAIN_POLL_MS`] each) for the detection loop to persist its tail before
/// the draft list is read — 50 ms × 100 = a 5 s cap.
const DRAIN_MAX_ITERS: u32 = 100;
/// Poll interval of the drain wait, ms.
const DRAIN_POLL_MS: u32 = 50;

/// Fallback thresholds before the shape defaults are known (stroke units).
const FALLBACK_DOWN: f32 = 0.1;
const FALLBACK_UP: f32 = 0.5;

/// Find an exercise's shape by id in the loaded catalog list.
fn shape_of(list: &[TrainerExerciseView], id: &str) -> Option<bandlog_core::shape::ExerciseShape> {
    list.iter().find(|e| e.id == id).map(|e| e.shape.clone())
}

#[component]
pub fn TrainerView() -> impl IntoView {
    let status = RwSignal::new(Status::Idle);
    let error_msg = RwSignal::new(String::new());
    let stage = RwSignal::new(String::new());
    let info = RwSignal::new(String::new());
    let reps = RwSignal::new(0u32);
    let fps = RwSignal::new(0u32);
    let phase = RwSignal::new(Phase::Top);
    // Smoothed stroke of the side the detector watches — live readout.
    let live_stroke = RwSignal::new(Option::<f32>::None);
    let running = RwSignal::new(false);
    let sets_saved = RwSignal::new(0u32);
    // The trainer catalog (exercises WITH a shape description), loaded from
    // the DB on mount; the selected exercise and its name.
    let exercises = RwSignal::new(Vec::<TrainerExerciseView>::new());
    let exercise = RwSignal::new("ex-squat".to_string());
    let exercise_name = RwSignal::new(String::new());
    // Stroke thresholds (from the DB, or the shape defaults).
    let down_thr = RwSignal::new(FALLBACK_DOWN);
    let up_thr = RwSignal::new(FALLBACK_UP);
    // Calibration margin: how far inside the observed stroke range the
    // thresholds land after guided calibration (per exercise, in the DB).
    let calib_margin = RwSignal::new(CALIB_DEFAULT_MARGIN);
    // Manual runtime stroke offset (fraction of the calibrated band).
    let stroke_offset = RwSignal::new(0.0f32);
    // Calibrated motion vector + static-zone band (from pose_config).
    let motion_axis = RwSignal::new(Option::<[f32; 2]>::None);
    let static_band = RwSignal::new(Option::<f32>::None);
    // Overlay hint while a static condition is violated (None = all hold).
    let form_hint = RwSignal::new(Option::<String>::None);
    // Calibration.
    let calibrating = RwSignal::new(false);
    let calib_finishing = RwSignal::new(false);
    let calib_reps = RwSignal::new(0u32);
    let calib_range = RwSignal::new(Option::<(f32, f32)>::None);
    // Raw smoothed stroke samples of the calibration session (written by the
    // detection loop) — the manual "Готово" computes the thresholds from them.
    let calib_samples: RwSignal<Vec<f32>> = RwSignal::new(Vec::new());
    let calib_trunc_frac: RwSignal<f32> = RwSignal::new(0.0);
    let calib_close_frac: RwSignal<f32> = RwSignal::new(0.0);
    // Debug readout for paired exercises.
    let dbg_pair: RwSignal<String> = RwSignal::new(String::new());
    // Rolling diagnostic log.
    let log_lines: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    // Readiness countdown before calibration/start.
    let calib_countdown = RwSignal::new(0u8);
    let pose_ready = RwSignal::new(false);
    let countdown_active = RwSignal::new(false);
    // Confirmation modal before the session.
    let confirm_start = RwSignal::new(false);
    let task_alive = RwSignal::new(false);
    let stream_sig: RwSignal<Option<JsValue>> = RwSignal::new(None);
    let reset_seq = RwSignal::new(0u32);
    let rep_pulse = RwSignal::new(0u32);
    let start_with_calib = RwSignal::new(false);
    let saving_set = RwSignal::new(false);
    let facing_front = RwSignal::new(false);
    let flip_seq = RwSignal::new(0u32);
    let view_warning = RwSignal::new(false);
    let nnapi_on = RwSignal::new(false);
    let pose_threads = RwSignal::new(0u8);
    let pose_thunder = RwSignal::new(false);

    // "Exercise summary" screen: the editable list of draft sets.
    let reviewing = RwSignal::new(false);
    let edits_sig: RwSignal<Vec<SetEdit>> = RwSignal::new(Vec::new());

    // WebView version — context for diagnosing screenshots.
    let webview_info = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .map(|ua| webview_version_from(&ua))
        .unwrap_or_else(|| "WebView: неизвестен".to_string());

    // Load the trainer catalog from the DB on mount. If the saved selection
    // is not in the catalog (e.g. it was merged/archived), fall back to the
    // first exercise.
    Effect::new(move |_| {
        spawn_local(async move {
            match ipc::call::<_, Vec<TrainerExerciseView>>(
                "list_trainer_exercises",
                &serde_json::json!({}),
            )
            .await
            {
                Ok(list) => {
                    if list.is_empty() {
                        error_msg.set(
                            "Каталог тренера пуст — нет упражнений с описанием формы".to_string(),
                        );
                        return;
                    }
                    let current = exercise.get_untracked();
                    if !list.iter().any(|e| e.id == current) {
                        exercise.set(list[0].id.clone());
                    }
                    exercises.set(list);
                }
                Err(e) => error_msg.set(format!("каталог упражнений: {e}")),
            }
        });
    });

    // Load the exercise thresholds, motion vector and static band (from the
    // DB, or the shape defaults) when the selection changes.
    Effect::new(move |_| {
        let ex = exercise.get();
        let name = exercises
            .get()
            .iter()
            .find(|e| e.id == ex)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        exercise_name.set(name);
        let shape = shape_of(&exercises.get(), &ex);
        spawn_local(async move {
            // Manual stroke offset (per-exercise setting).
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
            let def_down = shape
                .as_ref()
                .map(|s| s.defaults.down)
                .unwrap_or(FALLBACK_DOWN);
            let def_up = shape.as_ref().map(|s| s.defaults.up).unwrap_or(FALLBACK_UP);
            match ipc::call::<_, Option<PoseConfigView>>(
                "get_pose_config",
                &serde_json::json!({ "exerciseId": ex }),
            )
            .await
            {
                Ok(Some(cfg)) => {
                    // Stranding-only guard: replace stored thresholds only
                    // when they would strand the counter — `down` below the
                    // typical bottom or `up` above the typical top. A
                    // legitimate shallow/deep calibration is kept.
                    if cfg.down_threshold < def_down - CALIB_SANITY
                        || cfg.up_threshold > def_up + CALIB_SANITY
                    {
                        down_thr.set(def_down);
                        up_thr.set(def_up);
                    } else {
                        down_thr.set(cfg.down_threshold);
                        up_thr.set(cfg.up_threshold);
                    }
                    calib_margin.set(cfg.calib_margin);
                    motion_axis.set(match (cfg.motion_x, cfg.motion_y) {
                        (Some(x), Some(y)) => Some([x, y]),
                        _ => None,
                    });
                    static_band.set(cfg.static_band);
                }
                _ => {
                    down_thr.set(def_down);
                    up_thr.set(def_up);
                    calib_margin.set(CALIB_DEFAULT_MARGIN);
                    motion_axis.set(None);
                    static_band.set(None);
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

    // Save the current thresholds to the DB (called when the slider is
    // released). The motion vector and static band are kept (None = preserve).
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
                        motion_x: None,
                        motion_y: None,
                        static_band: None,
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

    // Finish guided calibration manually: thresholds from the observed range →
    // DB. Uses the SAME percentile + reachability path as the auto-finish.
    // The motion vector / static band are updated only by the auto-finish
    // (None here keeps the stored values).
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
        let shape = shape_of(&exercises.get_untracked(), &ex);
        // Robust-amplitude gate: judge the sustained (p5/p95) range, not the
        // raw min/max that transient strays inflate.
        let min_amp = shape
            .as_ref()
            .map(|s| s.defaults.min_amplitude)
            .unwrap_or(0.3);
        let amp = robust_amplitude(&samples).unwrap_or(max - min);
        if samples.len() < 10 || amp < min_amp {
            info.set(format!(
                "Амплитуда слишком мала ({amp:.2} < {min_amp:.2}) — калибровка не сохранена; выполняйте повторения с достаточной амплитудой."
            ));
            calibrating.set(false);
            return;
        }
        let margin = clamp_calib_margin(calib_margin.get_untracked());
        let (down, up) = calibrate_thresholds(&samples, margin);
        // Truncation gate: the working limb outside the frame in a significant
        // share of frames compresses the observed range — reject.
        let trunc_frac = calib_trunc_frac.get_untracked();
        if trunc_frac > CALIB_MAX_TRUNC_FRAC {
            info.set(format!(
                "Калибровка не сохранена: рабочая конечность выходит за кадр в {:.0}% кадров — амплитуда обрезана. Отойдите на 2–3 метра от камеры, чтобы вся амплитуда движения помещалась в кадр с запасом.",
                trunc_frac * 100.0
            ));
            calibrating.set(false);
            return;
        }
        let close_frac = calib_close_frac.get_untracked();
        if close_frac > CALIB_MAX_CLOSE_FRAC {
            info.set(format!(
                "Калибровка не сохранена: вы слишком близко к камере ({:.0}% кадров) — тело заполняет кадр, измерение искажено перспективой. Отойдите на 2–3 метра, чтобы тело целиком помещалось в кадр.",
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
                        motion_x: None,
                        motion_y: None,
                        static_band: None,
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

    // Start guided calibration: a readiness countdown first, then range
    // collection by reps. The camera must be running.
    let start_calibration = Callback::new(move |_: ()| {
        if running.get()
            && !calibrating.get()
            && calib_countdown.get() == 0
            && !countdown_active.get()
        {
            calib_reps.set(0);
            calib_range.set(None);
            scroll_camera_into_view();
            countdown_active.set(true);
            spawn_local(async move {
                let done = run_countdown(running, status, calib_countdown, pose_ready, info).await;
                countdown_active.set(false);
                if done && running.get() {
                    calibrating.set(true);
                    info.set(format!(
                        "Сделайте {} медленных повторений…",
                        CALIB_REPS_NEEDED
                    ));
                }
            });
        }
    });

    // "Finish exercise": stop the camera and show the list of draft sets.
    let finish_exercise = Callback::new(move |_: ()| {
        calib_countdown.set(0);
        stop_camera(running, stream_sig, status, reps, fps, calibrating);
        let ex = exercise.get_untracked();
        spawn_local(async move {
            // Wait for the detection loop to finish: its tail persists the set
            // that was still in progress.
            for _ in 0..DRAIN_MAX_ITERS {
                if !task_alive.get() {
                    break;
                }
                sleep_ms(DRAIN_POLL_MS).await;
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
                error_msg.set("Камера: направление не сохранено".to_string());
            }
        });
    });

    // Toggle NNAPI (NPU/GPU) inference and persist the choice.
    let toggle_nnapi = Callback::new(move |_: ()| {
        nnapi_on.update(|v| *v = !*v);
        let value = if nnapi_on.get() { "1" } else { "0" };
        spawn_local(async move {
            let mut failed = false;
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
                nnapi_on.update(|v| *v = !*v);
                error_msg.set("NNAPI: настройка не сохранена".to_string());
            }
        });
    });

    // Cycle the inference thread pool (auto → 2 → 4) and persist.
    let cycle_threads = Callback::new(move |_: ()| {
        let prev = pose_threads.get();
        pose_threads.update(|v| {
            *v = match *v {
                0 => 2,
                2 => 4,
                _ => 0,
            };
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
                pose_threads.set(prev);
                error_msg.set("Пулы потоков: настройка не сохранена".to_string());
            }
        });
    });

    // Toggle the pose model (Lightning 192 ↔ Thunder 256 INT8) and persist.
    let cycle_model = Callback::new(move |_: ()| {
        let prev = pose_thunder.get();
        pose_thunder.update(|v| *v = !*v);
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
                pose_thunder.set(prev);
                reset_seq.update(|s| *s += 1);
                error_msg.set("Модель позы: настройка не сохранена".to_string());
            }
        });
    });

    // "Поделиться логом": hand the diagnostic log out of the WebView.
    let share_log = Callback::new(move |_: ()| {
        let text = log_lines.get_untracked().join("\n");
        if text.is_empty() {
            info.set("Лог пуст — сначала проведи сессию детекции".into());
            return;
        }
        spawn_local(async move {
            match share_log_text(&text).await {
                Some(ShareChannel::Shared) => {}
                Some(ShareChannel::Copied) => {
                    info.set("Лог скопирован в буфер обмена — вставь его в мессенджер".into());
                }
                None => error_msg.set(
                    "Не удалось скопировать лог: меню «поделиться» и буфер обмена недоступны"
                        .to_string(),
                ),
            }
        });
    });

    // "Начать": show the confirmation modal instead of starting immediately.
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

    // Start the session: camera + detection loop, plus the readiness countdown.
    let begin_session = Callback::new(move |_: ()| {
        task_alive.set(true);
        status.set(Status::Loading);
        error_msg.set(String::new());
        info.set(String::new());
        sets_saved.set(0);
        // A fresh exercise session — drop the draft sets from previous
        // measurements (best-effort).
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
            error_msg.set("video-элемент не найден".to_string());
            task_alive.set(false);
            return;
        };
        let Some(canvas) = el_by_id::<HtmlCanvasElement>("trainer-canvas") else {
            task_alive.set(false);
            return;
        };
        let Some(capture) = el_by_id::<HtmlCanvasElement>("trainer-capture") else {
            status.set(Status::Error);
            error_msg.set("capture-элемент не найден".to_string());
            task_alive.set(false);
            return;
        };
        if let Some(ctx) = ctx2d(&canvas) {
            ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
        }

        // The selected exercise WITH its shape description (the detection loop
        // measures against it).
        let Some(exercise_view) = exercises
            .get()
            .iter()
            .find(|e| e.id == exercise.get())
            .cloned()
        else {
            status.set(Status::Error);
            error_msg.set("Упражнение не найдено в каталоге тренера".to_string());
            task_alive.set(false);
            return;
        };
        let sig = LoopSignals {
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
        };
        spawn_local(async move {
            run_detection_loop(sig, video, canvas, capture, exercise_view, task_alive).await;
        });
        // Readiness countdown over the camera: recording starts when it ends;
        // if the modal's «Калибровать» was pressed, calibration starts instead.
        countdown_active.set(true);
        spawn_local(async move {
            let done = run_countdown(running, status, calib_countdown, pose_ready, info).await;
            countdown_active.set(false);
            if done {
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

    // Modal «Калибровать»: same start, but calibration begins right after.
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
                                let ex = exercise.get();
                                let list = exercises.get();
                                let name = list.iter().find(|e| e.id == ex)
                                    .map(|e| e.name.as_str())
                                    .unwrap_or("…");
                                let pair = list.iter().find(|e| e.id == ex)
                                    .is_some_and(|e| e.shape.pair);
                                format!("{}{}", name, if pair { " · по руке" } else { "" })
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
                                each=move || exercises.get()
                                key=|e: &TrainerExerciseView| e.id.clone()
                                let:ex
                            >
                                <option value=ex.id>{ex.name.clone()}</option>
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

            <CameraPanel
                status=status
                running=running
                facing_front=facing_front
                nnapi_on=nnapi_on
                pose_threads=pose_threads
                pose_thunder=pose_thunder
                reps=reps
                phase=phase
                sets_saved=sets_saved
                live_stroke=live_stroke
                fps=fps
                calib_countdown=calib_countdown
                calibrating=calibrating
                rep_pulse=rep_pulse
                form_hint=form_hint
                flip_camera=flip_camera
                toggle_nnapi=toggle_nnapi
                cycle_threads=cycle_threads
                cycle_model=cycle_model
            />

            <Show when=move || running.get()>
                <Show when=move || view_warning.get()>
                    <div class="view-warning">
                        "⚠ Камера стоит на оси тела — измерение искажено, счёт ненадёжен. Разверните камеру сбоку (перпендикулярно телу), отойдите на 2–3 метра и откалибруйте упражнение заново."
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
                // Debug readout for paired exercises.
                <Show when=move || exercises.get().iter().any(|e| e.id == exercise.get() && e.shape.pair)>
                    <div
                        class="muted small"
                        style="margin-top:6px;font-family:monospace;font-size:11px;word-break:break-word"
                    >
                        {move || dbg_pair.get()}
                    </div>
                </Show>
                // Diagnostic log panel.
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

            <CalibrationPanel
                running=running
                calibrating=calibrating
                calib_reps=calib_reps
                calib_countdown=calib_countdown
                countdown_active=countdown_active
                down_thr=down_thr
                up_thr=up_thr
                calib_margin=calib_margin
                stroke_offset=stroke_offset
                start_calibration=start_calibration
                finish_calibration=finish_calibration
                persist_thresholds=persist_thresholds
                persist_stroke_offset=persist_stroke_offset
            />

            <Show when=move || exercises.get().iter().any(|e| e.id == exercise.get() && e.shape.pair)>
                <div class="muted small" style="margin-top:8px">
                    "Парное: работайте поочерёдно каждой рукой — в подход запишется сумма повторений."
                </div>
            </Show>
            </Show>

            <Show when=move || reviewing.get()>
                <ReviewScreen
                    exercise_name=exercise_name
                    edits=edits_sig
                    saving=saving_set
                    on_done=finish_review
                />
            </Show>

            // Pre-start confirmation: recording begins once the readiness
            // countdown after «ОК» ends.
            <Show when=move || confirm_start.get()>
                <StartModal
                    on_ok=confirm_start_cb
                    on_calibrate=confirm_calibrate_cb
                    hint=shape_of(&exercises.get(), &exercise.get())
                        .map(|s| s.hint)
                        .unwrap_or_default()
                />
            </Show>
        </div>
    }
}

/// WebView version string for diagnostics, parsed from the user agent.
fn webview_version_from(ua: &str) -> String {
    if let Some(i) = ua.find("Chrome/") {
        let digits: String = ua[i + 7..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        format!("WebView: Chrome {digits}")
    } else {
        "WebView: неизвестен".to_string()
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
