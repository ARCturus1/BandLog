//! The exercise shape description: which point is tracked, relative to which
//! reference it moves, along which axis, and which static points must stay in
//! their zones for a repetition to count. Stored per exercise as JSON
//! (`exercise.shape_json`) — the trainer reads exercises from the DB, not code.

use serde::{Deserialize, Serialize};

use super::points::BodyPoint;

/// Which stroke transition completes a repetition.
///
/// Purely mechanical — defined on the stroke coordinate (see
/// [`crate::shape::measure`]), not on the muscle action: the stroke oscillates
/// between a bottom extremum (below `down`) and a top extremum (above `up`),
/// and [`CountAt`] picks which transition counts.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum CountAt {
    /// The rep completes when the stroke climbs back above `up_threshold`
    /// after the bottom.
    #[default]
    Up,
    /// The rep completes when the stroke drops below `down_threshold` after
    /// the top; the return above `up_threshold` only re-arms the counter.
    Down,
}

/// Direction of the stroke — the axis along which the tracked point's
/// displacement from the reference is measured.
///
/// Image convention: y grows DOWNWARD. [`MotionAxis::Vertical`] is therefore
/// (0, 1); an exercise whose counted phase lowers the stroke uses signed
/// thresholds (calibration places them wherever the movement actually is).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum MotionAxis {
    /// Image vertical, y downward (0, 1): the stroke grows as the tracked
    /// point moves DOWN the image (e.g. knee below hip when standing).
    Vertical,
    /// Image vertical, y upward (0, -1): the stroke grows as the tracked
    /// point moves UP the image — "height" direction for exercises whose
    /// counted phase is a lift (deadlift, RDL, push-up).
    VerticalUp,
    /// Image horizontal (1, 0).
    Horizontal,
    /// Distance from the reference, unsigned — the signature of pulls whose
    /// travel direction varies with the camera side (rows to the chest, face
    /// pulls): the stroke shrinks as the hand approaches the anchor.
    Radial,
    /// A unit direction learned during calibration (stored in `pose_config`);
    /// the `fallback` direction is used until the first calibration.
    Calibrated {
        /// Unit direction used before calibration (image coordinates).
        fallback: [f32; 2],
    },
}

/// The body scale that normalizes the stroke — a segment length in normalized
/// frame units, invariant to the joint configuration and to camera distance.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScaleBasis {
    /// Hip–knee (thigh).
    Thigh,
    /// Shoulder–elbow (upper arm).
    UpperArm,
    /// Shoulder midpoint–hip midpoint (torso).
    Torso,
    /// Shoulder-line width.
    ShoulderWidth,
}

/// The moving point and what it is measured against.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct TrackedMotion {
    /// The tracked point (e.g. the knee).
    pub point: BodyPoint,
    /// The reference point (e.g. the hip): the stroke is the projection of
    /// (point − reference) onto the axis, normalized by the scale.
    pub reference: BodyPoint,
    pub axis: MotionAxis,
    pub scale: ScaleBasis,
}

/// A static point that must stay inside its zone for a rep to count — the
/// "hands at neck level" condition of a squat, for example.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct StaticAnchor {
    pub point: BodyPoint,
    pub zone: AnchorZone,
    /// Shown as an overlay hint while the condition is violated.
    pub hint: String,
}

/// The zone a static point must stay in, in scale units.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum AnchorZone {
    /// The point's level must stay within `band`·scale of the `level` point's
    /// level (vertical distance in the image).
    Level { level: BodyPoint, band: f32 },
    /// The point must stay within `radius`·scale of `target`.
    Near { target: BodyPoint, radius: f32 },
}

/// Pre-calibration defaults, in stroke units (fractions of the scale).
/// Guided calibration replaces the thresholds; these keep an uncalibrated
/// exercise countable and give the calibration its margin/amplitude bars.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct ShapeDefaults {
    /// Default "down" stroke threshold.
    pub down: f32,
    /// Default "up" stroke threshold.
    pub up: f32,
    /// Guided-calibration margin: how far inside the observed stroke range the
    /// thresholds land.
    pub margin: f32,
    /// Minimum robust (p5–p95) amplitude a calibration session must show.
    pub min_amplitude: f32,
}

/// The full shape description of one exercise.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ExerciseShape {
    /// The tracked motion: point, reference, axis, scale.
    pub tracked: TrackedMotion,
    /// Static conditions; ALL must hold for a rep to count. Empty = none.
    pub statics: Vec<StaticAnchor>,
    /// One-sided exercise (one arm/leg at a time; the set sums the reps).
    pub pair: bool,
    pub count_at: CountAt,
    /// Positioning recommendation shown in the pre-start modal.
    pub hint: String,
    pub defaults: ShapeDefaults,
}

/// Stroke values a valid threshold band may use. Generous bounds: the stroke
/// is a few body scales at most; anything outside is corruption.
pub const STROKE_RANGE: std::ops::RangeInclusive<f32> = -10.0..=10.0;

/// Whether a threshold band is finite, bounded and ordered.
pub fn stroke_band_is_valid(down: f32, up: f32) -> bool {
    down.is_finite()
        && up.is_finite()
        && STROKE_RANGE.contains(&down)
        && STROKE_RANGE.contains(&up)
        && down < up
}

impl ExerciseShape {
    /// Domain validation at the storage boundary: a shape with a non-positive
    /// zone band, an inverted default band or a negative margin would strand
    /// the counter, so it must never reach the DB.
    pub fn validate(&self) -> Result<(), crate::Error> {
        use crate::Error::Invalid;
        let d = &self.defaults;
        if !d.down.is_finite() || !d.up.is_finite() || d.down >= d.up {
            return Err(Invalid(format!(
                "некорректные пороги формы: {:.3}/{:.3}",
                d.down, d.up
            )));
        }
        if !d.margin.is_finite() || d.margin < 0.0 {
            return Err(Invalid("отрицательный отступ калибровки".into()));
        }
        if !d.min_amplitude.is_finite() || d.min_amplitude <= 0.0 {
            return Err(Invalid("некорректная минимальная амплитуда".into()));
        }
        for a in &self.statics {
            match a.zone {
                AnchorZone::Level { band, .. } | AnchorZone::Near { radius: band, .. }
                    if !band.is_finite() || band <= 0.0 =>
                {
                    return Err(Invalid(format!(
                        "некорректная зона статичной точки: {}",
                        a.hint
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_shape() -> ExerciseShape {
        ExerciseShape {
            tracked: TrackedMotion {
                point: BodyPoint::Knee,
                reference: BodyPoint::Hip,
                axis: MotionAxis::Vertical,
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
        }
    }

    #[test]
    fn valid_shape_passes() {
        assert!(minimal_shape().validate().is_ok());
    }

    #[test]
    fn inverted_default_band_is_rejected() {
        let mut s = minimal_shape();
        s.defaults.down = 0.6;
        s.defaults.up = 0.5;
        assert!(s.validate().is_err());
    }

    #[test]
    fn non_positive_zone_band_is_rejected() {
        let mut s = minimal_shape();
        s.statics.push(StaticAnchor {
            point: BodyPoint::LeftWrist,
            zone: AnchorZone::Level {
                level: BodyPoint::Neck,
                band: 0.0,
            },
            hint: "руки".into(),
        });
        assert!(s.validate().is_err());
    }

    #[test]
    fn stroke_band_validity() {
        assert!(stroke_band_is_valid(0.1, 0.5));
        assert!(!stroke_band_is_valid(0.5, 0.1));
        assert!(!stroke_band_is_valid(f32::NAN, 0.5));
        assert!(!stroke_band_is_valid(-11.0, 0.5));
    }
}
