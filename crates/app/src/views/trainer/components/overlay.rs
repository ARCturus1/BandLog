//! Overlays over the camera: the large translucent countdown in the center of
//! the camera view (before the exercise and before calibration), the blinking
//! «К» shown while the guided calibration is running, and the green rep check.

use leptos::prelude::*;
use leptos::task::spawn_local;

use super::super::camera::sleep_ms;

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

/// How long the rep flash stays visible (ms) — matches the CSS fade animation.
const REP_FLASH_MS: u32 = 750;

/// Large translucent green check shown over the camera each time a rep is
/// counted: the CSS animation fades it in and out over ~0.7 s, after which the
/// node is removed. A new pulse re-shows it (the generation guard keeps a
/// stale timer from hiding a flash that was just re-triggered).
#[component]
pub fn RepFlash(pulse: RwSignal<u32>) -> impl IntoView {
    let visible = RwSignal::new(false);
    Effect::new(move |_| {
        let p = pulse.get();
        if p == 0 {
            return;
        }
        visible.set(true);
        spawn_local(async move {
            sleep_ms(REP_FLASH_MS).await;
            // Hide only if no newer pulse arrived while the animation ran.
            if pulse.get() == p {
                visible.set(false);
            }
        });
    });
    view! {
        <Show when=move || visible.get()>
            <div class="cam-overlay rep-flash" aria-hidden="true">"✓"</div>
        </Show>
    }
}
