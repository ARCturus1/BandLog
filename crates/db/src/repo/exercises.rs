//! Репозиторий упражнений: каталог + свои.

use bandlog_core::model::{ExerciseDraft, ExerciseView};
use rusqlite::Connection;

use crate::{Result, new_id};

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
        .query_map([], |row| {
            let equipment: String = row.get(3)?;
            Ok(ExerciseView {
                id: row.get(0)?,
                name: row.get(1)?,
                muscle_group: row.get(2)?,
                equipment: serde_json::from_str(&format!("\"{equipment}\"")).unwrap_or_default(),
                is_custom: row.get::<_, i64>(4)? != 0,
                archived: row.get::<_, i64>(5)? != 0,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn save_exercise(conn: &Connection, draft: &ExerciseDraft) -> Result<ExerciseView> {
    let id = draft
        .id
        .clone()
        .unwrap_or_else(|| format!("ex-custom-{}", new_id()));
    let is_custom = if draft.id.is_none() { 1 } else { 0 };
    let equipment = serde_json::to_string(&draft.equipment).unwrap_or_default();
    // serde_json для enum со snake_case даёт "\"barbell\"" — срезаем кавычки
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
    Ok(list_exercises(conn, true)?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or(bandlog_core::Error::Invalid(format!(
            "exercise {id} пропало"
        )))?
        .clone())
}

pub fn archive_exercise(conn: &Connection, exercise_id: &str, archived: bool) -> Result<()> {
    conn.execute(
        "UPDATE exercise SET archived = ?2 WHERE id = ?1",
        (exercise_id, i64::from(archived)),
    )?;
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
        // повторный вызов с id — апдейт, не дубль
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
        // своё остаётся своим при апдейте
        assert!(updated.is_custom);
    }
}
