//! Calibration reset helpers. The loop clears the collected calibration state
//! from several paths (working-side switch, missing-pose grace, reset/exercise
//! change, camera flip). Grouping the five UI mirror signals into `CalibMirrors`
//! keeps each reset call to one line (and avoids a too-many-arguments signature).

use leptos::prelude::*;

use bandlog_core::shape::CycleCounter;

use super::support::CalibSession;

/// The five UI signals mirroring the calibration session state.
pub struct CalibMirrors {
    pub samples: RwSignal<Vec<f32>>,
    pub range: RwSignal<Option<(f32, f32)>>,
    pub reps: RwSignal<u32>,
    pub trunc_frac: RwSignal<f32>,
    pub close_frac: RwSignal<f32>,
}

impl CalibMirrors {
    /// Clear every mirrored calibration signal.
    pub fn clear(&self) {
        self.samples.set(Vec::new());
        self.range.set(None);
        self.reps.set(0);
        self.trunc_frac.set(0.0);
        self.close_frac.set(0.0);
    }
}

/// Reset the collected samples but keep the working side (a side switch
/// mid-session: the other arm's samples would pollute the range).
pub fn reset_calibration_samples(
    cycle: &mut CycleCounter,
    calib: &mut CalibSession,
    mirrors: &CalibMirrors,
    miss_streak: &mut Option<u64>,
) {
    cycle.reset();
    calib.reset_samples();
    mirrors.clear();
    *miss_streak = None;
}

/// Reset the whole session, including the working side (new exercise, reset
/// change, camera flip).
pub fn reset_calibration_session(
    cycle: &mut CycleCounter,
    calib: &mut CalibSession,
    mirrors: &CalibMirrors,
    miss_streak: &mut Option<u64>,
) {
    cycle.reset();
    calib.reset_session();
    mirrors.clear();
    *miss_streak = None;
}
