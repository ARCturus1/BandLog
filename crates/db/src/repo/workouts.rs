//! Workout and set repository. The load is computed by the domain on write.

use bandlog_core::domain::intensity::{Intensity, IntensitySource, from_rir};
use bandlog_core::domain::load::{LoadInput, compute};
use bandlog_core::model::{
    FinishWorkoutArgs, SetComputed, SetDraft, SetIntensityArgs, SetView, StartWorkoutArgs,
    WorkoutFilter, WorkoutSummary, WorkoutView,
};
use rusqlite::{Connection, OptionalExtension};

use crate::util::{SET_COLUMNS, row_to_set_view, sets_for_workout};
use crate::{Result, new_id, now_rfc3339};

pub fn start_workout(conn: &Connection, args: &StartWorkoutArgs) -> Result<WorkoutView> {
    let id = new_id();
    // started_at comes from the client: validate it and normalize to UTC.
    let started_at = match &args.started_at {
        Some(raw) => {
            let dt = chrono::DateTime::parse_from_rfc3339(raw).map_err(|_| {
                bandlog_core::Error::Invalid(format!("невалидный started_at: {raw}"))
            })?;
            dt.with_timezone(&chrono::Utc).to_rfc3339()
        }
        None => now_rfc3339(),
    };
    let source = if args.intensity.is_some() {
        "manual"
    } else {
        "default"
    };
    let locked = i64::from(args.intensity.is_some());
    conn.execute(
        "INSERT INTO workout (id, started_at, bodyweight_kg, intensity, intensity_source, intensity_locked)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (
            &id,
            &started_at,
            &args.bodyweight_kg,
            args.intensity.map(|i| format!("{i:?}").to_lowercase()),
            source,
            locked,
        ),
    )?;
    workout_detail(conn, &id)
}

pub fn get_active_workout(conn: &Connection) -> Result<Option<WorkoutView>> {
    let id: Option<String> = conn
        .query_row(
            "SELECT id FROM workout WHERE finished_at IS NULL ORDER BY started_at DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match id {
        Some(id) => Ok(Some(workout_detail(conn, &id)?)),
        None => Ok(None),
    }
}

/// Domain load computation for a set (authoritative — server-side).
fn compute_set(conn: &Connection, draft: &SetDraft) -> Result<SetComputed> {
    // Only this set's bands, not the whole inventory: an unknown id
    // will not land in the inventory, so compute returns BandNotFound.
    let inventory = crate::util::build_inventory_for(conn, &draft.bands)?;
    let input = LoadInput {
        weight_kg: draft.weight_kg,
        bands: draft.bands.clone(),
        stretch_at_bottom_pct: draft.stretch_at_bottom_pct,
    };
    let result = compute(&input, &inventory)?;
    Ok(SetComputed::from(&result))
}

pub fn add_set(conn: &Connection, draft: &SetDraft) -> Result<SetView> {
    // the active session, when workout_id is not given
    let workout_id = match &draft.workout_id {
        Some(id) => id.clone(),
        None => conn
            .query_row(
                "SELECT id FROM workout WHERE finished_at IS NULL ORDER BY started_at DESC LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => crate::DbError::Core(
                    bandlog_core::Error::Invalid("нет активной тренировки".into()),
                ),
                other => crate::DbError::Sql(other),
            })?,
    };

    // Domain computation happens before the transaction: on error nothing is written.
    let computed = compute_set(conn, draft)?;
    let bands_json = serde_json::to_string(&draft.bands)?;

    // idx computation + insert in one transaction (otherwise a race / duplicate idx).
    let tx = conn.unchecked_transaction()?;
    let id = new_id();
    {
        let idx: i64 = tx.query_row(
            "SELECT COALESCE(MAX(idx), 0) + 1 FROM set_entry \
             WHERE workout_id = ?1 AND exercise_id = ?2",
            (&workout_id, &draft.exercise_id),
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO set_entry (id, workout_id, exercise_id, idx, weight_kg, bands_json, \
             stretch_at_bottom_pct, reps, rir, tempo_ecc, rest_sec, \
             working_load_kg, peak_load_kg, bottom_load_kg, note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            (
                &id,
                &workout_id,
                &draft.exercise_id,
                idx,
                &draft.weight_kg,
                &bands_json,
                draft.stretch_at_bottom_pct,
                draft.reps as i64,
                &draft.rir,
                &draft.tempo_ecc,
                &draft.rest_sec.map(|v| v as i64),
                computed.working_load_kg,
                computed.peak_load_kg,
                computed.bottom_load_kg,
                &draft.note,
            ),
        )?;
    }
    tx.commit()?;
    set_detail(conn, &id)
}

