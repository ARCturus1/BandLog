//! Simulation: does the rep counter register a realistic squat measured
//! knee-over-hip (vertical, torso scale)? Mirrors the production pipeline
//! for `ex-squat` (seeded shape, `CountAt::Up`, time confirmation) —
//! synthetic side-view keypoints through the real [`measure`] + EMA +
//! [`StrokeCounter`]. The knee-over-hip signal catches leaning squats
//! where the hip barely drops but the knee bends forward.

use bandlog_core::filters::Ema;
use bandlog_core::shape::side::Side;
use bandlog_core::shape::{
    ExerciseShape, PosePoint, StrokeConfig, StrokeCounter, measure, seeded_shapes,
};

/// The seeded `ex-squat` shape (the same definition the trainer seeds into
/// the DB), so the regression tracks the production catalog.
fn squat_shape() -> ExerciseShape {
    seeded_shapes()
        .into_iter()
        .find(|s| s.id == "ex-squat")
        .expect("ex-squat must be in the seeded catalog")
        .shape
}

/// Side-view keypoints with the hip at `hip_y` and the knee at `knee_y`
/// (shoulders keep a fixed torso length of 0.4 above the hip), everything
/// else filler.
fn squat_kps(hip_y: f32, knee_y: f32) -> Vec<PosePoint> {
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
        y: hip_y - 0.4,
        score: 0.9,
    }; // left shoulder
    kps[6] = PosePoint {
        x: 0.52,
        y: hip_y - 0.4,
        score: 0.9,
    }; // right shoulder
    kps[11] = PosePoint {
        x: 0.48,
        y: hip_y,
        score: 0.9,
    }; // left hip
    kps[12] = PosePoint {
        x: 0.52,
        y: hip_y,
        score: 0.9,
    }; // right hip
    kps[13] = PosePoint {
        x: 0.48,
        y: knee_y,
        score: 0.9,
    }; // left knee
    kps[14] = PosePoint {
        x: 0.52,
        y: knee_y,
        score: 0.9,
    }; // right knee
    kps
}

/// `reps` repetitions: hip and knee drop from `top` to `bottom` and back at
/// ~25 fps, then a brief pause at the top. Returns how many were counted.
fn run_reps(top: (f32, f32), bottom: (f32, f32), reps: u32, dur_ms: u64) -> u32 {
    let shape = squat_shape();
    let mut det = StrokeCounter::new(StrokeConfig {
        down_threshold: shape.defaults.down,
        up_threshold: shape.defaults.up,
        bottom_timeout_ms: 3_000,
        confirm_ms: bandlog_core::filters::DEFAULT_CONFIRM_MS,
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
            let (hip_y, knee_y) = lerp(top, bottom, i as f32 / denom);
            let f = measure(
                &shape,
                &squat_kps(hip_y, knee_y),
                Some(Side::Left),
                None,
                None,
            );
            let sm = ema.update(f.stroke.expect("squat keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for i in 0..=half_frames {
            let (hip_y, knee_y) = lerp(bottom, top, i as f32 / denom);
            let f = measure(
                &shape,
                &squat_kps(hip_y, knee_y),
                Some(Side::Left),
                None,
                None,
            );
            let sm = ema.update(f.stroke.expect("squat keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for _ in 0..10 {
            let f = measure(
                &shape,
                &squat_kps(top.0, top.1),
                Some(Side::Left),
                None,
                None,
            );
            let sm = ema.update(f.stroke.expect("squat keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
    }
    counted
}

/// Full squat: hip 0.4 -> 0.6, knee 0.75 -> 0.65 (stroke 0.875 -> 0.125).
/// Every rep counts.
#[test]
fn full_squat_counts() {
    let counted = run_reps((0.4, 0.75), (0.6, 0.65), 5, 3_000);
    assert_eq!(counted, 5, "a full squat must count");
}

/// Leaning squat: hip barely drops (0.4 -> 0.45) but the knee bends
/// forward (0.75 -> 0.5). Stroke 0.875 -> 0.125 — counts, unlike a
/// hip-height-only signal.
#[test]
fn leaning_squat_counts() {
    let counted = run_reps((0.4, 0.75), (0.45, 0.5), 5, 3_000);
    assert_eq!(counted, 5, "a leaning squat must count");
}

/// Shallow squat: knee only reaches 0.65 (stroke 0.625, between the
/// thresholds) — nothing counts.
#[test]
fn shallow_squat_does_not_count() {
    let counted = run_reps((0.4, 0.75), (0.45, 0.65), 5, 3_000);
    assert_eq!(counted, 0, "a shallow squat must not count");
}
