//! Body points of the shape description: MoveNet keypoints (normalized frame
//! coordinates + confidence), generic side-resolved points and derived
//! midpoints, plus the resolution rules every measurement shares.

use serde::Deserialize;

use super::side::Side;

/// One pose keypoint: normalized coordinates (0..1) + confidence.
///
/// Lives in core so the shape measurement (pure Rust, tested on desktop) and
/// the wasm view share the exact same type; the pose IPC deserializes into it.
#[derive(Deserialize, Clone, Copy, Debug)]
pub struct PosePoint {
    pub x: f32,
    pub y: f32,
    pub score: f32,
}

/// Number of MoveNet body keypoints (COCO order). The pre-session readiness
/// gate requires all of them to be visible before the countdown starts.
pub const KEYPOINT_COUNT: usize = 17;

/// Minimum point confidence to use a keypoint in counting or draw it.
pub const MIN_SCORE: f32 = 0.3;

/// Keypoints slightly outside the frame are tolerated (the model can land a
/// point a hair outside); clearly outside means a truncated limb whose
/// coordinates are extrapolated garbage and must not reach the math.
pub const FRAME_MARGIN: f32 = 0.05;

/// Whether a keypoint sits inside the frame (plus [`FRAME_MARGIN`]).
/// NaN fails every comparison — a NaN keypoint is rejected.
pub fn keypoint_in_frame(x: f32, y: f32) -> bool {
    (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&x)
        && (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&y)
}

/// A measurable body point of the shape description.
///
/// Three kinds: an explicit MoveNet keypoint, a generic point resolved to the
/// working side (the locked side for non-paired exercises, the dominant side
/// for paired ones), and a derived midpoint. Coordinates are in normalized
/// frame units; y grows DOWNWARD (image convention).
#[derive(serde::Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum BodyPoint {
    // Explicit MoveNet keypoints (COCO order).
    Nose,
    LeftEye,
    RightEye,
    LeftEar,
    RightEar,
    LeftShoulder,
    RightShoulder,
    LeftElbow,
    RightElbow,
    LeftWrist,
    RightWrist,
    LeftHip,
    RightHip,
    LeftKnee,
    RightKnee,
    LeftAnkle,
    RightAnkle,
    // Generic — resolved to the working side.
    Shoulder,
    Elbow,
    Wrist,
    Hip,
    Knee,
    Ankle,
    // Derived midpoints.
    /// Midpoint of the shoulders — the "neck level" reference.
    Neck,
    /// Midpoint of the hips.
    HipMid,
    /// Midpoint of the ankles.
    AnkleMid,
}

impl BodyPoint {
    /// MoveNet keypoint index of an explicit variant; None for generic and
    /// derived points (they resolve from more than one keypoint).
    pub fn index(self) -> Option<usize> {
        Some(match self {
            Self::Nose => 0,
            Self::LeftEye => 1,
            Self::RightEye => 2,
            Self::LeftEar => 3,
            Self::RightEar => 4,
            Self::LeftShoulder => 5,
            Self::RightShoulder => 6,
            Self::LeftElbow => 7,
            Self::RightElbow => 8,
            Self::LeftWrist => 9,
            Self::RightWrist => 10,
            Self::LeftHip => 11,
            Self::RightHip => 12,
            Self::LeftKnee => 13,
            Self::RightKnee => 14,
            Self::LeftAnkle => 15,
            Self::RightAnkle => 16,
            Self::Shoulder
            | Self::Elbow
            | Self::Wrist
            | Self::Hip
            | Self::Knee
            | Self::Ankle
            | Self::Neck
            | Self::HipMid
            | Self::AnkleMid => return None,
        })
    }

    /// Side-specific variant of a generic point; None for explicit and derived.
    fn sided(self, side: Side) -> Option<Self> {
        Some(match self {
            Self::Shoulder => match side {
                Side::Left => Self::LeftShoulder,
                Side::Right => Self::RightShoulder,
            },
            Self::Elbow => match side {
                Side::Left => Self::LeftElbow,
                Side::Right => Self::RightElbow,
            },
            Self::Wrist => match side {
                Side::Left => Self::LeftWrist,
                Side::Right => Self::RightWrist,
            },
            Self::Hip => match side {
                Side::Left => Self::LeftHip,
                Side::Right => Self::RightHip,
            },
            Self::Knee => match side {
                Side::Left => Self::LeftKnee,
                Side::Right => Self::RightKnee,
            },
            Self::Ankle => match side {
                Side::Left => Self::LeftAnkle,
                Side::Right => Self::RightAnkle,
            },
            _ => return None,
        })
    }
}

