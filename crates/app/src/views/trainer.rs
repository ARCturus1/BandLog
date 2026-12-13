//! Экран «Тренер»: камера + скелет позы + счётчик повторений + калибровка.
//!
//! Пайплайн: getUserMedia → `<video>` → захват кадра в JPEG (base64)
//! → IPC `pose_frame` → нативный MoveNet (ONNX Runtime, Rust) → 17 ключевых
//! точек → `<canvas>`-оверлей скелета → RepDetector (bandlog-core) считает
//! повторения. Инференс живёт на нативной стороне (вне main-потока WebView),
//! поэтому интерфейс остаётся отзывчивым.
//!
//! Возможности:
//! • выбор упражнения (присед — угол колена, отжимания — угол локтя);
//! • guided-калибровка углов по 3 повторениям + ручная правка ползунками,
//!   пороги хранятся в БД (`pose_config`);
//! • сохранение подхода кнопкой в активную тренировку (`start_workout`/`add_set`).

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, MediaStream,
    MediaStreamConstraints, MediaTrackConstraints,
};

use bandlog_core::domain::load::BandSel;
use bandlog_core::model::{
    PoseConfigArgs, PoseConfigView, SaveSetDraftArgs, SetDraft, SetDraftView, SetView,
    StartWorkoutArgs, WorkoutView,
};
use bandlog_core::rep_counter::{
    CycleCounter, Phase, RepConfig, RepDetector, Side, active_side, angle_deg,
    thresholds_from_range,
};

use crate::components::set_fields::SetFields;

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
// Угол колена (hip/knee/ankle).
const L_HIP: usize = 11;
const L_KNEE: usize = 13;
const L_ANKLE: usize = 15;
const R_HIP: usize = 12;
const R_KNEE: usize = 14;
const R_ANKLE: usize = 16;
// Угол локтя (shoulder/elbow/wrist).
const L_SHOULDER: usize = 5;
const L_ELBOW: usize = 7;
const L_WRIST: usize = 9;
const R_SHOULDER: usize = 6;
const R_ELBOW: usize = 8;
const R_WRIST: usize = 10;
/// Минимальная уверенность точки, чтобы рисовать её / использовать в счёте.
const MIN_SCORE: f32 = 0.3;
/// Максимальная ширина захватываемого кадра (модель всё равно сжимает до 192).
const CAPTURE_W: u32 = 320;
/// Сколько повторений просим для guided-калибровки.
const CALIB_REPS_NEEDED: u32 = 3;

/// Через сколько миллисекунд без новых повторений подход автосохраняется (драфт).
const AUTO_SAVE_MS: f64 = 5000.0;

/// Сустав, по углу которого считается упражнение.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joint {
    Knee,
    Elbow,
}

/// Упражнение, доступное в трене: сустав, парность и пороги по умолчанию.
#[derive(Clone, Copy)]
struct ExerciseDef {
    id: &'static str,
    name: &'static str,
    joint: Joint,
    /// парное (одностороннее): поочерёдно одной рукой, потом другой;
    /// счёт идёт по активной руке, в подход пишется сумма.
    pair: bool,
    default_down: f32,
    default_up: f32,
}

impl ExerciseDef {
    fn joint_label(&self) -> &'static str {
        match self.joint {
            Joint::Knee => "колено",
            Joint::Elbow => "локоть",
        }
    }
}

