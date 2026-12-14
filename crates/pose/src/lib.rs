//! Native pose inference for BandLog: MoveNet SinglePose Lightning via ONNX Runtime.
//!
//! A JPEG camera frame goes in; 17 body keypoints come out as coordinates
//! normalized to the frame ([0..1]) plus a confidence score. The model is
//! embedded with `include_bytes!` and inference runs on the CPU.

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

/// Owns the ONNX Runtime environment and the MoveNet session.
///
/// Construct one instance for the lifetime of the app and reuse it per frame.
pub struct PoseDetector {
    /// Kept alive for the session's lifetime (one environment per process).
    _env: ort::environment::Environment,
    session: Session,
    /// Reusable input tensor, refilled on every frame (avoids a ~0.4 MB
    /// allocation per call).
    tensor: ndarray::Array4<i32>,
}

impl PoseDetector {
    /// Initialize ONNX Runtime and load the embedded model.
    pub fn new() -> Result<Self, PoseError> {
        let env = ort::init()
            .build()
            .map_err(|e| PoseError::Model(e.to_string()))?;
        let session = Session::builder(&env)
            .map_err(|e| PoseError::Model(e.to_string()))?
            .commit_from_memory(MODEL_BYTES)
            .map_err(|e| PoseError::Model(e.to_string()))?;
        let tensor = ndarray::Array4::from_elem((1, INPUT_SIZE, INPUT_SIZE, 3), 0);
        Ok(Self {
            _env: env,
            session,
            tensor,
        })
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