/// A usable keypoint: finite coordinates, confidence ≥ [`MIN_SCORE`], inside
/// the frame. Truncated limbs get extrapolated coordinates — their geometry is
/// garbage and must never reach a measurement.
fn usable(kp: Option<PosePoint>) -> Option<(f32, f32)> {
    let kp = kp?;
    if !kp.x.is_finite() || !kp.y.is_finite() || !kp.score.is_finite() {
        return None;
    }
    if kp.score < MIN_SCORE || !keypoint_in_frame(kp.x, kp.y) {
        return None;
    }
    Some((kp.x, kp.y))
}

fn kp(kps: &[PosePoint], i: usize) -> Option<(f32, f32)> {
    usable(kps.get(i).copied())
}

/// Midpoint of two keypoints, degrading to the single visible one when the
/// other side is occluded (side view). `None` when neither is usable.
fn midpoint(a: Option<(f32, f32)>, b: Option<(f32, f32)>) -> Option<(f32, f32)> {
    match (a, b) {
        (Some((ax, ay)), Some((bx, by))) => Some(((ax + bx) / 2.0, (ay + by) / 2.0)),
        (Some(p), None) | (None, Some(p)) => Some(p),
        (None, None) => None,
    }
}

/// All MoveNet keypoint indices a body point reads from: an explicit point
/// returns its own index, a generic one resolves via `side`, a derived
/// midpoint returns both sides' keypoints. Used by the quality gates to know
/// which keypoints a measurement depends on.
pub fn source_indices(bp: BodyPoint, side: Option<Side>) -> Vec<usize> {
    if let Some(i) = bp.index() {
        return vec![i];
    }
    match bp {
        BodyPoint::Neck => vec![5, 6],
        BodyPoint::HipMid => vec![11, 12],
        BodyPoint::AnkleMid => vec![15, 16],
        _ => match side {
            Some(s) => bp.sided(s).and_then(|p| p.index()).into_iter().collect(),
            None => vec![],
        },
    }
}

/// Resolve a body point to image coordinates.
///
/// `None` when the point (or any keypoint it derives from) is missing, below
/// [`MIN_SCORE`], or outside the frame. Generic points need a working `side`;
/// derived midpoints prefer both sides' keypoints but degrade to the single
/// visible one (side view: the far hip/shoulder is occluded, the near one
/// still anchors the reference and the torso scale).
pub fn resolve(bp: BodyPoint, kps: &[PosePoint], side: Option<Side>) -> Option<(f32, f32)> {
    if let Some(i) = bp.index() {
        return kp(kps, i);
    }
    match bp {
        BodyPoint::Neck => midpoint(kp(kps, 5), kp(kps, 6)),
        BodyPoint::HipMid => midpoint(kp(kps, 11), kp(kps, 12)),
        BodyPoint::AnkleMid => midpoint(kp(kps, 15), kp(kps, 16)),
        _ => {
            let sided = bp.sided(side?)?;
            kp(kps, sided.index()?)
        }
    }
}

