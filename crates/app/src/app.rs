//! Корневой компонент: навигация + роутер.

use leptos::prelude::*;
use leptos_router::components::{A, Route, Router, Routes};
use leptos_router::path;

use crate::state::provide_bands;
use crate::views::{
    analytics::AnalyticsView, exercises::ExercisesView, history::HistoryView,
    inventory::InventoryView, today::TodayView, trainer::TrainerView,
};

#[component]
pub fn App() -> impl IntoView {
    provide_bands();

    view! {
        <Router>
            <div class="shell">
                <header class="topbar">
                    <span class="logo">"BandLog"</span>
                </header>
                <main class="content">
                    <Routes fallback=|| view! { <div class="card muted">"Страница не найдена."</div> }>
                        <Route path=path!("/") view=TodayView />
                        <Route path=path!("/inventory") view=InventoryView />
                        <Route path=path!("/exercises") view=ExercisesView />
                        <Route path=path!("/history") view=HistoryView />
                        <Route path=path!("/analytics") view=AnalyticsView />
                        <Route path=path!("/trainer") view=TrainerView />
                    </Routes>
                </main>
                <nav class="bottomnav">
                    // A сам ставит aria-current="page" на активной ссылке
                    <A href="/" exact=true>"Сегодня"</A>
                    <A href="/inventory" exact=true>"Резинки"</A>
                    <A href="/exercises" exact=true>"Упражнения"</A>
                    <A href="/history" exact=true>"История"</A>
                    <A href="/analytics" exact=true>"Аналитика"</A>
                    <A href="/trainer" exact=true>"Тренер"</A>
                </nav>
            </div>
        </Router>
    }
}
