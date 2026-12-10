//! Аналитика v1: тоннаж, недельный баланс интенсивностей, лучшие e1RM.

use bandlog_core::model::DashboardView;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::weekly_bar::WeeklyBar;
use crate::ipc;

#[component]
pub fn AnalyticsView() -> impl IntoView {
    let (dash, set_dash) = signal(Option::<DashboardView>::None);

    Effect::new(move |_| {
        spawn_local(async move {
            match ipc::call::<_, DashboardView>(
                "dashboard",
                &serde_json::json!({ "rangeDays": 30 }),
            )
            .await
            {
                Ok(d) => set_dash.set(Some(d)),
                Err(e) => web_sys::console::error_1(&format!("dashboard: {e}").into()),
            }
        });
    });

    view! {
        <div class="view">
            <h2>"Аналитика · 30 дней"</h2>
            <Show
                when=move || dash.get().is_some()
                fallback=|| view! { <div class="card muted">"Загрузка…"</div> }
            >
                {move || dash.get().map(|d| view! {
                    <div class="card">
                        <div class="stat-grid">
                            <div class="stat">
                                <div class="stat-value">{d.workouts_count.to_string()}</div>
                                <div class="muted small">тренировок</div>
                            </div>
                            <div class="stat">
                                <div class="stat-value">{d.sets_count.to_string()}</div>
                                <div class="muted small">подходов</div>
                            </div>
                            <div class="stat">
                                <div class="stat-value">{format!("{:.0}", d.total_volume_kg)}</div>
                                <div class="muted small">кг тоннажа</div>
                            </div>
                            <div class="stat">
                                <div class="stat-value">{d.avg_rir.map(|r| format!("{r:.1}")).unwrap_or_else(|| "—".into())}</div>
                                <div class="muted small">средний RIR</div>
                            </div>
                        </div>
                    </div>

                    <div class="card">
                        <h3>"Недельный баланс"</h3>
                        <Show
                            when=move || !d.weekly.is_empty()
                            fallback=|| view! { <div class="muted">"Нет завершённых тренировок за период."</div> }
                        >
                            <For
                                each=move || dash.get().map(|d| d.weekly).unwrap_or_default()
                                key=|w: &bandlog_core::model::WeeklyBalance| w.week.clone()
                                let:w
                            >
                                <WeeklyBar week=w />
                            </For>
                        </Show>
                    </div>

                    <div class="card">
                        <h3>"Лучшие e1RM"</h3>
                        <For
                            each=move || dash.get().map(|d| d.e1rm_top).unwrap_or_default()
                            key=|b: &bandlog_core::model::ExerciseBest| b.exercise_id.clone()
                            let:b
                        >
                            <div class="ex-row">
                                <span>{b.exercise_name.clone()}</span>
                                <b>{format!("{:.0} кг", b.best_e1rm_kg)}</b>
                            </div>
                        </For>
                    </div>
                })}
            </Show>
        </div>
    }
}

