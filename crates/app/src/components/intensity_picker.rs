//! Сегмент-контрол интенсивности сессии: L / M / H.
//! Один тап, без модалок. Цвет + текст (дальтоники ок).

use bandlog_core::domain::intensity::Intensity;
use leptos::prelude::*;

pub fn intensity_label(i: Intensity) -> &'static str {
    match i {
        Intensity::Light => "Лёгкая",
        Intensity::Moderate => "Средняя",
        Intensity::Heavy => "Тяжёлая",
    }
}

pub fn intensity_short(i: Intensity) -> &'static str {
    match i {
        Intensity::Light => "L",
        Intensity::Moderate => "M",
        Intensity::Heavy => "H",
    }
}

fn intensity_class(i: Intensity) -> &'static str {
    match i {
        Intensity::Light => "int-light",
        Intensity::Moderate => "int-moderate",
        Intensity::Heavy => "int-heavy",
    }
}

/// Бейдж интенсивности (для списков и карточек).
#[component]
pub fn IntensityBadge(intensity: Option<Intensity>) -> impl IntoView {
    match intensity {
        Some(i) => view! { <span class={format!("badge {}", intensity_class(i))}>{intensity_label(i)}</span> }.into_any(),
        None => view! { <span class="badge badge-dim">"интенсивность не задана"</span> }.into_any(),
    }
}

#[component]
pub fn IntensityPicker(
    value: RwSignal<Option<Intensity>>,
    on_change: Callback<Intensity>,
) -> impl IntoView {
    view! {
        <div class="segmented">
            {Intensity::ALL.into_iter().map(|opt| {
                let active = move || value.get() == Some(opt);
                view! {
                    <button
                        class=move || format!("seg-btn {}", if active() { format!("selected {}", intensity_class(opt)) } else { String::new() })
                        on:click=move |_| {
                            value.set(Some(opt));
                            on_change.run(opt);
                        }
                    >
                        {intensity_label(opt)}
                    </button>
                }
            }).collect_view()}
        </div>
    }
}
