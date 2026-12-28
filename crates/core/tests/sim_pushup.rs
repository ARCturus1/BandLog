//! Simulation: does the rep counter register a realistic push-up?
//!
//! Mirrors the production pipeline for `ex-pushup` (seeded shape: neck tracked
//! above the wrist, `CountAt::Up`, 3-frame confirmation) — synthetic side-view
//! keypoints measured frame by frame through the real [`measure`] + EMA +
//! [`StrokeCounter`]. The neck heights below duplicate the seeded shape's
//! intent (full lockout vs chest-to-floor vs partial depth); if the seed
//! changes them, update them here so the regression stays faithful.

use bandlog_core::filters::Ema;
use bandlog_core::shape::side::Side;
use bandlog_core::shape::{
    ExerciseShape, PosePoint, StrokeConfig, StrokeCounter, measure, seeded_shapes,
};

/// The seeded `ex-pushup` shape (the same definition the trainer seeds into
/// the DB), so the regression tracks the production catalog.
fn pushup_shape() -> ExerciseShape {
    seeded_shapes()
        .into_iter()
        .find(|s| s.id == "ex-pushup")
        .expect("ex-pushup must be in the seeded catalog")
        .shape
}

/// Side-view keypoints at a given neck height (image y grows downward):
/// wrists planted on the floor at y=0.8, shoulders at `neck_y`, hips 0.3
/// below the shoulders (torso length stays constant as the plank lowers),
/// elbow one upper arm below the shoulder, everything else filler.
fn pushup_kps(neck_y: f32) -> Vec<PosePoint> {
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
        y: neck_y,
        score: 0.9,
    }; // left shoulder
    kps[6] = PosePoint {
        x: 0.52,
        y: neck_y,
        score: 0.9,
    }; // right shoulder
    kps[7] = PosePoint {
        x: 0.5,
        y: neck_y + 0.3,
        score: 0.9,
    }; // left elbow (upper arm 0.3)
    kps[11] = PosePoint {
        x: 0.48,
        y: neck_y + 0.3,
        score: 0.9,
    }; // left hip
    kps[12] = PosePoint {
        x: 0.52,
        y: neck_y + 0.3,
        score: 0.9,
    }; // right hip
    kps[9] = PosePoint {
        x: 0.5,
        y: 0.8,
        score: 0.9,
    }; // left wrist, planted
    kps
}

/// `reps` repetitions: a smooth lockout → chest → lockout sweep of the neck
/// over `dur_ms` at ~25 fps, then a brief pause at the top. Returns how many
/// were counted.
fn run_reps(top_neck: f32, bottom_neck: f32, reps: u32, dur_ms: u64) -> u32 {
    let shape = pushup_shape();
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
    for _ in 0..reps {
        for i in 0..=half_frames {
            let neck_y = top_neck + (bottom_neck - top_neck) * (i as f32 / denom);
            let f = measure(&shape, &pushup_kps(neck_y), Some(Side::Left), None, None);
            let sm = ema.update(f.stroke.expect("push-up keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for i in 0..=half_frames {
            let neck_y = bottom_neck + (top_neck - bottom_neck) * (i as f32 / denom);
            let f = measure(&shape, &pushup_kps(neck_y), Some(Side::Left), None, None);
            let sm = ema.update(f.stroke.expect("push-up keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for _ in 0..10 {
            let f = measure(&shape, &pushup_kps(top_neck), Some(Side::Left), None, None);
            let sm = ema.update(f.stroke.expect("push-up keypoints are usable"));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
    }
    counted
}

/// Chest-to-floor depth (neck ~0.65 above the planted wrist is ~0.15 of the
/// upper arm away) with full lockout: every rep counts.
#[test]
fn full_pushup_counts() {
    let counted = run_reps(0.2, 0.65, 5, 3_000);
    assert_eq!(counted, 5, "a full-depth push-up must count");
}

/// A partial rep (chest only reaches neck 0.38 → stroke ~1.4) stays above the
/// counting bar (down = 0.6): nothing counts.
#[test]
fn shallow_pushup_does_not_count() {
    let counted = run_reps(0.2, 0.38, 5, 3_000);
    assert_eq!(counted, 0, "a shallow push-up must not count");
}

/// A standard (non chest-to-floor) depth: with the torso scale the hip
/// drop dominates, so a partial rep already crosses `down` and counts.
/// The shallow bar (neck 0.38) still does not — see the shallow test.
#[test]
fn partial_pushup_counts_with_torso_scale() {
    let counted = run_reps(0.2, 0.53, 5, 3_000);
    assert_eq!(counted, 5, "a partial push-up counts with the torso scale");
}
