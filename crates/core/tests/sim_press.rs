//! Simulation: does the rep counter register a realistic standing press
//! measured torso-relative (wrist against the hip midpoint, torso scale)?
//!
//! Mirrors the production pipeline for `ex-press` (seeded shape, `CountAt::Up`,
//! 3-frame confirmation) — synthetic side-view keypoints through the real
//! [`measure`] + EMA + [`StrokeCounter`]. The key regression: the stroke must
//! not change when the person walks toward the camera (all keypoints scaled
//! about a centre) — the wrist-to-shoulder / upper-arm version produced
//! garbage reps in exactly that situation.

use bandlog_core::filters::Ema;
use bandlog_core::shape::side::Side;
use bandlog_core::shape::{
    ExerciseShape, PosePoint, StrokeConfig, StrokeCounter, measure, seeded_shapes,
};

/// The seeded `ex-press` shape (the same definition the trainer seeds into
/// the DB), so the regression tracks the production catalog.
fn press_shape() -> ExerciseShape {
    seeded_shapes()
        .into_iter()
        .find(|s| s.id == "ex-press")
        .expect("ex-press must be in the seeded catalog")
        .shape
}

/// Side-view keypoints with the left wrist at `(wx, wy)` (image y grows
/// downward): shoulders at y=0.3, hips at y=0.7 (torso scale 0.4), everything
/// else filler. The right arm is planted (filler) — only the left wrist moves.
fn press_kps(wx: f32, wy: f32) -> Vec<PosePoint> {
    let mut kps = vec![
        PosePoint {
            x: 0.5,
            y: 0.5,
            score: 0.9
        };
        bandlog_core::shape::points::KEYPOINT_COUNT
    ];
    kps[5] = PosePoint {
        x: 0.48,
        y: 0.3,
        score: 0.9,
    }; // left shoulder
    kps[6] = PosePoint {
        x: 0.52,
        y: 0.3,
        score: 0.9,
    }; // right shoulder
    kps[11] = PosePoint {
        x: 0.48,
        y: 0.7,
        score: 0.9,
    }; // left hip
    kps[12] = PosePoint {
        x: 0.52,
        y: 0.7,
        score: 0.9,
    }; // right hip
    kps[9] = PosePoint {
        x: wx,
        y: wy,
        score: 0.9,
    }; // left wrist
    kps
}

/// Scale every keypoint about the frame centre by `k` (walking toward the
/// camera: k > 1). Torso-relative stroke must be invariant to this.
fn scaled(kps: &[PosePoint], k: f32) -> Vec<PosePoint> {
    kps.iter()
        .map(|p| PosePoint {
            x: 0.5 + (p.x - 0.5) * k,
            y: 0.5 + (p.y - 0.5) * k,
            score: p.score,
        })
        .collect()
}

/// `reps` repetitions: wrist sweeps bent -> overhead -> bent at ~25 fps,
/// then a brief pause at the top. Returns how many were counted.
fn run_reps(bottom_wrist: (f32, f32), top_wrist: (f32, f32), reps: u32, dur_ms: u64) -> u32 {
    let shape = press_shape();
    let mut det = StrokeCounter::new(StrokeConfig {
        down_threshold: shape.defaults.down,
        up_threshold: shape.defaults.up,
        bottom_timeout_ms: 3_000,
        confirm_frames: bandlog_core::filters::DEFAULT_CONFIRM_FRAMES,
        count_at: shape.count_at,
    });
    let mut ema = Ema::new_default();
    let step = 40u64; // ms/frame (~25 fps)
    let half = (dur_ms / 2).max(step);
    let half_frames = (half / step).max(1);
    let denom = half_frames as f32;
    let mut now = 0u64;
    let mut counted = 0;
    let lerp =
        |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    for _ in 0..reps {
        for i in 0..=half_frames {
            let (x, y) = lerp(top_wrist, bottom_wrist, i as f32 / denom);
            let f = measure(&shape, &press_kps(x, y), Some(Side::Left), None, None);
            let sm = ema.update(f.stroke.expect("press keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for i in 0..=half_frames {
            let (x, y) = lerp(bottom_wrist, top_wrist, i as f32 / denom);
            let f = measure(&shape, &press_kps(x, y), Some(Side::Left), None, None);
            let sm = ema.update(f.stroke.expect("press keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for _ in 0..10 {
            let f = measure(
                &shape,
                &press_kps(top_wrist.0, top_wrist.1),
                Some(Side::Left),
                None,
                None,
            );
            let sm = ema.update(f.stroke.expect("press keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
    }
    counted
}

/// Full press: bent wrist (0.35, 0.40) -> overhead (0.5, 0.05). Every rep
/// counts.
#[test]
fn full_press_counts() {
    let counted = run_reps((0.35, 0.40), (0.5, 0.05), 5, 3_000);
    assert_eq!(counted, 5, "a full press must count");
}

/// Shallow press: wrist only rises halfway (0.425, 0.225) — stroke stays
/// between the thresholds, nothing counts.
#[test]
fn shallow_press_does_not_count() {
    let counted = run_reps((0.35, 0.40), (0.425, 0.225), 5, 3_000);
    assert_eq!(counted, 0, "a shallow press must not count");
}

/// Stroke must be invariant when the person walks toward the camera:
/// scaling every keypoint about the centre changes neither the
/// wrist-to-hip distance nor the torso scale in ratio. (k=1.5 keeps the
/// overhead wrist inside the frame's ±0.05 margin.)
#[test]
fn stroke_is_invariant_to_camera_distance() {
    let shape = press_shape();
    let base = measure(&shape, &press_kps(0.5, 0.15), Some(Side::Left), None, None)
        .stroke
        .expect("top position is usable");
    let near = measure(
        &shape,
        &scaled(&press_kps(0.5, 0.15), 1.5),
        Some(Side::Left),
        None,
        None,
    )
    .stroke
    .expect("scaled top position is usable");
    assert!((base - near).abs() < 1e-5, "stroke {base} vs scaled {near}");
}
