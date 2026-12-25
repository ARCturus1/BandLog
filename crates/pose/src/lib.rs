//! Native pose inference for BandLog: MoveNet SinglePose via ONNX Runtime.
//!
//! A JPEG camera frame goes in; 17 body keypoints come out as coordinates
//! normalized to the frame ([0..1]) plus a confidence score. Two models are
//! embedded (Lightning 192×192 INT32, Thunder 256×256 INT8); the input
//! tensor dtype and size are read from the model at init, so both share one
//! pipeline. Inference runs on the CPU by default.

use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::{TensorElementType, TensorRef, ValueType};
use serde::Serialize;

/// Embedded MoveNet SinglePose Lightning model (192×192, INT32 input 0..255).
const MODEL_BYTES: &[u8] = include_bytes!("../models/movenet.onnx");
/// Embedded MoveNet SinglePose Thunder model (256×256, INT8 quantized).
/// Higher resolution steadies the keypoints from frontal views (the skeleton
/// no longer jitters during frontal squats); the old model stays embedded as
/// the fallback / A-B option.
const MODEL_THUNDER_BYTES: &[u8] = include_bytes!("../models/movenet_thunder_int8.onnx");

/// Neutral gray padding value for letterboxing (mid-point of the 0..255 range),
/// converted to the tensor's element type.
const PAD_GRAY_U8: u8 = 127;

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

