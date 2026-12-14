//! Thin command layer: serialization -> domain -> transaction.
//! No business logic here — it all lives in bandlog-core / bandlog-db.
//!
//! All commands are `async`: a command without `async` runs on the main thread in
//! Tauri 2, so even a quick SQLite read stalls the window event loop. `async`
//! commands run on Tauri's async runtime instead. CPU-bound work (`pose_frame`)
//! additionally goes to the blocking pool via `spawn_blocking` — it must not sit
//! on an async worker either.

use bandlog_core::model::{
    BandDraft, BandView, CalibrationArgs, DashboardView, ExerciseDraft, ExerciseView,
    FinishWorkoutArgs, HistoryPoint, PoseConfigArgs, PoseConfigView, SaveSetDraftArgs, SetDraft,
    SetDraftView, SetIntensityArgs, SetView, SettingArgs, StartWorkoutArgs, WorkoutFilter,
    WorkoutSummary, WorkoutView,
};
use bandlog_db::repo;
use tauri::State;

use crate::AppState;

type R<T> = Result<T, String>;

fn lock<'a>(
    state: &'a tauri::State<'a, AppState>,
) -> R<std::sync::MutexGuard<'a, bandlog_db::Database>> {
    state.db.lock().map_err(|e| e.to_string())
}

fn map_err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- Inventory

#[tauri::command]
pub async fn list_bands(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> R<Vec<BandView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::list_bands(db.conn(), include_archived.unwrap_or(false)).map_err(map_err)
}

#[tauri::command]
pub async fn save_band(state: State<'_, AppState>, draft: BandDraft) -> R<BandView> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::save_band(db.conn(), &draft).map_err(map_err)
}

#[tauri::command]
pub async fn archive_band(state: State<'_, AppState>, band_id: String, archived: bool) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::archive_band(db.conn(), &band_id, archived).map_err(map_err)
}

#[tauri::command]
pub async fn delete_band(state: State<'_, AppState>, band_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::delete_band(db.conn(), &band_id).map_err(map_err)
}

#[tauri::command]
pub async fn add_calibration(
    state: State<'_, AppState>,
    args: CalibrationArgs,
) -> R<Vec<bandlog_core::domain::band::CalibPoint>> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::add_calibration(db.conn(), &args).map_err(map_err)
}

// -------------------------------------------------------------- Exercises

#[tauri::command]
pub async fn list_exercises(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> R<Vec<ExerciseView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::list_exercises(db.conn(), include_archived.unwrap_or(false)).map_err(map_err)
}

#[tauri::command]
pub async fn save_exercise(state: State<'_, AppState>, draft: ExerciseDraft) -> R<ExerciseView> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::save_exercise(db.conn(), &draft).map_err(map_err)
}

#[tauri::command]
pub async fn delete_exercise(state: State<'_, AppState>, exercise_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::delete_exercise(db.conn(), &exercise_id).map_err(map_err)
}

// ----------------------------------------------------------------- Session

#[tauri::command]
pub async fn start_workout(state: State<'_, AppState>, args: StartWorkoutArgs) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::start_workout(db.conn(), &args).map_err(map_err)
}

#[tauri::command]
pub async fn get_active_workout(state: State<'_, AppState>) -> R<Option<WorkoutView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::get_active_workout(db.conn()).map_err(map_err)
}

#[tauri::command]
pub async fn add_set(state: State<'_, AppState>, draft: SetDraft) -> R<SetView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::add_set(db.conn(), &draft).map_err(map_err)
}

#[tauri::command]
pub async fn update_set(state: State<'_, AppState>, set_id: String, draft: SetDraft) -> R<SetView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::update_set(db.conn(), &set_id, &draft).map_err(map_err)
}

#[tauri::command]
pub async fn delete_set(state: State<'_, AppState>, set_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::delete_set(db.conn(), &set_id).map_err(map_err)
}

#[tauri::command]
pub async fn finish_workout(state: State<'_, AppState>, args: FinishWorkoutArgs) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::finish_workout(db.conn(), &args).map_err(map_err)
}

#[tauri::command]
pub async fn discard_workout(state: State<'_, AppState>, workout_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::discard_workout(db.conn(), &workout_id).map_err(map_err)
}

#[tauri::command]
pub async fn set_workout_intensity(
    state: State<'_, AppState>,
    args: SetIntensityArgs,
) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::set_workout_intensity(db.conn(), &args).map_err(map_err)
}

