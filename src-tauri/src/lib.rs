//! BandLog — native side: a thin command layer over bandlog-db.
//! Validation via serde (deny_unknown_fields); load computation lives in core.

mod commands;
mod nnapi;

use std::sync::Mutex;

use bandlog_db::Database;
use tauri::Manager;

/// Application state: a single SQLite database under a mutex.
pub struct AppState {
    pub db: Mutex<Database>,
    /// Pose detector (MoveNet). Created lazily on the first `pose_frame` —
    /// loading the ONNX model costs real time on a phone and the trainer tab
    /// is not always used.
    pub pose: Mutex<PoseSlot>,
}

/// Lazy pose slot: `None` at startup, built on demand, failure remembered so we
/// do not retry ONNX initialization on every camera frame.
pub enum PoseSlot {
    Uninit,
    /// Failure plus the (nnapi, threads) config it was attempted with: a later
    /// change must retry, so the config is remembered instead of caching a
    /// permanent failure.
    Failed(String, (bool, usize, bool)),
    /// Detector plus the (nnapi, threads, thunder) config it was built with;
    /// a mismatch with the current setting triggers a rebuild so the changes
    /// take effect without an app restart.
    Ready(bandlog_pose::PoseDetector, (bool, usize, bool)),
}

impl PoseSlot {
    /// The (nnapi, threads, thunder) config the current slot state was built
    /// (or failed) with.
    pub fn flag(&self) -> Option<(bool, usize, bool)> {
        match self {
            Self::Ready(_, f) | Self::Failed(_, f) => Some(*f),
            Self::Uninit => None,
        }
    }

    /// Get the detector, building it on first use (or when the config changed).
    /// The error string reaches the trainer UI, which reports detection as
    /// unavailable.
    pub fn detector(
        &mut self,
        nnapi: bool,
        threads: usize,
        thunder: bool,
    ) -> Result<&mut bandlog_pose::PoseDetector, String> {
        let rebuild = match self {
            Self::Uninit => true,
            Self::Ready(_, used) | Self::Failed(_, used) => *used != (nnapi, threads, thunder),
        };
        if rebuild {
            match bandlog_pose::PoseDetector::new(nnapi, threads, thunder) {
                Ok(d) => *self = Self::Ready(d, (nnapi, threads, thunder)),
                Err(e) => {
                    eprintln!("pose: init failed: {e}");
                    *self = Self::Failed(e.to_string(), (nnapi, threads, thunder));
                }
            }
        }
        match self {
            Self::Ready(d, _) => Ok(d),
            Self::Failed(e, _) => Err(format!("pose detector unavailable: {e}")),
            Self::Uninit => Err("pose detector unavailable".to_string()),
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // The DB lives in appDataDir — resolved via the path resolver,
            // not hardcoded (mobile path differs; survives app updates).
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = Database::open(&dir.join("bandlog.sqlite3"))?;
            app.manage(AppState {
                db: Mutex::new(db),
                pose: Mutex::new(PoseSlot::Uninit),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Inventory
            commands::list_bands,
            commands::save_band,
            commands::archive_band,
            commands::delete_band,
            commands::add_calibration,
            // Exercises
            commands::list_exercises,
            commands::list_trainer_exercises,
            commands::save_exercise,
            commands::delete_exercise,
            // Session
            commands::start_workout,
            commands::get_active_workout,
            commands::add_set,
            commands::save_all_sets,
            commands::update_set,
            commands::delete_set,
            commands::finish_workout,
            commands::discard_workout,
            commands::set_workout_intensity,
            // History and analytics
            commands::list_workouts,
            commands::workout_detail,
            commands::exercise_history,
            commands::dashboard,
            // Pose / trainer
            commands::pose_frame,
            commands::trainer_log,
            commands::get_pose_config,
            commands::save_pose_config,
            commands::save_set_draft,
            commands::list_set_drafts,
            commands::clear_set_drafts,
            commands::get_setting,
            commands::set_setting,
            commands::clear_nnapi_crash_guard,
            commands::nnapi_state,
        ])
        .run(tauri::generate_context!())
        .expect("ошибка запуска tauri");
}
