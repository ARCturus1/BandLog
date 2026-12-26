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
    SetDraftView, SetIntensityArgs, SetView, SettingArgs, StartWorkoutArgs, TrainerExerciseView,
    WorkoutFilter, WorkoutSummary, WorkoutView,
};
use bandlog_db::repo;
use tauri::State;

use crate::AppState;

/// Default history page size when the caller omits `limit`.
const DEFAULT_HISTORY_LIMIT: u32 = 100;
/// Default dashboard range (days) when the caller omits `range_days`.
const DEFAULT_DASHBOARD_DAYS: i64 = 30;

/// Every command returns the serializable IPC error type: domain errors
/// (a missing band) stay typed, everything else surfaces as invalid data.
type R<T> = Result<T, bandlog_core::error::IpcError>;

fn lock<'a>(
    state: &'a tauri::State<'a, AppState>,
) -> R<std::sync::MutexGuard<'a, bandlog_db::Database>> {
    state.db.lock().map_err(map_err)
}

fn map_err<E: std::fmt::Display>(e: E) -> bandlog_core::error::IpcError {
    bandlog_core::error::IpcError::Invalid(e.to_string())
}

/// DB errors carry the domain error typed (a missing band stays
/// `BandNotFound`); driver/migration/JSON failures are invalid data.
fn db_err(e: bandlog_db::DbError) -> bandlog_core::error::IpcError {
    match e {
        bandlog_db::DbError::Core(inner) => inner.into(),
        other => bandlog_core::error::IpcError::Invalid(other.to_string()),
    }
}

// ---------------------------------------------------------------- Inventory

#[tauri::command]
pub async fn list_bands(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> R<Vec<BandView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::list_bands(db.conn(), include_archived.unwrap_or(false)).map_err(db_err)
}

#[tauri::command]
pub async fn save_band(state: State<'_, AppState>, draft: BandDraft) -> R<BandView> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::save_band(db.conn(), &draft).map_err(db_err)
}

#[tauri::command]
pub async fn archive_band(state: State<'_, AppState>, band_id: String, archived: bool) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::archive_band(db.conn(), &band_id, archived).map_err(db_err)
}

#[tauri::command]
pub async fn delete_band(state: State<'_, AppState>, band_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::delete_band(db.conn(), &band_id).map_err(db_err)
}

#[tauri::command]
pub async fn add_calibration(
    state: State<'_, AppState>,
    args: CalibrationArgs,
) -> R<Vec<bandlog_core::domain::band::CalibPoint>> {
    let db = lock(&state).map_err(map_err)?;
    repo::bands::add_calibration(db.conn(), &args).map_err(db_err)
}

// -------------------------------------------------------------- Exercises

#[tauri::command]
pub async fn list_exercises(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> R<Vec<ExerciseView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::list_exercises(db.conn(), include_archived.unwrap_or(false)).map_err(db_err)
}

/// Trainer exercises: catalog rows carrying a shape description, in catalog
/// order. The camera trainer reads its exercise list from here.
#[tauri::command]
pub async fn list_trainer_exercises(state: State<'_, AppState>) -> R<Vec<TrainerExerciseView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::shapes::list_trainer_exercises(db.conn()).map_err(db_err)
}

#[tauri::command]
pub async fn save_exercise(state: State<'_, AppState>, draft: ExerciseDraft) -> R<ExerciseView> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::save_exercise(db.conn(), &draft).map_err(db_err)
}

#[tauri::command]
pub async fn delete_exercise(state: State<'_, AppState>, exercise_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::exercises::delete_exercise(db.conn(), &exercise_id).map_err(db_err)
}

// ----------------------------------------------------------------- Session

#[tauri::command]
pub async fn start_workout(state: State<'_, AppState>, args: StartWorkoutArgs) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::start_workout(db.conn(), &args).map_err(db_err)
}

#[tauri::command]
pub async fn get_active_workout(state: State<'_, AppState>) -> R<Option<WorkoutView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::get_active_workout(db.conn()).map_err(db_err)
}

#[tauri::command]
pub async fn add_set(state: State<'_, AppState>, draft: SetDraft) -> R<SetView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::add_set(db.conn(), &draft).map_err(db_err)
}

/// Save all draft sets in one transaction (all or nothing): the trainer
/// review screen must not lose reps on a partial failure.
#[tauri::command]
pub async fn save_all_sets(state: State<'_, AppState>, drafts: Vec<SetDraft>) -> R<Vec<SetView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::save_all_sets(db.conn(), &drafts).map_err(db_err)
}

#[tauri::command]
pub async fn update_set(state: State<'_, AppState>, set_id: String, draft: SetDraft) -> R<SetView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::update_set(db.conn(), &set_id, &draft).map_err(db_err)
}

#[tauri::command]
pub async fn delete_set(state: State<'_, AppState>, set_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::delete_set(db.conn(), &set_id).map_err(db_err)
}

