//! Today / active session: start-finish, intensity, set logging.
//! Everything lives in one component — no prop-passing of signals.

use bandlog_core::domain::intensity::Intensity;
use bandlog_core::model::{
    ExerciseView, FinishWorkoutArgs, SetIntensityArgs, SetView, StartWorkoutArgs, WorkoutView,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::components::confirm_modal::ConfirmModal;
use crate::components::intensity_picker::{IntensityPicker, intensity_label};
use crate::components::set_editor::SetEditor;
use crate::components::set_row::SetRow;
use crate::ipc;
use crate::state::BandsCtx;
use crate::util::fmt_date;

#[component]
pub fn TodayView() -> impl IntoView {
    let _bands: BandsCtx = use_context().expect("BandsCtx");

    let active = RwSignal::new(Option::<WorkoutView>::None);
    let (exercises, set_exercises) = signal(Vec::<ExerciseView>::new());
    let selected_ex = RwSignal::new(String::new());
    let (show_editor, set_show_editor) = signal(false);
    let (busy, set_busy) = signal(false);
    let intensity_sig = RwSignal::new(Option::<Intensity>::None);
    // delete confirmation modals
    let (confirm_discard, set_confirm_discard) = signal(false);
    let (pending_set_del, set_pending_set_del) = signal(Option::<String>::None);
    // Action errors (finish / intensity / delete) — surfaced as a banner so a
    // failed mutation is never silently reported as done.
    let (error, set_error) = signal(String::new());

    let refresh = move || {
        let active = active;
        spawn_local(async move {
            match ipc::get::<Option<WorkoutView>>("get_active_workout").await {
                Ok(w) => {
                    intensity_sig.set(w.as_ref().and_then(|w| w.intensity));
                    active.set(w);
                }
                Err(e) => web_sys::console::error_1(&format!("get_active_workout: {e}").into()),
            }
        });
    };

    // load the exercise catalog and the active session on mount
    Effect::new(move |_| {
        spawn_local(async move {
            if let Ok(list) = ipc::get::<Vec<ExerciseView>>("list_exercises").await {
                if selected_ex.get_untracked().is_empty()
                    && let Some(first) = list.first()
                {
                    selected_ex.set(first.id.clone());
                }
                set_exercises.set(list);
            }
        });
        refresh();
    });

    let start = move |_| {
        set_busy.set(true);
        let refresh = refresh;
        spawn_local(async move {
            // Tauri 2: every command parameter is a separate payload key (camelCase)
            match ipc::call::<_, WorkoutView>(
                "start_workout",
                &serde_json::json!({ "args": StartWorkoutArgs::default() }),
            )
            .await
            {
                Ok(_) => refresh(),
                Err(e) => web_sys::console::error_1(&format!("start_workout: {e}").into()),
            }
            set_busy.set(false);
        });
    };

    let finish = move |_| {
        let Some(w) = active.get() else { return };
        let refresh = refresh;
        spawn_local(async move {
            match ipc::call::<_, ()>(
                "finish_workout",
                &serde_json::json!({
                    "args": FinishWorkoutArgs { workout_id: w.id, note: None }
                }),
            )
            .await
            {
                Ok(()) => set_error.set(String::new()),
                Err(e) => set_error.set(format!("завершение тренировки: {e}")),
            }
            refresh();
        });
    };

    // Delete the workout (sets cascade away) — called from the confirmation
    // modal; window.confirm is not used.
    let discard = move || {
        let Some(w) = active.get() else { return };
        let refresh = refresh;
        spawn_local(async move {
            if let Err(e) =
                ipc::call::<_, ()>("discard_workout", &serde_json::json!({ "workoutId": w.id }))
                    .await
            {
                web_sys::console::error_1(&format!("discard_workout: {e}").into());
            }
            refresh();
        });
    };

    let set_intensity = Callback::new(move |i: Intensity| {
        let Some(w) = active.get_untracked() else {
            return;
        };
        let refresh = refresh;
        spawn_local(async move {
            match ipc::call::<_, WorkoutView>(
                "set_workout_intensity",
                &serde_json::json!({
                    "args": SetIntensityArgs { workout_id: w.id, intensity: i, locked: true }
                }),
            )
            .await
            {
                Ok(_) => set_error.set(String::new()),
                Err(e) => set_error.set(format!("интенсивность: {e}")),
            }
            refresh();
        });
    });

    // Delete set — confirmation modal first, deletion on confirm.
    let delete_set = Callback::new(move |id: String| {
        set_pending_set_del.set(Some(id));
    });

    let confirm_delete_set = move || {
        let Some(id) = pending_set_del.get() else {
            return;
        };
        let refresh = refresh;
        spawn_local(async move {
            match ipc::call::<_, ()>("delete_set", &serde_json::json!({ "setId": id })).await {
                Ok(()) => set_error.set(String::new()),
                Err(e) => set_error.set(format!("удаление подхода: {e}")),
            }
            refresh();
        });
    };

    // set groups: (exercise_name, [SetView]) — group ALL sets by exercise
    // (not only consecutive ones). Sets inside a group are in logging order:
    // the backend returns them sorted by (idx, rowid), and within one exercise
    // idx grows with the moment of insertion. Group order = first appearance
    // of the exercise in the workout.
    let groups: Memo<Vec<(String, Vec<SetView>)>> = Memo::new(move |_| {
        let mut out: Vec<(String, String, Vec<SetView>)> = Vec::new(); // (ex_id, name, sets)
        if let Some(w) = active.get() {
            for s in w.sets {
                match out.iter_mut().find(|(id, _, _)| *id == s.exercise_id) {
                    Some((_, _, sets)) => sets.push(s),
                    _ => out.push((s.exercise_id.clone(), s.exercise_name.clone(), vec![s])),
                }
            }
        }
        out.into_iter()
            .map(|(_, name, sets)| (name, sets))
            .collect()
    });

    // Last set of the selected exercise — prefill for a new set
    // (weight, RIR and bands are inherited from the previous set of the same exercise).
    let last_set = Memo::new(move |_| {
        let ex = selected_ex.get();
        active
            .get()
            .and_then(|w| w.sets.iter().rev().find(|s| s.exercise_id == ex).cloned())
    });

    // Node ref + scroll effect: when the set-editor panel opens via
    // "+ Add set", scroll it so its top border lands at the top of
    // the visible area. setTimeout(0) defers the scroll until after the DOM
    // flush that inserts the panel.
    let editor_ref: NodeRef<leptos::html::Div> = NodeRef::default();
    Effect::new(move |_| {
        if !show_editor.get() {
            return;
        }
        if let Some(w) = web_sys::window() {
            let cb = Closure::once(move || {
                if let Some(node) = editor_ref.get() {
                    let el: &web_sys::Element = node.as_ref();
                    let opts = web_sys::ScrollIntoViewOptions::new();
                    opts.set_behavior(web_sys::ScrollBehavior::Smooth);
                    opts.set_block(web_sys::ScrollLogicalPosition::Start);
                    el.scroll_into_view_with_scroll_into_view_options(&opts);
                }
            });
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments(
                cb.as_ref().unchecked_ref(),
                0,
                &js_sys::Array::new(),
            );
            cb.forget();
        }
    });

    view! {
        <div class="view">
            <Show when=move || !error.get().is_empty()>
                <div class="error">{move || error.get()}</div>
            </Show>
            <Show
                when=move || active.get().is_none()
                fallback=move || view! {
                    // ---------- active session panel ----------
                    <div class="card">
                        <div class="row spread">
                            <div>
                                <div class="muted">"Идёт тренировка"</div>
                                <div class="muted small">
                                    {move || active.get().map(|w| fmt_date(&w.started_at)).unwrap_or_default()}
                                </div>
                            </div>
                            <button
                                class="btn btn-ghost"
                                on:click=move |_| set_confirm_discard.set(true)
                            >"Сбросить"</button>
                        </div>
                        <div class="row" style="margin-top:8px">
                            <span class="muted">"Интенсивность:"</span>
                            <IntensityPicker value=intensity_sig on_change=set_intensity />
                        </div>
                        <Show when=move || active.get().as_ref().and_then(|w| w.inferred_intensity).is_some()>
                            <div class="muted small" style="margin-top:4px">
                                "По RIR приложение думает: "
                                {move || active.get()
                                    .and_then(|w| w.inferred_intensity)
                                    .map(intensity_label)
                                    .unwrap_or_default()}
                            </div>
                        </Show>
                        <button class="btn btn-primary" style="margin-top:10px;width:100%" on:click=finish>
                            "✔ Завершить"
                        </button>
                    </div>

                    // ---------- exercise selection + set button ----------
                    <div class="card">
                        <label class="field">
                            <span class="muted">"Упражнение"</span>
                            <select prop:value=move || selected_ex.get()
                                on:change=move |ev| selected_ex.set(event_target_value(&ev))>
                                <For
                                    each=move || exercises.get()
                                    key=|e: &ExerciseView| e.id.clone()
                                    let:ex
                                >
                                    <option value=ex.id.clone()>{ex.name.clone()}</option>
                                </For>
                            </select>
                        </label>
                        <button class="btn btn-primary btn-big" on:click=move |_| set_show_editor.set(true)>
                            "＋ Добавить подход"
                        </button>
                    </div>

                    <Show when=move || show_editor.get()>
                        <div node_ref=editor_ref>
                            <SetEditor
                                exercise_id=selected_ex.get()
                                last_set=last_set.get()
                                on_changed=Callback::new(move |_| {
                                    set_show_editor.set(false);
                                    refresh();
                                })
                            />
                        </div>
                    </Show>

                    // ---------- set list ----------
                    // The group key includes the set count: on add/remove Leptos
                    // rebuilds the card with fresh data (with an unchanged key,
                    // For would keep showing a stale snapshot of the nested list).
                    <For
                        each=move || groups.get()
                        key=|(name, sets): &(String, Vec<SetView>)| format!("{name}:{}", sets.len())
                        let:group
                    >
                        {
                            let (name, sets) = group;
                            view! {
                                <div class="card">
                                    <h3>{name}</h3>
                                    <For
                                        each=move || sets.clone()
                                        key=|s: &SetView| s.id.clone()
                                        let:set
                                    >
                                        <SetRow set=set on_delete=delete_set />
                                    </For>
                                </div>
                            }
                        }
                    </For>
                }
            >
                // ---------- no active session ----------
                <div class="card start-card">
                    <h2>"Нет активной тренировки"</h2>
                    <p class="muted">"Один тап — и можно логировать подходы."</p>
                    <button
                        class="btn btn-primary btn-big"
                        disabled=move || busy.get()
                        on:click=start
                    >
                        "▶ Начать тренировку"
                    </button>
                </div>
            </Show>

            // ---------- confirmation modals ----------
            <Show when=move || confirm_discard.get()>
                <ConfirmModal
                    message="Удалить тренировку и все подходы?".to_string().into_any()
                    on_confirm=Callback::new(move |_| {
                        set_confirm_discard.set(false);
                        discard();
                    })
                    on_cancel=Callback::new(move |_| set_confirm_discard.set(false))
                />
            </Show>
            <Show when=move || pending_set_del.get().is_some()>
                <ConfirmModal
                    message="Удалить подход?".to_string().into_any()
                    on_confirm=Callback::new(move |_| {
                        // confirm_delete_set() reads pending_set_del synchronously,
                        // so clear the signal AFTER the call.
                        confirm_delete_set();
                        set_pending_set_del.set(None);
                    })
                    on_cancel=Callback::new(move |_| set_pending_set_del.set(None))
                />
            </Show>
        </div>
    }
}
