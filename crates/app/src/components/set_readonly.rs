//! Read-only "card" for a logged set — mirrors the SetEditor layout so the
//! user can review reps, RIR, weight, bands with stretch and the computed
//! load without opening an editor. Shown when a set row is clicked in History.

use bandlog_core::model::SetView;
use leptos::prelude::*;

use crate::state::BandsCtx;

#[component]
pub fn SetReadOnly(set: SetView) -> impl IntoView {
    let bands_ctx: BandsCtx = use_context().expect("BandsCtx");

    // Resolve band names once (the set is immutable here, no reactivity needed).
    let band_labels: Vec<String> = set
        .bands
        .iter()
        .map(|sel| {
            let name = bands_ctx
                .get()
                .iter()
                .find(|b| b.id == sel.band_id)
                .map(|b| b.name.clone())
                .unwrap_or_else(|| sel.band_id.clone());
            format!("{name} · {:.0}%", sel.stretch_pct)
        })
        .collect();

    let weight_text = match set.weight_kg {
        Some(w) if w > 0.0 => format!("{w} кг"),
        _ => "без веса".to_string(),
    };

    let rir_text = set
        .rir
        .map(|r| {
            if r >= 3 {
                "RIR 3+".to_string()
            } else {
                format!("RIR {r}")
            }
        })
        .unwrap_or_else(|| "RIR —".to_string());

    // Cached load computed at logging time (history does not "move" on model edits).
    let load_text = if set.bands.is_empty() {
        format!("~{:.0} кг", set.peak_load_kg)
    } else {
        format!(
            "низ {:.0} кг · пик {:.0} кг",
            set.bottom_load_kg, set.peak_load_kg
        )
    };

    view! {
        <div class="set-readonly">
            <div class="row">
                <b>{format!("{} повт", set.reps)}</b>
                <span class="muted">{rir_text}</span>
                <span class="muted">{" · "}{weight_text}</span>
            </div>

            // The set is immutable here — render conditionally at build time,
            // no reactive Show needed (avoids moving the labels vector).
            // Option<View> implements IntoView (None renders nothing).
            {(!band_labels.is_empty()).then(|| view! {
                <div class="band-picker">
                    {band_labels
                        .iter()
                        .map(|label| view! { <span class="band-chip selected">{label.clone()}</span> })
                        .collect::<Vec<_>>()}
                </div>
            })}

            <div class="preview small-preview">
                {load_text} <span class="muted">" расчётно"</span>
            </div>

            {set.note.clone().map(|n| view! { <div class="muted small">{n}</div> })}
        </div>
    }
}
