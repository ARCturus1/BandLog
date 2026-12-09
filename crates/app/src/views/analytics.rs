//! Аналитика v1: тоннаж, недельный баланс интенсивностей, лучшие e1RM.

use bandlog_core::model::DashboardView;
use leptos::prelude::*;
use leptos::task::spawn_local;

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

#[component]
fn WeeklyBar(week: bandlog_core::model::WeeklyBalance) -> impl IntoView {
    let max_score = week.load_score.max(0.01);
    let heavy_w =
        week.heavy as f64 * bandlog_core::domain::intensity::Intensity::Heavy.load_factor();
    let mod_w =
        week.moderate as f64 * bandlog_core::domain::intensity::Intensity::Moderate.load_factor();
    let light_w =
        week.light as f64 * bandlog_core::domain::intensity::Intensity::Light.load_factor();

    view! {
        <div class="week-row">
            <span class="week-label">{week.week.clone()}</span>
            <div class="week-bar">
                <div class="week-seg int-heavy" style=move || format!("width:{}%", heavy_w / max_score * 100.0)
                    title=move || format!("тяж: {}", week.heavy)></div>
                <div class="week-seg int-moderate" style=move || format!("width:{}%", mod_w / max_score * 100.0)
                    title=move || format!("средн: {}", week.moderate)></div>
                <div class="week-seg int-light" style=move || format!("width:{}%", light_w / max_score * 100.0)
                    title=move || format!("легк: {}", week.light)></div>
            </div>
            <span class="muted small">{format!("{:.1}", week.load_score)}</span>
        </div>
    }
}
