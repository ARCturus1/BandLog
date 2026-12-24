//! The exercise definition: joint, paired-ness, default thresholds and the
//! auxiliary gate configuration. Split from the catalog data so the model type
//! lives on its own.

use crate::views::trainer::enums::Joint;
use bandlog_core::rep_counter::{CountAt, GateConfig};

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
    /// (presses, legs, face pulls): the angle hysteresis is the signature.
    pub gate: Option<GateConfig>,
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
