//! Native pose inference for BandLog: MoveNet SinglePose Lightning via ONNX Runtime.
//!
//! A JPEG camera frame goes in; 17 body keypoints come out as coordinates
//! normalized to the frame ([0..1]) plus a confidence score. The model is
//! embedded with `include_bytes!` and inference runs on the CPU.

use ort::session::Session;
use ort::value::Value;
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
        Ok(Self { _env: env, session })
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
        let rgb = img.to_rgb8();
        let (tensor, scale, pad_h, pad_w) = letterbox(&rgb, INPUT_SIZE);

        let input = Value::from_array(tensor).map_err(|e| PoseError::Infer(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![input])
            .map_err(|e| PoseError::Infer(e.to_string()))?;
        let out = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|e| PoseError::Infer(e.to_string()))?;

        let keypoints = decode(&out, scale, pad_h, pad_w);
        Ok(keypoints
            .into_iter()
            .map(|(x, y, score)| KeyPoint {
                x: x / (w as f32),
                y: y / (h as f32),
                score,
            })
            .collect())
    }
}

/// Resize (letterbox) an RGB image into a square `size x size` INT32 NHWC tensor
/// with values 0..255, padding the shorter edge with neutral gray (127).
///
/// Returns the tensor and the parameters needed to map coordinates back:
/// `scale` (resize factor), `pad_h`/`pad_w` (top/left padding in the tensor).
fn letterbox(img: &image::RgbImage, size: usize) -> (ndarray::Array4<i32>, f32, f32, f32) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let scale = (size as f32 / w as f32).min(size as f32 / h as f32);
    let new_w = (w as f32 * scale).round().max(1.0) as usize;
    let new_h = (h as f32 * scale).round().max(1.0) as usize;
    let small = image::imageops::resize(
        img,
        new_w as u32,
        new_h as u32,
        image::imageops::FilterType::Nearest,
    );

    let mut buf = vec![127i32; size * size * 3];
    let pad_h = (size as i64 - new_h as i64) / 2;
    let pad_w = (size as i64 - new_w as i64) / 2;
    for (i, px) in small.pixels().enumerate() {
        let dy = (i / new_w) as i64 + pad_h;
        let dx = (i % new_w) as i64 + pad_w;
        if dy >= 0 && dy < size as i64 && dx >= 0 && dx < size as i64 {
            let idx = (dy as usize * size + dx as usize) * 3;
            buf[idx] = px[0] as i32;
            buf[idx + 1] = px[1] as i32;
            buf[idx + 2] = px[2] as i32;
        }
    }
    let tensor =
        ndarray::Array4::from_shape_vec((1, size, size, 3), buf).expect("letterbox buffer shape");
    (tensor, scale, pad_h as f32, pad_w as f32)
}

/// Decode the [1, 1, 17, 3] model output into (x, y, score) in source pixels.
///
/// Each keypoint stores normalized y, x, score; coordinates are mapped back
/// through the inverse letterbox transform.
fn decode(
    out: &ndarray::ArrayViewD<'_, f32>,
    scale: f32,
    pad_h: f32,
    pad_w: f32,
) -> Vec<(f32, f32, f32)> {
    let n = out.shape()[2];
    let inv = 1.0 / scale;
    let mut result = Vec::with_capacity(n);
    for k in 0..n {
        let ny = out[[0, 0, k, 0]];
        let nx = out[[0, 0, k, 1]];
        let score = out[[0, 0, k, 2]];
        let x = (nx * INPUT_SIZE as f32 - pad_w) * inv;
        let y = (ny * INPUT_SIZE as f32 - pad_h) * inv;
        result.push((x, y, score));
    }
    result
}
