//! Noise filtering for pose-derived signals.
//!
//! The pose model jitters: keypoints drift a few degrees between frames, and an
//! isolated frame can dip below a threshold without the person having moved.
//! Everything that keeps that jitter from turning into a counted repetition
//! lives here — one place, pure Rust, testable without a camera.
//!
//! Where each filter sits in the pipeline:
//!
//! 1. [`Ema`] smooths the raw stroke every frame (detection loop);
//! 2. [`ConfirmFilter`] requires the stroke to stay past a threshold for several
//!    frames in a row before the phase or a rep changes
//!    ([`crate::shape::StrokeCounter`]);
//! 3. the hysteresis band between the two thresholds absorbs what is left;
//! 4. keypoint confidence (`MIN_SCORE`) drops samples the model is unsure
//!    about — it lives next to the keypoints it guards.

/// Weight of the newest sample in the moving average (0..1).
///
/// 0.65 trades a little jitter rejection for less lag: at 0.5 the smoothed
/// top of a fast ascent stayed below `up` for the whole 3-frame
/// confirmation window, so reps whose raw peak crossed `up` were lost.
/// Single-frame jitter is still rejected by the confirmation filter.
pub const DEFAULT_EMA_ALPHA: f32 = 0.65;

/// How long (ms) a condition must hold before it is believed.
///
/// ~100 ms at any frame rate: a repetition always lasts several hundred
/// milliseconds, so the confirmation costs no missed reps but removes
/// single-frame dips. Time-based, not frame-based, so a weaker device
/// at 8–10 FPS confirms in the same wall-clock time.
pub const DEFAULT_CONFIRM_MS: u64 = 100;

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

/// Consecutive-sample confirmation, measured in time.
///
/// A single frame is not evidence: a keypoint can miss for one frame and the
/// computed angle drops below the threshold without any real movement. This
/// filter reports `true` only after the condition has held continuously for
/// `required_ms` (monotonic timestamps); a single `false` resets the streak.
#[derive(Debug, Clone)]
pub struct ConfirmFilter {
    required_ms: u64,
    since: Option<u64>,
}

impl ConfirmFilter {
    /// Create a filter; `required_ms` may be 0 (confirms immediately).
    pub fn new(required_ms: u64) -> Self {
        Self {
            required_ms,
            since: None,
        }
    }

    /// Default depth (`DEFAULT_CONFIRM_MS`).
    pub fn new_default() -> Self {
        Self::new(DEFAULT_CONFIRM_MS)
    }

    /// Feed one sample at monotonic time `now_ms`. Returns `true` once the
    /// condition has held continuously for `required_ms`.
    pub fn update(&mut self, sample: bool, now_ms: u64) -> bool {
        if !sample {
            self.since = None;
            return false;
        }
        let start = *self.since.get_or_insert(now_ms);
        now_ms.saturating_sub(start) >= self.required_ms
    }

    /// Forget the streak.
    pub fn reset(&mut self) {
        self.since = None;
    }

    /// How long (ms) the current streak has lasted — useful for diagnostics.
    pub fn streak_ms(&self, now_ms: u64) -> Option<u64> {
        self.since.map(|start| now_ms.saturating_sub(start))
    }

    /// Duration the condition must hold before it is believed.
    pub fn required_ms(&self) -> u64 {
        self.required_ms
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
    fn ema_damps_jitter() {
        let mut e = Ema::new_default();
        assert!((e.update(100.0) - 100.0).abs() < 1e-6);
        // a one-frame spike of 20° moves the smoothed value by 65% of it
        assert!((e.update(120.0) - 113.0).abs() < 1e-6);
        assert!((e.update(100.0) - 104.55).abs() < 1e-6);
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
    fn confirm_needs_consecutive_time() {
        let mut f = ConfirmFilter::new(100);
        assert!(!f.update(true, 0)); // starts the streak
        assert!(!f.update(true, 50)); // 50 ms < 100 ms
        assert!(f.update(true, 100)); // 100 ms — confirmed
        assert!(f.update(true, 150)); // stays confirmed
    }

    #[test]
    fn single_frame_dip_never_confirms() {
        // The case the detector used to get wrong: one frame past the
        // threshold must not confirm anything on its own.
        let mut f = ConfirmFilter::new(100);
        assert!(!f.update(true, 0));
        assert!(!f.update(true, 50));
        assert!(f.update(true, 100)); // confirmed

        // A single frame back inside the threshold wipes the streak, so the
        // next sample alone confirms nothing again.
        assert!(!f.update(false, 150));
        assert!(!f.update(true, 200));
        assert!(!f.update(true, 250));
        assert!(f.update(true, 300)); // confirmed again
    }

    #[test]
    fn isolated_frame_does_not_confirm() {
        // Interleaved single frames never reach the required duration.
        let mut f = ConfirmFilter::new(100);
        for i in 0..20 {
            assert!(!f.update(true, i * 100));
            assert!(!f.update(false, i * 100 + 50));
        }
    }

    #[test]
    fn zero_requirement_confirms_immediately() {
        let mut f = ConfirmFilter::new(0);
        assert_eq!(f.required_ms(), 0);
        assert!(f.update(true, 0)); // confirms immediately
    }

    #[test]
    fn reset_clears_the_streak() {
        let mut f = ConfirmFilter::new(100);
        assert!(!f.update(true, 0));
        assert_eq!(f.streak_ms(50), Some(50));
        f.reset();
        assert_eq!(f.streak_ms(50), None);
        assert!(!f.update(true, 50));
    }
}
