//! Trainer exercise shapes: seeding the built-in catalog into
//! `exercise.shape_json` and listing the shapes for the trainer screen.
//!
//! The trainer reads exercises from the DB, not from code; the built-in
//! definitions live in `bandlog_core::shape::seed` and are stored here on
//! first open. A user-edited shape is never overwritten by the seed.

use bandlog_core::model::TrainerExerciseView;
use bandlog_core::shape::seeded_shapes;
use rusqlite::Connection;

use crate::Result;

/// Seed the built-in trainer shapes. Built-in shapes are catalog data (there
/// is no UI to edit them), so they are REWRITTEN on every open — a shape fix
/// in a new app version reaches already-installed databases. Custom exercises
/// are not in the seed list and are never touched; the display order is
/// refreshed too.
pub fn seed_trainer_shapes(conn: &Connection) -> Result<()> {
    for (order, seed) in seeded_shapes().into_iter().enumerate() {
        let json = serde_json::to_string(&seed.shape).map_err(crate::DbError::Json)?;
        conn.execute(
            "UPDATE exercise \
             SET shape_json = ?2, trainer_order = ?3 \
             WHERE id = ?1",
            (&seed.id, &json, order as i64),
        )?;
    }
    Ok(())
}

/// Trainer exercises: catalog rows that carry a shape description, in catalog
/// order. A row with corrupt JSON is skipped (logged) instead of failing the
/// whole list — one bad seed must not blank the trainer.
pub fn list_trainer_exercises(conn: &Connection) -> Result<Vec<TrainerExerciseView>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, shape_json FROM exercise \
         WHERE shape_json IS NOT NULL AND archived = 0 \
         ORDER BY trainer_order, name",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, name, json) in rows {
        // A DB override wins over the seeded shape, so a shape can be
        // configured in the database without recompiling; an invalid
        // override falls back to the seed shape instead of hiding the row.
        let override_json: Option<String> = conn
            .query_row(
                "SELECT shape_json FROM shape_override WHERE exercise_id = ?1",
                [&id],
                |row| row.get(0),
            )
            .ok();
        match override_json
            .and_then(|j| serde_json::from_str::<bandlog_core::shape::ExerciseShape>(&j).ok())
            .or_else(|| serde_json::from_str::<bandlog_core::shape::ExerciseShape>(&json).ok())
        {
            Some(shape) => out.push(TrainerExerciseView { id, name, shape }),
            None => eprintln!("db: повреждённый exercise.shape_json ({id})"),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bandlog_core::shape::BodyPoint;

    #[test]
    fn seed_populates_every_trainer_exercise() {
        let db = crate::Database::open_in_memory().unwrap();
        seed_trainer_shapes(db.conn()).unwrap();
        let list = list_trainer_exercises(db.conn()).unwrap();
        // The seeded catalog is fully present and ordered.
        assert_eq!(list.len(), bandlog_core::shape::seeded_shapes().len());
        assert_eq!(list[0].id, "ex-squat");
        let squat = list.iter().find(|e| e.id == "ex-squat").unwrap();
        assert_eq!(squat.shape.tracked.point, BodyPoint::Knee);
        assert_eq!(squat.shape.tracked.reference, BodyPoint::Hip);
        // The hand gate was removed — no statics.
        assert!(squat.shape.statics.is_empty());
    }

    /// Built-in shapes are catalog data: the seed REWRITES them on every open,
    /// so a shape fix in a new app version reaches already-installed databases
    /// (a stale/corrupt built-in shape is replaced, not preserved).
    #[test]
    fn seed_refreshes_builtin_shapes_on_every_open() {
        let db = crate::Database::open_in_memory().unwrap();
        db.conn()
            .execute(
                "UPDATE exercise SET shape_json = '{\"custom\":true}' WHERE id = 'ex-squat'",
                [],
            )
            .unwrap();
        seed_trainer_shapes(db.conn()).unwrap();
        let list = list_trainer_exercises(db.conn()).unwrap();
        let squat = list.iter().find(|e| e.id == "ex-squat").unwrap();
        // The seed shape replaced the stale one.
        assert_eq!(squat.shape.tracked.point, BodyPoint::Knee);
        assert_eq!(squat.shape.tracked.reference, BodyPoint::Hip);
    }

    /// A shape_override row wins over the seeded shape, so a shape can be
    /// configured in the DB; an invalid override falls back to the seed.
    #[test]
    fn shape_override_wins_over_the_seed() {
        let db = crate::Database::open_in_memory().unwrap();
        seed_trainer_shapes(db.conn()).unwrap();
        let seed = bandlog_core::shape::seeded_shapes()
            .into_iter()
            .find(|s| s.id == "ex-squat")
            .unwrap();
        let mut custom = seed.shape;
        // Distinct from the seed's Knee, so the override is observable.
        custom.tracked.point = BodyPoint::HipMid;
        db.conn()
            .execute(
                "INSERT INTO shape_override (exercise_id, shape_json) VALUES (?1, ?2)",
                (&"ex-squat", &serde_json::to_string(&custom).unwrap()),
            )
            .unwrap();
        let list = list_trainer_exercises(db.conn()).unwrap();
        assert_eq!(
            list.iter()
                .find(|e| e.id == "ex-squat")
                .unwrap()
                .shape
                .tracked
                .point,
            BodyPoint::HipMid
        );
        // Invalid override → seed shape, row still listed.
        db.conn()
            .execute(
                "UPDATE shape_override SET shape_json = 'not json' WHERE exercise_id = 'ex-squat'",
                [],
            )
            .unwrap();
        let list = list_trainer_exercises(db.conn()).unwrap();
        assert_eq!(
            list.iter()
                .find(|e| e.id == "ex-squat")
                .unwrap()
                .shape
                .tracked
                .point,
            BodyPoint::Knee
        );
    }

    /// The merge result: duplicates are archived (hidden from the catalog and
    /// the trainer list), the merged row carries its neutral name, and the
    /// base exercise keeps its shape. (Moving pre-existing history is the
    /// migration's own UPDATE — it ran when the DB was created.)
    #[test]
    fn merged_duplicates_are_archived_and_renamed() {
        let db = crate::Database::open_in_memory().unwrap();
        let archived: i64 = db
            .conn()
            .query_row(
                "SELECT archived FROM exercise WHERE id = 'ex-band-squat'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived, 1);
        assert!(
            !crate::repo::exercises::list_exercises(db.conn(), false)
                .unwrap()
                .iter()
                .any(|e| e.id == "ex-band-squat")
        );
        let name: String = db
            .conn()
            .query_row("SELECT name FROM exercise WHERE id = 'ex-row'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "Тяга к поясу");
        let list = list_trainer_exercises(db.conn()).unwrap();
        assert!(list.iter().any(|e| e.id == "ex-squat"));
        assert!(!list.iter().any(|e| e.id == "ex-band-squat"));
    }

    #[test]
    fn corrupt_shape_json_is_skipped_not_fatal() {
        let db = crate::Database::open_in_memory().unwrap();
        seed_trainer_shapes(db.conn()).unwrap();
        db.conn()
            .execute(
                "UPDATE exercise SET shape_json = 'not json' WHERE id = 'ex-lunge'",
                [],
            )
            .unwrap();
        let list = list_trainer_exercises(db.conn()).unwrap();
        assert!(list.iter().any(|e| e.id == "ex-squat"));
        assert!(!list.iter().any(|e| e.id == "ex-lunge"));
    }
}