/// Reusable input tensor, one variant per dtype the embedded models declare.
/// Refilled on every frame (avoids a per-call allocation).
enum InputBuf {
    U8(ndarray::Array4<u8>),
    I32(ndarray::Array4<i32>),
    F32(ndarray::Array4<f32>),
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
    /// Square input resolution of the loaded model (192 or 256).
    input_size: usize,
    /// Reusable input tensor, refilled on every frame.
    buf: InputBuf,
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
    ///
    /// `thunder` selects the 256×256 INT8 model instead of the 192×192 one.
    pub fn new(nnapi: bool, threads: usize, thunder: bool) -> Result<Self, PoseError> {
        // Off Android there is no NNAPI candidate; silence the unused param.
        #[cfg(not(target_os = "android"))]
        let _ = nnapi;
        let env = shared_env()?;
        let model = if thunder {
            MODEL_THUNDER_BYTES
        } else {
            MODEL_BYTES
        };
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
            match builder.commit_from_memory(model) {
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
        // The input dtype and square size belong to the model: read them from
        // the session so the Lightning (INT32 192) and Thunder (INT8 256)
        // models share one pipeline without hardcoded assumptions.
        let (ty, size) = session
            .inputs()
            .first()
            .and_then(|o| match o.dtype() {
                ValueType::Tensor { ty, shape, .. } => Some((*ty, shape[1] as usize)),
                _ => None,
            })
            .ok_or_else(|| PoseError::Model("model exposes no tensor input".to_string()))?;
        if size < 8 {
            return Err(PoseError::Model(format!(
                "model input size {size} is not a square image dimension"
            )));
        }
        let buf = match ty {
            TensorElementType::Uint8 => {
                InputBuf::U8(ndarray::Array4::from_elem((1, size, size, 3), PAD_GRAY_U8))
            }
            TensorElementType::Int32 => {
                InputBuf::I32(ndarray::Array4::from_elem((1, size, size, 3), 0))
            }
            TensorElementType::Float32 => InputBuf::F32(ndarray::Array4::from_elem(
                (1, size, size, 3),
                PAD_GRAY_U8 as f32,
            )),
            other => {
                return Err(PoseError::Model(format!(
                    "unsupported model input dtype: {other:?}"
                )));
            }
        };
        Ok(Self {
            session,
            uses_nnapi: used_nnapi,
            input_size: size,
            buf,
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
        let (scale, pad_h, pad_w) = match &mut self.buf {
            InputBuf::U8(t) => letterbox_into(&rgb, t),
            InputBuf::I32(t) => letterbox_into(&rgb, t),
            InputBuf::F32(t) => letterbox_into(&rgb, t),
        };

        // Borrowed view of the reused tensor — no per-frame allocation or copy.
        // Each dtype branch runs its own session call: `ValueRef` is typed per
        // tensor element type, so the views cannot unify into one variable.
        let outputs = match &self.buf {
            InputBuf::U8(t) => self
                .session
                .run(ort::inputs![
                    TensorRef::from_array_view(t.view())
                        .map_err(|e| PoseError::Infer(e.to_string()))?
                ])
                .map_err(|e| PoseError::Infer(e.to_string()))?,
            InputBuf::I32(t) => self
                .session
                .run(ort::inputs![
                    TensorRef::from_array_view(t.view())
                        .map_err(|e| PoseError::Infer(e.to_string()))?
                ])
                .map_err(|e| PoseError::Infer(e.to_string()))?,
            InputBuf::F32(t) => self
                .session
                .run(ort::inputs![
                    TensorRef::from_array_view(t.view())
                        .map_err(|e| PoseError::Infer(e.to_string()))?
                ])
                .map_err(|e| PoseError::Infer(e.to_string()))?,
        };
        let out = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|e| PoseError::Infer(format!("output extract: {e}")))?;

        Ok(decode(
            &out,
            self.input_size,
            scale,
            pad_h,
            pad_w,
            w as f32,
            h as f32,
        ))
    }
}

/// Letterbox an RGB image into the reusable square `size x size` NHWC tensor
/// (pixel values 0..255 in the tensor's dtype), padding the shorter edge with
/// neutral gray (127).
///
/// Returns the parameters needed to map coordinates back: `scale` (resize
/// factor) and `pad_h`/`pad_w` (top/left padding in the tensor).
fn letterbox_into<T: From<u8> + Copy>(
    img: &image::RgbImage,
    tensor: &mut ndarray::Array4<T>,
) -> (f32, f32, f32) {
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
    buf.fill(T::from(PAD_GRAY_U8));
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
        buf[dst] = T::from(px[0]);
        buf[dst + 1] = T::from(px[1]);
        buf[dst + 2] = T::from(px[2]);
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
    input_size: usize,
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
        let x = (nx * input_size as f32 - pad_w) * inv;
        let y = (ny * input_size as f32 - pad_h) * inv;
        points.push(KeyPoint {
            x: x / frame_w,
            y: y / frame_h,
            score,
        });
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> image::RgbImage {
        image::RgbImage::from_pixel(w, h, image::Rgb(rgb))
    }

    /// Byte range of pixel (row, col) in the 8-wide NHWC tensor slice.
    fn px(row: usize, col: usize) -> std::ops::Range<usize> {
        let base = (row * 8 + col) * 3;
        base..base + 3
    }

    /// Square frame into a square tensor: scale fills it, no gray padding.
    #[test]
    fn letterbox_square_fills_tensor_without_padding() {
        let img = solid(4, 4, [10, 20, 30]);
        let mut t = ndarray::Array4::<u8>::from_elem((1, 8, 8, 3), 0);
        let (scale, pad_h, pad_w) = letterbox_into(&img, &mut t);
        assert_eq!(scale, 2.0);
        assert_eq!(pad_h, 0.0);
        assert_eq!(pad_w, 0.0);
        // Only source colors in the tensor — the 127 gray never appears.
        assert!(t.iter().all(|&p| p == 10 || p == 20 || p == 30));
    }

    /// Landscape frame: content is centered vertically, top/bottom rows gray.
    #[test]
    fn letterbox_landscape_pads_top_bottom_with_gray() {
        // 16x8 into 8x8: scale 0.5 → 8x4 content, pad_h = 2.
        let img = solid(16, 8, [200, 100, 50]);
        let mut t = ndarray::Array4::<u8>::from_elem((1, 8, 8, 3), 0);
        let (scale, pad_h, pad_w) = letterbox_into(&img, &mut t);
        assert_eq!(scale, 0.5);
        assert_eq!(pad_h, 2.0);
        assert_eq!(pad_w, 0.0);
        let s = t.as_slice().expect("input tensor is contiguous");
        // Rows 0-1: gray padding.
        assert_eq!(&s[px(1, 4)], &[127, 127, 127]);
        // Rows 2-5: image content.
        assert_eq!(&s[px(5, 3)], &[200, 100, 50]);
        // Rows 6-7: gray padding again.
        assert_eq!(&s[px(6, 0)], &[127, 127, 127]);
    }

    /// Portrait frame: content is centered horizontally, left/right columns gray.
    #[test]
    fn letterbox_portrait_pads_left_right_with_gray() {
        // 8x16 into 8x8: scale 0.5 → 4x8 content, pad_w = 2.
        let img = solid(8, 16, [10, 200, 30]);
        let mut t = ndarray::Array4::<u8>::from_elem((1, 8, 8, 3), 0);
        let (scale, pad_h, pad_w) = letterbox_into(&img, &mut t);
        assert_eq!(scale, 0.5);
        assert_eq!(pad_w, 2.0);
        assert_eq!(pad_h, 0.0);
        let s = t.as_slice().expect("input tensor is contiguous");
        // Column 0: gray padding; columns 2-5: content; column 7: gray.
        assert_eq!(&s[px(3, 0)], &[127, 127, 127]);
        assert_eq!(&s[px(3, 2)], &[10, 200, 30]);
        assert_eq!(&s[px(3, 7)], &[127, 127, 127]);
    }

    /// The letterbox works for every tensor dtype the embedded models declare.
    #[test]
    fn letterbox_fills_i32_and_f32_tensors() {
        let img = solid(4, 4, [9, 8, 7]);
        let mut t8 = ndarray::Array4::<i32>::from_elem((1, 8, 8, 3), 0);
        letterbox_into(&img, &mut t8);
        assert_eq!(t8[[0, 0, 0, 0]], 9);
        assert_eq!(t8[[0, 7, 7, 2]], 7);
        let mut tf = ndarray::Array4::<f32>::from_elem((1, 8, 8, 3), 0.0);
        letterbox_into(&img, &mut tf);
        assert_eq!(tf[[0, 0, 0, 0]], 9.0);
    }

    /// Tensor center maps back to the frame center through the inverse
    /// letterbox transform (384x192 frame letterboxed into 192: scale 0.5,
    /// pad_h 48, pad_w 0).
    #[test]
    fn decode_maps_tensor_center_to_frame_center() {
        let mut out = ndarray::Array4::<f32>::from_elem((1, 1, 17, 3), 0.0);
        for k in 0..17 {
            out[[0, 0, k, 0]] = 0.5; // y
            out[[0, 0, k, 1]] = 0.5; // x
            out[[0, 0, k, 2]] = 0.9; // score
        }
        let pts = decode(&out.view().into_dyn(), 192, 0.5, 48.0, 0.0, 384.0, 192.0);
        assert_eq!(pts.len(), 17);
        for p in &pts {
            // x = (0.5*192 - 0) * 2 / 384 = 0.5; y = (0.5*192 - 48) * 2 / 192 = 0.5
            assert!((p.x - 0.5).abs() < 1e-6, "x={}", p.x);
            assert!((p.y - 0.5).abs() < 1e-6, "y={}", p.y);
            assert!((p.score - 0.9).abs() < 1e-6);
        }
    }

    /// Tensor edges map to frame edges on a square frame with no padding.
    #[test]
    fn decode_maps_tensor_edges_to_frame_edges() {
        let mut out = ndarray::Array4::<f32>::from_elem((1, 1, 2, 3), 0.0);
        out[[0, 0, 0, 0]] = 0.0;
        out[[0, 0, 0, 1]] = 0.0; // top-left
        out[[0, 0, 1, 0]] = 1.0;
        out[[0, 0, 1, 1]] = 1.0; // bottom-right
        let pts = decode(&out.view().into_dyn(), 192, 1.0, 0.0, 0.0, 192.0, 192.0);
        assert!(pts[0].x.abs() < 1e-6 && pts[0].y.abs() < 1e-6);
        assert!((pts[1].x - 1.0).abs() < 1e-6 && (pts[1].y - 1.0).abs() < 1e-6);
    }
}
