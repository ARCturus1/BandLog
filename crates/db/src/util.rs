//! Helper functions for the repositories.

use bandlog_core::model::{BandView, SetView};
use rusqlite::{Connection, Result as SqlResult, Row};

use crate::Result;

/// Inventory built only from the bands mentioned in the set.
///
/// Computing one set used to load the whole inventory with a table scan and
/// a json calibration aggregate per band, although only 1-3 rows are needed.
/// A missing id does not end up in the inventory, so `compute` still
/// returns `BandNotFound` — the error semantics do not change.
pub fn build_inventory_for(
    conn: &Connection,
    bands: &[bandlog_core::domain::load::BandSel],
) -> Result<bandlog_core::domain::load::Inventory> {
    // Unique ids, order does not matter (HashMap inside Inventory).
    let mut ids: Vec<String> = Vec::new();
    for sel in bands {
        if !ids.contains(&sel.band_id) {
            ids.push(sel.band_id.clone());
        }
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let views = crate::repo::bands::bands_by_ids(conn, &refs)?;
    Ok(bandlog_core::domain::load::Inventory::new(
        views.iter().map(BandView::to_spec).collect(),
    ))
}

pub fn parse_bands_json(json: &str) -> Vec<bandlog_core::domain::load::BandSel> {
    match serde_json::from_str(json) {
        Ok(v) => v,
        Err(e) => {
            // Corruption must be diagnosable: a broken row used to degrade to
            // "no bands" (undercounted tonnage/load) with no trace at all.
            // Graceful degradation stays — one corrupt row must not break the
            // whole list — but it is now reported on stderr (logcat on Android).
            eprintln!("db: повреждённый bands_json ({e}): {json}");
            Vec::new()
        }
    }
}

pub fn row_to_bool(v: i64) -> bool {
    v != 0
}

pub fn row_opt_str(row: &Row, idx: usize) -> SqlResult<Option<String>> {
    row.get::<_, Option<String>>(idx)
}

/// SetView from a set_entry row (with the joined exercise.name), cols:
/// id, workout_id, exercise_id, exercise_name, idx, weight_kg,
/// bands_json, stretch_at_bottom_pct, reps, rir, tempo_ecc, rest_sec,
/// working_load_kg, peak_load_kg, bottom_load_kg, note
pub fn row_to_set_view(row: &Row) -> SqlResult<SetView> {
    let bands_json: String = row.get(6)?;
    Ok(SetView {
        id: row.get(0)?,
        workout_id: row.get(1)?,
        exercise_id: row.get(2)?,
        exercise_name: row.get(3)?,
        idx: row.get(4)?,
        weight_kg: row.get(5)?,
        bands: parse_bands_json(&bands_json),
        stretch_at_bottom_pct: row.get(7)?,
        reps: row.get::<_, i64>(8)? as u16,
        rir: row.get(9)?,
        tempo_ecc: row.get(10)?,
        rest_sec: row.get::<_, Option<i64>>(11)?.map(|v| v as u16),
        working_load_kg: row.get(12)?,
        peak_load_kg: row.get(13)?,
        bottom_load_kg: row.get(14)?,
        note: row.get(15)?,
    })
}

pub const SET_COLUMNS: &str = "set_entry.id, set_entry.workout_id, set_entry.exercise_id, \
     exercise.name, set_entry.idx, set_entry.weight_kg, set_entry.bands_json, \
     set_entry.stretch_at_bottom_pct, set_entry.reps, set_entry.rir, set_entry.tempo_ecc, \
     set_entry.rest_sec, set_entry.working_load_kg, set_entry.peak_load_kg, \
     set_entry.bottom_load_kg, set_entry.note";

/// SELECT set_entry ... JOIN exercise, by workout_id, sorted.
pub fn sets_for_workout(conn: &Connection, workout_id: &str) -> Result<Vec<SetView>> {
    let sql = format!(
        "SELECT {SET_COLUMNS} FROM set_entry \
         JOIN exercise ON exercise.id = set_entry.exercise_id \
         WHERE set_entry.workout_id = ?1 \
         ORDER BY set_entry.idx, set_entry.rowid"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([workout_id], row_to_set_view)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}
