//! Цикл детекции: захват кадра → IPC `pose_frame` → скелет + счётчик
//! повторений + guided-калибровка + автосохранение драфт-подходов.
//!
//! Вынесен из `TrainerView` в хелпер: компонент только собирает сигналы и
//! запускает задачу, а вся циклическая логика живёт здесь.

use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlVideoElement, MediaStream};

use bandlog_core::model::{PoseConfigArgs, PoseConfigView, SaveSetDraftArgs, SetDraftView};
use bandlog_core::rep_counter::{
    CycleCounter, Phase, RepConfig, RepDetector, Side, active_side, thresholds_from_range,
};

use super::camera::{
    KeyPoint, PoseFrameArgs, capture_jpeg_b64, ctx2d, draw_skeleton, js_now, next_frame,
    open_camera, wait_video_ready,
};
use super::catalog::{MIN_MOTION, exercise_def, joint_angle, joint_angles_both};
use super::enums::Status;
use crate::ipc;

/// Сколько повторений просим для guided-калибровки.
pub const CALIB_REPS_NEEDED: u32 = 3;

/// Минимальный интервал между двумя инференсами, мс (~28 FPS максимум).
///
/// Камера отдаёт кадры чаще, чем конвейер успевает их обработать (захват →
/// кодирование → IPC → декод → инференс → отрисовка). Прогонять каждый кадр
/// бессмысленно: повторение всегда длится 500 мс+, а лишние кадры — это
/// CPU и батарея. Раньше инференс шёл на каждый кадр, а показанный FPS был
/// частотой итераций цикла, а не реальной детекции.
const MIN_INFER_INTERVAL_MS: f64 = 36.0;

/// Через сколько миллисекунд без новых повторений подход автосохраняется (драфт).
const AUTO_SAVE_MS: f64 = 5000.0;

/// Сигналы, которые читает и пишет цикл детекции.
pub struct LoopSignals {
    pub running: RwSignal<bool>,
    pub stream_sig: RwSignal<Option<JsValue>>,
    pub status: RwSignal<Status>,
    pub error_msg: RwSignal<String>,
    pub reps: RwSignal<u32>,
    pub phase: RwSignal<Phase>,
    pub fps: RwSignal<u32>,
    pub calibrating: RwSignal<bool>,
    pub calib_reps: RwSignal<u32>,
    pub calib_range: RwSignal<Option<(f32, f32)>>,
    pub calib_countdown: RwSignal<u8>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    pub reset_seq: RwSignal<u32>,
    pub sets_saved: RwSignal<u32>,
    pub info: RwSignal<String>,
    pub facing_front: RwSignal<bool>,
    pub flip_seq: RwSignal<u32>,
}