#[tauri::command]
pub async fn finish_workout(state: State<'_, AppState>, args: FinishWorkoutArgs) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::finish_workout(db.conn(), &args).map_err(db_err)
}

#[tauri::command]
pub async fn discard_workout(state: State<'_, AppState>, workout_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::discard_workout(db.conn(), &workout_id).map_err(db_err)
}

#[tauri::command]
pub async fn set_workout_intensity(
    state: State<'_, AppState>,
    args: SetIntensityArgs,
) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::set_workout_intensity(db.conn(), &args).map_err(db_err)
}

// ------------------------------------------------------ History/analytics

#[tauri::command]
pub async fn list_workouts(
    state: State<'_, AppState>,
    filter: WorkoutFilter,
) -> R<Vec<WorkoutSummary>> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::list_workouts(db.conn(), &filter).map_err(db_err)
}

#[tauri::command]
pub async fn workout_detail(state: State<'_, AppState>, workout_id: String) -> R<WorkoutView> {
    let db = lock(&state).map_err(map_err)?;
    repo::workouts::workout_detail(db.conn(), &workout_id).map_err(db_err)
}

#[tauri::command]
pub async fn exercise_history(
    state: State<'_, AppState>,
    exercise_id: String,
    limit: Option<u32>,
) -> R<Vec<HistoryPoint>> {
    let db = lock(&state).map_err(map_err)?;
    repo::analytics::exercise_history(
        db.conn(),
        &exercise_id,
        limit.unwrap_or(DEFAULT_HISTORY_LIMIT),
    )
    .map_err(db_err)
}

#[tauri::command]
pub async fn dashboard(state: State<'_, AppState>, range_days: Option<i64>) -> R<DashboardView> {
    let db = lock(&state).map_err(map_err)?;
    repo::analytics::dashboard(db.conn(), range_days.unwrap_or(DEFAULT_DASHBOARD_DAYS))
        .map_err(db_err)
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
            .map_err(|e| map_err(format!("base64 decode: {e}")))?;
        let state = app.state::<AppState>();
        // NNAPI (NPU/GPU) inference is opt-in: some device NNAPI drivers crash
        // natively during graph compilation or session commit — a segfault no
        // in-process fallback can catch — so an unproven device must never
        // start it automatically.
        let dir = app.path().app_data_dir().map_err(map_err)?;
        // Crash/proof markers live in `crate::nnapi` (testable decision table).
        let flags = crate::nnapi::Flags::new(&dir);
        let (nnapi_enabled, consent, threads, thunder) = {
            let db = lock(&state).map_err(map_err)?;
            let read = |key: &str| {
                repo::settings::get_setting(db.conn(), key)
                    .map_err(db_err)
                    .map(|v| v.is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true")))
            };
            // 0 = ORT default pool (all cores); 2/4 = small pool for big.LITTLE.
            let threads = repo::settings::get_setting(db.conn(), "pose_threads")
                .map_err(db_err)?
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            // "thunder" = 256×256 INT8 model; anything else = 192×192 Lightning.
            let thunder = repo::settings::get_setting(db.conn(), "pose_model")
                .map_err(db_err)?
                .is_some_and(|v| v == "thunder");
            (
                read("nnapi_enabled")?,
                read("nnapi_consent")?,
                threads,
                thunder,
            )
        };
        let mut nnapi = false;
        if flags.attempt_active() {
            // The previous NNAPI attempt killed the process: force CPU and
            // reset both settings so the UI matches what runs.
            if nnapi_enabled || consent {
                eprintln!(
                    "pose: NNAPI attempt crashed last session; forcing CPU (toggle off/on to retry)"
                );
            }
            if let Ok(db) = lock(&state) {
                let _ = repo::settings::set_setting(db.conn(), "nnapi_enabled", "0");
                let _ = repo::settings::set_setting(db.conn(), "nnapi_consent", "0");
            }
        } else {
            // Start NNAPI only with an explicit consent (toggle flipped in this
            // install) or on a device where NNAPI already proved itself; a
            // persisted toggle from an older build must not crash-loop.
            nnapi = flags.decide(nnapi_enabled, consent);
            if nnapi {
                // Arm the crash guard BEFORE the detector is built: the crash
                // can happen during session commit, not just on first frame.
                if let Err(e) = flags.arm() {
                    eprintln!("pose: cannot arm NNAPI crash guard: {e}");
                }
            } else if nnapi_enabled && !flags.proven() {
                // Unproven persisted toggle: demote to off so the UI is honest.
                if let Ok(db) = lock(&state) {
                    let _ = repo::settings::set_setting(db.conn(), "nnapi_enabled", "0");
                }
            }
        }
        let mut guard = state.pose.lock().map_err(map_err)?;
        let detector = guard.detector(nnapi, threads, thunder).map_err(map_err)?;
        let out = detector.detect(&bytes).map_err(map_err)?;
        if nnapi {
            // Attempt survived: disarm the crash guard and record the proof.
            flags.survive();
        }
        Ok(out)
    })
    .await
    .map_err(map_err)?
}

