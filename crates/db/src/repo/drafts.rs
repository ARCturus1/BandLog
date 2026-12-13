//! Драфт-подходы тренера: автосохранение повторений во время упражнения
//! до финализации в тренировку («Готово»). Вес/резинки у драфта пусты.

use bandlog_core::domain::load::BandSel;
use bandlog_core::model::SetDraftView;
use rusqlite::{Connection, Row};

use crate::{Result, new_id, now_rfc3339};

const DRAFT_COLUMNS: &str = "id, exercise_id, idx, reps, weight_kg, bands_json";

fn row_to_draft_view(row: &Row) -> rusqlite::Result<SetDraftView> {
    let bands_json: String = row.get(5)?;
    let bands: Vec<BandSel> = serde_json::from_str(&bands_json).unwrap_or_default();
    Ok(SetDraftView {
        id: row.get(0)?,
        exercise_id: row.get(1)?,
        idx: row.get(2)?,
        reps: row.get::<_, i64>(3)? as u16,
        weight_kg: row.get(4)?,
        bands,
    })
}

fn get_draft(conn: &Connection, id: &str) -> Option<SetDraftView> {
    let sql = format!("SELECT {DRAFT_COLUMNS} FROM set_draft WHERE id = ?1");
    conn.query_row(&sql, [id], row_to_draft_view).ok()
}

/// Сохранить драфт-подход (только повторения; вес/резинки пусты).
pub fn save_set_draft(conn: &Connection, exercise_id: &str, reps: u16) -> Result<SetDraftView> {
    let id = new_id();
    let now = now_rfc3339();
    let tx = conn.unchecked_transaction()?;
    let idx: i64 = tx.query_row(
        "SELECT COALESCE(MAX(idx), 0) + 1 FROM set_draft WHERE exercise_id = ?1",
        [exercise_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO set_draft (id, exercise_id, idx, reps, weight_kg, bands_json, created_at) \
         VALUES (?1, ?2, ?3, ?4, NULL, '[]', ?5)",
        (&id, exercise_id, idx, reps as i64, &now),
    )?;
    tx.commit()?;
    get_draft(conn, &id)
        .ok_or_else(|| bandlog_core::Error::Invalid("set_draft не сохранился".to_string()).into())
}

/// Все драфт-подходы упражнения (по порядку idx).
pub fn list_set_drafts(conn: &Connection, exercise_id: &str) -> Result<Vec<SetDraftView>> {
    let sql = format!("SELECT {DRAFT_COLUMNS} FROM set_draft WHERE exercise_id = ?1 ORDER BY idx");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([exercise_id], row_to_draft_view)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Удалить все драфт-подходы упражнения (после финализации или новый старт).
pub fn clear_set_drafts(conn: &Connection, exercise_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM set_draft WHERE exercise_id = ?1",
        [exercise_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::exercises::save_exercise;
    use bandlog_core::model::ExerciseDraft;

    fn ex(conn: &Connection) -> String {
        save_exercise(
            conn,
            &ExerciseDraft {
                id: Some("ex-squat".into()),
                name: "Присед".into(),
                muscle_group: None,
                equipment: bandlog_core::model::Equipment::Bodyweight,
            },
        )
        .unwrap()
        .id
    }

    #[test]
    fn save_then_list_in_order() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        assert!(list_set_drafts(db.conn(), &id).unwrap().is_empty());
        let a = save_set_draft(db.conn(), &id, 10).unwrap();
        let b = save_set_draft(db.conn(), &id, 12).unwrap();
        assert_eq!(a.idx, 1);
        assert_eq!(b.idx, 2);
        assert_eq!(a.reps, 10);
        assert_eq!(b.reps, 12);
        assert!(a.weight_kg.is_none());
        assert!(a.bands.is_empty());
        let list = list_set_drafts(db.conn(), &id).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].idx, 1);
        assert_eq!(list[1].idx, 2);
    }

    #[test]
    fn clear_removes_all_for_exercise() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        save_set_draft(db.conn(), &id, 8).unwrap();
        save_set_draft(db.conn(), &id, 9).unwrap();
        clear_set_drafts(db.conn(), &id).unwrap();
        assert!(list_set_drafts(db.conn(), &id).unwrap().is_empty());
    }

    #[test]
    fn drafts_isolated_per_exercise() {
        let db = crate::Database::open_in_memory().unwrap();
        let squat = ex(db.conn());
        let pushup = save_exercise(
            db.conn(),
            &ExerciseDraft {
                id: Some("ex-pushup".into()),
                name: "Отжимания".into(),
                muscle_group: None,
                equipment: bandlog_core::model::Equipment::Bodyweight,
            },
        )
        .unwrap()
        .id;
        save_set_draft(db.conn(), &squat, 10).unwrap();
        save_set_draft(db.conn(), &pushup, 5).unwrap();
        assert_eq!(list_set_drafts(db.conn(), &squat).unwrap().len(), 1);
        assert_eq!(list_set_drafts(db.conn(), &pushup).unwrap().len(), 1);
        assert_eq!(list_set_drafts(db.conn(), &squat).unwrap()[0].reps, 10);
    }
}
