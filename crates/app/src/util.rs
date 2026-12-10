//! Shared UI helpers used across views.

use bandlog_core::model::Equipment;

/// Human-readable equipment label (Russian UI strings).
pub fn equipment_label(e: Equipment) -> &'static str {
    match e {
        Equipment::Barbell => "штанга",
        Equipment::Dumbbell => "гантели",
        Equipment::Kettlebell => "гиря",
        Equipment::Bodyweight => "вес тела",
        Equipment::Band => "резинка",
        Equipment::Cable => "блок",
        Equipment::Machine => "тренажёр",
        Equipment::Mixed => "гибрид",
    }
}

/// Format an RFC3339 timestamp as a local-time date string (DD.MM.YYYY HH:MM).
pub fn fmt_date(rfc3339: &str) -> String {
    // Timestamps are stored in UTC; parse via JS Date so the components
    // are rendered in the device's LOCAL timezone.
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(rfc3339));
    if d.get_time().is_nan() {
        // Fallback for a string without timezone / invalid format.
        if rfc3339.len() >= 16 {
            let day = &rfc3339[8..10];
            let m = &rfc3339[5..7];
            let y = &rfc3339[0..4];
            let hh = &rfc3339[11..13];
            let mm = &rfc3339[14..16];
            return format!("{day}.{m}.{y} {hh}:{mm}");
        }
        return rfc3339.to_string();
    }
    format!(
        "{:02}.{:02}.{:04} {:02}:{:02}",
        d.get_date(),
        d.get_month() + 1,
        d.get_full_year(),
        d.get_hours(),
        d.get_minutes()
    )
}