/// Append trainer diagnostic text to `<app_data_dir>/trainer_log.txt`.
///
/// The detection loop buffers per-frame signals and events and flushes them
/// here (and to the console), so a whole session — e.g. 10 reps one arm then
/// 10 the other — can be analysed after the fact without photographing the
/// screen mid-rep.
#[tauri::command]
pub async fn trainer_log(app: tauri::AppHandle, text: String) -> R<()> {
    use std::io::Write;
    use tauri::Manager;

    let dir = app.path().app_data_dir().map_err(map_err)?;
    std::fs::create_dir_all(&dir).map_err(map_err)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("trainer_log.txt"))
        .map_err(map_err)?;
    file.write_all(text.as_bytes()).map_err(map_err)?;
    Ok(())
}

/// Saved trainer stroke calibration for the exercise (None — none).
#[tauri::command]
pub async fn get_pose_config(
    state: State<'_, AppState>,
    exercise_id: String,
) -> R<Option<PoseConfigView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::pose::get_pose_config(db.conn(), &exercise_id).map_err(db_err)
}

/// Save (upsert) the stroke thresholds / motion vector for rep counting.
#[tauri::command]
pub async fn save_pose_config(
    state: State<'_, AppState>,
    args: PoseConfigArgs,
) -> R<PoseConfigView> {
    let db = lock(&state).map_err(map_err)?;
    repo::pose::save_pose_config(db.conn(), &args).map_err(db_err)
}

/// Auto-save a trainer draft set (reps without weight/bands).
#[tauri::command]
pub async fn save_set_draft(state: State<'_, AppState>, args: SaveSetDraftArgs) -> R<SetDraftView> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::save_set_draft(db.conn(), &args.exercise_id, args.reps).map_err(db_err)
}

/// List of the exercise's draft sets (the "Finish exercise" screen).
#[tauri::command]
pub async fn list_set_drafts(
    state: State<'_, AppState>,
    exercise_id: String,
) -> R<Vec<SetDraftView>> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::list_set_drafts(db.conn(), &exercise_id).map_err(db_err)
}

/// Clear the exercise's draft sets (after finalization or a fresh start).
#[tauri::command]
pub async fn clear_set_drafts(state: State<'_, AppState>, exercise_id: String) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::drafts::clear_set_drafts(db.conn(), &exercise_id).map_err(db_err)
}

/// Read an application setting by key (None — not set).
#[tauri::command]
pub async fn get_setting(state: State<'_, AppState>, key: String) -> R<Option<String>> {
    let db = lock(&state).map_err(map_err)?;
    repo::settings::get_setting(db.conn(), &key).map_err(db_err)
}

/// Whether NNAPI (NPU/GPU) inference will actually run on the next frame:
/// enabled + (explicit consent or proven device) and no live crash guard.
/// The trainer toggle reads this so the button never claims NPU while the
/// detector is really on CPU.
#[tauri::command]
pub async fn nnapi_state(app: tauri::AppHandle, state: State<'_, AppState>) -> R<bool> {
    use tauri::Manager;
    let dir = app.path().app_data_dir().map_err(map_err)?;
    let flags = crate::nnapi::Flags::new(&dir);
    let db = lock(&state).map_err(map_err)?;
    let read = |key: &str| {
        repo::settings::get_setting(db.conn(), key)
            .map_err(db_err)
            .map(|v| v.is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true")))
    };
    let enabled = read("nnapi_enabled")?;
    let consent = read("nnapi_consent")?;
    Ok(flags.decide(enabled, consent))
}

/// Clear the NNAPI crash-guard marker so the next session retries the NPU/GPU
/// path (called when the user re-enables the toggle).
#[tauri::command]
pub async fn clear_nnapi_crash_guard(app: tauri::AppHandle, state: State<'_, AppState>) -> R<()> {
    use tauri::Manager;
    let dir = app.path().app_data_dir().map_err(map_err)?;
    crate::nnapi::Flags::new(&dir).clear();
    // Flipping the toggle on is an explicit consent to retry NNAPI on this
    // install, even without the proof marker.
    let db = lock(&state).map_err(map_err)?;
    repo::settings::set_setting(db.conn(), "nnapi_consent", "1").map_err(db_err)?;
    Ok(())
}

/// Write (upsert) an application setting.
#[tauri::command]
pub async fn set_setting(state: State<'_, AppState>, args: SettingArgs) -> R<()> {
    let db = lock(&state).map_err(map_err)?;
    repo::settings::set_setting(db.conn(), &args.key, &args.value).map_err(db_err)
}
