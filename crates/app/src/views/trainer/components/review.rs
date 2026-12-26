//! "Exercise summary" card: the list of draft sets and the "Done" button.
//! Draft loading and finalization logic lives in `crate::views::trainer::review`.

use leptos::prelude::*;

use crate::components::set_fields::{RepStepper, SetFields};
use crate::views::trainer::review::SetEdit;

/// "Exercise summary" card: sets + the "Done" button.
#[component]
pub fn ReviewScreen(
    /// Display name of the selected exercise (from the loaded catalog).
    exercise_name: RwSignal<String>,
    edits: RwSignal<Vec<SetEdit>>,
    saving: RwSignal<bool>,
    on_done: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="card">
            <div class="row spread">
                <div>
                    <div class="muted">"Итог упражнения"</div>
                    <div class="muted small">
                        {move || exercise_name.get()}
                    </div>
                </div>
                <span class="badge">
                    {move || format!("{} подх.", edits.get().len())}
                </span>
            </div>
            <Show when=move || edits.get().is_empty()>
                <div class="muted small" style="margin-top:8px">
                    "Повторения не зафиксированы — подходов нет."
                </div>
            </Show>
            <For
                each=move || edits.get()
                key=|e: &SetEdit| e.id.clone()
                let:e
            >
                {
                    let id = e.id.clone();
                    let reps_sig = e.reps;
                    view! {
                        <div class="set-block">
                            <div class="row spread">
                                <div class="muted">"Подход"</div>
                                <button
                                    class="btn-icon"
                                    on:click=move |_| {
                                        edits.update(|v| v.retain(|x| x.id != id));
                                    }
                                >
                                    "✕"
                                </button>
                            </div>
                            // The same reps control as the set-creation form.
                            <RepStepper reps=reps_sig />
                            <SetFields
                                weight=e.weight
                                rir=e.rir
                                use_band=e.use_band
                                stretch=e.stretch
                                picked=e.picked
                            />
                        </div>
                    }
                }
            </For>
            <button
                class="btn btn-primary btn-big"
                style="margin-top:10px;width:100%"
                disabled=move || saving.get()
                on:click=move |_| on_done.run(())
            >
                {move || if saving.get() { "Сохранение…" } else { "✅ Готово" }}
            </button>
        </div>
    }
}
