//! Экран «Тренер»: камера + скелет позы + счётчик повторений.
//!
//! Пайплайн: getUserMedia → `<video>` → захват кадра в JPEG (base64)
//! → IPC `pose_frame` → нативный MoveNet (ONNX Runtime, Rust) → 17 ключевых
//! точек → `<canvas>`-оверлей скелета → RepDetector (bandlog-core) считает
//! повторения. Инференс живёт на нативной стороне (вне main-потока WebView),
//! поэтому интерфейс остаётся отзывчивым.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, MediaStream,
    MediaStreamConstraints, MediaTrackConstraints,
};

use bandlog_core::rep_counter::{Phase, RepConfig, RepDetector, angle_deg};

use crate::ipc;

/// Ключевая точка позы: нормализованные координаты (0..1) + уверенность.
#[derive(Deserialize, Clone, Copy)]
struct KeyPoint {
    x: f32,
    y: f32,
    score: f32,
}

/// Аргумент команды `pose_frame`: JPEG-кадр в base64 (без data-URI префикса).
#[derive(Serialize)]
struct PoseFrameArgs {
    image: String,
}

/// Соединения скелета MoveNet (17 точек, COCO-порядок): пары индексов.
const CONNECTIONS: &[(usize, usize)] = &[
    (0, 1),
    (0, 2),
    (1, 3),
    (2, 4), // голова
    (5, 6), // плечи
    (5, 7),
    (7, 9), // левая рука
    (6, 8),
    (8, 10), // правая рука
    (5, 11),
    (6, 12),  // плечи-бёдра
    (11, 12), // бёдра
    (11, 13),
    (13, 15), // левая нога
    (12, 14),
    (14, 16), // правая нога
];
// Индексы для угла колена (hip/knee/ankle).
const L_HIP: usize = 11;
const L_KNEE: usize = 13;
const L_ANKLE: usize = 15;
const R_HIP: usize = 12;
const R_KNEE: usize = 14;
const R_ANKLE: usize = 16;
/// Минимальная уверенность точки, чтобы рисовать её / использовать в счёте.
const MIN_SCORE: f32 = 0.3;
/// Максимальная ширина захватываемого кадра (модель всё равно сжимает до 192).
const CAPTURE_W: u32 = 320;

/// Состояние экрана для UI.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Idle,
    Loading,
    Running,
    Error,
}

/// Отдать event loop (~8 мс через setTimeout): UI остаётся отзывчивым, а
/// кнопка «Стоп» обрабатывается. Без этого цикл детекции крутится холостым
/// спинном и блокирует main-поток WebView.
async fn next_frame() {
    if web_sys::window().is_none() {
        return;
    }
    let timer = js_sys::eval("new Promise(r => setTimeout(r, 8))");
    if let Ok(p) = timer.and_then(|v| v.dyn_into::<js_sys::Promise>()) {
        let _ = JsFuture::from(p).await;
    }
}

/// 2D-контекст canvas (web-sys даёт generic get_context — кастим).
fn ctx2d(canvas: &HtmlCanvasElement) -> Option<CanvasRenderingContext2d> {
    canvas
        .get_context("2d")
        .ok()?
        .and_then(|obj| obj.dyn_into::<CanvasRenderingContext2d>().ok())
}

/// Найти элемент по id и привести к web-sys-типу.
fn el_by_id<T: wasm_bindgen::JsCast + Clone>(id: &str) -> Option<T> {
    let doc = web_sys::window()?.document()?;
    let el = doc.get_element_by_id(id)?;
    el.dyn_ref::<T>().cloned()
}

fn js_now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

/// Захватить текущий кадр видео как JPEG (base64) через offscreen-canvas.
/// Кадр ужимается до CAPTURE_W по ширине с сохранением пропорций.
fn capture_jpeg_b64(video: &HtmlVideoElement, capture: &HtmlCanvasElement) -> Option<String> {
    let vw = video.video_width() as f64;
    let vh = video.video_height() as f64;
    if vw <= 0.0 || vh <= 0.0 {
        return None;
    }
    let cw = vw.min(CAPTURE_W as f64) as u32;
    let ch = ((cw as f64) * vh / vw).round().max(1.0) as u32;
    if capture.width() != cw || capture.height() != ch {
        capture.set_width(cw);
        capture.set_height(ch);
    }
    let ctx = ctx2d(capture)?;
    ctx.draw_image_with_html_video_element_and_dw_and_dh(video, 0.0, 0.0, cw as f64, ch as f64)
        .ok()?;
    let url = capture.to_data_url_with_type("image/jpeg").ok()?;
    url.split_once(',').map(|(_, b64)| b64.to_string())
}