const EXERCISES: &[ExerciseDef] = &[
    // Ноги (угол колена)
    ExerciseDef {
        id: "ex-squat",
        name: "Присед",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-lunge",
        name: "Выпады",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-squat",
        name: "Присед с резиной",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    // Руки (угол локтя)
    ExerciseDef {
        id: "ex-pushup",
        name: "Отжимания",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-bench",
        name: "Жим лёжа",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-ohp",
        name: "Жим стоя",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-row",
        name: "Тяга штанги в наклоне",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-row",
        name: "Тяга резинки к поясу",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-facepull",
        name: "Тяга резинки к лицу",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-bench",
        name: "Жим лёжа с резиной",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    // Парные (односторонние, угол локтя)
    ExerciseDef {
        id: "ex-curl",
        name: "Подъём на бицепс",
        joint: Joint::Elbow,
        pair: true,
        default_down: 60.0,
        default_up: 150.0,
    },
    ExerciseDef {
        id: "ex-kb-press",
        name: "Жим гири одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-press",
        name: "Жим резинки одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-kb-row",
        name: "Тяга гири одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 90.0,
        default_up: 160.0,
    },
];

/// Минимальное изменение сглаженного угла (°), чтобы считать сторону «работающей».
const MIN_MOTION: f32 = 3.0;

fn exercise_def(id: &str) -> &'static ExerciseDef {
    EXERCISES
        .iter()
        .find(|e| e.id == id)
        .unwrap_or(&EXERCISES[0])
}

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

/// Пауза на `ms` миллисекунд (таймер через setTimeout), не блокируя UI.
async fn sleep_ms(ms: u32) {
    if let Ok(p) = js_sys::eval(&format!("new Promise(r => setTimeout(r, {ms}))"))
        .and_then(|v| v.dyn_into::<js_sys::Promise>())
    {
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

/// Углы и уверенность обеих сторон сустава: (левая, правая) = (score, angle).
fn side_angles(
    kps: &[KeyPoint],
    a: usize,
    b: usize,
    c: usize,
    a2: usize,
    b2: usize,
    c2: usize,
) -> (Option<(f32, f32)>, Option<(f32, f32)>) {
    let side = |p: usize, q: usize, r: usize| -> Option<(f32, f32)> {
        let (x, y, z) = (kps.get(p)?, kps.get(q)?, kps.get(r)?);
        if x.score < MIN_SCORE || y.score < MIN_SCORE || z.score < MIN_SCORE {
            return None;
        }
        Some((
            x.score + y.score + z.score,
            angle_deg((x.x, x.y), (y.x, y.y), (z.x, z.y)),
        ))
    };
    (side(a, b, c), side(a2, b2, c2))
}

/// Углы целевого сустава для упражнения: (левая сторона, правая сторона).
fn joint_side_angles(
    def: &ExerciseDef,
    kps: &[KeyPoint],
) -> (Option<(f32, f32)>, Option<(f32, f32)>) {
    match def.joint {
        Joint::Knee => side_angles(kps, L_HIP, L_KNEE, L_ANKLE, R_HIP, R_KNEE, R_ANKLE),
        Joint::Elbow => side_angles(
            kps, L_SHOULDER, L_ELBOW, L_WRIST, R_SHOULDER, R_ELBOW, R_WRIST,
        ),
    }
}

/// Угол стороны с большей суммой уверенности (для непарных упражнений).
fn joint_angle(def: &ExerciseDef, kps: &[KeyPoint]) -> Option<f32> {
    let (left, right) = joint_side_angles(def, kps);
    match (left, right) {
        (Some((sl, al)), Some((sr, ar))) => Some(if sl >= sr { al } else { ar }),
        (Some((_, al)), None) => Some(al),
        (None, Some((_, ar))) => Some(ar),
        (None, None) => None,
    }
}

/// Углы обеих сторон (для парных упражнений): (левый, правый).
fn joint_angles_both(def: &ExerciseDef, kps: &[KeyPoint]) -> (Option<f32>, Option<f32>) {
    let (left, right) = joint_side_angles(def, kps);
    (left.map(|(_, a)| a), right.map(|(_, a)| a))
}

/// Остановить камеру и сбросить состояние. Сигналы — Copy+Send, поэтому
/// функция годится и для on_cleanup (требует Send+Sync).
#[allow(clippy::too_many_arguments)]
fn stop_camera(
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

/// Редактируемый драфт-подход на экране «Итог упражнения». Сигналы создаются
/// один раз при загрузке драфтов и читаются при сохранении («Готово»).
#[derive(Clone)]
struct SetEdit {
    id: String,
    reps: RwSignal<u16>,
    weight: RwSignal<f64>,
    rir: RwSignal<u8>,
    use_band: RwSignal<bool>,
    stretch: RwSignal<f64>,
    picked: RwSignal<Vec<String>>,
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
                    let edits: Vec<SetEdit> = list
                        .into_iter()
                        .map(|d| SetEdit {
                            id: d.id,
                            reps: RwSignal::new(d.reps),
                            weight: RwSignal::new(d.weight_kg.unwrap_or(0.0)),
                            rir: RwSignal::new(2u8),
                            use_band: RwSignal::new(!d.bands.is_empty()),
                            stretch: RwSignal::new(
                                d.bands.first().map(|b| b.stretch_pct).unwrap_or(60.0),
                            ),
                            picked: RwSignal::new(
                                d.bands.iter().map(|b| b.band_id.clone()).collect(),
                            ),
                        })
                        .collect();
                    edits_sig.set(edits);
                    reviewing.set(true);
                }
                Err(e) => error_msg.set(format!("подходы: {e}")),
            }
        });
    });

    // «Готово»: записать драфт-подходы упражнения в тренировку и очистить их.
    let finish_review = Callback::new(move |_: ()| {
        if saving_set.get_untracked() {
            return;
        }
        saving_set.set(true);
        let ex = exercise.get_untracked();
        let edits = edits_sig.get_untracked();
        spawn_local(async move {
            // Активная тренировка, либо создаём новую.
            let workout_id = match ipc::get::<Option<WorkoutView>>("get_active_workout").await {
                Ok(Some(w)) => Some(w.id),
                Ok(None) => None,
                Err(e) => {
                    error_msg.set(format!("сессия: {e}"));
                    saving_set.set(false);
                    return;
                }
            };
            let workout_id = match workout_id {
                Some(id) => id,
                None => match ipc::call::<_, WorkoutView>(
                    "start_workout",
                    &serde_json::json!({ "args": StartWorkoutArgs::default() }),
                )
                .await
                {
                    Ok(w) => w.id,
                    Err(e) => {
                        error_msg.set(format!("старт тренировки: {e}"));
                        saving_set.set(false);
                        return;
                    }
                },
            };
            let mut saved = 0u32;
            for e in &edits {
                let n = e.reps.get_untracked();
                if n == 0 {
                    continue;
                }
                let w = e.weight.get_untracked();
                let use_band_v = e.use_band.get_untracked();
                let stretch_v = e.stretch.get_untracked();
                let picked_ids = e.picked.get_untracked();
                let rir_v = e.rir.get_untracked();
                let draft = SetDraft {
                    workout_id: Some(workout_id.clone()),
                    exercise_id: ex.clone(),
                    weight_kg: if w > 0.0 { Some(w) } else { None },
                    bands: if use_band_v {
                        picked_ids
                            .iter()
                            .map(|id| BandSel {
                                band_id: id.clone(),
                                stretch_pct: stretch_v,
                            })
                            .collect()
                    } else {
                        vec![]
                    },
                    stretch_at_bottom_pct: 0.0,
                    reps: n,
                    rir: Some(rir_v),
                    tempo_ecc: None,
                    rest_sec: None,
                    note: Some("Тренер: камера".into()),
                };
                match ipc::call::<_, SetView>("add_set", &serde_json::json!({ "draft": draft }))
                    .await
                {
                    Ok(_) => saved += 1,
                    Err(e) => error_msg.set(format!("сохранение подхода: {e}")),
                }
            }
            let _ =
                ipc::call::<_, ()>("clear_set_drafts", &serde_json::json!({ "exerciseId": ex }))
                    .await;
            saving_set.set(false);
            reviewing.set(false);
            edits_sig.set(Vec::new());
            reps.set(0);
            sets_saved.set(0);
            reset_seq.update(|s| *s += 1);
            info.set(if saved > 0 {
                format!("Упражнение сохранено: {saved} подх.")
            } else {
                "Упражнение завершено.".into()
            });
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

                            // Transition калибровки: при старте сбросить счётчик.
                            let cal = calibrating.get();
                            if cal != was_calibrating {
                                if cal {
                                    cycle.reset();
                                    calib_min = f32::MAX;
                                    calib_max = f32::MIN;
                                    calib_reps.set(0);
                                }
                                was_calibrating = cal;
                            }

                            if calibrating.get() {
                                // Guided-калибровка: угол выбранной стороны, копим диапазон.
                                if let Some(angle) = joint_angle(def, &kps) {
                                    let smooth =
                                        last_angle.map(|p| 0.5 * angle + 0.5 * p).unwrap_or(angle);
                                    last_angle = Some(smooth);
                                    calib_min = calib_min.min(smooth);
                                    calib_max = calib_max.max(smooth);
                                    calib_range.set(Some((calib_min, calib_max)));
                                    if cycle.update(smooth) {
                                        calib_reps.set(cycle.reps());
                                        if cycle.reps() >= CALIB_REPS_NEEDED {
                                            let (down, up) =
                                                thresholds_from_range(calib_min, calib_max);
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
                                                Ok(_) => info.set(
                                                    "Калибровка сохранена (3 повторения)".into(),
                                                ),
                                                Err(e) => error_msg
                                                    .set(format!("сохранение калибровки: {e}")),
                                            }
                                            calibrating.set(false);
                                            was_calibrating = false;
                                            cycle.reset();
                                            detector.restart();
                                            reps.set(0);
                                        }
                                    }
                                }
                            } else if calib_countdown.get() > 0 {
                                // Отсчёт перед калибровкой: пользователь готовится, счёт не ведём.
                            } else if def.pair {
                                // Парное: активная сторона по движению, счёт копится.
                                let (l_raw, r_raw) = joint_angles_both(def, &kps);
                                let l_sm = l_raw
                                    .map(|a| prev_l_sm.map(|p| 0.5 * a + 0.5 * p).unwrap_or(a));
                                let r_sm = r_raw
                                    .map(|a| prev_r_sm.map(|p| 0.5 * a + 0.5 * p).unwrap_or(a));
                                let active =
                                    active_side(l_sm, r_sm, prev_l_sm, prev_r_sm, MIN_MOTION);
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
                                    let rs = reset_seq.get();
                                    if rs != last_reset {
                                        detector.restart();
                                        last_reset = rs;
                                    }
                                    detector.set_thresholds(down_thr.get(), up_thr.get());
                                    let now = js_now();
                                    detector.update(angle, now as u64);
                                    reps.set(detector.reps());
                                    phase.set(detector.phase());
                                }
                            } else if let Some(angle) = joint_angle(def, &kps) {
                                // Непарное: угол выбранной стороны.
                                let smooth =
                                    last_angle.map(|p| 0.5 * angle + 0.5 * p).unwrap_or(angle);
                                last_angle = Some(smooth);
                                let rs = reset_seq.get();
                                if rs != last_reset {
                                    detector.restart();
                                    last_reset = rs;
                                }
                                detector.set_thresholds(down_thr.get(), up_thr.get());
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
                if !calibrating.get() && calib_countdown.get() == 0 {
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
            calibrating.set(false);
            task_alive.set(false);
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
                <div class="card">
                    <div class="row spread">
                        <div>
                            <div class="muted">"Итог упражнения"</div>
                            <div class="muted small">
                                {move || exercise_def(&exercise.get()).name.to_string()}
                            </div>
                        </div>
                        <span class="badge">
                            {move || format!("{} подх.", edits_sig.get().len())}
                        </span>
                    </div>
                    <Show when=move || edits_sig.get().is_empty()>
                        <div class="muted small" style="margin-top:8px">
                            "Повторения не зафиксированы — подходов нет."
                        </div>
                    </Show>
                    <For
                        each=move || edits_sig.get()
                        key=|e: &SetEdit| e.id.clone()
                        let:e
                    >
                        {
                            let id = e.id.clone();
                            let reps_sig = e.reps;
                            view! {
                                <div class="set-block">
                                    <div class="row spread">
                                        <div class="muted">"Подход"</div>
                                        <button
                                            class="btn-icon"
                                            on:click=move |_| {
                                                edits_sig.update(|v| v.retain(|x| x.id != id));
                                            }
                                        >
                                            "✕"
                                        </button>
                                    </div>
                                    <label class="field">
                                        <span class="muted">"Повторения"</span>
                                        <input
                                            type="number"
                                            min="1"
                                            prop:value=move || reps_sig.get().to_string()
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                                                    reps_sig.set(v);
                                                }
                                            }
                                        />
                                    </label>
                                    <SetFields
                                        weight=e.weight
                                        rir=e.rir
                                        use_band=e.use_band
                                        stretch=e.stretch
                                        picked=e.picked
                                    />
                                </div>
                            }
                        }
                    </For>
                    <button
                        class="btn btn-primary btn-big"
                        style="margin-top:10px;width:100%"
                        disabled=move || saving_set.get()
                        on:click=move |_| finish_review.run(())
                    >
                        {move || if saving_set.get() { "Сохранение…" } else { "✅ Готово" }}
                    </button>
                </div>
            </Show>
        </div>
    }
}
