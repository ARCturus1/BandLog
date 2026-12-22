//! Noise filtering for pose-derived signals.
//!
//! The pose model jitters: keypoints drift a few degrees between frames, and an
//! isolated frame can dip below a threshold without the person having moved.
//! Everything that keeps that jitter from turning into a counted repetition
//! lives here — one place, pure Rust, testable without a camera.
//!
//! Where each filter sits in the pipeline:
//!
//! 1. [`Ema`] smooths the raw joint angle every frame (detection loop);
//! 2. [`ConfirmFilter`] requires the angle to stay past a threshold for several
//!    frames in a row before the phase or a rep changes ([`crate::rep_counter`]);
//! 3. the hysteresis band between the two thresholds absorbs what is left;
//! 4. confidence (`MIN_SCORE`) and per-side motion (`MIN_MOTION`) drop samples
//!    the model is unsure about — those live in the app crate, next to the
//!    keypoints they guard.

/// Weight of the newest sample in the moving average (0..1).
///
/// 0.5 is a deliberate balance: it halves the per-frame jitter while keeping
/// the lag at roughly one frame, so the counter still reacts within ~40 ms.
pub const DEFAULT_EMA_ALPHA: f32 = 0.5;

/// How many consecutive frames must satisfy a condition before it is believed.
///
/// At the throttled detection rate (~28 FPS) three frames are ~100 ms, while a
/// repetition always lasts several hundred milliseconds — so the confirmation
/// costs no missed reps but removes single-frame dips.
pub const DEFAULT_CONFIRM_FRAMES: usize = 3;

/// Exponential moving average over a noisy signal.
///
/// The first sample passes through unchanged; every following one becomes
/// `alpha * sample + (1 - alpha) * previous`.
#[derive(Debug, Clone)]
pub struct Ema {
    alpha: f32,
    last: Option<f32>,
}

impl Ema {
    /// Create a filter; `alpha` is clamped into 0..1 (0 = no update, 1 = passthrough).
    pub fn new(alpha: f32) -> Self {
        Self {
            alpha: alpha.clamp(0.0, 1.0),
            last: None,
        }
    }

    /// Default smoothing used by the trainer (`DEFAULT_EMA_ALPHA`).
    pub fn new_default() -> Self {
        Self::new(DEFAULT_EMA_ALPHA)
    }

    /// Feed a sample and get the smoothed value back.
    ///
    /// A non-finite sample invalidates the history instead of poisoning it:
    /// every later frame would otherwise inherit NaN through the EMA.
    pub fn update(&mut self, sample: f32) -> f32 {
        if !sample.is_finite() {
            self.reset();
            return f32::NAN;
        }
        let value = match self.last {
            Some(prev) => self.alpha * sample + (1.0 - self.alpha) * prev,
            None => sample,
        };
        self.last = Some(value);
        value
    }

    /// Forget the history (the person left the frame / the exercise changed).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Smoothed value so far, if any.
    pub fn value(&self) -> Option<f32> {
        self.last
    }
}

/// Consecutive-sample confirmation.
///
/// A single frame is not evidence: a keypoint can miss for one frame and the
/// computed angle drops below the threshold without any real movement. This
/// filter reports `true` only after `required` samples in a row satisfy the
/// condition; a single `false` resets the streak.
#[derive(Debug, Clone)]
pub struct ConfirmFilter {
    required: usize,
    streak: usize,
}

impl ConfirmFilter {
    /// Create a filter; `required` is clamped to at least 1.
    pub fn new(required: usize) -> Self {
        Self {
            required: required.max(1),
            streak: 0,
        }
    }

    /// Default depth (`DEFAULT_CONFIRM_FRAMES`).
    pub fn new_default() -> Self {
        Self::new(DEFAULT_CONFIRM_FRAMES)
    }

    /// Feed one sample. Returns `true` once the condition is confirmed, i.e.
    /// after `required` consecutive `true` samples.
    pub fn update(&mut self, sample: bool) -> bool {
        self.streak = if sample {
            self.streak.saturating_add(1)
        } else {
            0
        };
        self.streak >= self.required
    }

    /// Forget the streak.
    pub fn reset(&mut self) {
        self.streak = 0;
    }

    /// Length of the current streak — useful for diagnostics in the UI.
    pub fn streak(&self) -> usize {
        self.streak
    }

    /// Number of consecutive samples required.
    pub fn required(&self) -> usize {
        self.required
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_first_sample_passes_through() {
        let mut e = Ema::new_default();
        assert!((e.update(90.0) - 90.0).abs() < 1e-6);
    }

    #[test]
    fn ema_halves_jitter() {
        let mut e = Ema::new_default();
        assert!((e.update(100.0) - 100.0).abs() < 1e-6);
        // a one-frame spike of 20° moves the smoothed value by only 10°
        assert!((e.update(120.0) - 110.0).abs() < 1e-6);
        assert!((e.update(100.0) - 105.0).abs() < 1e-6);
    }

    #[test]
    fn ema_rejects_non_finite_sample_without_poisoning_history() {
        let mut e = Ema::new_default();
        e.update(90.0);
        assert!(e.update(f32::NAN).is_nan());
        assert!(e.value().is_none());
        assert!((e.update(100.0) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn ema_reset_forgets_history() {
        let mut e = Ema::new_default();
        e.update(50.0);
        e.reset();
        assert!(e.value().is_none());
        assert!((e.update(180.0) - 180.0).abs() < 1e-6);
    }

    #[test]
    fn ema_alpha_is_clamped() {
        // alpha 0 freezes on the first sample
        let mut frozen = Ema::new(0.0);
        frozen.update(10.0);
        assert!((frozen.update(100.0) - 10.0).abs() < 1e-6);
        // alpha 1 is a passthrough
        let mut pass = Ema::new(2.0);
        pass.update(10.0);
        assert!((pass.update(100.0) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn confirm_needs_consecutive_samples() {
        let mut f = ConfirmFilter::new(3);
        assert!(!f.update(true)); // 1
        assert!(!f.update(true)); // 2
        assert!(f.update(true)); // 3 — confirmed
        assert!(f.update(true)); // stays confirmed
    }

    #[test]
    fn single_frame_dip_never_confirms() {
        // The case the detector used to get wrong: one frame past the
        // threshold must not confirm anything on its own.
        let mut f = ConfirmFilter::new(3);
        assert!(!f.update(true)); // streak 1
        assert!(!f.update(true)); // streak 2
        assert!(f.update(true)); // streak 3 — confirmed

        // A single frame back inside the threshold wipes the streak, so the
        // next sample alone confirms nothing again.
        assert!(!f.update(false)); // streak 0
        assert!(!f.update(true)); // streak 1
        assert!(!f.update(true)); // streak 2
        assert!(f.update(true)); // streak 3 — confirmed again
    }

    #[test]
    fn isolated_frame_does_not_confirm() {
        // Interleaved single frames never reach the required streak.
        let mut f = ConfirmFilter::new(3);
        for _ in 0..20 {
            assert!(!f.update(true));
            assert!(!f.update(false));
        }
    }

    #[test]
    fn required_below_one_is_clamped() {
        let mut f = ConfirmFilter::new(0);
        assert_eq!(f.required(), 1);
        assert!(f.update(true)); // confirms immediately
    }

    #[test]
    fn reset_clears_the_streak() {
        let mut f = ConfirmFilter::new(2);
        f.update(true);
        assert_eq!(f.streak(), 1);
        f.reset();
        assert_eq!(f.streak(), 0);
        assert!(!f.update(true));
    }
}
