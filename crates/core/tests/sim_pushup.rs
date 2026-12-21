//! Simulation: does the rep counter register a realistic push-up?
//!
//! Mirrors the production pipeline for `ex-pushup` (catalog.rs defaults:
//! elbow joint, `CountAt::Up`, 3-frame confirmation) — EMA-smoothed elbow
//! angles fed frame by frame through the real [`RepDetector`]. The threshold
//! constants below duplicate the catalog defaults; if the catalog changes them,
//! update them here so the regression stays faithful.

use bandlog_core::filters::Ema;
use bandlog_core::rep_counter::{CountAt, RepConfig, RepDetector};

// catalog.rs `ex-pushup` defaults.
const PUSHUP_DOWN: f32 = 95.0;
const PUSHUP_UP: f32 = 160.0;

fn pushup_detector() -> RepDetector {
    RepDetector::new(RepConfig {
        down_threshold: PUSHUP_DOWN,
        up_threshold: PUSHUP_UP,
        bottom_timeout_ms: 3_000,
        confirm_frames: 3,
        count_at: CountAt::Up,
    })
}

/// `reps` repetitions: a smooth top → bottom → top sweep over `dur_ms` at
/// ~25 fps, then a brief pause at the top. Returns how many were counted.
fn run_reps(top: f32, bottom: f32, reps: u32, dur_ms: u64) -> u32 {
    let mut det = pushup_detector();
    let mut ema = Ema::new_default();
    let step = 40u64; // ms/frame (~25 fps)
    let half = (dur_ms / 2).max(step);
    let half_frames = (half / step).max(1);
    let denom = half_frames as f32;
    let mut now = 0u64;
    let mut counted = 0;
    for _ in 0..reps {
        for i in 0..=half_frames {
            let sm = ema.update(top + (bottom - top) * (i as f32 / denom));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for i in 0..=half_frames {
            let sm = ema.update(bottom + (top - bottom) * (i as f32 / denom));
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
        for _ in 0..10 {
            let sm = ema.update(top);
            if det.update(sm, now) {
                counted += 1;
            }
            now += step;
        }
    }
    counted
}

/// Chest-to-floor depth (elbow ~85°) with full lockout: every rep counts.
#[test]
fn full_pushup_counts() {
    let counted = run_reps(175.0, 85.0, 5, 3_000);
    assert_eq!(counted, 5, "a full-depth push-up must count");
}

/// A partial rep (elbow only reaches ~125°) stays below the counting bar.
#[test]
fn shallow_pushup_does_not_count() {
    let counted = run_reps(170.0, 125.0, 5, 3_000);
    assert_eq!(counted, 0, "a shallow push-up must not count");
}

/// A standard (non chest-to-floor) depth is a PARTIAL rep: the elbow only
/// reaches ~102°, above the default `down` of 95°, so nothing counts. That is
/// the intended default behaviour — the full range of motion is the bar for a
/// counted push-up, and a user whose personal depth is shallower adapts the
/// thresholds through guided calibration rather than the default. (Raising the
/// default toward 102 would start counting partials; it was evaluated and
/// rejected — see plans/pushup-frontal-camera.md.)
#[test]
fn partial_pushup_is_not_counted_by_default() {
    let counted = run_reps(172.0, 102.0, 5, 3_000);
    assert_eq!(
        counted, 0,
        "a partial rep must not count against the default bar"
    );
}
