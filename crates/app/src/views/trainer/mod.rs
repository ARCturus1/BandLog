//! Экран «Тренер»: камера + скелет позы + счётчик повторений + калибровка.
//!
//! Пайплайн: getUserMedia → <video> → захват кадра в JPEG (base64)
//! → IPC pose_frame → нативный MoveNet (ONNX Runtime, Rust) → 17 ключевых
//! точек → canvas-оверлей скелета → RepDetector (bandlog-core) считает
//! повторения. Оркестрация (сигналы, колбэки, разметка) — здесь; камера/рендер,
//! каталог упражнений, цикл детекции и экран итога вынесены в подмодули.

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
use bandlog_core::rep_counter::{Phase, thresholds_from_range};

use camera::{ctx2d, el_by_id, sleep_ms, stop_camera};
use catalog::{EXERCISES, ExerciseDef, exercise_def};
use components::ReviewScreen;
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
    let running = RwSignal::new(false);
    let sets_saved = RwSignal::new(0u32);
    // Выбранное упражнение и его угловые пороги (загружаются из БД).
    let exercise = RwSignal::new("ex-squat".to_string());
    let down_thr = RwSignal::new(100.0f32);
    let up_thr = RwSignal::new(160.0f32);
    // Калибровка.
    let calibrating = RwSignal::new(false);
    let calib_reps = RwSignal::new(0u32);
    let calib_range = RwSignal::new(Option::<(f32, f32)>::None);
    // Отсчёт перед калибровкой: 5…1 секунд «приготовьтесь», потом сбор по повторениям.
    let calib_countdown = RwSignal::new(0u8);
    // Живая задача (камера+цикл) и поток.
    let task_alive = RwSignal::new(false);
    let stream_sig: RwSignal<Option<JsValue>> = RwSignal::new(None);
    // Сброс счётчика повторений (инкремент при сохранении подхода).
    let reset_seq = RwSignal::new(0u32);
    let saving_set = RwSignal::new(false);
    // Режим камеры: true — фронтальная, false — тыловая (сохраняется в БД).
    let facing_front = RwSignal::new(false);
    let flip_seq = RwSignal::new(0u32);

    // Экран «Итог упражнения»: редактируемый список драфт-подходов.
    let reviewing = RwSignal::new(false);
    let edits_sig: RwSignal<Vec<SetEdit>> = RwSignal::new(Vec::new());

    // Версия WebView — контекст для диагностики по скриншоту.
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

    // Загрузить пороги упражнения (из БД либо дефолт) при смене выбора.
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
                }
                _ => {
                    down_thr.set(def.default_down);
                    up_thr.set(def.default_up);
                }
            }
        });
    });

    // Загрузить сохранённый режим камеры при входе на экран.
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

    // Остановить камеру при уходе с экрана.
    Effect::new(move |_| {
        on_cleanup(move || {
            stop_camera(running, stream_sig, status, reps, fps, calibrating);
        });
    });

    // Сохранить текущие пороги в БД (вызывается при отпускании ползунка).
    let persist_thresholds = Callback::new(move |_: ()| {
        let ex = exercise.get_untracked();
        let down = down_thr.get_untracked();
        let up = up_thr.get_untracked();
        spawn_local(async move {
            if let Err(e) = ipc::call::<_, PoseConfigView>(
                "save_pose_config",
                &serde_json::json!({
                    "args": PoseConfigArgs {
                        exercise_id: ex,
                        down_threshold: down,
                        up_threshold: up,
                    }
                }),
            )
            .await
            {
                web_sys::console::error_1(&format!("save_pose_config: {e}").into());
            }
        });
    });

    // Завершить guided-калибровку: пороги из наблюдаемого диапазона → БД.
    let finish_calibration = Callback::new(move |_: ()| {
        if !calibrating.get_untracked() {
            return;
        }
        calibrating.set(false);
        let Some((min, max)) = calib_range.get_untracked() else {
            return;
        };
        if max - min < 15.0 {
            info.set("Амплитуда слишком мала — калибровка не сохранена".into());
            return;
        }
        let (down, up) = thresholds_from_range(min, max);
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

    // Начать guided-калибровку: сначала отсчёт 5 секунд («приготовьтесь»),
    // затем сбор диапазона по повторениям. Нужна включённая камера.
    let start_calibration = move |_| {
        if running.get() && !calibrating.get() && calib_countdown.get() == 0 {
            calib_reps.set(0);
            calib_range.set(None);
            calib_countdown.set(5);
            info.set("Приготовьтесь…".into());
            spawn_local(async move {
                for i in (1..=5u8).rev() {
                    if !running.get() {
                        calib_countdown.set(0);
                        info.set(String::new());
                        return;
                    }
                    calib_countdown.set(i);
                    sleep_ms(1000).await;
                }
                calib_countdown.set(0);
                if running.get() {
                    calibrating.set(true);
                    info.set(format!(
                        "Сделайте {} медленных повторений…",
                        CALIB_REPS_NEEDED
                    ));
                }
            });
        }
    };

    // «Закончить упражнение»: остановить камеру и показать список драфт-подходов.
    let finish_exercise = Callback::new(move |_: ()| {
        calib_countdown.set(0);
        stop_camera(running, stream_sig, status, reps, fps, calibrating);
        let ex = exercise.get_untracked();
        spawn_local(async move {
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

    // «Готово»: записать драфт-подходы упражнения в тренировку и очистить их.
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

    // Переключить фронтальную/тыловую камеру и сохранить выбор в БД.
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

    let start = move |_| {
        if running.get() {
            calib_countdown.set(0);
            stop_camera(running, stream_sig, status, reps, fps, calibrating);
            return;
        }
        if task_alive.get() {
            return; // задача уже выполняется — не плодим параллельные
        }
        task_alive.set(true);
        status.set(Status::Loading);
        error_msg.set(String::new());
        info.set(String::new());
        sets_saved.set(0);
        // Свежая сессия упражнения — убрать драфт-подходы от прошлых замеров.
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
            fps,
            calibrating,
            calib_reps,
            calib_range,
            calib_countdown,
            down_thr,
            up_thr,
            reset_seq,
            sets_saved,
            info,
            facing_front,
            flip_seq,
        };
        spawn_local(async move {
            run_detection_loop(sig, video, canvas, capture, exercise_id, task_alive).await;
        });
    };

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
                <Show when=move || !calibrating.get() && (calib_countdown.get() > 0)>
                    <div class="muted small" style="margin-top:8px">
                        "Приготовьтесь… " {move || calib_countdown.get()} " с"
                    </div>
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
                            }
                        }
                        on:change=move |_| persist_thresholds.run(())
                    />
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
        </div>
    }
}
