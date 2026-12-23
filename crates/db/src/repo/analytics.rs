//! Aggregates for the dashboard and the exercise progression.

use bandlog_core::model::{DashboardView, ExerciseBest, HistoryPoint, WeeklyBalance};
use rusqlite::Connection;

use crate::Result;
use crate::repo::workouts::intensity_to_str;
use bandlog_core::domain::intensity::Intensity;

/// Dashboard for the last `range_days` days.
///
/// Dates are compared via `datetime(...)`: SQLite converts offset strings
/// to UTC, so a local `started_at` (+03:00 etc.) does not drift at the boundaries.
///
/// Every aggregate counts FINISHED workouts only: the cards and the weekly
/// bars must add up (review item C1) — an in-progress session is not yet
/// part of the history analytics.
pub fn dashboard(conn: &Connection, range_days: i64) -> Result<DashboardView> {
    let since = format!("-{range_days} days");

    // Scalar aggregates in one pass: this used to be four independent
    // subqueries (COUNT(workout), COUNT(set_entry), SUM, AVG), each with its own
    // scan of workout/set_entry.
    let (workouts_count, sets_count, total_volume_kg, avg_rir): (i64, i64, f64, Option<f64>) = conn
        .query_row(
            "SELECT \
           (SELECT COUNT(*) FROM workout WHERE finished_at IS NOT NULL \
             AND datetime(started_at) >= datetime('now', ?1)), \
           COUNT(s.id), COALESCE(SUM(s.peak_load_kg * s.reps), 0), AVG(s.rir) \
           FROM set_entry s JOIN workout w ON w.id = s.workout_id \
           WHERE w.finished_at IS NOT NULL AND datetime(w.started_at) >= datetime('now', ?1)",
            [&since],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;

    // Best e1RM per exercise over the period. The formula itself lives in
    // `bandlog_core::stats::e1rm` (single source of truth, covered by tests):
    // the SQL only collects the raw (peak load, reps) of finished sets and
    // the per-exercise best is computed in Rust. The window is small (a few
    // hundred sets at most), so the extra rows are cheap.
    let mut stmt = conn.prepare(
        "SELECT s.exercise_id, e.name, s.peak_load_kg, s.reps \
         FROM set_entry s JOIN exercise e ON e.id = s.exercise_id \
         JOIN workout w ON w.id = s.workout_id \
         WHERE w.finished_at IS NOT NULL AND datetime(w.started_at) >= datetime('now', ?1)",
    )?;
    let rows = stmt
        .query_map([&since], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, i64>(3)? as u16,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut best: std::collections::HashMap<String, (String, f64)> =
        std::collections::HashMap::new();
    for (exercise_id, name, peak, reps) in rows {
        let value = bandlog_core::stats::e1rm(peak, reps);
        match best.get_mut(&exercise_id) {
            Some(entry) => {
                if value > entry.1 {
                    entry.1 = value;
                }
            }
            None => {
                best.insert(exercise_id, (name, value));
            }
        }
    }
    let mut e1rm_top: Vec<ExerciseBest> = best
        .into_iter()
        .map(
            |(exercise_id, (exercise_name, best_e1rm_kg))| ExerciseBest {
                exercise_id,
                exercise_name,
                best_e1rm_kg,
            },
        )
        .collect();
    e1rm_top.sort_by(|a, b| b.best_e1rm_kg.total_cmp(&a.best_e1rm_kg));
    e1rm_top.truncate(5);

    // Weekly intensity balance. %G-W%V is the ISO week (ISO year,
    // week starting Monday), as promised by WeeklyBalance.week.
    let mut stmt = conn.prepare(
        "SELECT strftime('%G-W%V', started_at) AS week, \
         SUM(CASE WHEN intensity = 'heavy' THEN 1 ELSE 0 END), \
         SUM(CASE WHEN intensity = 'moderate' THEN 1 ELSE 0 END), \
         SUM(CASE WHEN intensity = 'light' THEN 1 ELSE 0 END) \
         FROM workout \
         WHERE finished_at IS NOT NULL AND datetime(started_at) >= datetime('now', ?1) \
         GROUP BY week ORDER BY week",
    )?;
    let weekly = stmt
        .query_map([&since], |row| {
            let heavy: i64 = row.get(1)?;
            let moderate: i64 = row.get(2)?;
            let light: i64 = row.get(3)?;
            Ok(WeeklyBalance {
                week: row.get(0)?,
                load_score: heavy as f64 * Intensity::Heavy.load_factor()
                    + moderate as f64 * Intensity::Moderate.load_factor()
                    + light as f64 * Intensity::Light.load_factor(),
                heavy,
                moderate,
                light,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    Ok(DashboardView {
        range_days,
        workouts_count,
        sets_count,
        total_volume_kg,
        avg_rir,
        e1rm_top,
        weekly,
    })
}

/// Exercise set history: peak load + stretch, newest first.
pub fn exercise_history(
    conn: &Connection,
    exercise_id: &str,
    limit: u32,
) -> Result<Vec<HistoryPoint>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, w.started_at, s.reps, s.rir, s.peak_load_kg, s.bands_json \
         FROM set_entry s JOIN workout w ON w.id = s.workout_id \
         WHERE s.exercise_id = ?1 \
         ORDER BY w.started_at DESC, s.rowid DESC LIMIT ?2",
    )?;
    let rows = stmt
        .query_map((exercise_id, limit), |row| {
            let bands_json: String = row.get(5)?;
            let bands = crate::util::parse_bands_json(&bands_json);
            let max_stretch_pct = bands.iter().map(|b| b.stretch_pct).fold(0.0, f64::max);
            Ok(HistoryPoint {
                set_id: row.get(0)?,
                started_at: row.get(1)?,
                reps: row.get::<_, i64>(2)? as u16,
                rir: row.get(3)?,
                peak_load_kg: row.get(4)?,
                max_stretch_pct,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Sessions with the given intensity — for the history filter.
pub fn workouts_by_intensity(conn: &Connection, intensity: Intensity) -> Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT id FROM workout WHERE intensity = ?1 ORDER BY started_at DESC")?;
    let rows = stmt
        .query_map([intensity_to_str(intensity)], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::repo::workouts::*;
    use bandlog_core::model::*;

    /// The dashboard aggregates FINISHED workouts only: the cards must add up
    /// with the weekly bars (review item C1). An in-progress session — even
    /// one that already has sets — is not yet part of the analytics.
    #[test]
    fn dashboard_counts_finished_workouts_only() {
        let db = crate::Database::open_in_memory().unwrap();
        let w1 = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        for _ in 0..3 {
            add_set(
                db.conn(),
                &SetDraft {
                    workout_id: Some(w1.id.clone()),
                    exercise_id: "ex-bench".into(),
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
        finish_workout(
            db.conn(),
            &FinishWorkoutArgs {
                workout_id: w1.id.clone(),
                note: None,
            },
        )
        .unwrap();
        // A second workout still in progress, with one set: excluded entirely.
        let w2 = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w2.id),
                exercise_id: "ex-bench".into(),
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

        let d = dashboard(db.conn(), 30).unwrap();
        assert_eq!(
            d.workouts_count, 1,
            "считается только завершённая тренировка"
        );
        assert_eq!(
            d.sets_count, 3,
            "подходы незавершённой тренировки не учитываются"
        );
        assert!((d.total_volume_kg - 1500.0).abs() < 1e-9);
        assert_eq!(d.avg_rir, Some(1.0));
    }

    #[test]
    fn dashboard_counts_volume_and_weekly() {
        let db = crate::Database::open_in_memory().unwrap();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id.clone()),
                exercise_id: "ex-bench".into(),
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
        finish_workout(
            db.conn(),
            &FinishWorkoutArgs {
                workout_id: w.id,
                note: None,
            },
        )
        .unwrap();
        set_workout_intensity(
            db.conn(),
            &SetIntensityArgs {
                workout_id: db
                    .conn()
                    .query_row("SELECT id FROM workout", [], |r| r.get(0))
                    .unwrap(),
                intensity: Intensity::Heavy,
                locked: true,
            },
        )
        .unwrap();

        let d = dashboard(db.conn(), 30).unwrap();
        assert_eq!(d.workouts_count, 1);
        assert_eq!(d.sets_count, 1);
        assert!((d.total_volume_kg - 500.0).abs() < 1e-9);
        assert_eq!(d.avg_rir, Some(1.0));
        assert!(!d.weekly.is_empty());
        assert_eq!(d.weekly[0].heavy, 1);
        assert!((d.weekly[0].load_score - 1.0).abs() < 1e-9);
        assert_eq!(d.e1rm_top.len(), 1);
        // e1RM = 100 * (1 + 5/30) ≈ 116.67
        assert!((d.e1rm_top[0].best_e1rm_kg - 116.667).abs() < 0.01);
    }

    /// ISO week (%G-W%V) + offset normalization: SQLite converts
    /// timezone strings to UTC before strftime.
    #[test]
    fn weekly_uses_iso_week_and_normalizes_offset() {
        let db = crate::Database::open_in_memory().unwrap();
        // 2026-02-16 is a Monday of ISO week 2026-W08
        db.conn()
            .execute(
                "INSERT INTO workout (id, started_at, finished_at, intensity) \
                 VALUES ('w-iso', '2026-02-16T00:00:00Z', '2026-02-16T01:00:00Z', 'heavy')",
                [],
            )
            .unwrap();
        // 2026-02-16T02:00+03:00 = 2026-02-15T23:00Z — a Sunday, week 2026-W07
        db.conn()
            .execute(
                "INSERT INTO workout (id, started_at, finished_at, intensity) \
                 VALUES ('w-off', '2026-02-16T02:00:00+03:00', '2026-02-16T03:00:00Z', 'light')",
                [],
            )
            .unwrap();

        let d = dashboard(db.conn(), 100_000).unwrap();
        let weeks: Vec<&str> = d.weekly.iter().map(|w| w.week.as_str()).collect();
        assert!(weeks.contains(&"2026-W08"), "got {weeks:?}");
        assert!(weeks.contains(&"2026-W07"), "got {weeks:?}");
    }

    #[test]
    fn exercise_history_returns_points() {
        let db = crate::Database::open_in_memory().unwrap();
        // band b1 must exist — add_set computes the load server-side
        crate::repo::bands::save_band(
            db.conn(),
            &bandlog_core::model::BandDraft {
                id: Some("b1".into()),
                name: "b1".into(),
                color: None,
                length_mm: None,
                min_kg: 5.0,
                max_kg: 15.0,
                max_stretch: 1.0,
                notes: None,
            },
        )
        .unwrap();
        let w = start_workout(db.conn(), &StartWorkoutArgs::default()).unwrap();
        add_set(
            db.conn(),
            &SetDraft {
                workout_id: Some(w.id),
                exercise_id: "ex-bench".into(),
                weight_kg: None,
                bands: vec![
                    bandlog_core::domain::load::BandSel {
                        band_id: "b1".into(),
                        stretch_pct: 70.0,
                    },
                    bandlog_core::domain::load::BandSel {
                        band_id: "b1".into(),
                        stretch_pct: 40.0,
                    },
                ],
                stretch_at_bottom_pct: 0.0,
                reps: 12,
                rir: Some(2),
                tempo_ecc: None,
                rest_sec: None,
                note: None,
            },
        )
        .unwrap();
        let h = exercise_history(db.conn(), "ex-bench", 10).unwrap();
        assert_eq!(h.len(), 1);
        assert!((h[0].max_stretch_pct - 70.0).abs() < 1e-9);
    }
}
