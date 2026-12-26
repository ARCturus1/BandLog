//! Per-frame shape measurement: the stroke coordinate (the tracked point's
//! displacement from its reference, projected on the motion axis and
//! normalized by the body scale) plus the static-anchor conditions.
//!
//! The stroke replaces the old joint angle as the counter's signal: it is
//! camera-distance invariant (normalized by a bone length), and its direction
//! can be learned per user during calibration ([`MotionAxis::Calibrated`]).

use super::points::{PosePoint, resolve, scale_of};
use super::side::Side;
use super::spec::{AnchorZone, ExerciseShape, MotionAxis};

/// One frame's measurement of an exercise shape.
pub struct ShapeFrame<'a> {
    /// Stroke coordinate in scale units; `None` when a required point is
    /// missing/unusable or the scale is degenerate.
    pub stroke: Option<f32>,
    /// Raw displacement (tracked − reference) in normalized frame units —
    /// feeds the calibration's motion-vector estimate.
    pub disp: Option<[f32; 2]>,
    /// Body scale used for the normalization (diagnostics, quality gates).
    pub scale: Option<f32>,
    /// All static anchors hold this frame.
    pub statics_ok: bool,
    /// Per-anchor deviation in scale units (`None` when the anchor's point or
    /// zone reference is missing) — parallel to `shape.statics`. Calibration
    /// collects these to size the static zone band.
    pub static_devs: Vec<Option<f32>>,
    /// Hint of the first violated anchor (borrowed from the shape) — shown
    /// as an overlay hint while the condition is violated.
    pub violated_hint: Option<&'a str>,
}

/// Unit direction of a motion axis in image coordinates (y downward).
fn axis_unit(axis: MotionAxis, calibrated: Option<[f32; 2]>) -> Option<[f32; 2]> {
    match axis {
        MotionAxis::Vertical => Some([0.0, 1.0]),
        MotionAxis::VerticalUp => Some([0.0, -1.0]),
        MotionAxis::Horizontal => Some([1.0, 0.0]),
        // Radial has no direction (the stroke is the unsigned distance).
        MotionAxis::Radial => None,
        MotionAxis::Calibrated { fallback } => {
            let v = calibrated.unwrap_or(fallback);
            normalize(v)
        }
    }
}

/// Normalize a direction; `None` for a degenerate (zero/NaN) vector.
pub fn normalize(v: [f32; 2]) -> Option<[f32; 2]> {
    let len = v[0].hypot(v[1]);
    if !len.is_finite() || len <= 1e-6 {
        return None;
    }
    Some([v[0] / len, v[1] / len])
}

/// Measure one frame against the exercise shape.
///
/// `side` is the working side (locked/dominant); `calibrated_axis` is the
/// unit motion vector learned during calibration (used only for
/// [`MotionAxis::Calibrated`]). A missing keypoint yields no stroke and a
/// violated static — the loop then skips the frame instead of feeding garbage.
pub fn measure<'a>(
    shape: &'a ExerciseShape,
    kps: &[PosePoint],
    side: Option<Side>,
    calibrated_axis: Option<[f32; 2]>,
    static_band: Option<f32>,
) -> ShapeFrame<'a> {
    let tm = &shape.tracked;
    let scale = scale_of(tm.scale, kps, side);
    let p_tracked = resolve(tm.point, kps, side);
    let p_ref = resolve(tm.reference, kps, side);

    let (stroke, disp) = match (p_tracked, p_ref, scale) {
        (Some((tx, ty)), Some((rx, ry)), Some(sc)) => {
            let d = [tx - rx, ty - ry];
            let stroke = match axis_unit(tm.axis, calibrated_axis) {
                // Radial: the unsigned distance from the reference.
                None => d[0].hypot(d[1]) / sc,
                Some(axis) => (d[0] * axis[0] + d[1] * axis[1]) / sc,
            };
            if stroke.is_finite() {
                (Some(stroke), Some(d))
            } else {
                (None, Some(d))
            }
        }
        _ => (None, None),
    };

    let mut statics_ok = true;
    let mut violated_hint = None;
    let mut static_devs = Vec::with_capacity(shape.statics.len());
    for anchor in &shape.statics {
        let (ok, dev) = check_anchor(anchor, kps, side, scale, static_band);
        statics_ok &= ok;
        static_devs.push(dev);
        if !ok && violated_hint.is_none() {
            violated_hint = Some(anchor.hint.as_str());
        }
    }

    ShapeFrame {
        stroke,
        disp,
        scale,
        statics_ok,
        static_devs,
        violated_hint,
    }
}

