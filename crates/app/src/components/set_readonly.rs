//! Read-only "card" for a logged set — mirrors the SetEditor layout so the
//! user can review reps, RIR, weight, bands with stretch and the computed
//! load without opening an editor. Shown when a set row is clicked in History.

use bandlog_core::model::SetView;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::state::BandsCtx;

#[component]
pub fn SetReadOnly(set: SetView) -> impl IntoView {
    let bands_ctx: BandsCtx = use_context().expect("BandsCtx");

    // Resolve band names + passport ranges once (the set is immutable here,
    // no reactivity needed): «name · от–до кг · растяжение %».
    let band_labels: Vec<String> = set
        .bands
        .iter()
        .map(|sel| {
            bands_ctx
                .get()
                .iter()
                .find(|b| b.id == sel.band_id)
                .map(|b| {
                    format!(
                        "{} · {:.0}–{:.0} кг · растяжение {:.0}%",
                        b.name, b.min_kg, b.max_kg, sel.stretch_pct
                    )
                })
                .unwrap_or_else(|| {
                    format!("{} · растяжение {:.0}%", sel.band_id, sel.stretch_pct)
                })
        })
        .collect();

    let weight_text = match set.weight_kg {
        Some(w) if w > 0.0 => format!("{w} кг"),
        _ => "без веса".to_string(),
    };

    let rir_text = set
        .rir
        .map(|r| {
            if r >= 3 {
                "RIR 3+".to_string()
            } else {
                format!("RIR {r}")
            }
        })
        .unwrap_or_else(|| "RIR —".to_string());

    // Cached load computed at logging time (history does not "move" on model edits).
    let load_text = if set.bands.is_empty() {
        format!("~{:.0} кг", set.peak_load_kg)
    } else {
        format!(
            "низ {:.0} кг · пик {:.0} кг",
            set.bottom_load_kg, set.peak_load_kg
        )
    };

    // Scroll the card to the center of the viewport when it mounts — the
    // card only exists while the set row is expanded. setTimeout(0) defers
    // the scroll until after the DOM flush that inserts the card.
    let card_ref: NodeRef<leptos::html::Div> = NodeRef::default();
    if let Some(w) = web_sys::window() {
        let cb = Closure::once(move || {
            if let Some(node) = card_ref.get() {
                let el: &web_sys::Element = node.as_ref();
                let opts = web_sys::ScrollIntoViewOptions::new();
                opts.set_behavior(web_sys::ScrollBehavior::Smooth);
                opts.set_block(web_sys::ScrollLogicalPosition::Center);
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

    view! {
        <div class="set-readonly" node_ref=card_ref>
            <div class="row">
                <b>{format!("{} повт", set.reps)}</b>
                <span class="muted">{rir_text}</span>
                <span class="muted">{" · "}{weight_text}</span>
            </div>

            // The set is immutable here — render conditionally at build time,
            // no reactive Show needed (avoids moving the labels vector).
            // Option<View> implements IntoView (None renders nothing).
            {(!band_labels.is_empty()).then(|| view! {
                <div class="band-picker">
                    {band_labels
                        .iter()
                        .map(|label| view! { <span class="band-chip selected">{label.clone()}</span> })
                        .collect::<Vec<_>>()}
                </div>
            })}

            <div class="preview small-preview">
                {load_text} <span class="muted">" расчётно"</span>
            </div>

            {set.note.clone().map(|n| view! { <div class="muted small">{n}</div> })}
        </div>
    }
}
