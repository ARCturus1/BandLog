//! Trainer exercise catalog: joint, paired-ness and default thresholds, plus
//! computing angles from pose keypoints (single-sided and paired).

use super::camera::{KeyPoint, MIN_SCORE};
use super::enums::Joint;
use bandlog_core::rep_counter::{CountAt, GateAnchor, Side, angle_deg};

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
    /// Positioning recommendation shown in the pre-start modal.
    pub hint: &'static str,
    pub joint: Joint,
    /// paired (one-sided): one arm, then the other;
    /// counting follows the active arm, the set records the sum.
    pub pair: bool,
    /// Which phase completes a repetition: the pull (flexion-loaded
    /// exercises — rows, curls) or the push / stand-up (extension-loaded —
    /// presses, squats). See `bandlog_core::rep_counter::CountAt`.
    pub count_at: CountAt,
    /// Hard auxiliary gate: the body anchor the working hand must travel
    /// toward for the rep to count (see
    /// `bandlog_core::rep_counter::VectorGate`). `None` = no vector gate
    /// (presses, legs): the angle hysteresis is the signature.
    pub gate: Option<GateAnchor>,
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
        hint: "Станьте целиком в кадр, лучше боком к камере; камера на уровне бёдер, стопы на ширине плеч.",
        joint: Joint::Knee,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-lunge",
        name: "Выпады",
        hint: "Боком к камере; отойдите на 2–3 метра, чтобы бедро, колено и голень рабочей ноги были в кадре.",
        joint: Joint::Knee,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-squat",
        name: "Присед с резиной",
        hint: "Целиком в кадр, боком; резинка под стопами, отойдите так, чтобы колени не выходили за нижний край.",
        joint: Joint::Knee,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 100.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-rdl",
        name: "Румынская тяга",
        hint: "Боком к камере, спину держите прямо; отойдите, чтобы таз и колени были полностью в кадре.",
        joint: Joint::Knee,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 100.0,
        default_up: 160.0,
    },
    // Arms (elbow angle)
    ExerciseDef {
        id: "ex-pushup",
        name: "Отжимания",
        hint: "Боком к камере, тело целиком в кадре; не подходите слишком близко — плечо, локоть и запястье должны быть видны.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-bench",
        name: "Жим лёжа",
        hint: "Камера сбоку; лежите так, чтобы локоть, плечо и запястье были в кадре.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-ohp",
        name: "Жим стоя",
        hint: "Целиком в кадр, фронтально или боком; отойдите на 2–3 метра, чтобы руки полностью разгибались в кадре.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-row",
        name: "Тяга штанги в наклоне",
        hint: "Боком к камере в наклоне; таз, плечо и локоть должны быть в кадре.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Hip),
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-row",
        name: "Тяга резинки к поясу",
        hint: "Боком или фронтально, резинка закреплена спереди; локоть и плечо тянущей руки — в кадре, корпус (таз) целиком.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Hip),
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-row-chest",
        name: "Горизонтальная тяга к груди",
        hint: "Боком или фронтально, резинка закреплена спереди на уровне груди; тяните руки к корпусу — локоть и плечо рабочей руки в кадре, корпус (таз) целиком.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Hip),
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-row-chest-one",
        name: "Горизонтальная тяга к груди одной рукой",
        hint: "Боком или фронтально, резинка закреплена спереди на уровне груди; работайте одной рукой — локоть и плечо рабочей руки в кадре, корпус (таз) целиком.",
        joint: Joint::Elbow,
        pair: true,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Hip),
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-facepull",
        name: "Тяга резинки к лицу",
        hint: "Фронтально к камере, локти на уровне плеч; отойдите, чтобы локти не выходили за края кадра, плечо и запястье рабочей руки — в кадре.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Shoulder),
        default_down: 90.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-band-bench",
        name: "Жим лёжа с резиной",
        hint: "Камера сбоку; лежите так, чтобы локоть, плечо и запястье были видны.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    // Arms, two-handed (elbow angle)
    ExerciseDef {
        id: "ex-curl-both",
        name: "Подъём на бицепс",
        hint: "Фронтально, корпус неподвижно; отойдите на 2–3 метра, чтобы локти не выходили за кадр.",
        joint: Joint::Elbow,
        pair: false,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Shoulder),
        default_down: 60.0,
        default_up: 150.0,
    },
    // Paired (one-sided, elbow angle)
    ExerciseDef {
        id: "ex-curl",
        name: "Подъём на бицепс одной рукой",
        hint: "Фронтально; корпус неподвижен, работайте одной рукой — она должна быть целиком в кадре.",
        joint: Joint::Elbow,
        pair: true,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Shoulder),
        default_down: 60.0,
        default_up: 150.0,
    },
    ExerciseDef {
        id: "ex-press",
        name: "Жим одной рукой",
        hint: "Фронтально или боком; отойдите так, чтобы поднятая рука не выходила за верхний край кадра.",
        joint: Joint::Elbow,
        pair: true,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-ohp-one",
        name: "Жим стоя одной рукой",
        hint: "Фронтально; отойдите на 2–3 метра — поднятая рука должна полностью помещаться в кадр.",
        joint: Joint::Elbow,
        pair: true,
        count_at: CountAt::Up,
        gate: None,
        default_down: 95.0,
        default_up: 160.0,
    },
    ExerciseDef {
        id: "ex-kb-row",
        name: "Тяга гири одной рукой",
        hint: "Боком к камере, наклонитесь; плечо, локоть и запястье рабочей руки — в кадре, корпус (таз) целиком.",
        joint: Joint::Elbow,
        pair: true,
        count_at: CountAt::Down,
        gate: Some(GateAnchor::Hip),
        default_down: 90.0,
        default_up: 160.0,
    },
];

