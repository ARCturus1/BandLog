//! Overlays over the camera: the large translucent countdown in the center of
//! the camera view (before the exercise and before calibration) and the blinking
//! «К» shown while the guided calibration is running.

use leptos::prelude::*;

/// Large translucent countdown number in the center of the camera view.
/// Rendered only while `countdown` > 0; the counter disappears afterwards.
#[component]
pub fn CamCountdown(countdown: RwSignal<u8>) -> impl IntoView {
    view! {
        <Show when=move || countdown.get() != 0>
            <div class="cam-overlay">{move || countdown.get()}</div>
        </Show>
    }
}

/// Blinking large letter «К» in the center of the camera view while
/// the guided calibration is collecting repetitions.
#[component]
pub fn CalibIndicator(active: RwSignal<bool>) -> impl IntoView {
    view! {
        <Show when=move || active.get()>
            <div class="cam-overlay blink">"К"</div>
        </Show>
    }
}