/// Save all draft sets in ONE transaction: either every set is persisted,
/// or none is. The trainer review screen relies on this — a partial failure
/// must not lose the counted reps, and the drafts must survive to retry.
///
/// The workout is resolved once, like [`add_set`]: the first draft's
/// `workout_id`, or the active session when none is given. An empty list is
/// a no-op success.
pub fn save_all_sets(conn: &Connection, drafts: &[SetDraft]) -> Result<Vec<SetView>> {
    if drafts.is_empty() {
        return Ok(Vec::new());
    }
    let workout_id = match &drafts[0].workout_id {
        Some(id) => id.clone(),
        None => conn
            .query_row(
                "SELECT id FROM workout WHERE finished_at IS NULL ORDER BY started_at DESC LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => crate::DbError::Core(
                    bandlog_core::Error::Invalid("нет активной тренировки".into()),
                ),
                other => crate::DbError::Sql(other),
            })?,
    };

    // Domain computation happens before the transaction: on error nothing is written.
    let mut computed = Vec::with_capacity(drafts.len());
    for draft in drafts {
        computed.push(compute_set(conn, draft)?);
    }

    // idx computation + insert for every draft in one transaction.
    let mut ids = Vec::with_capacity(drafts.len());
    let tx = conn.unchecked_transaction()?;
    for (draft, comp) in drafts.iter().zip(&computed) {
        let id = new_id();
        let idx: i64 = tx.query_row(
            "SELECT COALESCE(MAX(idx), 0) + 1 FROM set_entry \
             WHERE workout_id = ?1 AND exercise_id = ?2",
            (&workout_id, &draft.exercise_id),
            |row| row.get(0),
        )?;
        let bands_json = serde_json::to_string(&draft.bands)?;
        tx.execute(
            "INSERT INTO set_entry (id, workout_id, exercise_id, idx, weight_kg, bands_json, \
             stretch_at_bottom_pct, reps, rir, tempo_ecc, rest_sec, \
             working_load_kg, peak_load_kg, bottom_load_kg, note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            (
                &id,
                &workout_id,
                &draft.exercise_id,
                idx,
                &draft.weight_kg,
                &bands_json,
                draft.stretch_at_bottom_pct,
                draft.reps as i64,
                &draft.rir,
                &draft.tempo_ecc,
                &draft.rest_sec.map(|v| v as i64),
                comp.working_load_kg,
                comp.peak_load_kg,
                comp.bottom_load_kg,
                &draft.note,
            ),
        )?;
        ids.push(id);
    }
    tx.commit()?;
    ids.iter().map(|id| set_detail(conn, id)).collect()
}

pub fn update_set(conn: &Connection, set_id: &str, draft: &SetDraft) -> Result<SetView> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM set_entry WHERE id = ?1)",
        [set_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(bandlog_core::Error::Invalid(format!("сет {set_id} не найден")).into());
    }
    let computed = compute_set(conn, draft)?;
    let bands_json = serde_json::to_string(&draft.bands)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE set_entry SET exercise_id = ?2, weight_kg = ?3, bands_json = ?4, \
         stretch_at_bottom_pct = ?5, reps = ?6, rir = ?7, tempo_ecc = ?8, rest_sec = ?9, \
         working_load_kg = ?10, peak_load_kg = ?11, bottom_load_kg = ?12, note = ?13 \
         WHERE id = ?1",
        (
            set_id,
            &draft.exercise_id,
            &draft.weight_kg,
            &bands_json,
            draft.stretch_at_bottom_pct,
            draft.reps as i64,
            &draft.rir,
            &draft.tempo_ecc,
            &draft.rest_sec.map(|v| v as i64),
            computed.working_load_kg,
            computed.peak_load_kg,
            computed.bottom_load_kg,
            &draft.note,
        ),
    )?;
    tx.commit()?;
    set_detail(conn, set_id)
}

