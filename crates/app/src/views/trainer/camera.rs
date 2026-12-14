//! Камера и рендер позы: захват кадра (JPEG/base64), скелет MoveNet на
//! canvas, DOM/JS-хелперы, состояние камеры и её остановка.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, MediaStream,
    MediaStreamConstraints, MediaTrackConstraints,
};

use super::enums::Status;

/// Ключевая точка позы: нормализованные координаты (0..1) + уверенность.
#[derive(Deserialize, Clone, Copy)]
pub struct KeyPoint {
    pub x: f32,
    pub y: f32,
    pub score: f32,
}

/// Аргумент команды `pose_frame`: JPEG-кадр в base64 (без data-URI префикса).
#[derive(Serialize)]
pub struct PoseFrameArgs {
    pub image: String,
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

/// Минимальная уверенность точки, чтобы рисовать её / использовать в счёте.
pub const MIN_SCORE: f32 = 0.3;
/// Максимальная ширина захватываемого кадра. MoveNet ест 192×192, поэтому
/// широкий кадр ничего не даёт, а стоит дорого: base64 (+33% к байтам),
/// JSON-строка через IPC и декод масштабируются с площадью кадра.
const CAPTURE_W: u32 = 256;
/// Качество JPEG для кадра, который уходит на инференс. Дефолт браузера ~0.92,
/// для входа 192×192 это лишние байты в транспорте при нулевой пользе для углов.
const JPEG_QUALITY: f64 = 0.7;
/// Пауза «отдать цикл событий» между кадрами детекции, мс.
const YIELD_MS: i32 = 8;

/// Promise, который резолвится через `ms` миллисекунд.
///
/// Раньше таймер собирался строкой — `js_sys::eval("new Promise(r => setTimeout(r, 8))")`:
/// движок WebView парсил JS-исходник на каждый кадр (40-120 раз в секунду), а при
/// любой включённой CSP такой вызов вообще упал бы (нужен `unsafe-eval`).
fn timeout_promise(ms: i32) -> Option<js_sys::Promise> {
    let window = web_sys::window()?;
    Some(js_sys::Promise::new(
        &mut |resolve: js_sys::Function, _reject| {
            let cb = wasm_bindgen::closure::Closure::once(move || {
                let _ = resolve.call0(&JsValue::undefined());
            });
            match window.set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                ms,
            ) {
                // Таймер принят — WebView вызовет колбэк, он же и резолвит промис.
                Ok(_) => cb.forget(),
                // Таймер не поставился: выбрасываем колбэк и гасим промис, иначе
                // цикл детекции зависнет на никогда не резолвящемся промисе.
                Err(_) => {
                    let _ = _reject.call1(
                        &JsValue::undefined(),
                        &JsValue::from_str("setTimeout failed"),
                    );
                }
            }
        },
    ))
}

/// Отдать event loop (~8 мс через setTimeout): UI остаётся отзывчивым, а
/// кнопка «Стоп» обрабатывается. Без этого цикл детекции крутится холостым
/// спинном и блокирует main-поток WebView.
pub async fn next_frame() {
    let Some(p) = timeout_promise(YIELD_MS) else {
        return;
    };
    let _ = JsFuture::from(p).await;
}

/// Пауза на `ms` миллисекунд (таймер через setTimeout), не блокируя UI.
pub async fn sleep_ms(ms: u32) {
    let Some(p) = timeout_promise(ms as i32) else {
        return;
    };
    let _ = JsFuture::from(p).await;
}

/// 2D-контекст canvas (web-sys даёт generic get_context — кастим).
pub fn ctx2d(canvas: &HtmlCanvasElement) -> Option<CanvasRenderingContext2d> {
    canvas
        .get_context("2d")
        .ok()?
        .and_then(|obj| obj.dyn_into::<CanvasRenderingContext2d>().ok())
}

/// Найти элемент по id и привести к web-sys-типу.
pub fn el_by_id<T: wasm_bindgen::JsCast + Clone>(id: &str) -> Option<T> {
    let doc = web_sys::window()?.document()?;
    let el = doc.get_element_by_id(id)?;
    el.dyn_ref::<T>().cloned()
}

pub fn js_now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

/// Захватить текущий кадр видео как JPEG (base64) через offscreen-canvas.
/// Кадр ужимается до CAPTURE_W по ширине с сохранением пропорций.
pub fn capture_jpeg_b64(video: &HtmlVideoElement, capture: &HtmlCanvasElement) -> Option<String> {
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
    let url = capture
        .to_data_url_with_type_and_encoder_options("image/jpeg", &JsValue::from_f64(JPEG_QUALITY))
        .ok()?;
    url.split_once(',').map(|(_, b64)| b64.to_string())
}

/// Нарисовать скелет MoveNet поверх видео (оверлей-canvas).
pub fn draw_skeleton(canvas: &HtmlCanvasElement, video: &HtmlVideoElement, kps: &[KeyPoint]) {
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

/// Остановить камеру и сбросить состояние. Сигналы — Copy+Send, поэтому
/// функция годится и для on_cleanup (требует Send+Sync).
#[allow(clippy::too_many_arguments)]
pub fn stop_camera(
    running: RwSignal<bool>,
    stream_sig: RwSignal<Option<JsValue>>,
    status: RwSignal<Status>,
    reps: RwSignal<u32>,
    fps: RwSignal<u32>,
    calibrating: RwSignal<bool>,
) {
    running.set(false);
    calibrating.set(false);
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

/// Включить камеру (getUserMedia): фронтальную (`facing_front`) или основную.
/// Ошибки — строкой для UI.
pub async fn open_camera(facing_front: bool) -> Result<MediaStream, String> {
    let Some(window) = web_sys::window() else {
        return Err("нет window".to_string());
    };
    let constraints = MediaStreamConstraints::new();
    let vt = MediaTrackConstraints::new();
    vt.set_facing_mode_str(if facing_front { "user" } else { "environment" });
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
    Ok(stream)
}

/// Дождаться реальных кадров (readyState >= HAVE_CURRENT_DATA). Вернёт false,
/// если камеру остановили по дороге.
pub async fn wait_video_ready(video: &HtmlVideoElement, running: RwSignal<bool>) -> bool {
    while (video.ready_state() < 2 || video.video_width() == 0) && running.get() {
        next_frame().await;
    }
    running.get()
}
