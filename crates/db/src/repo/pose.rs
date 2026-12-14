//! Trainer pose calibration: angle thresholds for reps, per exercise.

use bandlog_core::model::{PoseConfigArgs, PoseConfigView};
use rusqlite::{Connection, OptionalExtension};

use crate::{Result, now_rfc3339};

/// Saved calibration for the exercise (None — not calibrated yet).
pub fn get_pose_config(conn: &Connection, exercise_id: &str) -> Result<Option<PoseConfigView>> {
    let row = conn
        .query_row(
            "SELECT exercise_id, down_threshold, up_threshold, calibrated_at \
             FROM pose_config WHERE exercise_id = ?1",
            [exercise_id],
            |row| {
                Ok(PoseConfigView {
                    exercise_id: row.get(0)?,
                    down_threshold: row.get::<_, f64>(1)? as f32,
                    up_threshold: row.get::<_, f64>(2)? as f32,
                    calibrated_at: row.get(3)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Upsert the calibration; returns the stored view.
pub fn save_pose_config(conn: &Connection, args: &PoseConfigArgs) -> Result<PoseConfigView> {
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO pose_config (exercise_id, down_threshold, up_threshold, calibrated_at) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(exercise_id) DO UPDATE SET \
           down_threshold = excluded.down_threshold, \
           up_threshold = excluded.up_threshold, \
           calibrated_at = excluded.calibrated_at",
        (
            &args.exercise_id,
            args.down_threshold as f64,
            args.up_threshold as f64,
            &now,
        ),
    )?;
    get_pose_config(conn, &args.exercise_id)?
        .ok_or_else(|| bandlog_core::Error::Invalid("pose_config не сохранился".to_string()).into())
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
    fn get_missing_is_none() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        assert!(get_pose_config(db.conn(), &id).unwrap().is_none());
    }

    #[test]
    fn save_then_get_roundtrip() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        let saved = save_pose_config(
            db.conn(),
            &PoseConfigArgs {
                exercise_id: id.clone(),
                down_threshold: 95.0,
                up_threshold: 162.0,
            },
        )
        .unwrap();
        assert!((saved.down_threshold - 95.0).abs() < 1e-3);
        assert!((saved.up_threshold - 162.0).abs() < 1e-3);
        assert!(saved.calibrated_at.is_some());
        let got = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got.down_threshold - 95.0).abs() < 1e-3);
        // upsert does not create duplicates
        save_pose_config(
            db.conn(),
            &PoseConfigArgs {
                exercise_id: id.clone(),
                down_threshold: 100.0,
                up_threshold: 165.0,
            },
        )
        .unwrap();
        let got2 = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got2.down_threshold - 100.0).abs() < 1e-3);
    }
}
