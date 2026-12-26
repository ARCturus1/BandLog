//! The calibration card: guided-calibration control plus the persisted
//! threshold / margin / stroke-offset sliders. Extracted from `TrainerView`;
//! all state arrives as signals/callbacks so the view markup stays readable.
//!
//! Thresholds and margins are in stroke units (fractions of the body scale),
//! not degrees: the counter's signal is the shape-measured stroke coordinate.

use leptos::prelude::*;

use bandlog_core::shape::{CALIB_MARGIN_MAX, CALIB_MARGIN_MIN};

/// Stroke threshold slider bounds (scale units) — generous around any
/// calibrated band.
const THR_SLIDER_MIN: f32 = -2.5;
const THR_SLIDER_MAX: f32 = 2.5;
const THR_SLIDER_STEP: f32 = 0.05;
/// Margin slider step, stroke units.
const MARGIN_SLIDER_STEP: f32 = 0.01;
/// Minimum gap the ordered band keeps between the two thresholds.
const THR_MIN_GAP: f32 = 0.05;

/// "Калибровка движения" card: calibration control + threshold sliders.
#[component]
pub fn CalibrationPanel(
    running: RwSignal<bool>,
    calibrating: RwSignal<bool>,
    calib_reps: RwSignal<u32>,
    calib_countdown: RwSignal<u8>,
    countdown_active: RwSignal<bool>,
    down_thr: RwSignal<f32>,
    up_thr: RwSignal<f32>,
    calib_margin: RwSignal<f32>,
    stroke_offset: RwSignal<f32>,
    start_calibration: Callback<()>,
    finish_calibration: Callback<()>,
    persist_thresholds: Callback<()>,
    persist_stroke_offset: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="card">
            <div class="row spread">
                <div class="muted">"Калибровка движения"</div>
                <span class="muted small">
                    {move || format!("{:.2} / {:.2}", down_thr.get(), up_thr.get())}
                </span>
            </div>
            <Show when=move || !calibrating.get() && calib_countdown.get() == 0 && !countdown_active.get()>
                <button
                    class="btn"
                    style="margin-top:8px;width:100%"
                    disabled=move || !running.get()
                    on:click=move |_| start_calibration.run(())
                >
                    "🎯 Калибровать (3 повторения)"
                </button>
            </Show>
            <Show when=move || calibrating.get()>
                <div class="muted small" style="margin-top:8px">
                    "Повторений: " {move || calib_reps.get()} "/3"
                </div>
                <button
                    class="btn btn-primary"
                    style="margin-top:8px;width:100%"
                    on:click=move |_| finish_calibration.run(())
                >
                    "Готово"
                </button>
            </Show>
            <div style="margin-top:12px">
                <div class="muted small">
                    "Низ: движение < " {move || format!("{:.2}", down_thr.get())}
                </div>
                <input
                    type="range"
                    min={THR_SLIDER_MIN.to_string()}
                    max={THR_SLIDER_MAX.to_string()}
                    step={THR_SLIDER_STEP.to_string()}
                    style="width:100%"
                    prop:value=move || down_thr.get()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                            down_thr.set(v);
                            // Keep the band ordered (down < up): an inverted
                            // hysteresis would make the counter flap —
                            // push the up threshold away instead.
                            if v >= up_thr.get_untracked() {
                                up_thr.set(v + THR_MIN_GAP);
                            }
                        }
                    }
                    on:change=move |_| persist_thresholds.run(())
                />
                <div class="muted small">
                    "Верх: движение > " {move || format!("{:.2}", up_thr.get())}
                </div>
                <input
                    type="range"
                    min={THR_SLIDER_MIN.to_string()}
                    max={THR_SLIDER_MAX.to_string()}
                    step={THR_SLIDER_STEP.to_string()}
                    style="width:100%"
                    prop:value=move || up_thr.get()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                            up_thr.set(v);
                            // Keep the band ordered (down < up).
                            if v <= down_thr.get_untracked() {
                                down_thr.set(v - THR_MIN_GAP);
                            }
                        }
                    }
                    on:change=move |_| persist_thresholds.run(())
                />
                // Calibration margin: it decides how far inside the observed
                // stroke range the next guided calibration puts the two
                // thresholds. Larger = stricter counting, smaller = closer to
                // the raw extremes. Persisted per exercise.
                <div class="muted small">
                    "Отступ калибровки: " {move || format!("{:.2}", calib_margin.get())}
                </div>
                <input
                    type="range"
                    min={CALIB_MARGIN_MIN.to_string()}
                    max={CALIB_MARGIN_MAX.to_string()}
                    step={MARGIN_SLIDER_STEP.to_string()}
                    style="width:100%"
                    prop:value=move || calib_margin.get()
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                            calib_margin.set(v);
                        }
                    }
                    on:change=move |_| persist_thresholds.run(())
                />
                <div class="muted small">
                    "Действует на следующую калибровку: пороги ставятся на \
                     отступ внутрь наблюдаемого диапазона (по устойчивым \
                     перцентилям, одиночные провалы кейпоинтов отбрасываются)."
                </div>
                // Manual stroke offset: shifts the effective down threshold
                // toward up so short-amplitude (marginal) reps still count.
                // Applied immediately on top of the saved thresholds — no
                // recalibration needed. Persisted per exercise.
                <div class="muted small">
                    "Отступ повтора: " {move || (stroke_offset.get() * 100.0).round() as i32} "%"
                </div>
                <input
                    type="range"
                    min="0"
                    max="60"
                    step="1"
                    style="width:100%"
                    prop:value=move || stroke_offset.get() * 100.0
                    on:input=move |ev| {
                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                            stroke_offset.set(v / 100.0);
                        }
                    }
                    on:change=move |_| persist_stroke_offset.run(())
                />
                <div class="muted small">
                    "Уменьшает требуемую амплитуду: чем больше отступ, тем \
                     легче засчитывается повторение. Сжимает полосу с двух \
                     сторон — засчитывает недобор амплитуды и внизу, и \
                     вверху. Действует сразу, без перекалибровки."
                </div>
            </div>
        </div>
    }
}