/// Нарисовать скелет MoveNet поверх видео (оверлей-canvas).
fn draw_skeleton(canvas: &HtmlCanvasElement, video: &HtmlVideoElement, kps: &[KeyPoint]) {
    let vw = video.video_width() as f64;
    let vh = video.video_height() as f64;
    if vw <= 0.0 || vh <= 0.0 {
        return;
    }
    if (canvas.width() as f64) != vw || (canvas.height() as f64) != vh {
        canvas.set_width(vw as u32);
        canvas.set_height(vh as u32);
    }
    let Some(ctx) = ctx2d(canvas) else {
        return;
    };
    ctx.clear_rect(0.0, 0.0, vw, vh);

    // Линии скелета.
    ctx.set_stroke_style_str("#22d3ee");
    ctx.set_line_width(3.0);
    ctx.begin_path();
    for &(a, b) in CONNECTIONS {
        let (Some(la), Some(lb)) = (kps.get(a), kps.get(b)) else {
            continue;
        };
        if la.score < MIN_SCORE || lb.score < MIN_SCORE {
            continue;
        }
        ctx.move_to(la.x as f64 * vw, la.y as f64 * vh);
        ctx.line_to(lb.x as f64 * vw, lb.y as f64 * vh);
    }
    ctx.stroke();

    // Суставы.
    ctx.set_fill_style_str("#f43f5e");
    for kp in kps {
        if kp.score < MIN_SCORE {
            continue;
        }
        ctx.begin_path();
        let _ = ctx.arc(
            kp.x as f64 * vw,
            kp.y as f64 * vh,
            5.0,
            0.0,
            std::f64::consts::PI * 2.0,
        );
        ctx.fill();
    }
}

/// Угол колена (hip→knee→ankle) для более уверенной стороны; None — нет данных.
fn knee_angle(kps: &[KeyPoint]) -> Option<f32> {
    let side = |hip: usize, knee: usize, ankle: usize| -> Option<(f32, f32)> {
        let (h, k, a) = (kps.get(hip)?, kps.get(knee)?, kps.get(ankle)?);
        if h.score < MIN_SCORE || k.score < MIN_SCORE || a.score < MIN_SCORE {
            return None;
        }
        Some((
            h.score + k.score + a.score,
            angle_deg((h.x, h.y), (k.x, k.y), (a.x, a.y)),
        ))
    };
    let left = side(L_HIP, L_KNEE, L_ANKLE);
    let right = side(R_HIP, R_KNEE, R_ANKLE);
    match (left, right) {
        (Some((sl, al)), Some((sr, ar))) => Some(if sl >= sr { al } else { ar }),
        (Some((_, a)), None) => Some(a),
        (None, Some((_, a))) => Some(a),
        (None, None) => None,
    }
}

/// Остановить камеру и сбросить состояние. Сигналы — Copy+Send, поэтому
/// функция годится и для on_cleanup (требует Send+Sync).
fn stop_camera(
    running: RwSignal<bool>,
    stream_sig: RwSignal<Option<JsValue>>,
    status: RwSignal<Status>,
    reps: RwSignal<u32>,
    fps: RwSignal<u32>,
) {
    running.set(false);
    let stream = stream_sig.get();
    stream_sig.set(None);
    if let Some(v) = stream
        && let Ok(stream) = v.dyn_into::<MediaStream>()
    {
        let tracks = stream.get_tracks();
        for i in 0..tracks.length() {
            if let Some(t) = tracks.get(i).dyn_ref::<web_sys::MediaStreamTrack>() {
                t.stop();
            }
        }
    }
    if let Some(video) = el_by_id::<HtmlVideoElement>("trainer-video") {
        let _ = video.pause();
        video.set_src_object(None);
    }
    // Очистить canvas — иначе «призрак» прошлой детекции остаётся на экране.
    if let Some(canvas) = el_by_id::<HtmlCanvasElement>("trainer-canvas")
        && let Some(ctx) = ctx2d(&canvas)
    {
        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
    }
    status.set(Status::Idle);
    reps.set(0);
    fps.set(0);
}

