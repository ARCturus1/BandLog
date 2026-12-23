//! History: workout list -> card with all sets.

use bandlog_core::domain::intensity::Intensity;
use bandlog_core::model::{WorkoutFilter, WorkoutSummary, WorkoutView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::confirm_modal::ConfirmModal;
use crate::components::intensity_picker::IntensityBadge;
use crate::components::set_readonly::SetReadOnly;
use crate::ipc;
use crate::util::fmt_date;

/// Workouts per history page; "Загрузить ещё" appends the next one.
const PAGE_SIZE: u32 = 100;

#[component]
pub fn HistoryView() -> impl IntoView {
    let (filter_int, set_filter_int) = signal(Option::<Intensity>::None);
    let (workouts, set_workouts) = signal(Vec::<WorkoutSummary>::new());
    let (open_id, set_open_id) = signal(Option::<String>::None);
    let (detail, set_detail) = signal(Option::<WorkoutView>::None);
    // id of the set whose read-only detail card is expanded
    let (opened_set, set_opened_set) = signal(Option::<String>::None);
    // delete confirmation modals
    let (pending_set_del, set_pending_set_del) = signal(Option::<String>::None);
    let (pending_wk_del, set_pending_wk_del) = signal(Option::<String>::None);
    // Action errors (delete set / discard workout) — surfaced as a banner.
    let (error, set_error) = signal(String::new());

    // Pagination: the list loads PAGE_SIZE workouts at a time; "Загрузить
    // ещё" appends the next page while the previous one was full.
    let (has_more, set_has_more) = signal(false);

    let load_page = {
        move |offset: u32, append: bool| {
            let filter = WorkoutFilter {
                intensity: filter_int.get(),
                limit: Some(PAGE_SIZE),
                offset: if offset == 0 { None } else { Some(offset) },
            };
            spawn_local(async move {
                match ipc::call::<_, Vec<WorkoutSummary>>(
                    "list_workouts",
                    &serde_json::json!({ "filter": filter }),
                )
                .await
                {
                    Ok(list) => {
                        set_has_more.set(list.len() as u32 >= PAGE_SIZE);
                        if append {
                            set_workouts.update(|v| v.extend(list));
                        } else {
                            set_workouts.set(list);
                        }
                    }
                    Err(e) => web_sys::console::error_1(&format!("list_workouts: {e}").into()),
                }
            });
        }
    };

    let load = move || load_page(0, false);

    let load_more = move |_| {
        let offset = workouts.get().len() as u32;
        load_page(offset, true);
    };

    Effect::new(move |_| {
        let _ = filter_int.get();
        load();
    });

    let toggle_open = move |id: String| {
        if open_id.get().as_deref() == Some(id.as_str()) {
            set_open_id.set(None);
            set_detail.set(None);
        } else {
            set_open_id.set(Some(id.clone()));
            spawn_local(async move {
                if let Ok(d) = ipc::call::<_, WorkoutView>(
                    "workout_detail",
                    &serde_json::json!({ "workoutId": id }),
                )
                .await
                {
                    set_detail.set(Some(d));
                }
            });
        }
    };

    // Delete set — confirmation modal first.
    let delete_set = move |set_id: String| {
        set_pending_set_del.set(Some(set_id));
    };

    let confirm_delete_set = move || {
        let Some(id) = pending_set_del.get() else {
            return;
        };
        let open = open_id;
        let load = load;
        spawn_local(async move {
            match ipc::call::<_, ()>("delete_set", &serde_json::json!({ "setId": id })).await {
                Ok(()) => set_error.set(String::new()),
                Err(e) => set_error.set(format!("удаление подхода: {e}")),
            }
            if let Some(id) = open.get()
                && let Ok(d) = ipc::call::<_, WorkoutView>(
                    "workout_detail",
                    &serde_json::json!({ "workoutId": id }),
                )
                .await
            {
                set_detail.set(Some(d));
            }
            load();
        });
    };

    // Delete workout (sets cascade away) — from the modal.
    let confirm_delete_workout = move || {
        let Some(id) = pending_wk_del.get() else {
            return;
        };
        let load = load;
        spawn_local(async move {
            match ipc::call::<_, ()>("discard_workout", &serde_json::json!({ "workoutId": id }))
                .await
            {
                Ok(()) => {
                    set_error.set(String::new());
                    set_open_id.set(None);
                    set_detail.set(None);
                }
                Err(e) => set_error.set(format!("удаление тренировки: {e}")),
            }
            load();
        });
    };

    view! {
        <div class="view">
            <h2>"История"</h2>
            <Show when=move || !error.get().is_empty()>
                <div class="error">{move || error.get()}</div>
            </Show>
            <div class="row">
                <button
                    class="chip"
                    class:selected=move || filter_int.get().is_none()
                    on:click=move |_| set_filter_int.set(None)
                >"Все"</button>
                {[Intensity::Heavy, Intensity::Moderate, Intensity::Light].map(|i| view! {
                    <button
                        class="chip"
                        class:selected=move || filter_int.get() == Some(i)
                        on:click=move |_| set_filter_int.set(Some(i))
                    >
                        {crate::components::intensity_picker::intensity_label(i)}
                    </button>
                }).collect_view()}
            </div>

            <For
                each=move || workouts.get()
                key=|w: &WorkoutSummary| w.id.clone()
                let:w
            >
                {
                    let wid = w.id.clone();
                    let wid_check = wid.clone();
                    let wid_del = wid.clone();
                    view! {
                        <div class="card workout-card" on:click=move |_| toggle_open(wid.clone())>
                            <div class="row spread workout-head">
                                <div class="workout-info">
                                    <b>{fmt_date(&w.started_at)}</b>
                                    <div class="muted small">
                                        {format!("{} подходов · {:.0} кг тоннаж", w.sets_count, w.volume_kg)}
                                        {w.avg_rir.map(|r| format!(" · RIR {:.1}", r)).unwrap_or_default()}
                                        {(if w.finished_at.is_none() { " · идёт" } else { "" }).to_string()}
                                    </div>
                                </div>
                                <div class="row workout-actions">
                                    <IntensityBadge intensity=w.intensity />
                                    <button
                                        class="btn-icon"
                                        title="Удалить тренировку"
                                        on:click=move |ev| {
                                            ev.stop_propagation();
                                            set_pending_wk_del.set(Some(wid_del.clone()));
                                        }
                                    >"✕"</button>
                                </div>
                            </div>
                            <Show when=move || open_id.get().as_deref() == Some(wid_check.as_str())>
                                <div class="detail" on:click=move |ev| ev.stop_propagation()>
                                    <Show
                                        when=move || detail.get().is_some()
                                        fallback=|| view! { <div class="muted">"Загрузка…"</div> }
                                    >
                                        {move || detail.get().map(|d| {
                                            // Group sets by exercise; inside a group —
                                            // logging order (idx/rowid from the backend).
                                            let mut groups: Vec<(String, String, Vec<bandlog_core::model::SetView>)> = Vec::new();
                                            for s in d.sets {
                                                match groups.iter_mut().find(|(id, _, _)| *id == s.exercise_id) {
                                                    Some((_, _, sets)) => sets.push(s),
                                                    _ => groups.push((s.exercise_id.clone(), s.exercise_name.clone(), vec![s])),
                                                }
                                            }
                                            view! {
                                                <For
                                                    each=move || groups.clone()
                                                    key=|(id, _, _): &(String, String, Vec<bandlog_core::model::SetView>)| id.clone()
                                                    let:group
                                                >
                                                    {
                                                        let (_, ex_name, sets) = group;
                                                        view! {
                                                            <div class="detail-ex">
                                                                <h4>{ex_name}</h4>
                                                                <For
                                                                    each=move || sets.clone()
                                                                    key=|s: &bandlog_core::model::SetView| s.id.clone()
                                                                    let:set
                                                                >
                                                                    {
                                                                        let set_id = set.id.clone();
                                                                        let set_id_check = set_id.clone();
                                                                        let set_id_del = set.id.clone();
                                                                        let set_view = set.clone();
                                                                        view! {
                                                                            <div
                                                                                class="set-row"
                                                                                on:click=move |_| set_opened_set.update(|cur| {
                                                                                    *cur = if cur.as_deref() == Some(set_id.as_str()) {
                                                                                        None
                                                                                    } else {
                                                                                        Some(set_id.clone())
                                                                                    };
                                                                                })
                                                                            >
                                                                                <span class="set-idx">{set_view.idx}</span>
                                                                                <span class="set-main">
                                                                                    <b>{format!("{} повт", set_view.reps)}</b>
                                                                                    <span class="muted small">
                                                                                        {if let Some(w) = set_view.weight_kg { format!(" · {} кг", w) } else { String::new() }}
                                                                                        {if !set_view.bands.is_empty() { format!(" · резинка ×{}", set_view.bands.len()) } else { String::new() }}
                                                                                        {set_view.rir.map(|r| format!(" · RIR {r}")).unwrap_or_default()}
                                                                                    </span>
                                                                                </span>
                                                                                <span class="load-badge">~{format!("{:.0}", set_view.peak_load_kg)} кг*</span>
                                                                                <button class="btn-icon" on:click=move |ev| {
                                                                                    ev.stop_propagation();
                                                                                    delete_set(set_id_del.clone());
                                                                                }>"✕"</button>
                                                                            </div>
                                                                            <Show
                                                                                when=move || opened_set.get().as_deref() == Some(set_id_check.as_str())
                                                                            >
                                                                                <SetReadOnly set=set_view.clone() />
                                                                            </Show>
                                                                        }
                                                                    }
                                                                </For>
                                                            </div>
                                                        }
                                                    }
                                                </For>
                                            }
                                        })}
                                    </Show>
                                </div>
                            </Show>
                        </div>
                    }
                }
            </For>

            <Show when=move || has_more.get()>
                <button class="chip" on:click=load_more>"Загрузить ещё"</button>
            </Show>

            <Show when=move || workouts.get().is_empty()>
                <div class="card muted">"Пока пусто — проведите первую тренировку."</div>
            </Show>

            // ---------- confirmation modals ----------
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
            <Show when=move || pending_wk_del.get().is_some()>
                <ConfirmModal
                    message="Удалить тренировку и все подходы?".to_string().into_any()
                    on_confirm=Callback::new(move |_| {
                        // confirm_delete_workout() reads pending_wk_del synchronously,
                        // so clear the signal AFTER the call.
                        confirm_delete_workout();
                        set_pending_wk_del.set(None);
                    })
                    on_cancel=Callback::new(move |_| set_pending_wk_del.set(None))
                />
            </Show>
        </div>
    }
}
