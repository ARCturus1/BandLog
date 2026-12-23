//! Shared vocabulary of the repetition counter: movement phases, gate anchors,
//! body sides and detector configuration. Pure data types — no behaviour
//! beyond `Default` and the threshold-validity predicate.

use crate::filters::DEFAULT_CONFIRM_FRAMES;

/// Which phase of the movement completes a repetition — the direction of
/// the load. Rows and curls are loaded in flexion (the pull), presses and
/// squats in extension (the push/stand-up).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CountAt {
    /// The rep completes when the angle comes back above `up_threshold`
    /// after the bottom (press, squat, push-up — the working phase is the
    /// ascent).
    #[default]
    Up,
    /// The rep completes when the angle drops below `down_threshold` after
    /// the top (row, curl, face pull — the working phase is the pull);
    /// the return above `up_threshold` only re-arms the detector.
    Down,
}

/// Repetition phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Initial (vertical) position.
    Top,
    /// Bottom point of the movement.
    Down,
}

/// Body anchor the working hand must travel toward for the repetition to
/// count — the auxiliary signature of a movement, next to the joint angle.
/// A curl and a row bend the elbow almost identically; what separates them
/// is where the hand ends up: at the hip (row) or at the shoulder (curl,
/// face pull).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GateAnchor {
    /// Travel toward the hip (rowing pulls: the hand ends at the waist).
    #[default]
    Hip,
    /// Travel toward the shoulder (curls, face pulls: the hand ends near
    /// the shoulder / face).
    Shoulder,
}

/// Whether a threshold band is finite, physically bounded and ordered.
pub fn thresholds_are_valid(down: f32, up: f32) -> bool {
    down.is_finite()
        && up.is_finite()
        && (0.0..=180.0).contains(&down)
        && (0.0..=180.0).contains(&up)
        && down < up
}

/// Detector settings.
#[derive(Debug, Clone)]
pub struct RepConfig {
    /// Angle below which the position counts as "down" (e.g. 100° for a squat).
    pub down_threshold: f32,
    /// Angle above which it counts as "up" (hysteresis, e.g. 160°).
    pub up_threshold: f32,
    /// If the angle stays below `down_threshold` (the bottom of the movement)
    /// longer than this (ms) — the attempt is reset (twitching / resting).
    /// The timer measures continuous time at the bottom, not the whole rep
    /// duration, so slow controlled repetitions are not killed.
    pub bottom_timeout_ms: u64,
    /// Consecutive frames past a threshold before the phase changes or a rep
    /// counts. Guards against single-frame detector jitter (see `filters`).
    pub confirm_frames: usize,
    /// Which phase completes a repetition (see [`CountAt`]).
    pub count_at: CountAt,
}

impl Default for RepConfig {
    fn default() -> Self {
        Self {
            down_threshold: 100.0,
            up_threshold: 160.0,
            bottom_timeout_ms: 3_000,
            confirm_frames: DEFAULT_CONFIRM_FRAMES,
            count_at: CountAt::default(),
        }
    }
}

/// Body side — for paired (one-sided) exercises: press/row/curl performed
/// with one arm, then the other; the set records the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}
