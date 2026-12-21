//! Native pose inference for BandLog: MoveNet SinglePose Lightning via ONNX Runtime.
//!
//! A JPEG camera frame goes in; 17 body keypoints come out as coordinates
//! normalized to the frame ([0..1]) plus a confidence score. The model is
//! embedded with `include_bytes!` and inference runs on the CPU.

use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::TensorRef;
use serde::Serialize;

/// Embedded MoveNet SinglePose Lightning model.
/// Input `input`: [1, 192, 192, 3] INT32 (NHWC, values 0..255).
const MODEL_BYTES: &[u8] = include_bytes!("../models/movenet.onnx");
/// Square input resolution expected by the model.
const INPUT_SIZE: usize = 192;

/// One detected keypoint. `x`/`y` are normalized to the source frame ([0..1]).
#[derive(Serialize, Clone, Copy, Debug)]
pub struct KeyPoint {
    pub x: f32,
    pub y: f32,
    pub score: f32,
}

/// Model-loading or inference error.
#[derive(thiserror::Error, Debug)]
pub enum PoseError {
    #[error("decode image: {0}")]
    Image(#[from] image::ImageError),
    #[error("model load: {0}")]
    Model(String),
    #[error("inference: {0}")]
    Infer(String),
}

/// Process-wide ONNX Runtime environment.
///
/// ORT allows exactly ONE `Environment` per process ("only one environment is
/// allowed per process"), so the trainer's NNAPI toggle — which rebuilds the
/// detector to swap execution providers — must not init a second one. Kept for
/// the process lifetime via `OnceLock`; every `PoseDetector` session borrows it.
fn shared_env() -> Result<&'static ort::environment::Environment, PoseError> {
    static ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
    static INIT_LOCK: Mutex<()> = Mutex::new(());
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    // Serialise init so two concurrent detector builds cannot each call
    // `ort::init()` (the second call would fail: one environment per process).
    let _guard = INIT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    let env = ort::init()
        .build()
        .map_err(|e| PoseError::Model(e.to_string()))?;
    // A racing thread may have installed theirs while we waited on the lock;
    // keep theirs and drop ours.
    if ENV.set(env).is_err() {
        return Ok(ENV.get().expect("env installed by racing thread"));
    }
    Ok(ENV.get().expect("just installed"))
}

/// Owns the MoveNet session on the shared ONNX Runtime environment.
///
/// Construct one instance for the lifetime of a session and reuse it per frame.
pub struct PoseDetector {
    session: Session,
    /// Whether this session was built with the NNAPI execution provider;
    /// the crash guard in the command layer needs it to disarm the marker
    /// after the first successful frame.
    uses_nnapi: bool,
    /// Reusable input tensor, refilled on every frame (avoids a ~0.4 MB
    /// allocation per call).
    tensor: ndarray::Array4<i32>,
}

