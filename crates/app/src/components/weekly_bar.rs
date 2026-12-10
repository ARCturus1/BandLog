//! Weekly intensity-balance bar for the analytics view: stacked heavy /
//! moderate / light segments scaled to the week's load score. Extracted
//! from views/analytics.

use bandlog_core::domain::intensity::Intensity;
use bandlog_core::model::WeeklyBalance;
use leptos::prelude::*;

#[component]
pub fn WeeklyBar(week: WeeklyBalance) -> impl IntoView {
    let max_score = week.load_score.max(0.01);
    let heavy_w = week.heavy as f64 * Intensity::Heavy.load_factor();
    let mod_w = week.moderate as f64 * Intensity::Moderate.load_factor();
    let light_w = week.light as f64 * Intensity::Light.load_factor();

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
