//! Быстрый лог подхода: повторения → поля нагрузки (вес/RIR/резинка/растяжение)
//! → сохранение. Поля нагрузки вынесены в общий [`SetFields`] (тот же UI и тот
//! же расчёт превью, что и в трене). Расчёт — локальный `compute()` из core.

use bandlog_core::domain::load::BandSel;
use bandlog_core::model::{SetDraft, SetView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::set_fields::SetFields;
use crate::ipc;

#[component]
pub fn SetEditor(
    exercise_id: String,
    /// Last set of this exercise — weight, RIR and bands (incl. stretch)
    /// are prefilled from the previous set of the same exercise.
    last_set: Option<SetView>,
    /// Вызывается после успешного сохранения («данные изменились»).
    on_changed: Callback<()>,
) -> impl IntoView {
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
    let weight = RwSignal::new(last_weight.unwrap_or(0.0));
    let rir = RwSignal::new(last_rir.unwrap_or(2));
    let use_band = RwSignal::new(!last_band_ids.is_empty());
    let stretch = RwSignal::new(last_stretch);
    let picked = RwSignal::new(last_band_ids); // band_id
    let (saving, set_saving) = signal(false);
    let (error, set_error) = signal(String::new());

    let submit = move |_| {
        if saving.get() {
            return;
        }
        set_saving.set(true);
        set_error.set(String::new());
        let w = weight.get();
        let draft = SetDraft {
            workout_id: None,
            exercise_id: exercise_id.clone(),
            weight_kg: if w > 0.0 { Some(w) } else { None },
            bands: if use_band.get() {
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

    view! {
        <section class="card set-editor">
            // REP
            <div class="row">
                <div class="stepper">
                    <button class="step-btn" on:click=move |_| set_reps.update(|v| *v = v.saturating_sub(1))>"−"</button>
                    <span class="step-value">{move || reps.get().to_string()}</span>
                    <button class="step-btn" on:click=move |_| set_reps.update(|v| *v = (*v + 1).min(999))>"+"</button>
                    <span class="muted">"повт"</span>
                </div>
            </div>

            // ВЕС / RIR / РЕЗИНКА / РАСТЯЖЕНИЕ / ПРЕВЬЮ — общий компонент
            <SetFields weight=weight rir=rir use_band=use_band stretch=stretch picked=picked />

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
