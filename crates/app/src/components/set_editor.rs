//! Быстрый лог подхода: reps → RIR → резинка → ползунок растяжения
//! → живое превью «~N кг». Расчёт — локальный compute() из core:
//! ноль IPC на движение ползунка, цифра в превью = цифра в БД.

use bandlog_core::domain::load::{BandSel, Inventory, LoadInput, compute};
use bandlog_core::model::{BandView, SetDraft, SetView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::ipc;
use crate::state::BandsCtx;

const STRETCH_PRESETS: [f64; 4] = [30.0, 50.0, 70.0, 90.0];

#[component]
pub fn SetEditor(
    exercise_id: String,
    /// Last set of this exercise — weight, RIR and bands (incl. stretch)
    /// are prefilled from the previous set of the same exercise.
    last_set: Option<SetView>,
    /// Вызывается после успешного сохранения (и после отмены — со значением false в Props нет;
    /// здесь просто колбэк «данные изменились»).
    on_changed: Callback<()>,
) -> impl IntoView {
    let bands_ctx: BandsCtx = use_context().expect("BandsCtx");

    let last_weight = last_set.as_ref().and_then(|s| s.weight_kg);
    let last_rir = last_set.as_ref().and_then(|s| s.rir);
    // Bands and stretch are inherited from the previous set of the same exercise.
    let last_band_ids: Vec<String> = last_set
        .as_ref()
        .map(|s| s.bands.iter().map(|b| b.band_id.clone()).collect())
        .unwrap_or_default();
    let last_stretch = last_set
        .as_ref()
        .and_then(|s| s.bands.first().map(|b| b.stretch_pct))
        .unwrap_or(60.0);

    // --- состояние подхода ---
    let (reps, set_reps) = signal(10u16);
    let (rir, set_rir) = signal(last_rir.unwrap_or(2));
    let (weight, set_weight) = signal(last_weight.unwrap_or(0.0));
    let (use_band, set_use_band) = signal(!last_band_ids.is_empty());
    let (stretch, set_stretch) = signal(last_stretch);
    let (picked, set_picked) = signal(last_band_ids); // band_id
    let (saving, set_saving) = signal(false);
    let (error, set_error) = signal(String::new());

    // --- ЖИВОЙ РАСЧЁТ: чистый домен, тот же код, что и на бэкенде ---
    let preview = Memo::new(move |_| -> String {
        let use_band = use_band.get();
        let w = weight.get();
        if !use_band || picked.get().is_empty() {
            if w > 0.0 {
                return format!("{w:.0} кг");
            }
            return "— кг".into();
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
        set_picked.update(|v| {
            if let Some(pos) = v.iter().position(|x| *x == id) {
                v.remove(pos);
            } else {
                v.push(id);
            }
        });
    };

    let submit = move |_| {
        if saving.get() {
            return;
        }
        set_saving.set(true);
        set_error.set(String::new());
        let use_band = use_band.get();
        let draft = SetDraft {
            workout_id: None,
            exercise_id: exercise_id.clone(),
            weight_kg: if weight.get() > 0.0 {
                Some(weight.get())
            } else {
                None
            },
            bands: if use_band {
                picked
                    .get()
                    .iter()
                    .map(|id| BandSel {
                        band_id: id.clone(),
                        stretch_pct: stretch.get(),
                    })
                    .collect()
            } else {
                vec![]
            },
            stretch_at_bottom_pct: 0.0,
            reps: reps.get(),
            rir: Some(rir.get()),
            tempo_ecc: None,
            rest_sec: None,
            note: None,
        };
        let on_changed = on_changed;
        spawn_local(async move {
            match ipc::call::<_, SetView>("add_set", &serde_json::json!({ "draft": draft })).await {
                Ok(_) => {
                    set_saving.set(false);
                    on_changed.run(());
                }
                Err(e) => {
                    set_saving.set(false);
                    set_error.set(e);
                }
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
        <section class="card set-editor">
            // REP / RIR
            <div class="row">
                <div class="stepper">
                    <button class="step-btn" on:click=move |_| set_reps.update(|v| *v = v.saturating_sub(1))>"−"</button>
                    <span class="step-value">{move || reps.get().to_string()}</span>
                    <button class="step-btn" on:click=move |_| set_reps.update(|v| *v = (*v + 1).min(999))>"+"</button>
                    <span class="muted">"повт"</span>
                </div>
                <div class="rir-group">
                    <span class="muted">"RIR"</span>
                    {[0u8, 1, 2, 3].map(|n| view! {
                        <button
                            class="rir-btn"
                            class:selected=move || rir.get() == n
                            on:click=move |_| set_rir.set(n)
                        >
                            {if n == 3 { "3+".to_string() } else { n.to_string() }}
                        </button>
                    }).collect_view()}
                </div>
            </div>

            // ВЕС
            <label class="field">
                <span class="muted">"Вес, кг"</span>
                <input type="number" min="0" step="2.5" prop:value=move || weight.get().to_string()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f64>() { set_weight.set(v.max(0.0)); }
                    } />
            </label>

            // РЕЗИНКА
            <label class="check">
                <input type="checkbox" prop:checked=use_band on:change=move |ev| {
                    set_use_band.set(event_target_checked(&ev));
                } />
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
                    <input type="range" min="0" max="120" step="5"
                        prop:value=move || stretch.get().to_string()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f64>() { set_stretch.set(v); }
                        } />
                    <div class="row">
                        {STRETCH_PRESETS.iter().map(|p| view! {
                            <button class="chip" on:click=move |_| set_stretch.set(*p)>
                                {format!("{p:.0}%")}
                            </button>
                        }).collect_view()}
                    </div>
                </div>
            </Show>

            // ПРЕВЬЮ НАГРУЗКИ
            <div class="preview">
                {move || preview.get()}
                <span class="muted">" расчётно"</span>
            </div>

            <Show when=move || !error.get().is_empty()>
                <div class="error">{move || error.get()}</div>
            </Show>

            <button
                class="btn btn-primary btn-big"
                disabled=move || saving.get()
                on:click=submit
            >
                {move || if saving.get() { "Сохранение…" } else { "Добавить подход" }.to_string()}
            </button>
        </section>
    }
}
