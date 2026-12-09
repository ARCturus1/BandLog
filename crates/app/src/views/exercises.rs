//! Упражнения: каталог + свои, с тегом equipment.

use bandlog_core::model::{Equipment, ExerciseDraft, ExerciseView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::ipc;

fn equipment_label(e: Equipment) -> &'static str {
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

const EQUIPMENTS: [Equipment; 8] = [
    Equipment::Barbell,
    Equipment::Dumbbell,
    Equipment::Kettlebell,
    Equipment::Bodyweight,
    Equipment::Band,
    Equipment::Cable,
    Equipment::Machine,
    Equipment::Mixed,
];

#[component]
pub fn ExercisesView() -> impl IntoView {
    let (exercises, set_exercises) = signal(Vec::<ExerciseView>::new());
    let (form_open, set_form_open) = signal(false);
    let (name, set_name) = signal(String::new());
    let (muscle, set_muscle) = signal(String::new());
    let (equipment, set_equipment) = signal(Equipment::Mixed);
    let (error, set_error) = signal(String::new());

    let load = {
        move || {
            spawn_local(async move {
                if let Ok(list) = ipc::get::<Vec<ExerciseView>>("list_exercises").await {
                    set_exercises.set(list);
                }
            });
        }
    };
    Effect::new(move |_| load());

    let save = move |_| {
        if name.get().trim().is_empty() {
            set_error.set("Укажите название".into());
            return;
        }
        let draft = ExerciseDraft {
            id: None,
            name: name.get().trim().to_string(),
            muscle_group: (!muscle.get().trim().is_empty())
                .then(|| muscle.get().trim().to_string()),
            equipment: equipment.get(),
        };
        let load = load;
        spawn_local(async move {
            match ipc::call::<_, ExerciseView>(
                "save_exercise",
                &serde_json::json!({ "draft": draft }),
            )
            .await
            {
                Ok(_) => {
                    set_form_open.set(false);
                    set_name.set(String::new());
                    set_muscle.set(String::new());
                    load();
                }
                Err(e) => set_error.set(e),
            }
        });
    };

    view! {
        <div class="view">
            <div class="row spread">
                <h2>"Упражнения"</h2>
                <button class="btn btn-primary" on:click=move |_| {
                    set_error.set(String::new());
                    set_form_open.set(true);
                }>"＋ Своё"</button>
            </div>

            <Show when=move || form_open.get()>
                <div class="card">
                    <h3>"Новое упражнение"</h3>
                    <label class="field">
                        <span class="muted">"Название"</span>
                        <input type="text" prop:value=name on:input=move |ev| set_name.set(event_target_value(&ev)) />
                    </label>
                    <label class="field">
                        <span class="muted">"Группа мышц (необязательно)"</span>
                        <input type="text" prop:value=muscle on:input=move |ev| set_muscle.set(event_target_value(&ev)) />
                    </label>
                    <label class="field">
                        <span class="muted">"Снаряд"</span>
                        <select prop:value=move || format!("{:?}", equipment.get())
                            on:change=move |ev| {
                                let v = event_target_value(&ev);
                                if let Some(e) = EQUIPMENTS.iter().find(|e| format!("{e:?}") == v) {
                                    set_equipment.set(*e);
                                }
                            }>
                            <For
                                each=move || EQUIPMENTS.to_vec()
                                key=|e: &Equipment| format!("{e:?}")
                                let:e
                            >
                                <option value={format!("{e:?}")}>{equipment_label(e)}</option>
                            </For>
                        </select>
                    </label>
                    <Show when=move || !error.get().is_empty()>
                        <div class="error">{move || error.get()}</div>
                    </Show>
                    <div class="row">
                        <button class="btn btn-primary" on:click=save>"Сохранить"</button>
                        <button class="btn btn-ghost" on:click=move |_| set_form_open.set(false)>"Отмена"</button>
                    </div>
                </div>
            </Show>

            <div class="card">
                <For
                    each=move || exercises.get()
                    key=|e: &ExerciseView| e.id.clone()
                    let:ex
                >
                    <div class="ex-row">
                        <span>{ex.name.clone()}</span>
                        <span class="muted small">
                            {ex.muscle_group.clone().unwrap_or_default()}
                            " · " {equipment_label(ex.equipment)}
                            {if ex.is_custom { " · своё" } else { "" }}
                        </span>
                    </div>
                </For>
            </div>
        </div>
    }
}
