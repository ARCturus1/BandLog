//! Exercises: catalog + custom, tagged with equipment.

use bandlog_core::model::{Equipment, ExerciseDraft, ExerciseView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::confirm_modal::ConfirmModal;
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
    // custom exercise deletion: id in the confirmation modal + error
    let (pending_del, set_pending_del) = signal(Option::<String>::None);
    let (del_error, set_del_error) = signal(String::new());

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

    // Delete a custom exercise — from the confirmation modal.
    let confirm_delete = move || {
        let Some(id) = pending_del.get() else {
            return;
        };
        let load = load;
        spawn_local(async move {
            match ipc::call::<_, ()>("delete_exercise", &serde_json::json!({ "exerciseId": id }))
                .await
            {
                Ok(()) => {
                    set_del_error.set(String::new());
                    load();
                }
                Err(e) => set_del_error.set(e),
            }
        });
    };

    // modal text — includes the exercise name
    let del_message = Memo::new(move |_| {
        let id = pending_del.get();
        let name = exercises
            .get()
            .iter()
            .find(|e| Some(&e.id) == id.as_ref())
            .map(|e| e.name.clone())
            .unwrap_or_default();
        format!("Удалить упражнение «{name}»?")
    });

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
                <Show when=move || !del_error.get().is_empty()>
                    <div class="error">{move || del_error.get()}</div>
                </Show>
                <For
                    each=move || exercises.get()
                    key=|e: &ExerciseView| e.id.clone()
                    let:ex
                >
                    <div class="ex-row">
                        <span>{ex.name.clone()}</span>
                        <span class="row">
                            <span class="muted small">
                                {ex.muscle_group.clone().unwrap_or_default()}
                                " · " {equipment_label(ex.equipment)}
                                {if ex.is_custom { " · своё" } else { "" }}
                            </span>
                            <Show when=move || ex.is_custom>
                                {
                                    let ex_id = ex.id.clone();
                                    view! {
                                        <button
                                            class="btn-icon"
                                            title="Удалить упражнение"
                                            on:click=move |ev| {
                                                ev.stop_propagation();
                                                set_del_error.set(String::new());
                                                set_pending_del.set(Some(ex_id.clone()));
                                            }
                                        >"✕"</button>
                                    }
                                }
                            </Show>
                        </span>
                    </div>
                </For>
            </div>

            <Show when=move || pending_del.get().is_some()>
                <ConfirmModal
                    message=view! { <span>{move || del_message.get()}</span> }.into_any()
                    on_confirm=Callback::new(move |_| {
                        // confirm_delete() reads pending_del synchronously,
                        // so clear the signal AFTER the call.
                        confirm_delete();
                        set_pending_del.set(None);
                    })
                    on_cancel=Callback::new(move |_| set_pending_del.set(None))
                />
            </Show>
        </div>
    }
}
