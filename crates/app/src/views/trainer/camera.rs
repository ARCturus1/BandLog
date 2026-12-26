//! Camera and pose rendering: frame capture (JPEG/base64), MoveNet skeleton on
//! canvas, DOM/JS helpers, camera state and its shutdown.

use leptos::prelude::*;
use serde::Serialize;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, MediaStream,
    MediaStreamConstraints, MediaTrackConstraints,
};

use super::enums::Status;

/// One pose keypoint: normalized coordinates (0..1) + confidence.
///
/// Re-exported from core: the shape measurement (pure Rust) and this view
/// share the exact type, and the pose IPC deserializes into it (the backend
/// serializes `{x, y, score}`).
pub type KeyPoint = bandlog_core::shape::PosePoint;

/// Number of MoveNet body keypoints (COCO order). The pre-session readiness
/// gate requires all of them to be visible before the countdown starts.
pub use bandlog_core::shape::KEYPOINT_COUNT;
/// Minimum point confidence to draw it / use it in the count (shared with the
/// shape measurement).
pub use bandlog_core::shape::MIN_SCORE;

/// Argument of the `pose_frame` command: a JPEG frame in base64 (no data-URI prefix).
#[derive(Serialize)]
pub struct PoseFrameArgs {
    pub image: String,
}

/// MoveNet skeleton connections (17 points, COCO order): index pairs.
const CONNECTIONS: &[(usize, usize)] = &[
    (0, 1),
    (0, 2),
    (1, 3),
    (2, 4), // head
    (5, 6), // shoulders
    (5, 7),
    (7, 9), // left arm
    (6, 8),
    (8, 10), // right arm
    (5, 11),
    (6, 12),  // shoulders-hips
    (11, 12), // hips
    (11, 13),
    (13, 15), // left leg
    (12, 14),
    (14, 16), // right leg
];

/// Skeleton stroke width (canvas px).
const SKELETON_LINE_WIDTH: f64 = 3.0;
/// Joint dot radius (canvas px).
const JOINT_RADIUS: f64 = 5.0;
/// Maximum width of the captured frame. The Thunder model eats 256×256 natively
/// (Lightning letterboxes 256→192 as before), so 256 feeds both models at their
/// native resolution; the extra decode cost (~2 ms) is acceptable and frontal
/// views keep the keypoint detail they had with 256.
const CAPTURE_W: u32 = 256;
/// JPEG quality for the frame sent to inference. The browser default is ~0.92,
/// for a 192×192 input that is wasted transport bytes with no benefit for the angles.
const JPEG_QUALITY: f64 = 0.7;
/// "yield the event loop" pause between detection frames, ms.
const YIELD_MS: i32 = 8;

/// A promise that resolves after `ms` milliseconds.
///
/// The timer used to be built from a string — `js_sys::eval("new Promise(r => setTimeout(r, 8))")`:
/// the WebView engine parsed the JS source on every frame (40-120 times per second), and with
/// any CSP enabled that call would fail outright (it needs `unsafe-eval`).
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
                // The timer was accepted — WebView will call the callback, which resolves the promise.
                Ok(_) => cb.forget(),
                // The timer was not scheduled: drop the callback and settle the promise, otherwise
                // the detection loop would hang on a promise that never resolves.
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

/// Yield the event loop (~8 ms via setTimeout): the UI stays responsive and the
/// "Stop" button gets handled. Without this the detection loop spins idle
/// and blocks the WebView main thread.
pub async fn next_frame() {
    let Some(p) = timeout_promise(YIELD_MS) else {
        return;
    };
    let _ = JsFuture::from(p).await;
}

/// Pause for `ms` milliseconds (setTimeout), without blocking the UI.
pub async fn sleep_ms(ms: u32) {
    let Some(p) = timeout_promise(ms as i32) else {
        return;
    };
    let _ = JsFuture::from(p).await;
}

/// Readiness countdown hold duration in seconds, shown over the camera as 5→1.
const COUNTDOWN_SECS: u8 = 5;
/// One countdown tick lasts this many milliseconds.
const COUNTDOWN_TICK_MS: u32 = 1000;
/// How often the readiness wait re-checks the pose-ready flag / running state.
const READY_POLL_MS: u32 = 100;
/// Hint shown while waiting for the user to step back until the whole body is
/// in frame (all keypoints visible).
const READY_HINT: &str = "Отойдите, чтобы всё тело было в кадре…";
/// Hint shown during the hold count — the user is in frame, hold still.
const HOLD_HINT: &str = "Держитесь…";

