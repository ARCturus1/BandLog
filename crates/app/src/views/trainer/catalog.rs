//! Trainer exercise catalog: joint, paired-ness and default thresholds, plus
//! computing angles from pose keypoints (single-sided and paired).

use super::camera::{KeyPoint, MIN_SCORE};
use super::enums::Joint;
use bandlog_core::rep_counter::angle_deg;

// Knee angle (hip/knee/ankle).
const L_HIP: usize = 11;
const L_KNEE: usize = 13;
const L_ANKLE: usize = 15;
const R_HIP: usize = 12;
const R_KNEE: usize = 14;
const R_ANKLE: usize = 16;
// Elbow angle (shoulder/elbow/wrist).
const L_SHOULDER: usize = 5;
const L_ELBOW: usize = 7;
const L_WRIST: usize = 9;
const R_SHOULDER: usize = 6;
const R_ELBOW: usize = 8;
const R_WRIST: usize = 10;

/// An exercise available in the trainer: joint, paired-ness and default thresholds.
#[derive(Clone, Copy)]
pub struct ExerciseDef {
    pub id: &'static str,
    pub name: &'static str,
    pub joint: Joint,
    /// paired (one-sided): one arm, then the other;
    /// counting follows the active arm, the set records the sum.
    pub pair: bool,
    pub default_down: f32,
    pub default_up: f32,
}

impl ExerciseDef {
    pub fn joint_label(&self) -> &'static str {
        match self.joint {
            Joint::Knee => "колено",
            Joint::Elbow => "локоть",
        }
    }
}

pub const EXERCISES: &[ExerciseDef] = &[
    // Legs (knee angle)
    ExerciseDef {
        id: "ex-squat",
        name: "Присед",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-lunge",
        name: "Выпады",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-squat",
        name: "Присед с резиной",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-rdl",
        name: "Румынская тяга",
        joint: Joint::Knee,
        pair: false,
        default_down: 100.0,
        default_up: 160.0,
    },
    // Arms (elbow angle)
    ExerciseDef {
        id: "ex-pushup",
        name: "Отжимания",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-bench",
        name: "Жим лёжа",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-ohp",
        name: "Жим стоя",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-row",
        name: "Тяга штанги в наклоне",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-row",
        name: "Тяга резинки к поясу",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-facepull",
        name: "Тяга резинки к лицу",
        joint: Joint::Elbow,
        pair: false,
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-bench",
        name: "Жим лёжа с резиной",
        joint: Joint::Elbow,
        pair: false,
        default_down: 95.0,
        default_up: 160.0,
    },
    // Arms, two-handed (elbow angle)
    ExerciseDef {
        id: "ex-curl-both",
        name: "Подъём на бицепс",
        joint: Joint::Elbow,
        pair: false,
        default_down: 60.0,
        default_up: 150.0,
    },
    // Paired (one-sided, elbow angle)
    ExerciseDef {
        id: "ex-curl",
        name: "Подъём на бицепс одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 60.0,
        default_up: 150.0,
    },
    ExerciseDef {
        id: "ex-press",
        name: "Жим одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-ohp-one",
        name: "Жим стоя одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-kb-row",
        name: "Тяга гири одной рукой",
        joint: Joint::Elbow,
        pair: true,
        default_down: 90.0,
        default_up: 160.0,
    },
];

/// Minimum change of the smoothed angle (°) for a side to count as "working".
pub const MIN_MOTION: f32 = 3.0;

pub fn exercise_def(id: &str) -> &'static ExerciseDef {
    EXERCISES
        .iter()
        .find(|e| e.id == id)
        .unwrap_or(&EXERCISES[0])
}

/// One side reading: (sum of confidences, angle in degrees).
type SideReading = Option<(f32, f32)>;
/// A pair of readings (left side, right side).
type SidePair = (SideReading, SideReading);

/// Angles and confidence of both sides of a joint: (left, right).
fn side_angles(
    kps: &[KeyPoint],
    a: usize,
    b: usize,
    c: usize,
    a2: usize,
    b2: usize,
    c2: usize,
) -> SidePair {
    let side = |p: usize, q: usize, r: usize| -> SideReading {
        let (x, y, z) = (kps.get(p)?, kps.get(q)?, kps.get(r)?);
        if x.score < MIN_SCORE || y.score < MIN_SCORE || z.score < MIN_SCORE {
            return None;
        }
        Some((
            x.score + y.score + z.score,
            angle_deg((x.x, x.y), (y.x, y.y), (z.x, z.y)),
        ))
    };
    (side(a, b, c), side(a2, b2, c2))
}

/// Target joint angles for the exercise: (left side, right side).
fn joint_side_angles(def: &ExerciseDef, kps: &[KeyPoint]) -> SidePair {
    match def.joint {
        Joint::Knee => side_angles(kps, L_HIP, L_KNEE, L_ANKLE, R_HIP, R_KNEE, R_ANKLE),
        Joint::Elbow => side_angles(
            kps, L_SHOULDER, L_ELBOW, L_WRIST, R_SHOULDER, R_ELBOW, R_WRIST,
        ),
    }
}

/// Angle of the side with the higher confidence sum (for non-paired exercises).
pub fn joint_angle(def: &ExerciseDef, kps: &[KeyPoint]) -> Option<f32> {
    let (left, right) = joint_side_angles(def, kps);
    match (left, right) {
        (Some((sl, al)), Some((sr, ar))) => Some(if sl >= sr { al } else { ar }),
        (Some((_, al)), None) => Some(al),
        (None, Some((_, ar))) => Some(ar),
        (None, None) => None,
    }
}

/// Angles of both sides (for paired exercises): (left, right).
pub fn joint_angles_both(def: &ExerciseDef, kps: &[KeyPoint]) -> (Option<f32>, Option<f32>) {
    let (left, right) = joint_side_angles(def, kps);
    (left.map(|(_, a)| a), right.map(|(_, a)| a))
}