pub fn delete_set(conn: &Connection, set_id: &str) -> Result<()> {
    let n = conn.execute("DELETE FROM set_entry WHERE id = ?1", [set_id])?;
    if n == 0 {
        // A mutation on a missing id must not report success (review item C1).
        return Err(bandlog_core::Error::Invalid(format!("сет {set_id} не найден")).into());
    }
    Ok(())
}

pub fn finish_workout(conn: &Connection, args: &FinishWorkoutArgs) -> Result<()> {
    let finished: Option<String> = conn
        .query_row(
            "SELECT finished_at FROM workout WHERE id = ?1",
            [&args.workout_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            bandlog_core::Error::Invalid(format!("тренировка {} не найдена", args.workout_id))
        })?;
    if finished.is_some() {
        return Err(bandlog_core::Error::Invalid(format!(
            "тренировка {} уже завершена",
            args.workout_id
        ))
        .into());
    }
    let now = now_rfc3339();
    conn.execute(
        "UPDATE workout SET finished_at = ?2, note = COALESCE(?3, note) WHERE id = ?1",
        (&args.workout_id, &now, &args.note),
    )?;
    Ok(())
}

pub fn discard_workout(conn: &Connection, workout_id: &str) -> Result<()> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workout WHERE id = ?1)",
            [workout_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    if !exists {
        return Err(
            bandlog_core::Error::Invalid(format!("тренировка {workout_id} не найдена")).into(),
        );
    }
    // Deleting finished workouts is allowed; sets are removed by cascade (FK ON).
    conn.execute("DELETE FROM workout WHERE id = ?1", [workout_id])?;
    Ok(())
}

/// Manual intensity label. source='manual'; locked controls whether
/// automation may overwrite the label later.
pub fn set_workout_intensity(conn: &Connection, args: &SetIntensityArgs) -> Result<WorkoutView> {
    let n = conn.execute(
        "UPDATE workout SET intensity = ?2, intensity_source = 'manual', intensity_locked = ?3 \
         WHERE id = ?1",
        (
            &args.workout_id,
            format!("{:?}", args.intensity).to_lowercase(),
            i64::from(args.locked),
        ),
    )?;
    if n == 0 {
        // Without this check the UPDATE silently affects 0 rows and the
        // following workout_detail fails with a raw "query returned no rows".
        return Err(bandlog_core::Error::Invalid(format!(
            "тренировка {} не найдена",
            args.workout_id
        ))
        .into());
    }
    workout_detail(conn, &args.workout_id)
}

pub fn workout_detail(conn: &Connection, workout_id: &str) -> Result<WorkoutView> {
    let sets = sets_for_workout(conn, workout_id)?;
    let avg_rir = avg_rir_for_sets(&sets);
    let (started_at, finished_at, bodyweight_kg, note, intensity, source, locked) = conn
        .query_row(
            "SELECT started_at, finished_at, bodyweight_kg, note, intensity, intensity_source, \
         intensity_locked FROM workout WHERE id = ?1",
            [workout_id],
            |row| {
                let intensity: Option<String> = row.get(4)?;
                let source: String = row.get(5)?;
                let locked: i64 = row.get(6)?;
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<f64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    intensity,
                    source,
                    locked != 0,
                ))
            },
        )?;
    Ok(WorkoutView {
        id: workout_id.to_string(),
        started_at,
        finished_at,
        bodyweight_kg,
        note,
        intensity: intensity.as_deref().and_then(parse_intensity),
        intensity_source: parse_source(&source),
        intensity_locked: locked,
        inferred_intensity: from_rir(avg_rir),
        sets,
    })
}

