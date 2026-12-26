//! DTO crossing the IPC boundary: the same types in the native process
//! and in the wasm view, no ts-rs.

use serde::{Deserialize, Serialize};

use crate::domain::band::{BandSpec, CalibPoint};
use crate::domain::intensity::{Intensity, IntensitySource};
use crate::domain::load::{BandSel, LoadResult};
use crate::shape::ExerciseShape;

// ---------------------------------------------------------------- Inventory

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BandDraft {
    /// None — create a new one
    pub id: Option<String>,
    pub name: String,
    pub color: Option<String>,
    pub length_mm: Option<i32>,
    /// Passport spec "from", kg
    pub min_kg: f64,
    /// Passport spec "to", kg
    pub max_kg: f64,
    /// Maximum stretch, fraction (1.0 = 100%)
    pub max_stretch: f64,
    pub notes: Option<String>,
}

impl BandDraft {
    /// Domain validation at the draft → storage boundary. A rejected band
    /// must never reach the tension model: an inverted `min_kg`/`max_kg`
    /// pair would give a NEGATIVE slope (tension *dropping* as the band is
    /// stretched), an empty name is unlabelable in history, and a
    /// non-positive or non-finite `max_stretch` makes the passport slope
    /// meaningless.
    pub fn validate(&self) -> Result<(), crate::Error> {
        use crate::Error::Invalid;
        if self.name.trim().is_empty() {
            return Err(Invalid("название резинки не может быть пустым".into()));
        }
        if !self.min_kg.is_finite() || self.min_kg < 0.0 {
            return Err(Invalid(
                "минимальное усилие должно быть конечным и ≥ 0".into(),
            ));
        }
        if !self.max_kg.is_finite() || self.max_kg < self.min_kg {
            return Err(Invalid(
                "максимальное усилие должно быть ≥ минимального".into(),
            ));
        }
        if !self.max_stretch.is_finite() || self.max_stretch <= 0.0 {
            return Err(Invalid(
                "максимальное растяжение должно быть конечным и > 0".into(),
            ));
        }
        if self.length_mm.is_some_and(|mm| mm < 0) {
            return Err(Invalid("длина резинки не может быть отрицательной".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BandView {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub length_mm: Option<i32>,
    pub min_kg: f64,
    pub max_kg: f64,
    pub max_stretch: f64,
    pub archived: bool,
    pub notes: Option<String>,
    pub calibration: Vec<CalibPoint>,
}

impl BandView {
    pub fn to_spec(&self) -> BandSpec {
        BandSpec {
            id: self.id.clone(),
            name: self.name.clone(),
            min_kg: self.min_kg,
            max_kg: self.max_kg,
            max_stretch: self.max_stretch,
            calibration: self.calibration.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CalibrationArgs {
    pub band_id: String,
    pub points: Vec<CalibPoint>,
}

impl CalibrationArgs {
    /// Domain validation at the args → storage boundary: the calibration
    /// curve is only meaningful inside the promised stretch window (0..=120%)
    /// with non-negative finite tension.
    pub fn validate(&self) -> Result<(), crate::Error> {
        use crate::Error::Invalid;
        if self.points.is_empty() {
            return Err(Invalid("нет ни одной калибровочной точки".into()));
        }
        for p in &self.points {
            if !p.stretch_pct.is_finite() || !(0.0..=120.0).contains(&p.stretch_pct) {
                return Err(Invalid(format!(
                    "растяжение калибровочной точки должно быть в 0..=120%: {}",
                    p.stretch_pct
                )));
            }
            if !p.tension_kg.is_finite() || p.tension_kg < 0.0 {
                return Err(Invalid(format!(
                    "натяжение калибровочной точки должно быть конечным и ≥ 0: {}",
                    p.tension_kg
                )));
            }
        }
        Ok(())
    }
}

// -------------------------------------------------------------- Exercises

/// A trainer exercise as the camera trainer sees it: catalog row plus its
/// shape description (stored in `exercise.shape_json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrainerExerciseView {
    pub id: String,
    pub name: String,
    /// The shape description: tracked motion, static anchors, defaults.
    pub shape: ExerciseShape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Equipment {
    Barbell,
    Dumbbell,
    Kettlebell,
    Bodyweight,
    Band,
    Cable,
    Machine,
    /// Hybrid: weights + band
    #[default]
    Mixed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExerciseDraft {
    pub id: Option<String>,
    pub name: String,
    pub muscle_group: Option<String>,
    pub equipment: Equipment,
}

impl ExerciseDraft {
    /// Domain validation at the draft → storage boundary.
    pub fn validate(&self) -> Result<(), crate::Error> {
        if self.name.trim().is_empty() {
            return Err(crate::Error::Invalid(
                "название упражнения не может быть пустым".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseView {
    pub id: String,
    pub name: String,
    pub muscle_group: Option<String>,
    pub equipment: Equipment,
    pub is_custom: bool,
    pub archived: bool,
}

// ---------------------------------------------------------------- Session

// ------------------------------------------------- Trainer pose calibration

/// Saved calibration for rep counting of an exercise (camera trainer).
///
/// Thresholds are in stroke units (fractions of the body scale), not degrees:
/// the counter's signal is the shape-measured stroke coordinate.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseConfigView {
    pub exercise_id: String,
    /// Stroke below which the phase is "down" (scale units)
    pub down_threshold: f32,
    /// Stroke above which a rep counts (hysteresis), scale units
    pub up_threshold: f32,
    /// Guided-calibration margin, scale units: how far inside the observed
    /// stroke range the thresholds land (down = min + margin, up = max - margin).
    pub calib_margin: f32,
    /// Calibrated motion vector (unit direction of the tracked point's travel,
    /// image coordinates) for `MotionAxis::Calibrated` shapes; None until the
    /// first calibration or for fixed-axis exercises.
    pub motion_x: Option<f32>,
    pub motion_y: Option<f32>,
    /// Calibrated static-zone band (scale units) replacing the spec band of
    /// the static anchors; None until the first calibration.
    pub static_band: Option<f32>,
    pub calibrated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoseConfigArgs {
    pub exercise_id: String,
    pub down_threshold: f32,
    pub up_threshold: f32,
    /// Calibration margin in stroke units. Clamped by bandlog-core into the
    /// slider range before the thresholds are computed.
    pub calib_margin: f32,
    /// Calibrated motion vector (unit direction); None keeps the previous one.
    pub motion_x: Option<f32>,
    pub motion_y: Option<f32>,
    /// Calibrated static-zone band; None keeps the previous one.
    pub static_band: Option<f32>,
}

/// Arguments of the `set_setting` command — an application key-value setting.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingArgs {
    pub key: String,
    pub value: String,
}

/// Trainer draft set: reps auto-saved during the exercise
/// before being finalized into the workout ("Done"). Weight/bands are usually empty.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDraftView {
    pub id: String,
    pub exercise_id: String,
    pub idx: i64,
    pub reps: u16,
    pub weight_kg: Option<f64>,
    pub bands: Vec<BandSel>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSetDraftArgs {
    pub exercise_id: String,
    pub reps: u16,
}

// ------------------------------------------------------------- Session

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartWorkoutArgs {
    /// RFC3339; None — now (on the backend)
    pub started_at: Option<String>,
    pub bodyweight_kg: Option<f64>,
    pub intensity: Option<Intensity>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetDraft {
    /// workout_id is only required when editing; when adding,
    /// the backend takes the active session.
    pub workout_id: Option<String>,
    pub exercise_id: String,
    /// Constant load (weight), kg
    pub weight_kg: Option<f64>,
    pub bands: Vec<BandSel>,
    /// Stretch at the bottom of the range of motion, % (usually 0)
    pub stretch_at_bottom_pct: f64,
    pub reps: u16,
    pub rir: Option<u8>,
    pub tempo_ecc: Option<f64>,
    pub rest_sec: Option<u16>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetView {
    pub id: String,
    pub workout_id: String,
    pub exercise_id: String,
    pub exercise_name: String,
    pub idx: i64,
    pub weight_kg: Option<f64>,
    pub bands: Vec<BandSel>,
    pub stretch_at_bottom_pct: f64,
    pub reps: u16,
    pub rir: Option<u8>,
    pub tempo_ecc: Option<f64>,
    pub rest_sec: Option<u16>,
    /// Cached computation (history does not drift when the model changes)
    pub working_load_kg: f64,
    pub peak_load_kg: f64,
    pub bottom_load_kg: f64,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutView {
    pub id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub bodyweight_kg: Option<f64>,
    pub note: Option<String>,
    pub intensity: Option<Intensity>,
    pub intensity_source: IntensitySource,
    pub intensity_locked: bool,
    /// What would be computed now from the sets' RIR
    pub inferred_intensity: Option<Intensity>,
    pub sets: Vec<SetView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutSummary {
    pub id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub note: Option<String>,
    pub intensity: Option<Intensity>,
    pub intensity_source: IntensitySource,
    pub sets_count: i64,
    pub volume_kg: f64,
    /// Average RIR across the session
    pub avg_rir: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutFilter {
    pub intensity: Option<Intensity>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetIntensityArgs {
    pub workout_id: String,
    pub intensity: Intensity,
    /// true — a manual label, no longer overwritten
    pub locked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinishWorkoutArgs {
    pub workout_id: String,
    pub note: Option<String>,
}

// ------------------------------------------------------------- Analytics

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyBalance {
    /// ISO week, "2026-W07"
    pub week: String,
    pub heavy: i64,
    pub moderate: i64,
    pub light: i64,
    pub load_score: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardView {
    pub range_days: i64,
    pub workouts_count: i64,
    pub sets_count: i64,
    pub total_volume_kg: f64,
    pub avg_rir: Option<f64>,
    pub e1rm_top: Vec<ExerciseBest>,
    pub weekly: Vec<WeeklyBalance>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseBest {
    pub exercise_id: String,
    pub exercise_name: String,
    /// Best e1RM over the period, kg
    pub best_e1rm_kg: f64,
}

/// One exercise progression point: set → peak load.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub set_id: String,
    pub started_at: String,
    pub reps: u16,
    pub rir: Option<u8>,
    pub peak_load_kg: f64,
    /// Maximum stretch among the set's bands, %
    pub max_stretch_pct: f64,
}

// helpers

impl From<&LoadResult> for SetComputed {
    fn from(r: &LoadResult) -> Self {
        SetComputed {
            working_load_kg: r.working_load_kg,
            peak_load_kg: r.peak_load_kg,
            bottom_load_kg: r.bottom_load_kg,
        }
    }
}

/// Computation fields cached in set_entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SetComputed {
    pub working_load_kg: f64,
    pub peak_load_kg: f64,
    pub bottom_load_kg: f64,
}