impl PoseDetector {
    /// Initialize ONNX Runtime and load the embedded model.
    ///
    /// `nnapi` (Android only) asks for the NNAPI execution provider, which lets
    /// the system driver route the graph to the NPU (Hexagon HTP on Snapdragon)
    /// or GPU instead of the CPU. It is opt-in because some device NNAPI drivers
    /// crash natively during graph compilation — a segfault the `Result` chain
    /// cannot catch — so the caller decides per session. When enabled and the
    /// NNAPI session fails to commit, we fall back to a plain CPU session.
    pub fn new(nnapi: bool, threads: usize) -> Result<Self, PoseError> {
        let env = shared_env()?;
        // Candidate EP configurations, in preference order: NNAPI first when
        // requested and available, CPU as the guaranteed fallback.
        #[cfg(target_os = "android")]
        let candidates: &[bool] = if nnapi { &[true, false] } else { &[false] };
        #[cfg(not(target_os = "android"))]
        let candidates: &[bool] = &[false];
        // Every failed attempt is recorded with its EP label so the error that
        // reaches the UI (and logcat) says WHICH provider failed and why,
        // instead of only the last one.
        let mut errors: Vec<String> = Vec::new();
        let mut session = None;
        let mut used_nnapi = false;
        for &use_nnapi in candidates {
            let label = if use_nnapi { "NNAPI" } else { "CPU" };
            let mut builder = match Session::builder(env) {
                Ok(b) => b,
                Err(e) => {
                    errors.push(format!("{label} builder: {e}"));
                    continue;
                }
            };
            if threads > 0 {
                // big.LITTLE: ORT's default pool may spin-wait on the weak
                // cores; a small pool is often faster and steadier for light
                // models. 0 keeps the ORT default (all cores).
                builder = match builder.with_intra_threads(threads) {
                    Ok(b) => b,
                    Err(e) => {
                        errors.push(format!("{label} threads: {e}"));
                        continue;
                    }
                };
            }
            // The NNAPI EP type only exists with the android-only `nnapi` feature;
            // off Android the candidates are CPU-only, so keep this cfg-gated to
            // keep host builds (and analyzers) compiling.
            #[cfg(target_os = "android")]
            if use_nnapi {
                // FP16 relaxation roughly halves memory bandwidth on GPU/NPU
                // with negligible pose-accuracy impact.
                builder = match builder
                    .with_execution_providers([ort::ep::NNAPI::default().with_fp16(true).build()])
                {
                    Ok(b) => b,
                    Err(e) => {
                        errors.push(format!("{label} EP register: {e}"));
                        continue;
                    }
                };
            }
            #[cfg(not(target_os = "android"))]
            if use_nnapi {
                // Unreachable: candidates are CPU-only off Android.
                errors.push(format!("{label}: NNAPI EP unavailable on this target"));
                continue;
            }
            match builder.commit_from_memory(MODEL_BYTES) {
                Ok(s) => {
                    if !use_nnapi && !errors.is_empty() {
                        // Fell back: say so in logcat so a silent NNAPI failure
                        // is still visible when debugging on device.
                        eprintln!("pose: CPU fallback after: {}", errors.join("; "));
                    }
                    session = Some(s);
                    used_nnapi = use_nnapi;
                    break;
                }
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
        let session = match session {
            Some(s) => s,
            None => {
                let detail = if errors.is_empty() {
                    "no execution provider candidate".to_string()
                } else {
                    errors.join("; ")
                };
                return Err(PoseError::Model(detail));
            }
        };
        let tensor = ndarray::Array4::from_elem((1, INPUT_SIZE, INPUT_SIZE, 3), 0);
        Ok(Self {
            session,
            uses_nnapi: used_nnapi,
            tensor,
        })
    }

    /// Whether the session runs on the NNAPI execution provider (NPU/GPU).
    pub fn uses_nnapi(&self) -> bool {
        self.uses_nnapi
    }

    /// Detect the 17 MoveNet keypoints in a JPEG frame.
    ///
    /// Returned coordinates are normalized to the frame size, so the caller can
    /// scale them to any canvas resolution.
    pub fn detect(&mut self, jpeg: &[u8]) -> Result<Vec<KeyPoint>, PoseError> {
        let img = image::load_from_memory(jpeg)?;
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w == 0 || h == 0 {
            return Err(PoseError::Infer("empty frame".to_string()));
        }
        // JPEG decodes straight into RGB8, so `into_rgb8()` reclaims the buffer
        // the decoder already filled. `to_rgb8()` would allocate a second
        // full-frame copy on every camera frame.
        let rgb = img.into_rgb8();
        let (scale, pad_h, pad_w) = letterbox_into(&rgb, &mut self.tensor);

        // Borrowed view of the reused tensor — no per-frame allocation or copy.
        let input = TensorRef::from_array_view(self.tensor.view())
            .map_err(|e| PoseError::Infer(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![input])
            .map_err(|e| PoseError::Infer(e.to_string()))?;
        let out = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|e| PoseError::Infer(e.to_string()))?;

        Ok(decode(&out, scale, pad_h, pad_w, w as f32, h as f32))
    }
}

/// Letterbox an RGB image into the reusable square `size x size` INT32 NHWC
/// tensor (values 0..255), padding the shorter edge with neutral gray (127).
///
/// Returns the parameters needed to map coordinates back: `scale` (resize
/// factor) and `pad_h`/`pad_w` (top/left padding in the tensor).
fn letterbox_into(img: &image::RgbImage, tensor: &mut ndarray::Array4<i32>) -> (f32, f32, f32) {
    let size = tensor.shape()[1];
    let (w, h) = (img.width() as usize, img.height() as usize);
    let scale = (size as f32 / w as f32).min(size as f32 / h as f32);
    // Clamping keeps new_w/new_h in [1, size], so the padding below is always
    // non-negative and every resized pixel is guaranteed to land inside the
    // tensor — no per-pixel bounds check needed.
    let new_w = (w as f32 * scale).round().clamp(1.0, size as f32) as usize;
    let new_h = (h as f32 * scale).round().clamp(1.0, size as f32) as usize;
    let small = image::imageops::resize(
        img,
        new_w as u32,
        new_h as u32,
        image::imageops::FilterType::Nearest,
    );

    let buf = tensor.as_slice_mut().expect("input tensor is contiguous");
    buf.fill(127);
    let pad_h = (size - new_h) / 2;
    let pad_w = (size - new_w) / 2;

    // Row-wise write with an incremental cursor instead of a flat index: this
    // removes the per-pixel division/modulo of the previous version. After the
    // last pixel of a row, `row_skip` steps over that pixel's own width plus the
    // gray padding to reach the first pixel of the next tensor row.
    let row_skip = (size - new_w + 1) * 3;
    let mut dst = (pad_h * size + pad_w) * 3;
    let mut col = 0usize;
    for px in small.pixels() {
        buf[dst] = px[0] as i32;
        buf[dst + 1] = px[1] as i32;
        buf[dst + 2] = px[2] as i32;
        col += 1;
        if col == new_w {
            col = 0;
            dst += row_skip;
        } else {
            dst += 3;
        }
    }
    (scale, pad_h as f32, pad_w as f32)
}

/// Decode the [1, 1, 17, 3] model output into normalized keypoints.
///
/// Each keypoint stores normalized y, x, score; coordinates are mapped back
/// through the inverse letterbox transform and divided by the source frame
/// size in the same pass — one buffer, one loop instead of an intermediate
/// tuple vector that then gets rebuilt as `KeyPoint`s.
fn decode(
    out: &ndarray::ArrayViewD<'_, f32>,
    scale: f32,
    pad_h: f32,
    pad_w: f32,
    frame_w: f32,
    frame_h: f32,
) -> Vec<KeyPoint> {
    let inv = 1.0 / scale;
    let n = out.shape()[2];
    let mut points = Vec::with_capacity(n);
    for k in 0..n {
        let ny = out[[0, 0, k, 0]];
        let nx = out[[0, 0, k, 1]];
        let score = out[[0, 0, k, 2]];
        let x = (nx * INPUT_SIZE as f32 - pad_w) * inv;
        let y = (ny * INPUT_SIZE as f32 - pad_h) * inv;
        points.push(KeyPoint {
            x: x / frame_w,
            y: y / frame_h,
            score,
        });
    }
    points
}
