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

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement};

use bandlog_core::model::{PoseConfigArgs, PoseConfigView, SetDraftView, SettingArgs};
use bandlog_core::rep_counter::{
    CALIB_DEFAULT_MARGIN, CALIB_MARGIN_MAX, CALIB_MARGIN_MIN, Phase, calibrate_thresholds,
    clamp_calib_margin,
};

use camera::{ctx2d, el_by_id, run_countdown, scroll_camera_into_view, sleep_ms, stop_camera};
use catalog::{EXERCISES, ExerciseDef, exercise_def};
use components::{CalibIndicator, CamCountdown, RepFlash, ReviewScreen, StartModal};
use detection::{CALIB_REPS_NEEDED, LoopSignals, run_detection_loop};
use enums::Status;
use review::{SetEdit, load_drafts};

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
    // Calibration.
    let calibrating = RwSignal::new(false);
    let calib_reps = RwSignal::new(0u32);
    let calib_range = RwSignal::new(Option::<(f32, f32)>::None);
    // Raw smoothed angle samples of the calibration session (written by the
    // detection loop) — the manual "Готово" computes the thresholds from them
    // with the same percentiles + reachability guard as the auto-finish.
    let calib_samples: RwSignal<Vec<f32>> = RwSignal::new(Vec::new());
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

    // "Exercise summary" screen: the editable list of draft sets.
    let reviewing = RwSignal::new(false);
    let edits_sig: RwSignal<Vec<SetEdit>> = RwSignal::new(Vec::new());

    // WebView version — context for diagnosing screenshots.
    let webview_info = {
        let ua = web_sys::window()
            .and_then(|w| w.navigator().user_agent().ok())
            .unwrap_or_default();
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
    };

    // Load the exercise thresholds (from the DB, or defaults) when the selection changes.
    Effect::new(move |_| {
        let ex = exercise.get();
        spawn_local(async move {
            let def = exercise_def(&ex);
            match ipc::call::<_, Option<PoseConfigView>>(
                "get_pose_config",
                &serde_json::json!({ "exerciseId": ex }),
            )
            .await
            {
                Ok(Some(cfg)) => {
                    down_thr.set(cfg.down_threshold);
                    up_thr.set(cfg.up_threshold);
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

    // Finish guided calibration: thresholds from the observed range → DB.
    // Uses the SAME percentile + reachability path as the auto-finish after
    // CALIB_REPS_NEEDED reps, so a manual early finish does not fall back to
    // raw min/max (a single transient keypoint dip would strand the band).
    let finish_calibration = Callback::new(move |_: ()| {
        if !calibrating.get_untracked() {
            return;
        }
        calibrating.set(false);
        let samples = calib_samples.get_untracked();
        let Some((min, max)) = calib_range.get_untracked() else {
            return;
        };
        if samples.len() < 10 || max - min < 15.0 {
            info.set("Амплитуда слишком мала — калибровка не сохранена".into());
            return;
        }
        let margin = clamp_calib_margin(calib_margin.get_untracked());
        let (down, up) = calibrate_thresholds(&samples, margin);
        let ex = exercise.get_untracked();
        down_thr.set(down);
        up_thr.set(up);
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
                Ok(_) => info.set("Калибровка сохранена".into()),
                Err(e) => error_msg.set(format!("сохранение калибровки: {e}")),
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
            let _ = ipc::call::<_, ()>(
                "set_setting",
                &serde_json::json!({
                    "args": SettingArgs {
                        key: "camera_facing".to_string(),
                        value: value.to_string(),
                    }
                }),
            )
            .await;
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
        {
            let ex_clear = exercise.get();
            spawn_local(async move {
                let _ = ipc::call::<_, ()>(
                    "clear_set_drafts",
                    &serde_json::json!({ "exerciseId": ex_clear }),
                )
                .await;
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
