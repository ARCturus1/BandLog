//! One logged set row in the Today view: reps, weight/bands summary, RIR,
//! cached load badge and a delete button. Extracted from views/today.

use bandlog_core::model::SetView;
use leptos::prelude::*;

#[component]
pub fn SetRow(set: SetView, on_delete: Callback<String>) -> impl IntoView {
    let load_text = move || {
        if set.bands.is_empty() {
            format!("{} кг", set.weight_kg.unwrap_or(0.0))
        } else {
            format!("+ резинки ×{}", set.bands.len())
        }
    };
    view! {
        <div class="set-row">
            <span class="set-idx">{set.idx}</span>
            <span class="set-main">
                <b>{format!("{} повт", set.reps)}</b>
                <span class="muted small">" " {load_text()}</span>
                <Show when=move || set.rir.is_some()>
                    <span class="muted small">{move || format!(" RIR {}", set.rir.unwrap_or(0))}</span>
                </Show>
            </span>
            <span class="load-badge">~{format!("{:.0}", set.peak_load_kg)} кг*</span>
            <button class="btn-icon" title="Удалить" on:click=move |_| on_delete.run(set.id.clone())>"✕"</button>
        </div>
    }
}
