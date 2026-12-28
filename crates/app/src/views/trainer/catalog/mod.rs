//! Trainer catalog helpers: body-scale / torso-openness geometry shared by the
//! guards and quality gates, working-side selection, and per-frame pose
//! quality checks.
//!
//! The exercise catalog itself (shapes, thresholds, hints) lives in the DB —
//! see `bandlog_core::shape` and the `list_trainer_exercises` IPC command.

use super::camera::{KEYPOINT_COUNT, KeyPoint, MIN_SCORE};
use bandlog_core::shape::{ExerciseShape, Side, keypoint_in_frame, measure, source_indices};

/// Movement-invariant body scale for the approach guard: the LARGER of the
/// torso length and the shoulder-line width, in normalized frame units.
///
/// Neither segment alone is invariant in every view: a frontal squat leans the
/// trunk TOWARD the camera (torso foreshortens) while the shoulder line stays
/// in the image plane; a side squat leans IN the image plane (torso length
/// survives in-plane rotation) while the shoulder line collapses out of plane.
/// Taking the larger keeps one in-plane segment alive in both views, and both
/// grow when the person walks toward the camera — exactly the signal the guard
/// must see.
pub fn body_scale(kps: &[KeyPoint]) -> Option<f32> {
    let kp = |i: usize| {
        kps.get(i)
            .filter(|k| k.score.is_finite() && k.score >= MIN_SCORE && keypoint_in_frame(k.x, k.y))
    };
    let ls = kp(5);
    let rs = kp(6);
    let lh = kp(11);
    let rh = kp(12);
    let mut best: Option<f32> = None;
    if let (Some(ls), Some(rs)) = (ls, rs) {
        best = Some((rs.x - ls.x).hypot(rs.y - ls.y));
    }
    if let (Some(ls), Some(rs), Some(lh), Some(rh)) = (ls, rs, lh, rh) {
        let torso_len = ((ls.x + rs.x) / 2.0 - (lh.x + rh.x) / 2.0)
            .hypot((ls.y + rs.y) / 2.0 - (lh.y + rh.y) / 2.0);
        best = Some(match best {
            Some(b) => b.max(torso_len),
            None => torso_len,
        });
    }
    best.filter(|v| v.is_finite() && *v > 1e-6)
}

/// How "open" the torso faces the camera: the shoulder-line width relative to
/// the torso length (shoulder midpoint → hip midpoint), in normalized frame
/// units. Frontal → wide; turned toward/away → foreshortened. Used by the
/// axis-view guard to detect the camera sitting on the body's long axis.
pub fn torso_openness(kps: &[KeyPoint]) -> Option<f32> {
    let kp = |i: usize| {
        kps.get(i)
            .filter(|k| k.score.is_finite() && k.score >= MIN_SCORE && keypoint_in_frame(k.x, k.y))
    };
    let ls = kp(5)?;
    let rs = kp(6)?;
    let lh = kp(11)?;
    let rh = kp(12)?;
    let shoulder_w = (rs.x - ls.x).hypot(rs.y - ls.y);
    let torso_len = ((ls.x + rs.x) / 2.0 - (lh.x + rh.x) / 2.0)
        .hypot((ls.y + rs.y) / 2.0 - (lh.y + rh.y) / 2.0);
    if !torso_len.is_finite() || torso_len < 1e-6 {
        return None;
    }
    let openness = shoulder_w / torso_len;
    if !openness.is_finite() {
        None
    } else {
        Some(openness)
    }
}

/// Whether all 17 MoveNet keypoints are visible: confidence ≥ [`MIN_SCORE`]
/// and inside the frame. This is the pre-session readiness gate — the user
/// must step back until the whole body is in frame before the countdown
/// starts; leaving the frame during the count resets it.
pub fn all_keypoints_visible(kps: &[KeyPoint]) -> bool {
    kps.len() >= KEYPOINT_COUNT
        && (0..KEYPOINT_COUNT).all(|i| {
            let k = &kps[i];
            k.score.is_finite() && k.score >= MIN_SCORE && keypoint_in_frame(k.x, k.y)
        })
}

/// Sum of the side's keypoint confidences (arm + leg points) — a rough
/// "how well is this side seen" score for side selection.
fn side_score(kps: &[KeyPoint], side: Side) -> f32 {
    let (ls, le, lw, lh, lk, la) = match side {
        Side::Left => (5, 7, 9, 11, 13, 15),
        Side::Right => (6, 8, 10, 12, 14, 16),
    };
    [ls, le, lw, lh, lk, la]
        .iter()
        .filter_map(|&i| kps.get(i))
        .filter(|k| k.score.is_finite() && k.score >= MIN_SCORE && keypoint_in_frame(k.x, k.y))
        .map(|k| k.score)
        .sum()
}

