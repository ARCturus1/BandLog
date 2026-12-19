//! BandLog — native side: a thin command layer over bandlog-db.
//! Validation via serde (deny_unknown_fields); load computation lives in core.

mod commands;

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
    Failed(String),
    Ready(bandlog_pose::PoseDetector),
}

impl PoseSlot {
    /// Get the detector, building it on first use. The error string reaches the
    /// trainer UI, which reports detection as unavailable.
    pub fn detector(&mut self) -> Result<&mut bandlog_pose::PoseDetector, String> {
        if matches!(self, Self::Uninit) {
            match bandlog_pose::PoseDetector::new() {
                Ok(d) => *self = Self::Ready(d),
                Err(e) => {
                    eprintln!("pose: init failed: {e}");
                    *self = Self::Failed(e.to_string());
                }
            }
        }
        match self {
            Self::Ready(d) => Ok(d),
            Self::Failed(e) => Err(format!("pose detector unavailable: {e}")),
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
            commands::save_exercise,
            commands::delete_exercise,
            // Session
            commands::start_workout,
            commands::get_active_workout,
            commands::add_set,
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
        ])
        .run(tauri::generate_context!())
        .expect("ошибка запуска tauri");
}