#[component]
pub fn TrainerView() -> impl IntoView {
    let status = RwSignal::new(Status::Idle);
    let error_msg = RwSignal::new(String::new());
    let stage = RwSignal::new(String::new());
    let reps = RwSignal::new(0u32);
    let fps = RwSignal::new(0u32);
    let phase = RwSignal::new(Phase::Top);
    let running = RwSignal::new(false);
    // Живая задача (камера+цикл). Защита от параллельных запусков.
    let task_alive = RwSignal::new(false);
    // Живой MediaStream (JsValue — Send+Sync) для остановки камеры.
    let stream_sig: RwSignal<Option<JsValue>> = RwSignal::new(None);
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

    // Остановить камеру при уходе с экрана.
    Effect::new(move |_| {
        on_cleanup(move || {
            stop_camera(running, stream_sig, status, reps, fps);
        });
    });

    let start = move |_| {
        if running.get() {
            stop_camera(running, stream_sig, status, reps, fps);
            return;
        }
        if task_alive.get() {
            return; // задача уже выполняется — не плодим параллельные
        }
        task_alive.set(true);
        status.set(Status::Loading);
        error_msg.set(String::new());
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
        // Очистить canvas от прошлого скелета.
        if let Some(ctx) = ctx2d(&canvas) {
            ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
        }

        spawn_local(async move {
            // 1. Камера (задняя).
            let stream_res = async {
                let Some(window) = web_sys::window() else {
                    return Err("нет window".to_string());
                };
                let constraints = MediaStreamConstraints::new();
                let vt = MediaTrackConstraints::new();
                vt.set_facing_mode_str("environment");
                constraints.set_video_media_track_constraints(&vt);
                constraints.set_audio_bool(false);

                let devices = window
                    .navigator()
                    .media_devices()
                    .map_err(|e| format!("mediaDevices: {e:?}"))?;
                let promise = devices
                    .get_user_media_with_constraints(&constraints)
                    .map_err(|e| format!("getUserMedia: {e:?}"))?;
                let stream = JsFuture::from(promise)
                    .await
                    .map_err(|e| format!("камера недоступна: {e:?}"))?;
                let stream: MediaStream = stream
                    .dyn_into()
                    .map_err(|_| "неожиданный тип потока".to_string())?;
                Ok::<MediaStream, String>(stream)
            }
            .await;

            let stream = match stream_res {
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
            running.set(true); // кнопка → «Стоп», остановка возможна уже сейчас

            // Дождаться реальных кадров (readyState >= HAVE_CURRENT_DATA).
            while (video.ready_state() < 2 || video.video_width() == 0) && running.get() {
                next_frame().await;
            }
            if !running.get() {
                task_alive.set(false);
                return;
            }
            status.set(Status::Running);

            // 3. Цикл: захват кадра → IPC pose_frame → скелет + счётчик.
            let mut detector = RepDetector::new(RepConfig::default());
            let mut last_video_time = -1.0f64;
            let mut last_angle: Option<f32> = None;
            let mut frames = 0u32;
            let mut fps_ts = js_now();
            let mut err_count = 0u32;

            loop {
                if !running.get() {
                    break;
                }
                next_frame().await;

                let ct = video.current_time();
                if ct == last_video_time {
                    continue; // нового кадра нет
                }
                last_video_time = ct;

                let Some(b64) = capture_jpeg_b64(&video, &capture) else {
                    continue;
                };
                match ipc::call::<PoseFrameArgs, Vec<KeyPoint>>(
                    "pose_frame",
                    &PoseFrameArgs { image: b64 },
                )
                .await
                {
                    Ok(kps) => {
                        err_count = 0;
                        if kps.is_empty() {
                            detector.reset();
                            last_angle = None;
                            if let Some(ctx) = ctx2d(&canvas) {
                                ctx.clear_rect(
                                    0.0,
                                    0.0,
                                    canvas.width() as f64,
                                    canvas.height() as f64,
                                );
                            }
                        } else {
                            draw_skeleton(&canvas, &video, &kps);
                            if let Some(angle) = knee_angle(&kps) {
                                // Сглаживаем угол (EMA) против шума детекции.
                                let smooth =
                                    last_angle.map(|p| 0.5 * angle + 0.5 * p).unwrap_or(angle);
                                last_angle = Some(smooth);
                                let now = js_now();
                                if detector.update(smooth, now as u64) {
                                    reps.set(detector.reps());
                                }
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

                frames += 1;
                let now = js_now();
                if now - fps_ts >= 1000.0 {
                    fps.set(frames);
                    frames = 0;
                    fps_ts = now;
                }
            }

            // Не перезаписывать ошибку: пользователь должен её увидеть.
            if status.get() != Status::Error {
                status.set(Status::Idle);
            }
            running.set(false);
            task_alive.set(false);
        });
    };

    view! {
        <div class="view">
            <div class="card">
                <div class="row spread">
                    <div>
                        <div class="muted">"Тренер по камере"</div>
                        <div class="muted small">"Приседания: угол колена"</div>
                        <div class="muted small">{webview_info}</div>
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
                <Show when=move || !stage.get().is_empty() && status.get() != Status::Running>
                    <div class="muted small" style="margin-top:6px">{move || stage.get()}</div>
                </Show>
            </div>

            <div class="cam-wrap card">
                <video
                    id="trainer-video"
                    playsinline=true
                    muted=true
                    autoplay=true
                ></video>
                <canvas id="trainer-canvas"></canvas>
                <canvas id="trainer-capture" style="display:none"></canvas>
            </div>

            <div class="card">
                <div class="row spread">
                    <div>
                        <div class="stat-big">{move || reps.get()}</div>
                        <div class="muted small">"повторений"</div>
                    </div>
                    <div>
                        <div class="stat-big">{move || fps.get()}</div>
                        <div class="muted small">"FPS"</div>
                    </div>
                    <div>
                        <div class="stat-big">
                            {move || match phase.get() {
                                Phase::Top => "—",
                                Phase::Down => "▼",
                            }}
                        </div>
                        <div class="muted small">"фаза"</div>
                    </div>
                </div>
                <Show when=move || status.get() == Status::Error>
                    <div class="error-text" style="margin-top:8px">
                        {move || error_msg.get()}
                    </div>
                </Show>
                <button
                    class="btn btn-primary btn-big"
                    style="margin-top:10px;width:100%"
                    on:click=start
                >
                    {move || if running.get() { "Стоп" } else { "Начать" }}
                </button>
            </div>
        </div>
    }
}