pub fn set_detail(conn: &Connection, set_id: &str) -> Result<SetView> {
    let sql = format!(
        "SELECT {SET_COLUMNS} FROM set_entry \
         JOIN exercise ON exercise.id = set_entry.exercise_id \
         WHERE set_entry.id = ?1"
    );
    conn.query_row(&sql, [set_id], row_to_set_view)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => {
                bandlog_core::Error::Invalid(format!("сет {set_id} не найден")).into()
            }
            other => crate::DbError::Sql(other),
        })
}

pub fn list_workouts(conn: &Connection, filter: &WorkoutFilter) -> Result<Vec<WorkoutSummary>> {
    let limit = filter.limit.unwrap_or(50).min(500);
    let offset = filter.offset.unwrap_or(0);
    // Set aggregates in one LEFT JOIN + GROUP BY. This used to be three
    // correlated subqueries (COUNT / SUM / AVG over set_entry), i.e.
    // a separate set_entry scan per result row.
    //
    // COALESCE(SUM(...), 0) and AVG(s.rir) keep the previous semantics: a
    // workout without sets gets tonnage 0 and avg_rir NULL.
    let mut sql = String::from(
        "SELECT w.id, w.started_at, w.finished_at, w.note, w.intensity, w.intensity_source, \
         COUNT(s.id), COALESCE(SUM(s.peak_load_kg * s.reps), 0), AVG(s.rir) \
         FROM workout w LEFT JOIN set_entry s ON s.workout_id = w.id",
    );
    if filter.intensity.is_some() {
        sql.push_str(" WHERE w.intensity = ?1");
    }
    sql.push_str(" GROUP BY w.id ORDER BY w.started_at DESC LIMIT ? OFFSET ?");

    let intensity_str = filter.intensity.map(|i| intensity_to_str(i).to_string());

    let mut stmt = conn.prepare(&sql)?;
    let mapped = match intensity_str {
        Some(ref s) => stmt.query_map(
            rusqlite::params![s.as_str(), limit, offset],
            map_summary_row,
        )?,
        None => stmt.query_map(rusqlite::params![limit, offset], map_summary_row)?,
    };
    let rows = mapped.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn map_summary_row(row: &rusqlite::Row) -> rusqlite::Result<WorkoutSummary> {
    let intensity: Option<String> = row.get(4)?;
    let source: String = row.get(5)?;
    Ok(WorkoutSummary {
        id: row.get(0)?,
        started_at: row.get(1)?,
        finished_at: row.get(2)?,
        note: row.get(3)?,
        intensity: intensity.as_deref().and_then(parse_intensity),
        intensity_source: parse_source(&source),
        sets_count: row.get(6)?,
        volume_kg: row.get(7)?,
        avg_rir: row.get(8)?,
    })
}

pub fn avg_rir_for_sets(sets: &[SetView]) -> Option<f64> {
    let vals: Vec<f64> = sets
        .iter()
        .filter_map(|s| s.rir.map(|r| r as f64))
        .collect();
    if vals.is_empty() {
        None
    } else {
        Some(vals.iter().sum::<f64>() / vals.len() as f64)
    }
}

fn parse_intensity(s: &str) -> Option<Intensity> {
    match s {
        "light" => Some(Intensity::Light),
        "moderate" => Some(Intensity::Moderate),
        "heavy" => Some(Intensity::Heavy),
        _ => None,
    }
}

fn parse_source(s: &str) -> IntensitySource {
    match s {
        "manual" => IntensitySource::Manual,
        "inferred" => IntensitySource::Inferred,
        _ => IntensitySource::Default,
    }
}

pub fn intensity_to_str(i: Intensity) -> &'static str {
    match i {
        Intensity::Light => "light",
        Intensity::Moderate => "moderate",
        Intensity::Heavy => "heavy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::{bands::save_band, exercises::save_exercise};
    use bandlog_core::domain::load::BandSel;
    use bandlog_core::model::{ExerciseDraft, FinishWorkoutArgs};

    fn setup() -> (crate::Database, String) {
        let db = crate::Database::open_in_memory().unwrap();
        let ex = save_exercise(
            db.conn(),
            &ExerciseDraft {
                id: Some("ex-bench".into()),
                name: "Жим лёжа".into(),
                muscle_group: None,
                equipment: bandlog_core::model::Equipment::Mixed,
            },
        )
        .unwrap();
        (db, ex.id)
    }

    #[test]
    fn start_finish_discard() {
        let (db, _ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        assert!(w.finished_at.is_none());
        assert!(get_active_workout(db.conn()).unwrap().is_some());
        finish_workout(
            db.conn(),
            &FinishWorkoutArgs {
                workout_id: w.id.clone(),
                note: None,
            },
        )
        .unwrap();
        assert!(get_active_workout(db.conn()).unwrap().is_none());
        discard_workout(db.conn(), &w.id).unwrap();
        assert!(
            list_workouts(db.conn(), &WorkoutFilter::default())
                .unwrap()
                .is_empty()
        );
    }

    /// FK CASCADE: after discard_workout the sets must be gone (PRAGMA foreign_keys = ON).
    #[test]
    fn discard_workout_cascades_sets() {
        let (db, ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id.clone()),
                exercise_id: ex,
                weight_kg: Some(60.0),
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
                reps: 5,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
        discard_workout(db.conn(), &w.id).unwrap();
        let orphan: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM set_entry", [], |r| r.get(0))
            .unwrap();
        assert_eq!(orphan, 0, "сеты должны удалиться каскадом");
    }

    #[test]
    fn add_set_computes_load_and_caches() {
        let (db, ex) = setup();
        save_band(
            db.conn(),
            &bandlog_core::model::BandDraft {
                id: Some("band-l3".into()),
                name: "L3".into(),
                color: None,
                length_mm: None,
                min_kg: 8.0,
                max_kg: 20.0,
                max_stretch: 1.0,
                notes: None,
            },
        )
        .unwrap();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();

        let s = add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id.clone()),
                exercise_id: ex.clone(),
                weight_kg: Some(70.0),
                bands: vec![BandSel {
                    band_id: "band-l3".into(),
                    stretch_pct: 70.0,
                }],
                stretch_at_bottom_pct: 20.0,
                reps: 8,
                rir: Some(2),
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
        // 70 + (8 + 12*0.7) = 70 + 16.4
        assert!((s.peak_load_kg - 86.4).abs() < 1e-9);
        // bottom: 8 + 12*0.2 = 10.4 => 80.4
        assert!((s.bottom_load_kg - 80.4).abs() < 1e-9);
        assert_eq!(s.idx, 1);
        // another set of the same exercise — idx=2
        let s2 = add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id),
                exercise_id: ex,
                weight_kg: Some(75.0),
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
                reps: 5,
                rir: Some(1),
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
        assert_eq!(s2.idx, 2);
        assert!((s2.peak_load_kg - 75.0).abs() < 1e-9);
    }

    /// save_all_sets: every draft lands in ONE transaction with sequential
    /// idx; an invalid draft rolls the whole batch back (the trainer must not
    /// lose reps on a partial failure).
    #[test]
    fn save_all_sets_is_atomic() {
        let (db, ex) = setup();
        save_band(
            db.conn(),
            &bandlog_core::model::BandDraft {
                id: Some("band-l3".into()),
                name: "L3".into(),
                color: None,
                length_mm: None,
                min_kg: 8.0,
                max_kg: 20.0,
                max_stretch: 1.0,
                notes: None,
            },
        )
        .unwrap();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();

        let good = |reps: u16| SetDraft {
            workout_id: Some(w.id.clone()),
            exercise_id: ex.clone(),
            weight_kg: None,
            bands: vec![BandSel {
                band_id: "band-l3".into(),
                stretch_pct: 60.0,
            }],
            stretch_at_bottom_pct: 0.0,
            reps,
            rir: Some(2),
            tempo_ecc: None,
            rest_sec: None,
            note: None,
        };

        // The second draft references an unknown band: computation fails
        // before any write, so the whole batch must roll back.
        let mut drafts = vec![good(10), good(8)];
        drafts[1].bands[0].band_id = "band-nope".into();
        let err = save_all_sets(db.conn(), &drafts).unwrap_err();
        assert!(
            matches!(
                err,
                crate::DbError::Core(bandlog_core::Error::BandNotFound(_))
            ),
            "{err:?}"
        );
        assert!(workout_detail(db.conn(), &w.id).unwrap().sets.is_empty());

        // A clean batch saves completely, with idx 1..N.
        let views = save_all_sets(db.conn(), &[good(10), good(8), good(6)]).unwrap();
        assert_eq!(views.len(), 3);
        assert_eq!(
            views.iter().map(|v| v.idx).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(workout_detail(db.conn(), &w.id).unwrap().sets.len(), 3);
    }

    /// An empty list is a no-op success (the review screen may hand in zero
    /// drafts when every set was zeroed out).
    #[test]
    fn save_all_sets_empty_is_noop() {
        let (db, _ex) = setup();
        assert!(save_all_sets(db.conn(), &[]).unwrap().is_empty());
    }

    #[test]
    fn add_set_without_active_workout_fails() {
        let (db, ex) = setup();
        let e = add_set(
            db.conn(),
            &SetDraft {
                workout_id: None,
                exercise_id: ex,
                weight_kg: None,
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
                reps: 10,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
    }

    #[test]
    fn manual_intensity_is_locked() {
        let (db, _ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        let v = set_workout_intensity(
            db.conn(),
            &SetIntensityArgs {
                workout_id: w.id.clone(),
                intensity: Intensity::Heavy,
                locked: true,
            },
        )
        .unwrap();
        assert_eq!(v.intensity, Some(Intensity::Heavy));
        assert_eq!(v.intensity_source, IntensitySource::Manual);
        assert!(v.intensity_locked);
    }

    #[test]
    fn inferred_intensity_from_avg_rir() {
        let (db, ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        for _ in 0..3 {
            add_set(
                db.conn(),
                &SetDraft {
                    workout_id: Some(w.id.clone()),
                    exercise_id: ex.clone(),
                    weight_kg: Some(100.0),
                    bands: vec![],
                    stretch_at_bottom_pct: 0.0,
                    reps: 5,
                    rir: Some(1),
                    tempo_ecc: None,
                    rest_sec: None,
                    note: None,
                },
            )
            .unwrap();
        }
        let v = workout_detail(db.conn(), &w.id).unwrap();
        assert_eq!(v.inferred_intensity, Some(Intensity::Heavy));
    }

    #[test]
    fn list_workouts_filter_and_volume() {
        let (db, ex) = setup();
        let w1 = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w1.id.clone()),
                exercise_id: ex.clone(),
                weight_kg: Some(50.0),
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
                reps: 10,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
        set_workout_intensity(
            db.conn(),
            &SetIntensityArgs {
                workout_id: w1.id.clone(),
                intensity: Intensity::Light,
                locked: true,
            },
        )
        .unwrap();
        let _w2 = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();

        let all = list_workouts(db.conn(), &WorkoutFilter::default()).unwrap();
        assert_eq!(all.len(), 2);
        let light = list_workouts(
            db.conn(),
            &WorkoutFilter {
                intensity: Some(Intensity::Light),
                limit: None,
                offset: None,
            },
        )
        .unwrap();
        assert_eq!(light.len(), 1);
        assert!((light[0].volume_kg - 500.0).abs() < 1e-9);
    }

    /// locked=false — the label is manual, but automation may still overwrite it.
    #[test]
    fn intensity_locked_flag_respected() {
        let (db, _ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        let v = set_workout_intensity(
            db.conn(),
            &SetIntensityArgs {
                workout_id: w.id.clone(),
                intensity: Intensity::Light,
                locked: false,
            },
        )
        .unwrap();
        assert_eq!(v.intensity, Some(Intensity::Light));
        assert_eq!(v.intensity_source, IntensitySource::Manual);
        assert!(!v.intensity_locked);
    }

    #[test]
    fn double_finish_is_error() {
        let (db, _ex) = setup();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        let args = FinishWorkoutArgs {
            workout_id: w.id.clone(),
            note: None,
        };
        finish_workout(db.conn(), &args).unwrap();
        let e = finish_workout(db.conn(), &args).unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
    }

    #[test]
    fn finish_discard_missing_workout_is_error() {
        let db = crate::Database::open_in_memory().unwrap();
        let e = finish_workout(
            db.conn(),
            &FinishWorkoutArgs {
                workout_id: "nope".into(),
                note: None,
            },
        )
        .unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
        let e = discard_workout(db.conn(), "nope").unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
    }

    #[test]
    fn started_at_validated_and_normalized_to_utc() {
        let db = crate::Database::open_in_memory().unwrap();
        // garbage — an error
        let e = start_workout(
            db.conn(),
            &StartWorkoutArgs {
                started_at: Some("не дата".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::Invalid(_))
        ));
        // offset +03:00 → normalized to UTC
        let w = start_workout(
            db.conn(),
            &StartWorkoutArgs {
                started_at: Some("2026-02-14T10:00:00+03:00".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            w.started_at.starts_with("2026-02-14T07:00:00"),
            "got {}",
            w.started_at
        );
    }

    #[test]
    fn add_set_failure_writes_nothing() {
        let (db, ex) = setup();
        // the band is not in the inventory — computation fails, nothing must be inserted
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        let e = add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id),
                exercise_id: ex,
                weight_kg: None,
                bands: vec![BandSel {
                    band_id: "ghost".into(),
                    stretch_pct: 50.0,
                }],
                stretch_at_bottom_pct: 0.0,
                reps: 5,
                rir: None,
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap_err();
        assert!(matches!(
            e,
            crate::DbError::Core(bandlog_core::Error::BandNotFound(_))
        ));
        let active = get_active_workout(db.conn()).unwrap().unwrap();
        assert!(active.sets.is_empty());
    }

    /// Mutations on a missing id must be errors, not silent successes
    /// (review item C1): before this, delete_set "succeeded" and
    /// set_workout_intensity failed with a raw "query returned no rows".
    #[test]
    fn mutations_on_missing_ids_are_errors() {
        let (db, _ex) = setup();
        let err = delete_set(db.conn(), "no-such-set").unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
        let err = set_workout_intensity(
            db.conn(),
            &SetIntensityArgs {
                workout_id: "no-such-workout".into(),
                intensity: Intensity::Heavy,
                locked: true,
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, crate::DbError::Core(bandlog_core::Error::Invalid(_))),
            "{err:?}"
        );
    }

    /// History pagination: limit/offset page through the list newest-first
    /// (the "Загрузить ещё" button relies on this).
    #[test]
    fn list_workouts_paginates() {
        let (db, _ex) = setup();
        for _ in 0..3 {
            start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        }
        let page1 = list_workouts(
            db.conn(),
            &WorkoutFilter {
                limit: Some(2),
                offset: None,
                ..WorkoutFilter::default()
            },
        )
        .unwrap();
        assert_eq!(page1.len(), 2);
        let page2 = list_workouts(
            db.conn(),
            &WorkoutFilter {
                limit: Some(2),
                offset: Some(2),
                ..WorkoutFilter::default()
            },
        )
        .unwrap();
        assert_eq!(page2.len(), 1);
        // pages do not overlap
        assert_ne!(page1[0].id, page2[0].id);
    }
}
