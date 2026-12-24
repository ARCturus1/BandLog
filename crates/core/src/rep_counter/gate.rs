//! Hard auxiliary gate: the repetition counts only when the working hand
//! travels toward a body anchor by a confirmed amount.

use crate::filters::ConfirmFilter;

use super::types::GateAnchor;

/// Shrink of the wrist-anchor distance, in body-scale units, that confirms
/// the travel. Body scale: torso (shoulder-hip) for [`GateAnchor::Hip`],
/// upper arm (shoulder-elbow) for [`GateAnchor::Shoulder`]. Normalizing by
/// the body makes the threshold invariant to camera distance and zoom.
///
/// A row travels ~0.4–0.6 torso toward the hip, a curl ~0.1 — 0.3 separates
/// them with margin; walking swings change the distance by ~0.
pub const GATE_RATIO_HIP: f32 = 0.30;

/// Same, for the shoulder anchor (upper-arm units).
pub const GATE_RATIO_SHOULDER: f32 = 0.35;

/// Default shrink ratio for an anchor.
pub const fn gate_ratio(anchor: GateAnchor) -> f32 {
    match anchor {
        GateAnchor::Hip => GATE_RATIO_HIP,
        GateAnchor::Shoulder => GATE_RATIO_SHOULDER,
    }
}

/// Per-exercise auxiliary travel-gate configuration: the body anchor the
/// working hand travels toward and the shrink ratio (in body-scale units)
/// that confirms the travel. `Option::None` disables the gate (angle
/// hysteresis is the signature — presses, legs, face pulls).
#[derive(Debug, Clone, Copy)]
pub struct GateConfig {
    pub anchor: GateAnchor,
    /// Required wrist-anchor shrink in body-scale units to confirm the travel.
    pub ratio: f32,
}

impl GateConfig {
    /// Config for an anchor with the standard shrink ratio.
    pub const fn new(anchor: GateAnchor) -> Self {
        Self {
            anchor,
            ratio: gate_ratio(anchor),
        }
    }
}

/// Lower bound for the body scale fed to [`VectorGate::update`].
///
/// The scale comes from normalized keypoint coordinates (0..1), so a torso is
/// ~0.1–0.3 — the guard only has to keep a degenerate (~0) scale from
/// shrinking the required travel to zero; clamping it up to 1.0 would instead
/// demand a travel larger than any body part and no gated rep could ever
/// confirm (the regression this constant replaces demanded 0.30–0.35 of the
/// whole frame).
const GATE_MIN_SCALE: f32 = 1e-3;

/// Hard auxiliary gate: the repetition counts only if the working hand
/// travels toward the anchor by at least `ratio` body scales during the
/// counted phase, confirmed over `DEFAULT_CONFIRM_FRAMES` consecutive
/// samples (jitter cannot fake a travel).
///
/// Fed by the detection loop once per frame: while the joint is at the top
/// the gate is armed with the current distance, during the counted phase
/// each sample extends the shrink streak. Once confirmed it stays confirmed
/// until re-armed (one confirmation per repetition cycle).
///
/// If the measurement is unavailable (anchor or wrist out of frame) the loop
/// simply does not feed the gate — a hard gate then suppresses the rep, which
/// is what stops phantom reps when the person walks toward the phone.
#[derive(Debug, Clone)]
pub struct VectorGate {
    anchor: GateAnchor,
    ratio: f32,
    confirm: ConfirmFilter,
    /// Wrist-anchor distance at the top of the movement.
    start: Option<f32>,
    /// Sticky per-cycle confirmation.
    confirmed: bool,
}

impl VectorGate {
    pub fn new(anchor: GateAnchor, ratio: f32) -> Self {
        Self {
            anchor,
            ratio,
            confirm: ConfirmFilter::new_default(),
            start: None,
            confirmed: false,
        }
    }

    /// Whether the start distance is currently latched (the gate is armed
    /// at the top of the movement).
    pub fn is_armed(&self) -> bool {
        self.start.is_some()
    }

    /// Arm the gate with the starting distance (joint at the top).
    pub fn arm(&mut self, distance: f32) {
        if !distance.is_finite() {
            self.reset();
            return;
        }
        self.start = Some(distance);
        self.confirmed = false;
        self.confirm.reset();
    }

    /// Feed one sample; returns whether the travel is confirmed (sticky).
    pub fn update(&mut self, distance: f32, scale: f32) -> bool {
        if !distance.is_finite() || !scale.is_finite() {
            self.break_confirmation();
            return self.confirmed;
        }
        if let Some(start) = self.start {
            // `scale.max(GATE_MIN_SCALE)`: a degenerate body scale must not
            // shrink the required travel to zero. The scale is in the same
            // units as the distance (normalized frame coordinates), so any
            // larger clamp would inflate the required travel beyond body size.
            let shrink = start - distance;
            if self
                .confirm
                .update(shrink >= self.ratio * scale.max(GATE_MIN_SCALE))
            {
                self.confirmed = true;
            }
        }
        self.confirmed
    }

    /// Whether the travel of the current cycle is confirmed.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// Forget the cycle (re-arms on the next `arm`).
    pub fn reset(&mut self) {
        self.start = None;
        self.confirmed = false;
        self.confirm.reset();
    }

    /// Break the current confirmation streak without forgetting a valid cycle.
    pub fn break_confirmation(&mut self) {
        self.confirm.reset();
    }

    pub fn anchor(&self) -> GateAnchor {
        self.anchor
    }
}
