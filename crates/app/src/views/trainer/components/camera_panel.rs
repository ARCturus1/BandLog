//! The camera block: video/canvas, overlay indicators, camera control buttons
//! and the live stats strip. Extracted from `TrainerView`; all state arrives
//! as signals/callbacks so the view markup stays readable.

use leptos::prelude::*;

use bandlog_core::shape::Phase;

use crate::views::trainer::enums::Status;

use super::overlay::{CalibIndicator, CamCountdown, RepFlash};

/// Camera block: video + overlays + control buttons + live stats.
#[component]
pub fn CameraPanel(
    status: RwSignal<Status>,
    running: RwSignal<bool>,
    facing_front: RwSignal<bool>,
    nnapi_on: RwSignal<bool>,
    pose_threads: RwSignal<u8>,
    pose_thunder: RwSignal<bool>,
    reps: RwSignal<u32>,
    phase: RwSignal<Phase>,
    sets_saved: RwSignal<u32>,
    live_stroke: RwSignal<Option<f32>>,
    fps: RwSignal<u32>,
    calib_countdown: RwSignal<u8>,
    calibrating: RwSignal<bool>,
    rep_pulse: RwSignal<u32>,
    /// Overlay hint while a static condition is violated (None = all hold).
    form_hint: RwSignal<Option<String>>,
    flip_camera: Callback<()>,
    toggle_nnapi: Callback<()>,
    cycle_threads: Callback<()>,
    cycle_model: Callback<()>,
) -> impl IntoView {
    view! {
        <div
            id="trainer-cam"
            class="cam-wrap card"
            style=move || if status.get() == Status::Idle { "display:none" } else { "" }
        >
            <video id="trainer-video" playsinline=true muted=true autoplay=true></video>
            <canvas id="trainer-canvas"></canvas>
            <canvas id="trainer-capture" style="display:none"></canvas>
            // Large translucent countdown over the camera (before the exercise
            // and before calibration); the counter disappears when it ends.
            <CamCountdown countdown=calib_countdown />
            // Blinking "К" while the guided calibration is running.
            <CalibIndicator active=calibrating />
            // Green check flashed over the camera on every counted rep.
            <RepFlash pulse=rep_pulse />
            // Form hint: a static condition is violated — repetitions do not
            // count until it holds again.
            <Show when=move || form_hint.get().is_some() && running.get()>
                <div class="cam-hint" aria-hidden="true">
                    {move || form_hint.get().unwrap_or_default()}
                </div>
            </Show>
            <Show when=move || running.get()>
                <button class="cam-flip" on:click=move |_| flip_camera.run(())>
                    {move || if facing_front.get() { "Фронтальная" } else { "Задняя" }}
                </button>
                <button class="cam-npu" on:click=move |_| toggle_nnapi.run(())>
                    {move || if nnapi_on.get() { "NPU/GPU: вкл" } else { "NPU/GPU: выкл" }}
                </button>
                <button class="cam-threads" on:click=move |_| cycle_threads.run(())>
                    {move || match pose_threads.get() {
                        0 => "потоки: авто".to_string(),
                        n => format!("потоки: {n}"),
                    }}
                </button>
                <button class="cam-model" on:click=move |_| cycle_model.run(())>
                    {move || if pose_thunder.get() { "модель: 256" } else { "модель: 192" }}
                </button>
                <div class="cam-stats">
                    <span class="cs"><b>{move || reps.get()}</b> повт</span>
                    <span class="cs">
                        <b>{move || match phase.get() { Phase::Top => "—", Phase::Down => "▼" }}</b> фаза
                    </span>
                    <span class="cs"><b>{move || sets_saved.get()}</b> подх</span>
                    <span class="cs">
                        "движение "
                        <b>
                            {move || {
                                live_stroke
                                    .get()
                                    .map(|s| format!("{:.2}", s))
                                    .unwrap_or_else(|| "—".to_string())
                            }}
                        </b>
                    </span>
                    <span class="cs cs-right"><b>{move || fps.get()}</b> FPS</span>
                </div>
            </Show>
        </div>
    }
}
