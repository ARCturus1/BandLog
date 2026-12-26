//! Trainer pose calibration: stroke thresholds, motion vector and static-zone
//! band for reps, per exercise.

use bandlog_core::model::{PoseConfigArgs, PoseConfigView};
use rusqlite::{Connection, OptionalExtension};

use crate::{Result, now_rfc3339};

/// Saved calibration for the exercise (None — not calibrated yet).
pub fn get_pose_config(conn: &Connection, exercise_id: &str) -> Result<Option<PoseConfigView>> {
    let row = conn
        .query_row(
            "SELECT exercise_id, down_threshold, up_threshold, calib_margin, motion_x, motion_y, \
             static_band, calibrated_at \
             FROM pose_config WHERE exercise_id = ?1",
            [exercise_id],
            |row| {
                Ok(PoseConfigView {
                    exercise_id: row.get(0)?,
                    down_threshold: row.get::<_, f64>(1)? as f32,
                    up_threshold: row.get::<_, f64>(2)? as f32,
                    calib_margin: row.get::<_, f64>(3)? as f32,
                    motion_x: row.get::<_, Option<f64>>(4)?.map(|v| v as f32),
                    motion_y: row.get::<_, Option<f64>>(5)?.map(|v| v as f32),
                    static_band: row.get::<_, Option<f64>>(6)?.map(|v| v as f32),
                    calibrated_at: row.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Upsert the calibration; returns the stored view.
///
/// `None` motion/static_band keeps the previously stored value (the manual
/// threshold sliders must not wipe the calibrated vector).
pub fn save_pose_config(conn: &Connection, args: &PoseConfigArgs) -> Result<PoseConfigView> {
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO pose_config (exercise_id, down_threshold, up_threshold, calib_margin, \
         motion_x, motion_y, static_band, calibrated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT(exercise_id) DO UPDATE SET \
           down_threshold = excluded.down_threshold, \
           up_threshold = excluded.up_threshold, \
           calib_margin = excluded.calib_margin, \
           motion_x = COALESCE(excluded.motion_x, pose_config.motion_x), \
           motion_y = COALESCE(excluded.motion_y, pose_config.motion_y), \
           static_band = COALESCE(excluded.static_band, pose_config.static_band), \
           calibrated_at = excluded.calibrated_at",
        (
            &args.exercise_id,
            args.down_threshold as f64,
            args.up_threshold as f64,
            args.calib_margin as f64,
            args.motion_x.map(|v| v as f64),
            args.motion_y.map(|v| v as f64),
            args.static_band.map(|v| v as f64),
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
                down_threshold: 0.1,
                up_threshold: 0.5,
                calib_margin: 0.065,
                motion_x: None,
                motion_y: None,
                static_band: None,
            },
        )
        .unwrap();
        assert!((saved.down_threshold - 0.1).abs() < 1e-3);
        assert!((saved.up_threshold - 0.5).abs() < 1e-3);
        assert!((saved.calib_margin - 0.065).abs() < 1e-3);
        assert!(saved.calibrated_at.is_some());
        let got = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got.down_threshold - 0.1).abs() < 1e-3);
        // upsert does not create duplicates
        save_pose_config(
            db.conn(),
            &PoseConfigArgs {
                exercise_id: id.clone(),
                down_threshold: 0.2,
                up_threshold: 0.7,
                calib_margin: 0.12,
                motion_x: None,
                motion_y: None,
                static_band: None,
            },
        )
        .unwrap();
        let got2 = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got2.down_threshold - 0.2).abs() < 1e-3);
        assert!((got2.calib_margin - 0.12).abs() < 1e-3);
    }

    /// The calibrated motion vector and static band survive a round trip, and
    /// a later save with `None` keeps the previously stored values (the manual
    /// threshold sliders must not wipe them).
    #[test]
    fn motion_vector_and_static_band_roundtrip_and_keep() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        save_pose_config(
            db.conn(),
            &PoseConfigArgs {
                exercise_id: id.clone(),
                down_threshold: 0.1,
                up_threshold: 0.5,
                calib_margin: 0.1,
                motion_x: Some(0.6),
                motion_y: Some(0.8),
                static_band: Some(0.3),
            },
        )
        .unwrap();
        let got = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got.motion_x.unwrap() - 0.6).abs() < 1e-6);
        assert!((got.motion_y.unwrap() - 0.8).abs() < 1e-6);
        assert!((got.static_band.unwrap() - 0.3).abs() < 1e-6);
        // A manual threshold save without the vector keeps it.
        save_pose_config(
            db.conn(),
            &PoseConfigArgs {
                exercise_id: id.clone(),
                down_threshold: 0.15,
                up_threshold: 0.55,
                calib_margin: 0.1,
                motion_x: None,
                motion_y: None,
                static_band: None,
            },
        )
        .unwrap();
        let got2 = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got2.down_threshold - 0.15).abs() < 1e-3);
        assert!((got2.motion_x.unwrap() - 0.6).abs() < 1e-6);
        assert!((got2.static_band.unwrap() - 0.3).abs() < 1e-6);
    }

    /// A row written before the migration (no calib_margin) reads back the
    /// default 10.0 — the old hardcoded value, so thresholds do not shift.
    #[test]
    fn default_margin_for_rows_without_it() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        db.conn()
            .execute(
                "INSERT INTO pose_config (exercise_id, down_threshold, up_threshold) \
                 VALUES (?1, 90.0, 160.0)",
                [&id],
            )
            .unwrap();
        let got = get_pose_config(db.conn(), &id).unwrap().unwrap();
        assert!((got.calib_margin - 10.0).abs() < 1e-3);
    }

    /// The CHECK constraint rejects nonsense margins.
    #[test]
    fn nonsense_margin_is_rejected() {
        let db = crate::Database::open_in_memory().unwrap();
        let id = ex(db.conn());
        let err = db
            .conn()
            .execute(
                "INSERT INTO pose_config (exercise_id, down_threshold, up_threshold, \
                 calib_margin) VALUES (?1, 90.0, 160.0, -1.0)",
                [&id],
            )
            .unwrap_err();
        assert!(matches!(err, rusqlite::Error::SqliteFailure(..)));
    }
}