/// Body scale for a basis: a bone/segment length in normalized frame units.
///
/// A scale is invariant to the joint configuration (a repetition does not
/// change a bone length) and changes only with the camera distance, so it
/// normalizes the stroke to be camera-distance invariant. `None` when any
/// required keypoint is unusable or the segment is degenerate.
pub fn scale_of(
    basis: super::spec::ScaleBasis,
    kps: &[PosePoint],
    side: Option<Side>,
) -> Option<f32> {
    let dist = |a: BodyPoint, b: BodyPoint| {
        let (ax, ay) = resolve(a, kps, side)?;
        let (bx, by) = resolve(b, kps, side)?;
        let d = (ax - bx).hypot(ay - by);
        if d.is_finite() && d > 1e-6 {
            Some(d)
        } else {
            None
        }
    };
    match basis {
        super::spec::ScaleBasis::Thigh => dist(BodyPoint::Hip, BodyPoint::Knee),
        super::spec::ScaleBasis::UpperArm => dist(BodyPoint::Shoulder, BodyPoint::Elbow),
        super::spec::ScaleBasis::Torso => dist(BodyPoint::Neck, BodyPoint::HipMid),
        super::spec::ScaleBasis::ShoulderWidth => {
            let (lx, ly) = resolve(BodyPoint::LeftShoulder, kps, side)?;
            let (rx, ry) = resolve(BodyPoint::RightShoulder, kps, side)?;
            let d = (lx - rx).hypot(ly - ry);
            if d.is_finite() && d > 1e-6 {
                Some(d)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f32, y: f32, score: f32) -> PosePoint {
        PosePoint { x, y, score }
    }

    /// 17 keypoints, all confident; only the ones a test needs get real coords.
    fn full_kps() -> Vec<PosePoint> {
        vec![pt(0.5, 0.5, 0.9); KEYPOINT_COUNT]
    }

    #[test]
    fn explicit_points_resolve_by_index() {
        let mut kps = full_kps();
        kps[13] = pt(0.4, 0.7, 0.9); // left knee
        let (x, y) = resolve(BodyPoint::LeftKnee, &kps, None).unwrap();
        assert!((x - 0.4).abs() < 1e-6 && (y - 0.7).abs() < 1e-6);
        // A generic Knee without a side resolves to nothing.
        assert!(resolve(BodyPoint::Knee, &kps, None).is_none());
        // With a side it picks the sided keypoint.
        assert!(resolve(BodyPoint::Knee, &kps, Some(Side::Left)).is_some());
        // The right knee is unusable filler → None for the right side.
        kps[14] = pt(0.5, 0.5, 0.1);
        assert!(resolve(BodyPoint::Knee, &kps, Some(Side::Right)).is_none());
    }

    #[test]
    fn low_score_and_out_of_frame_are_rejected() {
        let mut kps = full_kps();
        kps[13] = pt(0.4, 0.7, 0.1); // below MIN_SCORE
        assert!(resolve(BodyPoint::LeftKnee, &kps, None).is_none());
        kps[13] = pt(1.4, 0.7, 0.9); // outside the frame
        assert!(resolve(BodyPoint::LeftKnee, &kps, None).is_none());
        kps[13] = pt(f32::NAN, 0.7, 0.9);
        assert!(resolve(BodyPoint::LeftKnee, &kps, None).is_none());
    }

    #[test]
    fn derived_midpoints_degrade_to_the_visible_side() {
        let mut kps = full_kps();
        kps[5] = pt(0.4, 0.2, 0.9); // left shoulder
        kps[6] = pt(0.6, 0.2, 0.9); // right shoulder
        let (x, y) = resolve(BodyPoint::Neck, &kps, None).unwrap();
        assert!((x - 0.5).abs() < 1e-6 && (y - 0.2).abs() < 1e-6);
        // Side view: far shoulder occluded — fall back to the visible one.
        kps[6] = pt(0.6, 0.2, 0.1); // right shoulder lost
        let (x, y) = resolve(BodyPoint::Neck, &kps, None).unwrap();
        assert!((x - 0.4).abs() < 1e-6 && (y - 0.2).abs() < 1e-6);
        // HipMid: same fallback to the single visible hip.
        kps[11] = pt(0.45, 0.5, 0.9); // left hip
        kps[12] = pt(0.55, 0.5, 0.1); // right hip lost
        let (x, y) = resolve(BodyPoint::HipMid, &kps, None).unwrap();
        assert!((x - 0.45).abs() < 1e-6 && (y - 0.5).abs() < 1e-6);
        // Neither side usable → None.
        kps[5] = pt(0.4, 0.2, 0.1);
        assert!(resolve(BodyPoint::Neck, &kps, None).is_none());
    }

    #[test]
    fn scale_of_is_a_bone_length() {
        let mut kps = full_kps();
        kps[11] = pt(0.4, 0.5, 0.9); // left hip
        kps[13] = pt(0.4, 0.8, 0.9); // left knee
        let s = scale_of(
            crate::shape::spec::ScaleBasis::Thigh,
            &kps,
            Some(Side::Left),
        )
        .unwrap();
        assert!((s - 0.3).abs() < 1e-6);
        // No side → no thigh scale.
        assert!(scale_of(crate::shape::spec::ScaleBasis::Thigh, &kps, None).is_none());
    }

    #[test]
    fn keypoint_in_frame_bounds() {
        assert!(keypoint_in_frame(0.0, 0.0));
        assert!(keypoint_in_frame(1.0, 1.0));
        assert!(keypoint_in_frame(0.5, -0.03));
        assert!(!keypoint_in_frame(1.2, 0.5));
        assert!(!keypoint_in_frame(-0.3, 0.5));
        assert!(!keypoint_in_frame(f32::NAN, 0.5));
    }
}