/// Minimum change of the smoothed angle (°) for a side to count as "working".
///
/// Applied to the EMA-smoothed per-frame delta, which is roughly HALF the raw
/// change (EMA alpha = 0.5): a typical paired rep moves 1–3°/frame smoothed,
/// so the threshold must stay well below that — at 3° slow paired reps never
/// registered (the active side came back None for most of the movement).
pub const MIN_MOTION: f32 = 1.0;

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

/// Auxiliary-gate measurement for one side: (wrist-anchor distance, body
/// scale). The anchor is the exercise's [`GateAnchor`]: the hip for rowing
/// pulls, the shoulder for curls / face pulls. Body scale normalizes the
/// travel threshold to the person's size (torso for the hip anchor, upper
/// arm for the shoulder anchor), making it invariant to camera distance.
///
/// `None` when the exercise has no gate or a required keypoint is missing or
/// below [`MIN_SCORE`] — the loop then feeds nothing and the hard gate
/// suppresses the rep (person out of frame / walking toward the phone).
pub fn gate_measurement(def: &ExerciseDef, kps: &[KeyPoint], side: Side) -> Option<(f32, f32)> {
    let anchor = def.gate?;
    let (sh_i, el_i, wr_i, hip_i, hip_alt) = match side {
        Side::Left => (L_SHOULDER, L_ELBOW, L_WRIST, 11, 12),
        Side::Right => (R_SHOULDER, R_ELBOW, R_WRIST, 12, 11),
    };
    let kp = |i: usize| kps.get(i).filter(|k| k.score >= MIN_SCORE);
    let wr = kp(wr_i)?;
    let sh = kp(sh_i)?;
    let (dist, scale) = match anchor {
        GateAnchor::Hip => {
            let hip = kp(hip_i).or_else(|| kp(hip_alt))?;
            (
                (wr.x - hip.x).hypot(wr.y - hip.y),
                (sh.x - hip.x).hypot(sh.y - hip.y),
            )
        }
        GateAnchor::Shoulder => {
            let el = kp(el_i)?;
            (
                (wr.x - sh.x).hypot(wr.y - sh.y),
                (sh.x - el.x).hypot(sh.y - el.y),
            )
        }
    };
    Some((dist, scale))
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

/// Side-locked joint angle for non-paired exercises: once a side is chosen,
/// keep it while its keypoints stay visible. Picking the higher-confidence
/// side per frame lets the angle jump between the two sides whenever the
/// confidence flips — the EMA sees a jump as movement and the counter can
/// double-count one rep or swallow it entirely. Returns (angle, side).
pub fn joint_angle_locked(
    def: &ExerciseDef,
    kps: &[KeyPoint],
    prev: Option<Side>,
) -> (Option<f32>, Option<Side>) {
    let (left, right) = joint_side_angles(def, kps);
    // Stay on the locked side while it is still visible.
    match prev {
        Some(Side::Left) if left.is_some() => {
            return (left.map(|(_, a)| a), Some(Side::Left));
        }
        Some(Side::Right) if right.is_some() => {
            return (right.map(|(_, a)| a), Some(Side::Right));
        }
        _ => {}
    }
    // No lock (or the locked side disappeared): pick the more confident one.
    match (left, right) {
        (Some((sl, al)), Some((sr, ar))) => {
            if sl >= sr {
                (Some(al), Some(Side::Left))
            } else {
                (Some(ar), Some(Side::Right))
            }
        }
        (Some((_, al)), None) => (Some(al), Some(Side::Left)),
        (None, Some((_, ar))) => (Some(ar), Some(Side::Right)),
        (None, None) => (None, None),
    }
}

/// Angles of both sides (for paired exercises): (left, right).
pub fn joint_angles_both(def: &ExerciseDef, kps: &[KeyPoint]) -> (Option<f32>, Option<f32>) {
    let (left, right) = joint_side_angles(def, kps);
    (left.map(|(_, a)| a), right.map(|(_, a)| a))
}
