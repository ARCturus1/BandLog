//! DTO, пересекающие границу IPC: одни и те же типы в нативном процессе
//! и в wasm-вью, никаких ts-rs.

use serde::{Deserialize, Serialize};

use crate::domain::band::{BandSpec, CalibPoint};
use crate::domain::intensity::{Intensity, IntensitySource};
use crate::domain::load::{BandSel, LoadResult};

// ---------------------------------------------------------------- Инвентарь

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BandDraft {
    /// None — создать новую
    pub id: Option<String>,
    pub name: String,
    pub color: Option<String>,
    pub length_mm: Option<i32>,
    /// Паспорт «от», кг
    pub min_kg: f64,
    /// Паспорт «до», кг
    pub max_kg: f64,
    /// Предельное растяжение, доля (1.0 = 100%)
    pub max_stretch: f64,
    pub notes: Option<String>,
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

// -------------------------------------------------------------- Упражнения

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
    /// Гибрид: веса + резинка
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

// ---------------------------------------------------------------- Сессия

// ------------------------------------------------- Позная калибровка тренера

/// Сохранённые угловые пороги повторений для упражнения (тренер по камере).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseConfigView {
    pub exercise_id: String,
    /// Угол ниже которого фаза «внизу», градусы
    pub down_threshold: f32,
    /// Угол выше которого повторение засчитывается (гистерезис), градусы
    pub up_threshold: f32,
    pub calibrated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoseConfigArgs {
    pub exercise_id: String,
    pub down_threshold: f32,
    pub up_threshold: f32,
}

/// Аргументы команды `set_setting` — key-value настройка приложения.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingArgs {
    pub key: String,
    pub value: String,
}

/// Драфт-подход тренера: автосохранение повторений во время упражнения
/// до финализации в тренировку («Готово»). Вес/резинки обычно пусты.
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

// ------------------------------------------------------------- Сессия

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartWorkoutArgs {
    /// RFC3339; None — сейчас (на бэкенде)
    pub started_at: Option<String>,
    pub bodyweight_kg: Option<f64>,
    pub intensity: Option<Intensity>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetDraft {
    /// workout_id обязателен только при редактировании; при добавлении
    /// бэкенд берёт активную сессию.
    pub workout_id: Option<String>,
    pub exercise_id: String,
    /// Постоянная нагрузка (вес), кг
    pub weight_kg: Option<f64>,
    pub bands: Vec<BandSel>,
    /// Растяжение в нижней точке амплитуды, % (обычно 0)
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
    /// Кэшированный расчёт (история не «поезжает» при правке модели)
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
    /// Что бы посчиталось сейчас из RIR подходов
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
    /// Средний RIR по сессии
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
    /// true — ручная метка, больше не перезаписывается
    pub locked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinishWorkoutArgs {
    pub workout_id: String,
    pub note: Option<String>,
}

// ------------------------------------------------------------- Аналитика

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyBalance {
    /// ISO-неделя, "2026-W07"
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
    /// Лучший e1RM за период, кг
    pub best_e1rm_kg: f64,
}

/// Точка прогрессии упражнения: подход → пиковая нагрузка.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub set_id: String,
    pub started_at: String,
    pub reps: u16,
    pub rir: Option<u8>,
    pub peak_load_kg: f64,
    /// Максимальное растяжение среди резинок подхода, %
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

/// Кэшируемые в set_entry поля расчёта.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SetComputed {
    pub working_load_kg: f64,
    pub peak_load_kg: f64,
    pub bottom_load_kg: f64,
}