// ------------------------------------------------------ History/analytics

#[tauri::command]
pub async fn list_workouts(
    state: State<'_, AppState>,
    filter: WorkoutFilter,
) -> R<Vec<WorkoutSummary>> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::list_workouts(db.conn(), &filter).map_err(map_err)
}

#[tauri::command]
pub async fn workout_detail(state: State<'_, AppState>, workout_id: String) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::workout_detail(db.conn(), &workout_id).map_err(map_err)
}

#[tauri::command]
pub async fn exercise_history(
    state: State<'_, AppState>,
    exercise_id: String,
    limit: Option<u32>,
) -> R<Vec<HistoryPoint>> {
    let db = lock(&state).map_err(map_err)?;
    repo::analytics::exercise_history(db.conn(), &exercise_id, limit.unwrap_or(100))
        .map_err(map_err)
}

#[tauri::command]
pub async fn dashboard(state: State<'_, AppState>, range_days: Option<i64>) -> R<DashboardView> {
    let db = lock(&state).map_err(map_err)?;
    repo::analytics::dashboard(db.conn(), range_days.unwrap_or(30)).map_err(map_err)
}

// ------------------------------------------------------------------- Pose

/// Run MoveNet pose detection on a JPEG video frame (base64-encoded).
///
/// Returns the 17 keypoints with coordinates normalized to the frame, so the
/// frontend can draw the skeleton at any canvas resolution.
///
/// ONNX inference is CPU-bound, so the whole job goes to the blocking pool:
/// neither the main thread (that freezes the window) nor an async worker
/// (that starves the other commands) should hold it. Base64 decoding happens
/// inside the blocking job too, so no frame work touches the main thread.
#[tauri::command]
pub async fn pose_frame(app: tauri::AppHandle, image: String) -> R<Vec<bandlog_pose::KeyPoint>> {
    use base64::{Engine as _, engine::general_purpose};
    use tauri::Manager;

    tauri::async_runtime::spawn_blocking(move || {
        let bytes = general_purpose::STANDARD
            .decode(image.trim().as_bytes())
            .map_err(|e| format!("base64 decode: {e}"))?;
        let state = app.state::<AppState>();
        let mut guard = state.pose.lock().map_err(map_err)?;
        let detector = guard.detector()?;
        detector.detect(&bytes).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

/// Сохранённая угловая калибровка тренера для упражнения (None — нет).
#[tauri::command]
pub async fn get_pose_config(
    state: State<'_, AppState>,
    exercise_id: String,
) -> R<Option<PoseConfigView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::pose::get_pose_config(db.conn(), &exercise_id).map_err(map_err)
}

/// Сохранить (upsert) угловые пороги повторения для упражнения.
#[tauri::command]
pub async fn save_pose_config(
    state: State<'_, AppState>,
    args: PoseConfigArgs,
) -> R<PoseConfigView> {
    let db = lock(&state).map_err(map_err)?;
    repo::pose::save_pose_config(db.conn(), &args).map_err(map_err)
}

/// Автосохранение драфт-подхода тренера (повторения без веса/резинок).
#[tauri::command]
pub async fn save_set_draft(state: State<'_, AppState>, args: SaveSetDraftArgs) -> R<SetDraftView> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::save_set_draft(db.conn(), &args.exercise_id, args.reps).map_err(map_err)
}

/// Список драфт-подходов упражнения (экран «Закончить упражнение»).  
#[tauri::command]
pub async fn list_set_drafts(
    state: State<'_, AppState>,
    exercise_id: String,
) -> R<Vec<SetDraftView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::list_set_drafts(db.conn(), &exercise_id).map_err(map_err)
}

/// Очистить драфт-подходы упражнения (после финализации или новый старт).
#[tauri::command]
pub async fn clear_set_drafts(state: State<'_, AppState>, exercise_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::clear_set_drafts(db.conn(), &exercise_id).map_err(map_err)
}

/// Прочитать настройку приложения по ключу (None — не задана).
#[tauri::command]
pub async fn get_setting(state: State<'_, AppState>, key: String) -> R<Option<String>> {
    let db = lock(&state).map_err(map_err)?;
    repo::settings::get_setting(db.conn(), &key).map_err(map_err)
}

/// Записать (upsert) настройку приложения.
#[tauri::command]
pub async fn set_setting(state: State<'_, AppState>, args: SettingArgs) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::settings::set_setting(db.conn(), &args.key, &args.value).map_err(map_err)
}
