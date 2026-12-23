//! Set fields: reps stepper + weight + RIR + band + stretch + live load preview.
//!
//! Reused by the "Today" editor (SetEditor) and the "Trainer" screen
//! (camera), including its exercise-summary screen. The preview calculation is
//! a local `compute()` from core (the same code as the backend), so the
//! preview number equals the DB number.

use bandlog_core::domain::load::{BandSel, Inventory, LoadInput, compute};
use bandlog_core::model::BandView;
use leptos::prelude::*;

use crate::state::BandsCtx;

const STRETCH_PRESETS: [f64; 4] = [30.0, 50.0, 70.0, 90.0];

/// Rep counter stepper (− N + повт): the shared reps control of the "Today"
/// set editor and the trainer's exercise-summary screen.
#[component]
pub fn RepStepper(reps: RwSignal<u16>) -> impl IntoView {
    view! {
        <div class="row">
            <div class="stepper">
                <button
                    class="step-btn"
                    on:click=move |_| reps.update(|v| *v = v.saturating_sub(1))
                >
                    "−"
                </button>
                <span class="step-value">{move || reps.get().to_string()}</span>
                <button
                    class="step-btn"
                    on:click=move |_| reps.update(|v| *v = (*v + 1).min(999))
                >
                    "+"
                </button>
                <span class="muted">"повт"</span>
            </div>
        </div>
    }
}

/// Load fields of a set. The owner (parent) creates the signals and reads them
/// on save; the component only edits and shows the preview.
#[component]
pub fn SetFields(
    weight: RwSignal<f64>,
    rir: RwSignal<u8>,
    use_band: RwSignal<bool>,
    stretch: RwSignal<f64>,
    picked: RwSignal<Vec<String>>,
) -> impl IntoView {
    let bands_ctx: BandsCtx = use_context().expect("BandsCtx");

    // Live computation: pure domain, zero IPC on slider movement.
    let preview = Memo::new(move |_| -> String {
        let w = weight.get();
        if !use_band.get() || picked.get().is_empty() {
            return if w > 0.0 {
                format!("{w:.0} кг")
            } else {
                "— кг".into()
            };
        }
        let inventory = Inventory::new(
            bands_ctx
                .get()
                .iter()
                .filter(|b| !b.archived)
                .map(|b| b.to_spec())
                .collect(),
        );
        let sels: Vec<BandSel> = picked
            .get()
            .iter()
            .filter_map(|id| {
                inventory.get(id)?;
                Some(BandSel {
                    band_id: id.clone(),
                    stretch_pct: stretch.get(),
                })
            })
            .collect();
        let input = LoadInput {
            weight_kg: if w > 0.0 { Some(w) } else { None },
            bands: sels,
            stretch_at_bottom_pct: 0.0,
        };
        match compute(&input, &inventory) {
            Ok(r) if r.working_load_kg > 0.0 => {
                format!(
                    "низ {:.0} кг · пик {:.0} кг",
                    r.bottom_load_kg, r.peak_load_kg
                )
            }
            Ok(r) => format!("{:.0} кг", r.peak_load_kg),
            Err(_) => "— кг".into(),
        }
    });

    let toggle_band = move |id: String| {
        picked.update(|v| {
            if let Some(pos) = v.iter().position(|x| *x == id) {
                v.remove(pos);
            } else {
                v.push(id);
            }
        });
    };

    let active_bands = move || {
        bands_ctx
            .get()
            .into_iter()
            .filter(|b| !b.archived)
            .collect::<Vec<_>>()
    };

    view! {
        // WEIGHT
        <label class="field">
            <span class="muted">"Вес, кг"</span>
            <input
                type="number"
                min="0"
                step="2.5"
                prop:value=move || weight.get().to_string()
                on:input=move |ev| {
                    if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                        weight.set(v.max(0.0));
                    }
                }
            />
        </label>

        // RIR
        //
        // The "3+" button stores the canonical value of the light bucket (4):
        // `Intensity::from_rir` classifies RIR 4+ as Light, so a "3+" set must
        // record 4, not 3 — otherwise light recovery work is permanently
        // labelled Moderate and the weekly load score is inflated.
        // `set_readonly` still renders any r >= 3 as "RIR 3+".
        <div class="rir-group">
            <span class="muted">"RIR"</span>
            {[0u8, 1, 2, 4]
                .map(|n| view! {
                    <button
                        class="rir-btn"
                        class:selected=move || rir.get() == n
                        on:click=move |_| rir.set(n)
                    >
                        {if n == 4 { "3+".to_string() } else { n.to_string() }}
                    </button>
                })
                .collect_view()}
        </div>

        // BAND
        <label class="check">
            <input
                type="checkbox"
                prop:checked=use_band
                on:change=move |ev| { use_band.set(event_target_checked(&ev)); }
            />
            <span>"Резинка"</span>
        </label>

        <Show when=move || use_band.get()>
            <div class="band-picker">
                <For
                    each=active_bands
                    key=|b: &BandView| b.id.clone()
                    let:band
                >
                    {
                        let band_id = band.id.clone();
                        let band_id_check = band_id.clone();
                        let band_name = band.name.clone();
                        let band_range = format!("{}–{} кг", band.min_kg, band.max_kg);
                        view! {
                            <button
                                class="band-chip"
                                class:selected=move || picked.get().contains(&band_id_check)
                                on:click=move |_| toggle_band(band_id.clone())
                            >
                                {band_name} " " {band_range}
                            </button>
                        }
                    }
                </For>
            </div>

            <div class="stretch">
                <label class="muted">"Растяжение: " {move || format!("{:.0}%", stretch.get())}</label>
                <input
                    type="range"
                    min="0"
                    max="120"
                    step="5"
                    prop:value=move || stretch.get().to_string()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                            stretch.set(v);
                        }
                    }
                />
                <div class="row">
                    {STRETCH_PRESETS
                        .iter()
                        .map(|p| view! {
                            <button class="chip" on:click=move |_| stretch.set(*p)>
                                {format!("{p:.0}%")}
                            </button>
                        })
                        .collect_view()}
                </div>
            </div>
        </Show>

        // LOAD PREVIEW
        <div class="preview">
            {move || preview.get()}
            <span class="muted">" расчётно"</span>
        </div>
    }
}