/// Working side for a NON-paired exercise: a single leg is measured, so the
/// first pick sticks for the whole session. `pair=false` means one counter
/// (not two per-leg counters), but the generic `Knee`/`Hip` points still
/// have to resolve to one concrete MoveNet leg — the side is that leg, not
/// a second counter.
///
/// The locked side is kept even when its keypoints drop out for a frame:
/// the caller counts the miss and only releases the lock after the grace
/// period. Switching legs mid-rep would apply thresholds calibrated on one
/// leg to the other leg, whose stroke baseline differs (the near/far leg
/// projects differently onto the calibrated axis), so the phase would stick
/// in `Down` and the rep would be swallowed. Picking the higher-confidence
/// side per frame would likewise let the smoother read a leg jump as
/// movement and double-count or swallow a rep.
pub fn select_side(shape: &ExerciseShape, kps: &[KeyPoint], prev: Option<Side>) -> Option<Side> {
    if let Some(side) = prev {
        return Some(side);
    }
    let resolves = |side: Side| measure(shape, kps, Some(side), None, None).stroke.is_some();
    let l_ok = resolves(Side::Left);
    let r_ok = resolves(Side::Right);
    match (l_ok, r_ok) {
        (true, true) => {
            if side_score(kps, Side::Left) >= side_score(kps, Side::Right) {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
        (true, false) => Some(Side::Left),
        (false, true) => Some(Side::Right),
        (false, false) => None,
    }
}

/// Per-frame pose quality for the calibration gates:
/// `(working limb truncated at the frame edge, body too close to the camera)`.
///
/// Truncation: an existing keypoint of the tracked/reference/static geometry
/// sits outside the frame — the model extrapolates it and the measurement is
/// garbage. Too close: the shape's scale segment fills the frame (the limb
/// spans a large share of it), so the projection is perspective garbage even
/// though every keypoint is still inside.
pub fn frame_quality(shape: &ExerciseShape, kps: &[KeyPoint], side: Option<Side>) -> (bool, bool) {
    let outside = |i: usize| {
        kps.get(i).is_some_and(|k| {
            k.score.is_finite() && k.score >= MIN_SCORE && !keypoint_in_frame(k.x, k.y)
        })
    };
    // Truncation: any keypoint the shape's geometry reads from sits outside.
    // Generic points resolve via the working side (source_indices).
    let mut oof = false;
    for bp in [shape.tracked.point, shape.tracked.reference] {
        for i in source_indices(bp, side) {
            oof |= outside(i);
        }
    }
    for a in &shape.statics {
        for i in source_indices(a.point, side) {
            oof |= outside(i);
        }
        let zone_bp = match a.zone {
            bandlog_core::shape::AnchorZone::Level { level, .. }
            | bandlog_core::shape::AnchorZone::Near { target: level, .. } => level,
        };
        for i in source_indices(zone_bp, side) {
            oof |= outside(i);
        }
    }
    // Too close: the scale segment is large relative to the frame.
    let limit = match shape.tracked.scale {
        bandlog_core::shape::ScaleBasis::UpperArm => 0.20,
        bandlog_core::shape::ScaleBasis::Thigh => 0.30,
        bandlog_core::shape::ScaleBasis::Torso | bandlog_core::shape::ScaleBasis::ShoulderWidth => {
            0.35
        }
    };
    let close =
        bandlog_core::shape::scale_of(shape.tracked.scale, kps, side).is_some_and(|s| s > limit);
    (oof, close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bandlog_core::shape::seeded_shapes;

    fn pt(x: f32, y: f32, score: f32) -> KeyPoint {
        KeyPoint { x, y, score }
    }

    fn squat() -> ExerciseShape {
        seeded_shapes()
            .into_iter()
            .find(|s| s.id == "ex-squat")
            .unwrap()
            .shape
    }

    #[test]
    fn select_side_picks_once_and_keeps_the_locked_side() {
        let mut kps = vec![pt(0.5, 0.5, 0.9); KEYPOINT_COUNT];
        // Left leg fully visible (hip + knee in frame, shoulders at the
        // top), right hip/knee truncated (outside the frame). The squat
        // shape is Knee-Hip / Torso scale, so the torso segment
        // (shoulder -> hip) must be non-degenerate for a stroke.
        kps[5] = pt(0.48, 0.2, 0.9);
        kps[6] = pt(0.52, 0.2, 0.9);
        kps[11] = pt(0.5, 0.5, 0.9);
        kps[13] = pt(0.5, 0.8, 0.9);
        kps[12] = pt(1.5, 0.5, 0.9);
        kps[14] = pt(1.5, 0.8, 0.9);
        let shape = squat();
        // No lock: the visible side wins.
        assert_eq!(select_side(&shape, &kps, None), Some(Side::Left));
        // Locked Left stays.
        assert_eq!(
            select_side(&shape, &kps, Some(Side::Left)),
            Some(Side::Left)
        );
        // Locked Right stays even though it does not resolve this frame:
        // a transient dropout must not switch the leg mid-rep (the caller
        // releases the lock only after the grace period).
        assert_eq!(
            select_side(&shape, &kps, Some(Side::Right)),
            Some(Side::Right)
        );
    }

    #[test]
    fn frame_quality_flags_truncation_and_proximity() {
        let mut kps = vec![pt(0.5, 0.5, 0.9); KEYPOINT_COUNT];
        kps[11] = pt(0.5, 0.5, 0.9);
        kps[13] = pt(0.5, 0.8, 0.9);
        kps[9] = pt(0.5, 0.2, 0.9);
        kps[10] = pt(0.52, 0.2, 0.9);
        kps[5] = pt(0.48, 0.15, 0.9);
        kps[6] = pt(0.52, 0.15, 0.9);
        let shape = squat();
        let (oof, close) = frame_quality(&shape, &kps, Some(Side::Left));
        assert!(!oof);
        assert!(!close);
        // Truncate the tracked knee (generic → left side): flagged.
        kps[13] = pt(1.5, 0.8, 0.9);
        let (oof, _) = frame_quality(&shape, &kps, Some(Side::Left));
        assert!(oof);
    }
}
