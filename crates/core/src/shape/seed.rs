//! Seed shapes of the trainer exercise catalog.
//!
//! The trainer reads exercises from the DB (`exercise.shape_json`), not from
//! code; these definitions seed the built-in catalog on first open and are
//! stored from then on. Every shape states WHAT is tracked (the point),
//! relative to WHAT (the reference), and along WHICH axis the stroke is
//! measured; optional STATIC points may additionally gate the count.
//!
//! Stroke convention: image y grows downward; the stroke is the projection of
//! (tracked − reference) onto the axis, normalized by the scale. Thresholds
//! are signed scale-unit values — calibration places them per user.

use super::points::BodyPoint;
use super::spec::{CountAt, ExerciseShape, MotionAxis, ScaleBasis, ShapeDefaults, TrackedMotion};

/// One seeded trainer exercise: its catalog id and shape description.
pub struct ShapeSeed {
    /// `exercise.id` the shape is stored under.
    pub id: &'static str,
    pub shape: ExerciseShape,
}

/// The built-in trainer catalog, in display order.
pub fn seeded_shapes() -> Vec<ShapeSeed> {
    vec![
        // ------------------------------------------------------------ legs
        ShapeSeed {
            id: "ex-squat",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Knee,
                    reference: BodyPoint::Hip,
                    // Fixed vertical axis: in the side view the depth
                    // signal is the knee-over-hip height (1.0 standing,
                    // ~0.5 at a 90° knee). A learned diagonal axis
                    // collapsed that amplitude to ~0.25 (stroke 0.75…1.00
                    // for deep squats) because its extremes were picked
                    // from the stroke projection itself, so shallow or
                    // dropped bottom frames poisoned the direction.
                    axis: MotionAxis::Vertical,
                    scale: ScaleBasis::Thigh,
                },
                // No static hand gate: the wrist keypoint on a bar/band grip is
                // unreliable (it jumps at the bottom of a leaned squat), so a
                // "hands at neck level" zone false-blocked valid reps. The
                // knee-vs-hip stroke is the signature; "holding the bar/band"
                // is not detectable from pose keypoints anyway (no object
                // detection in the pipeline).
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Станьте целиком в кадр, лучше боком к камере; камера на уровне бёдер, стопы на ширине плеч; держите руки со штангой или резиной на уровне шеи.".to_string(),
                // The deep bottom of a squat is held only briefly, so the
                // robust (p95−p5) amplitude of a genuine full-range set reads
                // ~0.35–0.4 — far below the raw range that a single sustained
                // hold would give. The floor is deliberately low (0.20): the
                // vertical projection shrinks with phone tilt / camera yaw,
                // and partial squats are a legitimate choice — thresholds
                // must fit the range the user actually performs, not an
                // ideal 90°. Below 0.20 only noise/drift remains; cycle
                // turn confirmation and the reachability guards still
                // keep such sessions from producing thresholds.
                defaults: ShapeDefaults {
                    down: 0.1,
                    up: 0.5,
                    margin: 0.1,
                    min_amplitude: 0.20,
                },
            },
        },
        ShapeSeed {
            id: "ex-lunge",
            shape: ExerciseShape {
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
                hint: "Боком к камере; отойдите на 2–3 метра, чтобы бедро, колено и голень рабочей ноги были в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.1,
                    up: 0.5,
                    margin: 0.1,
                    min_amplitude: 0.4,
                },
            },
        },
        ShapeSeed {
            id: "ex-rdl",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    // Bar height above the knee: the stroke grows as the bar
                    // rises from the shins back to the hips.
                    reference: BodyPoint::Knee,
                    axis: MotionAxis::VerticalUp,
                    scale: ScaleBasis::Thigh,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Боком к камере, спину держите прямо; отойдите, чтобы таз и колени были полностью в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.0,
                    up: 0.5,
                    margin: 0.1,
                    min_amplitude: 0.6,
                },
            },
        },
        ShapeSeed {
            id: "ex-deadlift",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // The hips rise relative to the knees as the bar leaves
                    // the floor — the deadlift signature (arms stay straight,
                    // so the wrists are not the moving point here).
                    point: BodyPoint::HipMid,
                    reference: BodyPoint::Knee,
                    axis: MotionAxis::VerticalUp,
                    scale: ScaleBasis::Thigh,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Боком к камере; стопы под грифом, спину держите прямо; таз и колени полностью в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.35,
                    up: 0.65,
                    margin: 0.1,
                    min_amplitude: 0.4,
                },
            },
        },
        // ------------------------------------------------------------- arms
        ShapeSeed {
            id: "ex-pushup",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // The neck (shoulder midpoint) rises from the chest level
                    // back to full arm extension — the push-up phase.
                    point: BodyPoint::Neck,
                    reference: BodyPoint::Wrist,
                    axis: MotionAxis::VerticalUp,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Боком к камере, тело целиком в кадре; не подходите слишком близко — плечо, локоть и запястье должны быть видны.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.6,
                    up: 1.2,
                    margin: 0.1,
                    min_amplitude: 0.6,
                },
            },
        },
        ShapeSeed {
            id: "ex-bench",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // Radial: the wrist-to-shoulder distance is orientation
                    // independent (the camera side does not matter lying down).
                    // The reference is the WORKING side's shoulder, not the
                    // shoulder midpoint: at the chest the wrist sits close to
                    // the shoulder joint, while the midpoint is offset by half
                    // the shoulder width — the distance to it never drops
                    // below a usable "down" threshold.
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Shoulder,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Камера сбоку; лежите так, чтобы локоть, плечо и запястье были в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.4,
                    up: 1.5,
                    margin: 0.1,
                    min_amplitude: 0.8,
                },
            },
        },
        ShapeSeed {
            id: "ex-ohp",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // Reference: the working side's shoulder (see ex-bench).
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Shoulder,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Up,
                hint: "Целиком в кадр, фронтально или боком; отойдите на 2–3 метра, чтобы руки полностью разгибались в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.4,
                    up: 1.5,
                    margin: 0.1,
                    min_amplitude: 0.8,
                },
            },
        },
        ShapeSeed {
            id: "ex-row",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // The hand travels toward the hip as the elbow pulls —
                    // the radial stroke IS the old travel gate, as a threshold.
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Hip,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::Torso,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Down,
                hint: "Боком к камере в наклоне; таз, плечо и локоть должны быть в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.3,
                    up: 0.7,
                    margin: 0.1,
                    min_amplitude: 0.4,
                },
            },
        },
        ShapeSeed {
            id: "ex-row-chest",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Neck,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Down,
                hint: "Боком или фронтально, резинка закреплена спереди на уровне груди; тяните руки к корпусу — локоть и плечо рабочей руки в кадре, корпус (таз) целиком.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.6,
                    up: 1.4,
                    margin: 0.15,
                    min_amplitude: 0.6,
                },
            },
        },
        ShapeSeed {
            id: "ex-row-chest-one",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Neck,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: true,
                count_at: CountAt::Down,
                hint: "Боком или фронтально, резинка закреплена спереди на уровне груди; работайте одной рукой — локоть и плечо рабочей руки в кадре, корпус (таз) целиком.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.6,
                    up: 1.4,
                    margin: 0.15,
                    min_amplitude: 0.6,
                },
            },
        },
        ShapeSeed {
            id: "ex-band-facepull",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Neck,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Down,
                hint: "Фронтально к камере, локти на уровне плеч; отойдите, чтобы локти не выходили за края кадра, плечо и запястье рабочей руки — в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.7,
                    up: 1.4,
                    margin: 0.15,
                    min_amplitude: 0.6,
                },
            },
        },
        ShapeSeed {
            id: "ex-curl-both",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Shoulder,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: false,
                count_at: CountAt::Down,
                hint: "Фронтально, корпус неподвижно; отойдите на 2–3 метра, чтобы локти не выходили за кадр.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.6,
                    up: 1.5,
                    margin: 0.15,
                    min_amplitude: 0.7,
                },
            },
        },
        ShapeSeed {
            id: "ex-curl",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Shoulder,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: true,
                count_at: CountAt::Down,
                hint: "Фронтально; корпус неподвижен, работайте одной рукой — она должна быть целиком в кадре.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.6,
                    up: 1.5,
                    margin: 0.15,
                    min_amplitude: 0.7,
                },
            },
        },
        ShapeSeed {
            id: "ex-press",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    // Reference: the working side's shoulder (see ex-bench) —
                    // at the bottom the wrist sits close to the shoulder joint,
                    // so the stroke reliably drops below the "down" threshold.
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Shoulder,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::UpperArm,
                },
                statics: vec![],
                pair: true,
                count_at: CountAt::Up,
                hint: "Фронтально или боком; отойдите так, чтобы поднятая рука не выходила за верхний край кадра.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.4,
                    up: 1.5,
                    margin: 0.1,
                    // Robust (p5/p95) amplitude of a genuine full-range press
                    // reads ~0.7 because the top hold is brief and p95 trims it;
                    // 0.5 accepts that set while still refusing shallow ones.
                    // (The old 0.8 rejected real calibrations and left the
                    // counter stuck on stale thresholds.)
                    min_amplitude: 0.5,
                },
            },
        },
        ShapeSeed {
            id: "ex-kb-row",
            shape: ExerciseShape {
                tracked: TrackedMotion {
                    point: BodyPoint::Wrist,
                    reference: BodyPoint::Hip,
                    axis: MotionAxis::Radial,
                    scale: ScaleBasis::Torso,
                },
                statics: vec![],
                pair: true,
                count_at: CountAt::Down,
                hint: "Боком к камере, наклонитесь; плечо, локоть и запястье рабочей руки — в кадре, корпус (таз) целиком.".to_string(),
                defaults: ShapeDefaults {
                    down: 0.3,
                    up: 0.7,
                    margin: 0.1,
                    min_amplitude: 0.4,
                },
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_shape_is_valid() {
        for seed in seeded_shapes() {
            seed.shape
                .validate()
                .unwrap_or_else(|e| panic!("{}: {e}", seed.id));
        }
    }

    #[test]
    fn seeds_are_unique_and_cover_the_trainer_catalog() {
        let seeds = seeded_shapes();
        let mut ids: Vec<&str> = seeds.iter().map(|s| s.id).collect();
        let before = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), before, "duplicate seed ids");
        assert!(ids.contains(&"ex-squat"));
        assert!(ids.contains(&"ex-deadlift"));
    }

    #[test]
    fn squat_tracks_knee_vs_hip() {
        let seeds = seeded_shapes();
        let squat = seeds.iter().find(|s| s.id == "ex-squat").unwrap();
        assert_eq!(squat.shape.tracked.point, BodyPoint::Knee);
        assert_eq!(squat.shape.tracked.reference, BodyPoint::Hip);
        // Fixed vertical axis (see the seed comment): a learned diagonal
        // axis collapsed the deep-squat amplitude.
        assert_eq!(squat.shape.tracked.axis, MotionAxis::Vertical);
        // The hand gate was removed — no statics.
        assert!(squat.shape.statics.is_empty());
    }
}
