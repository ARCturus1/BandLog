//! The UI signals the detection loop reads and writes: status/readouts the
//! component renders, controls the user flips, and the calibration mirrors
//! the manual "Готово" path needs.

use leptos::prelude::*;
use wasm_bindgen::prelude::*;

use bandlog_core::rep_counter::Phase;

use crate::views::trainer::enums::Status;

/// Signals read and written by the detection loop.
pub struct LoopSignals {
    pub running: RwSignal<bool>,
    pub stream_sig: RwSignal<Option<JsValue>>,
    pub status: RwSignal<Status>,
    pub error_msg: RwSignal<String>,
    pub reps: RwSignal<u32>,
    pub phase: RwSignal<Phase>,
    /// Smoothed angle of the side the detector currently watches (UI readout).
    pub live_angle: RwSignal<Option<f32>>,
    pub fps: RwSignal<u32>,
    pub calibrating: RwSignal<bool>,
    /// True while a manual/auto calibration save is in flight. The detection
    /// loop pauses collection so samples cannot change under the save.
    pub calib_finishing: RwSignal<bool>,
    pub calib_reps: RwSignal<u32>,
    pub calib_range: RwSignal<Option<(f32, f32)>>,
    /// Raw smoothed angle samples of the current calibration session —
    /// mirrored to a signal so the manual "Готово" path can compute the
    /// thresholds from percentiles (same as the auto-finish).
    pub calib_samples: RwSignal<Vec<f32>>,
    /// Share of calibration frames whose working limb was truncated at the
    /// frame edge (0..1) — mirrored to a signal so the manual "Готово" path
    /// can reject a garbage calibration the same way the auto-finish does.
    pub calib_trunc_frac: RwSignal<f32>,
    /// Share of calibration frames whose body scale marked the person as too
    /// close to the camera (0..1) — mirrored to a signal for the manual path.
    pub calib_close_frac: RwSignal<f32>,
    /// Debug readout for paired exercises: both arms' raw→smoothed angle and
    /// body scale, the side the detector/calibration currently follows, and
    /// (during calibration) the per-side cumulative motion and truncation
    /// share. Surfaced in the UI to inspect which arm is being picked and
    /// whether its pose signal is sane.
    pub dbg_pair: RwSignal<String>,
    /// Rolling diagnostic log (capped) surfaced in the UI so a session can be
    /// reviewed/photographed after the fact; also written to the backend file.
    pub log_lines: RwSignal<Vec<String>>,
    pub calib_countdown: RwSignal<u8>,
    /// True while all pose keypoints are visible — the pre-session readiness
    /// gate the countdown waits for (the user steps back until the whole body
    /// is in frame). Set by the loop every frame.
    pub pose_ready: RwSignal<bool>,
    /// True while the readiness countdown runs. The loop pauses rep counting and
    /// auto-save for its whole duration — the session has not officially started.
    pub countdown_active: RwSignal<bool>,
    pub down_thr: RwSignal<f32>,
    pub up_thr: RwSignal<f32>,
    /// Per-exercise calibration margin (degrees), persisted in pose_config.
    pub calib_margin: RwSignal<f32>,
    /// Manual runtime offset (fraction of the calibrated band): shifts the
    /// effective `down` threshold toward `up` so short-amplitude reps still
    /// count. Applied on top of the saved thresholds, persisted per exercise.
    pub stroke_offset: RwSignal<f32>,
    pub reset_seq: RwSignal<u32>,
    pub sets_saved: RwSignal<u32>,
    /// Incremented every time a rep is counted — drives the green-check overlay.
    pub rep_pulse: RwSignal<u32>,
    pub info: RwSignal<String>,
    pub facing_front: RwSignal<bool>,
    pub flip_seq: RwSignal<u32>,
    /// True while the camera sits on the body's long axis (head/feet-on view),
    /// where the joint angle is measured parallel to the limb's swing and stops
    /// reflecting the movement — drives the over-camera warning banner.
    pub view_warning: RwSignal<bool>,
}
