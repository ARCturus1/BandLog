//! Band repository: CRUD + calibration.

use bandlog_core::model::{BandDraft, BandView, CalibrationArgs};
use rusqlite::{Connection, OptionalExtension, Row};

use crate::{Result, new_id};

/// `band` row -> `BandView` (columns in the order of the SELECT below).
fn row_to_band_view(row: &Row) -> rusqlite::Result<BandView> {
    let calibration_json: String = row.get(9)?;
    Ok(BandView {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        length_mm: row.get(3)?,
        min_kg: row.get(4)?,
        max_kg: row.get(5)?,
        max_stretch: row.get(6)?,
        archived: row.get::<_, i64>(7)? != 0,
        notes: row.get(8)?,
        calibration: match serde_json::from_str(&calibration_json) {
            Ok(v) => v,
            Err(e) => {
                // Corruption must be diagnosable: the band silently loses its
                // calibration curve and falls back to the passport model.
                eprintln!("db: повреждённый band.calibration ({e}): {calibration_json}");
                Vec::new()
            }
        },
    })
}

/// `band` columns + aggregated calibration points.
const BAND_COLUMNS: &str = "b.id, b.name, b.color, b.length_mm, b.min_kg, b.max_kg, \
     b.max_stretch, b.archived, b.notes, \
     (SELECT json_group_array(json_object( \
         'stretchPct', c.stretch_pct, 'tensionKg', c.tension_kg)) \
      FROM band_calibration c WHERE c.band_id = b.id)";

pub fn list_bands(conn: &Connection, include_archived: bool) -> Result<Vec<BandView>> {
    let sql = format!(
        "SELECT {BAND_COLUMNS} FROM band b {} ORDER BY b.min_kg, b.name",
        if include_archived {
            ""
        } else {
            "WHERE b.archived = 0"
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], row_to_band_view)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// One band by id — without scanning and sorting the whole inventory.
pub fn band_detail(conn: &Connection, band_id: &str) -> Result<Option<BandView>> {
    let sql = format!("SELECT {BAND_COLUMNS} FROM band b WHERE b.id = ?1");
    Ok(conn
        .query_row(&sql, [band_id], row_to_band_view)
        .optional()?)
}

/// Bands by a list of ids (archived included) — only what the computation
/// of a specific set actually needs, instead of all bands at once.
/// An empty list yields no rows: `IN ()` is invalid in SQLite.
pub fn bands_by_ids(conn: &Connection, ids: &[&str]) -> Result<Vec<BandView>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders: Vec<String> = (0..ids.len()).map(|i| format!("?{}", i + 1)).collect();
    let sql = format!(
        "SELECT {BAND_COLUMNS} FROM band b WHERE b.id IN ({})",
        placeholders.join(",")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(ids), row_to_band_view)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn save_band(conn: &Connection, draft: &BandDraft) -> Result<BandView> {
    // Domain validation before any write: an inverted passport or an empty
    // name must never reach the tension model / history.
    draft.validate().map_err(crate::DbError::Core)?;
    let id = draft.id.clone().unwrap_or_else(new_id);
    conn.execute(
        "INSERT INTO band (id, name, color, length_mm, min_kg, max_kg, max_stretch, notes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           color = excluded.color,
           length_mm = excluded.length_mm,
           min_kg = excluded.min_kg,
           max_kg = excluded.max_kg,
           max_stretch = excluded.max_stretch,
           notes = excluded.notes",
        (
            &id,
            &draft.name,
            &draft.color,
            &draft.length_mm,
            draft.min_kg,
            draft.max_kg,
            draft.max_stretch,
            &draft.notes,
        ),
    )?;
    // This used to be a full list_bands scan with a json calibration aggregate
    // per row, to find exactly one stored row.
    band_detail(conn, &id)?.ok_or_else(|| {
        crate::DbError::from(bandlog_core::Error::Invalid(format!(
            "band {id} пропала после save"
        )))
    })
}

pub fn archive_band(conn: &Connection, band_id: &str, archived: bool) -> Result<()> {
    let n = conn.execute(
        "UPDATE band SET archived = ?2 WHERE id = ?1",
        (band_id, i64::from(archived)),
    )?;
    if n == 0 {
        // A mutation on a missing id must not report success (review item C1).
        return Err(bandlog_core::Error::Invalid(format!("резинка {band_id} не найдена")).into());
    }
    Ok(())
}

/// Delete a band. If it is referenced in the set history — an error:
/// otherwise recomputing an old set would fail with BandNotFound. The soft path is archiving.
pub fn delete_band(conn: &Connection, band_id: &str) -> Result<()> {
    // bands_json is stored camelCase (BandSel => bandId)
    let used: bool = conn
        .query_row(
            "SELECT EXISTS(
               SELECT 1 FROM set_entry s, json_each(s.bands_json) j
               WHERE json_extract(j.value, '$.bandId') = ?1)",
            [band_id],
            |row| row.get(0),
        )
        // SQLite without JSON1, or broken JSON in history — do not delete blindly
        .map_err(|e| {
            bandlog_core::Error::Invalid(format!(
                "не удалось проверить использования резинки {band_id}: {e}"
            ))
        })?;
    if used {
        return Err(bandlog_core::Error::Invalid(format!(
            "резинка {band_id} используется в истории; архивируйте вместо удаления"
        ))
        .into());
    }
    conn.execute("DELETE FROM band WHERE id = ?1", [band_id])?;
    Ok(())
}