/// Whether one static anchor holds, plus its deviation in scale units (`None`
/// when the point or the zone reference is missing). The calibrated band
/// (when present) replaces the spec band — the zone adapts to the user's
/// actual hand level.
fn check_anchor(
    anchor: &super::spec::StaticAnchor,
    kps: &[PosePoint],
    side: Option<Side>,
    scale: Option<f32>,
    static_band: Option<f32>,
) -> (bool, Option<f32>) {
    let sc = match scale {
        Some(s) => s,
        None => return (false, None),
    };
    let p = match resolve(anchor.point, kps, side) {
        Some(p) => p,
        None => return (false, None),
    };
    match anchor.zone {
        AnchorZone::Level { level, band } => {
            let lp = match resolve(level, kps, side) {
                Some(l) => l,
                None => return (false, None),
            };
            let band = static_band.unwrap_or(band);
            let dev = (p.1 - lp.1).abs();
            (dev <= band * sc, Some(dev / sc))
        }
        AnchorZone::Near { target, radius } => {
            let tp = match resolve(target, kps, side) {
                Some(t) => t,
                None => return (false, None),
            };
            let d = (p.0 - tp.0).hypot(p.1 - tp.1);
            (d <= radius * sc, Some(d / sc))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::points::{self, BodyPoint};
    use crate::shape::spec::*;

    fn pt(x: f32, y: f32) -> PosePoint {
        PosePoint { x, y, score: 0.9 }
    }

    /// 17 filler keypoints; tests place the ones they need.
    fn kps() -> Vec<PosePoint> {
        vec![pt(0.5, 0.5); points::KEYPOINT_COUNT]
    }

    fn squat_shape() -> ExerciseShape {
        ExerciseShape {
            tracked: TrackedMotion {
                point: BodyPoint::Knee,
                reference: BodyPoint::Hip,
                axis: MotionAxis::Vertical,
                scale: ScaleBasis::Thigh,
            },
            statics: vec![StaticAnchor {
                point: BodyPoint::LeftWrist,
                zone: AnchorZone::Level {
                    level: BodyPoint::Neck,
                    band: 0.25,
                },
                hint: "руки на уровне шеи".to_string(),
            }],
            pair: false,
            count_at: CountAt::Up,
            hint: "тест".into(),
            defaults: ShapeDefaults {
                down: 0.1,
                up: 0.5,
                margin: 0.1,
                min_amplitude: 0.5,
            },
        }
    }

    #[test]
    fn squat_stroke_is_knee_minus_hip_over_thigh() {
        let mut k = kps();
        // Side view, y downward: hip at 0.5, knee one thigh BELOW the hip
        // (standing), thigh length 0.3.
        k[11] = pt(0.5, 0.5); // left hip
        k[13] = pt(0.5, 0.8); // left knee
        k[9] = pt(0.5, 0.2); // left wrist
        k[5] = pt(0.48, 0.15); // left shoulder
        k[6] = pt(0.52, 0.15); // right shoulder → neck level 0.15
        let shape = squat_shape();
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        // stroke = (0.8 − 0.5) / 0.3 = 1.0
        assert!((f.stroke.unwrap() - 1.0).abs() < 1e-6);
        assert!(
            f.statics_ok,
            "wrist at neck level: |0.2 − 0.15| = 0.05 ≤ 0.25·0.3"
        );
    }

    #[test]
    fn deep_squat_flips_the_stroke_negative() {
        let mut k = kps();
        // Deep squat: the hip drops BELOW the knee.
        k[11] = pt(0.5, 0.7); // hip low
        k[13] = pt(0.5, 0.6); // knee above the hip
        k[9] = pt(0.5, 0.2);
        k[5] = pt(0.48, 0.15);
        k[6] = pt(0.52, 0.15);
        let shape = squat_shape();
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        // stroke = (0.6 − 0.7) / 0.3 ≈ −0.33
        assert!(f.stroke.unwrap() < 0.0);
    }

    #[test]
    fn wrist_below_neck_violates_the_static() {
        let mut k = kps();
        k[11] = pt(0.5, 0.5);
        k[13] = pt(0.5, 0.8);
        k[9] = pt(0.5, 0.9); // wrist far below the neck
        k[5] = pt(0.48, 0.15);
        k[6] = pt(0.52, 0.15);
        let shape = squat_shape();
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        assert!(!f.statics_ok);
        assert_eq!(f.violated_hint, Some("руки на уровне шеи"));
    }

    #[test]
    fn missing_keypoint_yields_no_stroke_and_violation() {
        let mut k = kps();
        k[11] = pt(0.5, 0.5);
        k[13] = pt(1.5, 0.8); // knee outside the frame
        k[9] = pt(0.5, 0.2);
        k[5] = pt(0.48, 0.15);
        k[6] = pt(0.52, 0.15);
        let shape = squat_shape();
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        assert!(f.stroke.is_none());
        assert!(!f.statics_ok);
    }

    #[test]
    fn calibrated_axis_replaces_the_fallback() {
        let shape = ExerciseShape {
            tracked: TrackedMotion {
                point: BodyPoint::Knee,
                reference: BodyPoint::Hip,
                axis: MotionAxis::Calibrated {
                    fallback: [0.0, 1.0],
                },
                scale: ScaleBasis::Thigh,
            },
            statics: vec![],
            pair: false,
            count_at: CountAt::Up,
            hint: "тест".into(),
            defaults: ShapeDefaults {
                down: 0.1,
                up: 0.5,
                margin: 0.1,
                min_amplitude: 0.5,
            },
        };
        let mut k = kps();
        // Diagonal displacement: knee down-right of the hip by (0.3, 0.4),
        // length 0.5.
        k[11] = pt(0.4, 0.4);
        k[13] = pt(0.7, 0.8);
        // Fallback vertical axis: stroke = 0.4 / 0.5 = 0.8.
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        assert!((f.stroke.unwrap() - 0.8).abs() < 1e-6);
        // Calibrated diagonal axis (0.6, 0.8): stroke = (0.3·0.6 + 0.4·0.8)/0.5
        // = 0.5/0.5 = 1.0.
        let f2 = measure(&shape, &k, Some(Side::Left), Some([0.6, 0.8]), None);
        assert!((f2.stroke.unwrap() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn radial_axis_is_the_unsigned_distance() {
        let shape = ExerciseShape {
            tracked: TrackedMotion {
                point: BodyPoint::Wrist,
                reference: BodyPoint::Hip,
                axis: MotionAxis::Radial,
                scale: ScaleBasis::Torso,
            },
            statics: vec![],
            pair: false,
            count_at: CountAt::Down,
            hint: "тест".into(),
            defaults: ShapeDefaults {
                down: 0.3,
                up: 0.7,
                margin: 0.1,
                min_amplitude: 0.4,
            },
        };
        let mut k = kps();
        // Hip at (0.5, 0.5), torso (neck-hipmid) = 0.4 exactly (shoulders
        // centred over the hip midpoint). Wrist 0.2 away in any direction:
        // radial stroke = 0.2/0.4 = 0.5.
        k[11] = pt(0.5, 0.5);
        k[12] = pt(0.52, 0.5);
        k[5] = pt(0.5, 0.1);
        k[6] = pt(0.52, 0.1);
        k[9] = pt(0.7, 0.5); // wrist to the RIGHT of the hip
        let f = measure(&shape, &k, Some(Side::Left), None, None);
        assert!((f.stroke.unwrap() - 0.5).abs() < 1e-6);
        // Same distance on the LEFT side: identical stroke (unsigned).
        k[9] = pt(0.3, 0.5);
        let f2 = measure(&shape, &k, Some(Side::Left), None, None);
        assert!((f2.stroke.unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn calibrated_static_band_replaces_the_spec_band() {
        let mut k = kps();
        k[11] = pt(0.5, 0.5);
        k[13] = pt(0.5, 0.8);
        k[9] = pt(0.5, 0.35); // 0.2 below the neck level 0.15
        k[5] = pt(0.48, 0.15);
        k[6] = pt(0.52, 0.15);
        // Spec band 0.25·0.3 = 0.075 → violated.
        assert!(!measure(&squat_shape(), &k, Some(Side::Left), None, None).statics_ok);
        // Calibrated band 0.7 → 0.7·0.3 = 0.21 ≥ 0.2 → holds.
        assert!(measure(&squat_shape(), &k, Some(Side::Left), None, Some(0.7)).statics_ok);
    }
}
