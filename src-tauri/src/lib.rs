//! BandLog — нативная сторона: тонкий командный слой над bandlog-db.
//! Валидация через serde (deny_unknown_fields), расчёт нагрузки — в core.

mod commands;

use std::sync::Mutex;

use bandlog_db::Database;
use tauri::Manager;

/// Состояние приложения: одна SQLite-база под мьютексом.
pub struct AppState {
    pub db: Mutex<Database>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // БД живёт в appDataDir — путьresolver'ом, не хардкод
            // (на мобильных путь другой, переживает обновления приложения).
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = Database::open(&dir.join("bandlog.sqlite3"))?;
            app.manage(AppState { db: Mutex::new(db) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Инвентарь
            commands::list_bands,
            commands::save_band,
            commands::archive_band,
            commands::delete_band,
            commands::add_calibration,
            // Упражнения
            commands::list_exercises,
            commands::save_exercise,
            // Сессия
            commands::start_workout,
            commands::get_active_workout,
            commands::add_set,
            commands::update_set,
            commands::delete_set,
            commands::finish_workout,
            commands::discard_workout,
            commands::set_workout_intensity,
            // История и аналитика
            commands::list_workouts,
            commands::workout_detail,
            commands::exercise_history,
            commands::dashboard,
        ])
        .run(tauri::generate_context!())
        .expect("ошибка запуска tauri");
}