/// Запустить камеру и крутить цикл детекции, пока камера не остановлена.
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
    } = sig;

    // 1. Камера (фронтальная или основная — по сигналу).
    let stream = match open_camera(facing_front.get()).await {
        Ok(s) => s,
        Err(e) => {
            status.set(Status::Error);
            error_msg.set(e);
            task_alive.set(false);
            return;
        }
    };

    // 2. Видео — сразу (превью независимо от детекции).
    video.set_src_object(Some(&stream));
    if let Err(e) = video.play() {
        status.set(Status::Error);
        error_msg.set(format!("play(): {e:?}"));
        task_alive.set(false);
        return;
    }
    stream_sig.set(Some(stream.unchecked_ref::<JsValue>().clone()));
    running.set(true); // кнопка → «Закончить упражнение», остановка возможна уже сейчас

    if !wait_video_ready(&video, running).await {
        task_alive.set(false);
        return;
    }
    status.set(Status::Running);

    // 3. Цикл: захват кадра → IPC pose_frame → скелет + счётчик.
    let mut detector = RepDetector::new(RepConfig {
        down_threshold: down_thr.get_untracked(),
        up_threshold: up_thr.get_untracked(),
        bottom_timeout_ms: 3_000,
    });
    let mut cycle = CycleCounter::new();
    let mut calib_min = f32::MAX;
    let mut calib_max = f32::MIN;
    let mut was_calibrating = calibrating.get();
    let mut last_reset = reset_seq.get();
    let mut last_video_time = -1.0f64;
    let mut last_angle: Option<f32> = None;
    // Автосохранение подхода: последний счёт повторений и время его роста.
    let mut last_rep_count: u32 = 0;
    let mut last_rep_time = js_now();
    // Парные упражнения: сглаженные углы сторон + активная сторона.
    let mut prev_l_sm: Option<f32> = None;
    let mut prev_r_sm: Option<f32> = None;
    let mut last_side: Option<Side> = None;
    let def = exercise_def(&exercise_id);
    // Счётчик инференсов (а не итераций цикла) — то, что реально показывает
    // скорость детекции. Плюс время последнего инференса для throttle'а.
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

        // Переключение камеры: пересобрать поток при смене facing.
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
            last_angle = None;
            continue;
        }

        let ct = video.current_time();
        if ct == last_video_time {
            continue; // нового кадра нет
        }
        last_video_time = ct;

        // Throttle: захват и кодирование кадра стоят дороже, чем интервал до
        // следующего инференса, поэтому кадр пропускаем, а не обрабатываем.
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
                    last_angle = None;
                    if let Some(ctx) = ctx2d(&canvas) {
                        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
                    }
                } else {
                    draw_skeleton(&canvas, &video, &kps);

                    // Transition калибровки: при старте сбросить счётчик.
                    let cal = calibrating.get_untracked();
                    if cal != was_calibrating {
                        if cal {
                            cycle.reset();
                            calib_min = f32::MAX;
                            calib_max = f32::MIN;
                            calib_reps.set(0);
                        }
                        was_calibrating = cal;
                    }

                    if calibrating.get_untracked() {
                        // Guided-калибровка: угол выбранной стороны, копим диапазон.
                        if let Some(angle) = joint_angle(def, &kps) {
                            let smooth = last_angle.map(|p| 0.5 * angle + 0.5 * p).unwrap_or(angle);
                            last_angle = Some(smooth);
                            calib_min = calib_min.min(smooth);
                            calib_max = calib_max.max(smooth);
                            calib_range.set(Some((calib_min, calib_max)));
                            if cycle.update(smooth) {
                                calib_reps.set(cycle.reps());
                                if cycle.reps() >= CALIB_REPS_NEEDED {
                                    let (down, up) = thresholds_from_range(calib_min, calib_max);
                                    down_thr.set(down);
                                    up_thr.set(up);
                                    let saved = ipc::call::<_, PoseConfigView>(
                                        "save_pose_config",
                                        &serde_json::json!({
                                            "args": PoseConfigArgs {
                                                exercise_id: exercise_id.clone(),
                                                down_threshold: down,
                                                up_threshold: up,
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
                        // Отсчёт перед калибровкой: пользователь готовится, счёт не ведём.
                    } else if def.pair {
                        // Парное: активная сторона по движению, счёт копится.
                        let (l_raw, r_raw) = joint_angles_both(def, &kps);
                        let l_sm = l_raw.map(|a| prev_l_sm.map(|p| 0.5 * a + 0.5 * p).unwrap_or(a));
                        let r_sm = r_raw.map(|a| prev_r_sm.map(|p| 0.5 * a + 0.5 * p).unwrap_or(a));
                        let active = active_side(l_sm, r_sm, prev_l_sm, prev_r_sm, MIN_MOTION);
                        prev_l_sm = l_sm;
                        prev_r_sm = r_sm;
                        if let Some(side) = active {
                            if Some(side) != last_side {
                                detector.reset(); // новая рука: сброс фазы, счёт копится
                                last_side = Some(side);
                            }
                            let angle = if side == Side::Left {
                                l_sm.unwrap_or(0.0)
                            } else {
                                r_sm.unwrap_or(0.0)
                            };
                            // Чтение сигналов по кадру — только untracked: подписка
                            // здесь не нужна (цикл и так опрашивает их сам),
                            // а get() каждый кадр платит за реактивный механизм.
                            let rs = reset_seq.get_untracked();
                            if rs != last_reset {
                                detector.restart();
                                last_reset = rs;
                            }
                            detector
                                .set_thresholds(down_thr.get_untracked(), up_thr.get_untracked());
                            let now = js_now();
                            detector.update(angle, now as u64);
                            reps.set(detector.reps());
                            phase.set(detector.phase());
                        }
                    } else if let Some(angle) = joint_angle(def, &kps) {
                        // Непарное: угол выбранной стороны.
                        let smooth = last_angle.map(|p| 0.5 * angle + 0.5 * p).unwrap_or(angle);
                        last_angle = Some(smooth);
                        let rs = reset_seq.get_untracked();
                        if rs != last_reset {
                            detector.restart();
                            last_reset = rs;
                        }
                        detector.set_thresholds(down_thr.get_untracked(), up_thr.get_untracked());
                        let now = js_now();
                        detector.update(smooth, now as u64);
                        reps.set(detector.reps());
                        phase.set(detector.phase());
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                web_sys::console::error_1(&JsValue::from_str(&format!("pose_frame: {e}")));
                // терпим короткими сбоями, но падаем при устойчивой ошибке
                if err_count >= 20 {
                    status.set(Status::Error);
                    error_msg.set(e);
                    break;
                }
            }
        }

        // Автосохранение подхода: 5 секунд без новых повторений →
        // драфт-подход в БД и старт нового сета (счёт обнуляется).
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

    // Не перезаписывать ошибку: пользователь должен её увидеть.
    if status.get() != Status::Error {
        status.set(Status::Idle);
    }
    running.set(false);
    calibrating.set(false);
    task_alive.set(false);
}
