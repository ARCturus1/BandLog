//! Exercise repository: catalog + custom.

use crate::{Result, new_id};
use bandlog_core::model::{Equipment, ExerciseDraft, ExerciseView};
use rusqlite::{Connection, OptionalExtension, Row};

/// `exercise` row -> `ExerciseView`. `equipment` is stored as the serde name
/// of the variant, so it is re-read wrapped in a JSON string.
fn row_to_exercise_view(row: &Row) -> rusqlite::Result<ExerciseView> {
    let equipment: String = row.get(3)?;
    Ok(ExerciseView {
        id: row.get(0)?,
        name: row.get(1)?,
        muscle_group: row.get(2)?,
        equipment: match serde_json::from_str(&format!("\"{equipment}\"")) {
            Ok(v) => v,
            Err(e) => {
                // Corruption must be diagnosable: the exercise falls back to
                // the default equipment instead of failing the whole list.
                eprintln!("db: повреждённый exercise.equipment ({e}): {equipment}");
                Equipment::default()
            }
        },
        is_custom: row.get::<_, i64>(4)? != 0,
        archived: row.get::<_, i64>(5)? != 0,
    })
}

pub fn list_exercises(conn: &Connection, include_archived: bool) -> Result<Vec<ExerciseView>> {
    let sql = format!(
        "SELECT id, name, muscle_group, equipment, is_custom, archived \
         FROM exercise {} ORDER BY is_custom, name",
        if include_archived {
            ""
        } else {
            "WHERE archived = 0"
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], row_to_exercise_view)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn save_exercise(conn: &Connection, draft: &ExerciseDraft) -> Result<ExerciseView> {
    // Domain validation before any write.
    draft.validate().map_err(crate::DbError::Core)?;
    let id = draft
        .id
        .clone()
        .unwrap_or_else(|| format!("ex-custom-{}", new_id()));
    let is_custom = if draft.id.is_none() { 1 } else { 0 };
    let equipment = serde_json::to_string(&draft.equipment).unwrap_or_default();
    // serde_json for a snake_case enum yields "\"barbell\"" — strip the quotes
    let equipment = equipment.trim_matches('"').to_string();
    conn.execute(
        "INSERT INTO exercise (id, name, muscle_group, equipment, is_custom)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           muscle_group = excluded.muscle_group,
           equipment = excluded.equipment",
        (&id, &draft.name, &draft.muscle_group, &equipment, is_custom),
    )?;
    // This used to be a full list_exercises scan to find exactly one
    // stored row.
    exercise_detail(conn, &id)?.ok_or_else(|| {
        crate::DbError::from(bandlog_core::Error::Invalid(format!(
            "exercise {id} пропало"
        )))
    })
}

/// One exercise by id — without scanning and sorting the whole catalog.
pub fn exercise_detail(conn: &Connection, exercise_id: &str) -> Result<Option<ExerciseView>> {
    Ok(conn
        .query_row(
            "SELECT id, name, muscle_group, equipment, is_custom, archived \
             FROM exercise WHERE id = ?1",
            [exercise_id],
            row_to_exercise_view,
        )
        .optional()?)
}

pub fn archive_exercise(conn: &Connection, exercise_id: &str, archived: bool) -> Result<()> {
    let n = conn.execute(
        "UPDATE exercise SET archived = ?2 WHERE id = ?1",
        (exercise_id, i64::from(archived)),
    )?;
    if n == 0 {
        // A mutation on a missing id must not report success (review item C1).
        return Err(
            bandlog_core::Error::Invalid(format!("упражнение {exercise_id} не найдено")).into(),
        );
    }
    Ok(())
}

/// Delete a CUSTOM exercise. Catalog entries and exercises referenced by
/// workout sets cannot be deleted (FK constraint / history loss).
pub fn delete_exercise(conn: &Connection, exercise_id: &str) -> Result<()> {
    let is_custom: i64 = conn.query_row(
        "SELECT is_custom FROM exercise WHERE id = ?1",
        [exercise_id],
        |row| row.get(0),
    )?;
    if is_custom == 0 {
        return Err(bandlog_core::Error::Invalid(
            "нельзя удалить упражнение из каталога".to_string(),
        )
        .into());
    }
    let used: i64 = conn.query_row(
        "SELECT COUNT(*) FROM set_entry WHERE exercise_id = ?1",
        [exercise_id],
        |row| row.get(0),
    )?;
    if used > 0 {
        return Err(bandlog_core::Error::Invalid(format!(
            "упражнение используется в {used} подходах — сначала удалите связанные тренировки"
        ))
        .into());
    }
    conn.execute("DELETE FROM exercise WHERE id = ?1", [exercise_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bandlog_core::model::Equipment;

    #[test]
    fn seed_catalog_present() {
        let db = crate::Database::open_in_memory().unwrap();
        let list = list_exercises(db.conn(), false).unwrap();
        assert!(list.len() >= 10);
        assert!(list.iter().any(|e| e.name == "Жим лёжа"));
    }

    #[test]
    fn save_custom_exercise() {
        let db = crate::Database::open_in_memory().unwrap();
        let draft = ExerciseDraft {
            id: None,
            name: "Тяга гирью".into(),
            muscle_group: Some("спина".into()),
            equipment: Equipment::Kettlebell,
        };
        let saved = save_exercise(db.conn(), &draft).unwrap();
        assert!(saved.is_custom);
        assert_eq!(saved.equipment, Equipment::Kettlebell);
        // calling again with an id updates, no duplicate
        let updated = save_exercise(
            db.conn(),
            &ExerciseDraft {
                id: Some(saved.id.clone()),
                name: "Тяга гирьёй".into(),
                muscle_group: None,
                equipment: Equipment::Kettlebell,
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Тяга гирьёй");
        // custom stays custom after update
        assert!(updated.is_custom);
    }

    #[test]
    fn delete_custom_exercise() {
        let db = crate::Database::open_in_memory().unwrap();
        let saved = save_exercise(
            db.conn(),
            &ExerciseDraft {
                id: None,
                name: "Тяга гирью".into(),
                muscle_group: None,
                equipment: Equipment::Kettlebell,
            },
        )
        .unwrap();
        delete_exercise(db.conn(), &saved.id).unwrap();
        assert!(
            !list_exercises(db.conn(), false)
                .unwrap()
                .iter()
                .any(|e| e.id == saved.id)
        );
    }

    #[test]
    fn delete_catalog_exercise_rejected() {
        let db = crate::Database::open_in_memory().unwrap();
        let catalog = list_exercises(db.conn(), false).unwrap();
        let err = delete_exercise(db.conn(), &catalog[0].id).unwrap_err();
        assert!(err.to_string().contains("каталога"));
    }

    #[test]
    fn delete_exercise_in_use_rejected() {
        let db = crate::Database::open_in_memory().unwrap();
        let saved = save_exercise(
            db.conn(),
            &ExerciseDraft {
                id: None,
                name: "Тяга гирью".into(),
                muscle_group: None,
                equipment: Equipment::Kettlebell,
            },
        )
        .unwrap();
        let w = repo_workouts_start(db.conn());
        repo_workouts_add_set(db.conn(), &w, &saved.id);
        let err = delete_exercise(db.conn(), &saved.id).unwrap_err();
        assert!(err.to_string().contains("подходах"));
    }

    // helpers for the "exercise in use" test
    fn repo_workouts_start(conn: &Connection) -> bandlog_core::model::WorkoutView {
        use bandlog_core::model::StartWorkoutArgs;
        crate::repo::workouts::start_workout(conn, &StartWorkoutArgs::default()).unwrap()
    }

    fn repo_workouts_add_set(
        conn: &Connection,
        w: &bandlog_core::model::WorkoutView,
        exercise_id: &str,
    ) {
        use bandlog_core::model::SetDraft;
        crate::repo::workouts::add_set(
            conn,
            &SetDraft {
                workout_id: Some(w.id.clone()),
                exercise_id: exercise_id.to_string(),
                reps: 5,
                weight_kg: Some(20.0),
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
    }

    /// An empty name is unlabelable in history — rejected at the boundary.
    #[test]
    fn save_exercise_rejects_empty_name() {
        let db = crate::Database::open_in_memory().unwrap();
        let draft = ExerciseDraft {
            id: None,
            name: "   ".into(),
            muscle_group: None,
            equipment: Equipment::Band,
        };
        let err = save_exercise(db.conn(), &draft).unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
    }

    /// Archiving a missing exercise must be an error, not a silent success.
    #[test]
    fn archive_exercise_missing_is_error() {
        let db = crate::Database::open_in_memory().unwrap();
        let err = archive_exercise(db.conn(), "no-such-exercise", true).unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
    }
}