/// Upsert calibration points; returns the band's full point list.
pub fn add_calibration(
    conn: &Connection,
    args: &CalibrationArgs,
) -> Result<Vec<bandlog_core::domain::band::CalibPoint>> {
    // Domain validation before any write: the calibration curve is only
    // meaningful inside 0..=120% with non-negative tension.
    args.validate().map_err(crate::DbError::Core)?;
    let now = crate::now_rfc3339();
    let tx = conn.unchecked_transaction()?;
    for p in &args.points {
        tx.execute(
            "INSERT INTO band_calibration (band_id, stretch_pct, tension_kg, measured_on)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(band_id, stretch_pct) DO UPDATE SET
               tension_kg = excluded.tension_kg,
               measured_on = excluded.measured_on",
            (&args.band_id, p.stretch_pct, p.tension_kg, &now),
        )?;
    }
    tx.commit()?;

    let mut stmt = conn.prepare(
        "SELECT stretch_pct, tension_kg FROM band_calibration \
         WHERE band_id = ?1 ORDER BY stretch_pct",
    )?;
    let points = stmt
        .query_map([&args.band_id], |row| {
            Ok(bandlog_core::domain::band::CalibPoint {
                stretch_pct: row.get(0)?,
                tension_kg: row.get(1)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(name: &str, min: f64, max: f64) -> BandDraft {
        BandDraft {
            id: None,
            name: name.into(),
            color: None,
            length_mm: None,
            min_kg: min,
            max_kg: max,
            max_stretch: 1.0,
            notes: None,
        }
    }

    #[test]
    fn save_and_list() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L3 жёлтая", 8.0, 20.0)).unwrap();
        assert!(!b.id.is_empty());
        assert!(!b.archived);
        let list = list_bands(db.conn(), false).unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn update_existing_band() {
        let db = crate::Database::open_in_memory().unwrap();
        let mut b = save_band(db.conn(), &draft("L3", 8.0, 20.0)).unwrap();
        b.name = "L3 новая".into();
        let updated = save_band(db.conn(), &b.clone().into_draft()).unwrap();
        assert_eq!(updated.name, "L3 новая");
        assert_eq!(list_bands(db.conn(), false).unwrap().len(), 1);
    }

    #[test]
    fn archive_hides_from_active() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L2", 5.0, 12.0)).unwrap();
        archive_band(db.conn(), &b.id, true).unwrap();
        assert!(list_bands(db.conn(), false).unwrap().is_empty());
        assert_eq!(list_bands(db.conn(), true).unwrap().len(), 1);
    }

    #[test]
    fn calibration_roundtrip() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L3", 8.0, 20.0)).unwrap();
        let args = CalibrationArgs {
            band_id: b.id.clone(),
            points: vec![
                bandlog_core::domain::band::CalibPoint {
                    stretch_pct: 60.0,
                    tension_kg: 14.0,
                },
                bandlog_core::domain::band::CalibPoint {
                    stretch_pct: 30.0,
                    tension_kg: 6.0,
                },
            ],
        };
        let points = add_calibration(db.conn(), &args).unwrap();
        // sorted by stretch_pct
        assert_eq!(points[0].stretch_pct, 30.0);
        assert_eq!(points[1].stretch_pct, 60.0);
        // upsert: the same stretch_pct replaces, not duplicates
        let args2 = CalibrationArgs {
            band_id: b.id.clone(),
            points: vec![bandlog_core::domain::band::CalibPoint {
                stretch_pct: 30.0,
                tension_kg: 7.0,
            }],
        };
        let points = add_calibration(db.conn(), &args2).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].tension_kg, 7.0);
    }

    // BandView → BandDraft for tests
    trait IntoDraft {
        fn into_draft(self) -> BandDraft;
    }
    impl IntoDraft for BandView {
        fn into_draft(self) -> BandDraft {
            BandDraft {
                id: Some(self.id),
                name: self.name,
                color: self.color,
                length_mm: self.length_mm,
                min_kg: self.min_kg,
                max_kg: self.max_kg,
                max_stretch: self.max_stretch,
                notes: self.notes,
            }
        }
    }

    #[test]
    fn delete_unused_band_ok() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L2", 5.0, 12.0)).unwrap();
        delete_band(db.conn(), &b.id).unwrap();
        assert!(list_bands(db.conn(), true).unwrap().is_empty());
    }

    #[test]
    fn delete_band_used_in_history_is_blocked() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L3", 8.0, 20.0)).unwrap();
        // a workout with a set using this band
        let ex = crate::repo::exercises::save_exercise(
            db.conn(),
            &bandlog_core::model::ExerciseDraft {
                id: Some("ex-1".into()),
                name: "Тяга".into(),
                muscle_group: None,
                equipment: bandlog_core::model::Equipment::Band,
            },
        )
        .unwrap();
        let w = crate::repo::workouts::start_workout(
            db.conn(),
            &bandlog_core::model::StartWorkoutArgs::default(),
        )
        .unwrap();
        crate::repo::workouts::add_set(
            db.conn(),
            &bandlog_core::model::SetDraft {
                workout_id: Some(w.id),
                exercise_id: ex.id,
                weight_kg: None,
                bands: vec![bandlog_core::domain::load::BandSel {
                    band_id: b.id.clone(),
                    stretch_pct: 60.0,
                }],
                stretch_at_bottom_pct: 0.0,
                reps: 10,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();

        let e = delete_band(db.conn(), &b.id).unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
        // the band is still there, archiving is the soft path
        assert_eq!(list_bands(db.conn(), true).unwrap().len(), 1);
        archive_band(db.conn(), &b.id, true).unwrap();
        assert!(list_bands(db.conn(), false).unwrap().is_empty());
    }

    /// An inverted passport (min > max) would give the tension model a
    /// negative slope — rejected at the boundary, nothing is stored.
    #[test]
    fn save_band_rejects_inverted_passport() {
        let db = crate::Database::open_in_memory().unwrap();
        let err = save_band(db.conn(), &draft("L3", 20.0, 5.0)).unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
        assert!(list_bands(db.conn(), false).unwrap().is_empty());
    }

    #[test]
    fn save_band_rejects_empty_name_and_bad_spec() {
        let db = crate::Database::open_in_memory().unwrap();
        assert!(save_band(db.conn(), &draft("   ", 8.0, 20.0)).is_err());
        let mut d = draft("L2", 5.0, 12.0);
        d.max_stretch = 0.0;
        assert!(save_band(db.conn(), &d).is_err());
        d.max_stretch = 1.0;
        d.min_kg = f64::NAN;
        assert!(save_band(db.conn(), &d).is_err());
        assert!(list_bands(db.conn(), false).unwrap().is_empty());
    }

    /// Calibration points outside the promised 0..=120% window (or empty)
    /// are rejected before any write.
    #[test]
    fn add_calibration_rejects_out_of_range_points() {
        let db = crate::Database::open_in_memory().unwrap();
        let b = save_band(db.conn(), &draft("L3", 8.0, 20.0)).unwrap();
        let bad = CalibrationArgs {
            band_id: b.id.clone(),
            points: vec![bandlog_core::domain::band::CalibPoint {
                stretch_pct: 150.0,
                tension_kg: 14.0,
            }],
        };
        assert!(add_calibration(db.conn(), &bad).is_err());
        let empty = CalibrationArgs {
            band_id: b.id.clone(),
            points: vec![],
        };
        assert!(add_calibration(db.conn(), &empty).is_err());
    }

    /// Archiving a missing band must be an error, not a silent success.
    #[test]
    fn archive_band_missing_is_error() {
        let db = crate::Database::open_in_memory().unwrap();
        let err = archive_band(db.conn(), "no-such-band", true).unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
    }
}
