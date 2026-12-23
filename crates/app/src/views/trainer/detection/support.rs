//! Pure helpers of the detection loop: timing smoothing, debug formatting,
//! per-exercise calibration amplitude rules and the loop's tuning constants.
//! Kept separate from the loop itself (`super`) so the rules are testable
//! without a camera.

use bandlog_core::rep_counter::Side;

use super::super::catalog::ExerciseDef;
use super::super::enums::Joint;

#[cfg(test)]
use super::super::catalog::exercise_def;

/// How many repetitions we ask for during guided calibration.
pub const CALIB_REPS_NEEDED: u32 = 3;

/// EMA for pipeline timings: the first sample passes through so the log shows
/// a real value immediately; later ones blend 80/20 to stay stable.
pub fn timing_ema(prev: f64, sample: f64) -> f64 {
    if prev <= 0.0 {
        sample
    } else {
        0.8 * prev + 0.2 * sample
    }
}

/// Minimum interval between two inferences, ms (~28 FPS at most).
///
/// The camera produces frames faster than the pipeline can process them (capture →
/// encode → IPC → decode → inference → draw). Running every frame is pointless:
/// a rep always lasts 500 ms+, and extra frames cost
/// CPU and battery. Inference used to run on every frame, and the displayed FPS
/// was the loop iteration rate, not the real detection rate.
pub const MIN_INFER_INTERVAL_MS: f64 = 36.0;

/// After how many ms without new reps a set is auto-saved (as a draft).
pub const AUTO_SAVE_MS: f64 = 5000.0;
pub const FRAME_LOG_INTERVAL_MS: f64 = 200.0;
pub const LOG_FLUSH_INTERVAL_MS: f64 = 1000.0;
pub const CALIB_MAX_SAMPLES: usize = 4096;
pub const CALIB_SAMPLE_DRAIN: usize = 256;

/// Share of the exercise's default band width (`default_up - default_down`)
/// the calibration samples must span, or the calibration repetitions were too
/// shallow to characterise the movement. A shallow session yields a narrow
/// band that the stroke offset then squeezes below anything usable (observed:
/// a 32° sample span with a 10° margin produced a 12° band, ~1.5° after the
/// offset — reps stopped counting). Scaling by the exercise keeps the bar fair
/// across exercises with different ranges.
pub const CALIB_MIN_AMP_RATIO: f32 = 0.7;

/// Floor for the minimum calibration amplitude, in degrees — exercises with a
/// narrow default band still require at least this much observed movement.
pub const CALIB_MIN_AMP_FLOOR: f32 = 15.0;

/// The approach guard needs a scale that is invariant to the exercise itself.
/// Whole-body knee movements also move/foreshorten the torso, so their projected
/// body scale can change during a valid rep and must not discard the rep or the
/// calibration samples. Elbow exercises retain the guard.
pub fn approach_guard_enabled(def: &ExerciseDef) -> bool {
    // OHP one also rotates the torso between arms; its projected body scale
    // can drift during a valid rep and must not discard the attempt.
    !matches!(def.joint, Joint::Knee) && def.id != "ex-ohp-one"
}

/// Minimum robust amplitude for calibration. Knee exercises use the absolute
/// floor: their default band is not a reliable measure of the projected angle
/// range, and a genuine deep squat may produce a smaller 2D range.
pub fn calibration_min_amplitude(def: &ExerciseDef) -> f32 {
    match def.joint {
        Joint::Knee => CALIB_MIN_AMP_FLOOR,
        Joint::Elbow => {
            let expected_width = (def.default_up - def.default_down).abs();
            CALIB_MIN_AMP_FLOOR.max(expected_width * CALIB_MIN_AMP_RATIO)
        }
    }
}

/// Consecutive frames without a usable joint angle (person out of frame, joint
/// keypoints below MIN_SCORE) before the detector state is dropped.
///
/// The pose model ALWAYS returns 17 keypoints (with scores), so the
/// "person left the frame" case is low scores, not an empty vec. Without a
/// drop, a stale phase/EMA/gate armed distance can complete a phantom rep
/// when the person returns (e.g. hand close to the anchor right away).
/// ~10 frames at the throttled rate ≈ 350 ms — far shorter than any rest.
pub const NO_POSE_GRACE_FRAMES: u32 = 10;

/// Calibration working-arm selection: the challenger side's cumulative motion
/// must exceed the leader's by this factor PLUS an absolute margin before the
/// side switches. Damps flips caused by the resting arm's keypoint noise.
pub const CALIB_SIDE_DOMINANCE: f32 = 1.3;
pub const CALIB_SIDE_MARGIN: f32 = 2.0;

/// Decay of the per-side "recent motion level" EMA used for the paired sticky
/// side lock. The working arm's level stays elevated through the brief pauses
/// at the movement extremes, so the resting arm's keypoint jitter cannot
/// out-dominate it and flip the side mid-rep (each flip resets the detector and
/// swallows the rep). ~0.95/frame ≈ a 0.7 s memory at the throttled rate.
pub const SIDE_MOTION_DECAY: f32 = 0.95;

/// One arm's debug fragment: raw→smoothed angle (degrees) and body scale.
/// `—` when the side has no usable keypoints.
pub fn arm_dbg(raw: &Option<(f32, f32)>, sm: Option<f32>) -> String {
    match (raw, sm) {
        (Some((a, s)), Some(sm_v)) => format!("{:.0}→{:.0}° sc{:.3}", a, sm_v, s),
        _ => "—".to_string(),
    }
}

pub fn side_label(side: Option<Side>) -> &'static str {
    match side {
        Some(Side::Left) => "Л",
        Some(Side::Right) => "П",
        None => "—",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knee_disables_approach_guard_and_uses_absolute_amplitude_floor() {
        for id in ["ex-squat", "ex-lunge", "ex-band-squat", "ex-rdl"] {
            let def = exercise_def(id);
            assert!(!approach_guard_enabled(def), "{id}");
            assert_eq!(calibration_min_amplitude(def), CALIB_MIN_AMP_FLOOR, "{id}");
        }
    }

    #[test]
    fn ohp_one_disables_guard_without_affecting_other_elbows() {
        assert!(!approach_guard_enabled(exercise_def("ex-ohp-one")));
        assert!(approach_guard_enabled(exercise_def("ex-press")));
    }

    #[test]
    fn elbow_retains_approach_guard_and_default_band_ratio() {
        for id in ["ex-pushup", "ex-curl", "ex-row"] {
            let def = exercise_def(id);
            assert!(approach_guard_enabled(def), "{id}");
            let expected = CALIB_MIN_AMP_FLOOR
                .max((def.default_up - def.default_down).abs() * CALIB_MIN_AMP_RATIO);
            assert_eq!(calibration_min_amplitude(def), expected, "{id}");
        }
    }
}