/// Pre-session readiness countdown, shown as a large translucent overlay over
/// the camera.
///
/// Phase 1 waits until all pose keypoints are visible — the user steps back
/// until the whole body is in frame (no time limit; [`READY_HINT`] is shown).
/// Phase 2 then holds a [`COUNTDOWN_SECS`]-second count. If the user leaves the
/// frame during the count, it resets back to phase 1. Used in two places:
/// before the exercise recording starts (after the «ОК» modal) and before the
/// guided calibration collects repetitions. Waits until the camera reaches
/// `Status::Running` first, so the overlay does not appear over a black screen.
/// Returns `true` when the countdown ran to completion (the caller decides what
/// happens next, e.g. switching on the calibration collection); `false` when
/// the session stopped or failed — the counter is reset in both cases.
pub async fn run_countdown(
    running: RwSignal<bool>,
    status: RwSignal<Status>,
    calib_countdown: RwSignal<u8>,
    pose_ready: RwSignal<bool>,
    info: RwSignal<String>,
) -> bool {
    // Wait while the camera is still opening (Loading). Note: `running` is
    // false until the stream opens, so it must not gate this wait. Any
    // terminal state (Error/Idle) means the session will not start.
    while status.get() == Status::Loading {
        sleep_ms(READY_POLL_MS).await;
    }
    if status.get() != Status::Running {
        calib_countdown.set(0);
        return false;
    }
    loop {
        // Phase 1: wait until the whole body is in frame (all keypoints).
        calib_countdown.set(0);
        info.set(READY_HINT.into());
        while !pose_ready.get() {
            if !running.get() {
                calib_countdown.set(0);
                return false;
            }
            sleep_ms(READY_POLL_MS).await;
        }
        // Phase 2: the hold count; leaving the frame resets to phase 1.
        info.set(HOLD_HINT.into());
        let mut completed = true;
        for i in (1..=COUNTDOWN_SECS).rev() {
            if !running.get() {
                calib_countdown.set(0);
                return false;
            }
            if !pose_ready.get() {
                completed = false;
                break;
            }
            calib_countdown.set(i);
            sleep_ms(COUNTDOWN_TICK_MS).await;
        }
        if completed {
            break;
        }
    }
    calib_countdown.set(0);
    true
}

/// Canvas 2D context (web-sys exposes a generic get_context — we cast).
pub fn ctx2d(canvas: &HtmlCanvasElement) -> Option<CanvasRenderingContext2d> {
    canvas
        .get_context("2d")
        .ok()?
        .and_then(|obj| obj.dyn_into::<CanvasRenderingContext2d>().ok())
}

/// Find an element by id and cast it to a web-sys type.
pub fn el_by_id<T: wasm_bindgen::JsCast + Clone>(id: &str) -> Option<T> {
    let doc = web_sys::window()?.document()?;
    let el = doc.get_element_by_id(id)?;
    el.dyn_ref::<T>().cloned()
}

/// Smoothly scroll the camera control into view.
///
/// Used when calibration starts: the calibration card sits below the camera,
/// so the scroll brings the live view back on screen while the user gets ready.
pub fn scroll_camera_into_view() {
    if let Some(el) = el_by_id::<web_sys::Element>("trainer-cam") {
        let opts = web_sys::ScrollIntoViewOptions::new();
        opts.set_behavior(web_sys::ScrollBehavior::Smooth);
        opts.set_block(web_sys::ScrollLogicalPosition::Start);
        el.scroll_into_view_with_scroll_into_view_options(&opts);
    }
}

pub fn js_now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

/// Capture the current video frame as JPEG (base64) via an offscreen canvas.
/// The frame is scaled to CAPTURE_W wide, preserving the aspect ratio.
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

/// Draw the MoveNet skeleton over the video (overlay canvas).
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

    // Skeleton lines.
    ctx.set_stroke_style_str("#22d3ee");
    ctx.set_line_width(SKELETON_LINE_WIDTH);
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

    // Joints.
    ctx.set_fill_style_str("#f43f5e");
    for kp in kps {
        if kp.score < MIN_SCORE {
            continue;
        }
        ctx.begin_path();
        let _ = ctx.arc(
            kp.x as f64 * vw,
            kp.y as f64 * vh,
            JOINT_RADIUS,
            0.0,
            std::f64::consts::PI * 2.0,
        );
        ctx.fill();
    }
}

/// Stop the camera and reset the state. The signals are Copy+Send, so
/// the function also works from on_cleanup (which requires Send+Sync).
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
    // Clear the canvas — otherwise the "ghost" of the last detection stays on screen.
    if let Some(canvas) = el_by_id::<HtmlCanvasElement>("trainer-canvas")
        && let Some(ctx) = ctx2d(&canvas)
    {
        ctx.clear_rect(0.0, 0.0, canvas.width() as f64, canvas.height() as f64);
    }
    status.set(Status::Idle);
    reps.set(0);
    fps.set(0);
}

/// Turn the camera on (getUserMedia): front (`facing_front`) or rear.
/// Errors are returned as a string for the UI.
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

/// Wait for real frames (readyState >= HAVE_CURRENT_DATA). Returns false
/// if the camera was stopped along the way.
pub async fn wait_video_ready(video: &HtmlVideoElement, running: RwSignal<bool>) -> bool {
    while (video.ready_state() < 2 || video.video_width() == 0) && running.get() {
        next_frame().await;
    }
    running.get()
}
