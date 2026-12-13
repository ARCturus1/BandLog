//! BandLog — native side: a thin command layer over bandlog-db.
//! Validation via serde (deny_unknown_fields); load computation lives in core.

mod commands;

use std::sync::Mutex;

use bandlog_db::Database;
use tauri::Manager;

/// Application state: a single SQLite database under a mutex.
pub struct AppState {
    pub db: Mutex<Database>,
    /// Pose detector (MoveNet); `None` if ONNX Runtime failed to initialize.
    pub pose: Mutex<Option<bandlog_pose::PoseDetector>>,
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
            // Pose inference is optional: if ONNX Runtime fails to initialize
            // the app still runs and the trainer reports detection unavailable.
            let pose = match bandlog_pose::PoseDetector::new() {
                Ok(p) => Some(p),
                Err(e) => {
                    eprintln!("pose: init failed: {e}");
                    None
                }
            };
            app.manage(AppState {
                db: Mutex::new(db),
                pose: Mutex::new(pose),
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
