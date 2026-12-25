//! Guards that suppress counting when the geometry is unreliable: the person
//! walking toward/away from the camera, and the camera sitting on the body's
//! long axis.

use std::collections::VecDeque;

use crate::filters::Ema;

/// Length of the smoothed-scale drift window, frames (~0.9 s at the throttled
/// detection rate).
const APPROACH_WINDOW: usize = 25;

/// Smoothing alpha of the body-scale EMA in [`ApproachGuard`] — how much of the
/// newest scale sample moves the smoothed value.
const APPROACH_EMA_ALPHA: f32 = 0.3;

/// Relative trend of the smoothed bone length over the window that counts as
/// "walking toward/away from the camera". The metric is the difference of the
/// window halves' means: random keypoint jitter cancels in both means (~1% on
/// the difference), while a steady approach/retreat shows up as a systematic
/// difference (~12% of the slope per frame over the window). A max-min spread
/// would false-flag on jittery bone-length readings instead.
const APPROACH_DRIFT: f32 = 0.05;

/// Consecutive drifting frames before the caller should drop the stale
/// detector/EMA state (a half-finished rep cannot be completed later).
const APPROACH_RESET_FRAMES: u32 = 10;

/// Detects the person walking toward/away from the camera by the apparent body
/// scale — a bone length (shoulder–elbow, hip–knee) in normalized frame units.
///
/// The scale is invariant to the joint angle (a repetition does NOT change it)
/// but grows as the person approaches, so a drifting scale means the joint
/// angle is perspective garbage (truncated limbs, foreshortening) and must not
/// feed the counter. This is what stops phantom reps when the person walks up
/// to the phone with bent arms: the bent-arm angle sits below the bottom
/// threshold, and any perspective drift across the top threshold used to
/// complete a phantom repetition.
pub struct ApproachGuard {
    ema: Ema,
    window: VecDeque<f32>,
    streak: u32,
}

impl Default for ApproachGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ApproachGuard {
    pub fn new() -> Self {
        Self {
            ema: Ema::new(APPROACH_EMA_ALPHA),
            window: VecDeque::new(),
            streak: 0,
        }
    }

    /// Feed one scale sample. Returns `true` while the scale is stable (the
    /// counter may be fed); `false` while the person is approaching/leaving.
    pub fn update(&mut self, scale: f32) -> bool {
        if !scale.is_finite() {
            self.reset();
            return false;
        }
        let smoothed = self.ema.update(scale);
        self.window.push_back(smoothed);
        if self.window.len() > APPROACH_WINDOW {
            self.window.pop_front();
        }
        let n = self.window.len();
        if n < 4 {
            // Not enough history to judge a trend yet.
            self.streak = 0;
            return true;
        }
        let half = n / 2;
        let first: f32 = self.window.iter().take(half).sum::<f32>() / half as f32;
        let second: f32 = self.window.iter().skip(half).sum::<f32>() / (n - half) as f32;
        let mean = (first + second) / 2.0;
        // Trend robust to keypoint noise: jitter cancels in both half-means;
        // a steady approach/retreat shows up as a systematic difference.
        let drifting = mean > 0.0 && (second - first).abs() / mean > APPROACH_DRIFT;
        if drifting {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.streak = 0;
        }
        !drifting
    }

    /// True while the drift is sustained — the caller should drop the stale
    /// detector/EMA state and re-arm the guard.
    pub fn resetting(&self) -> bool {
        self.streak >= APPROACH_RESET_FRAMES
    }

    /// Forget the history (side switch / camera flip / pose loss).
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// Torso-openness values bounding the "camera on the body axis" warning.
///
/// `torso_openness` is the shoulder-line width divided by the torso length
/// (shoulder midpoint → hip midpoint), in normalized frame units. For an
/// UPRIGHT person facing the camera — the frontal view recommended for curls /
/// face pulls — both segments lie in the image plane and the ratio sits near
/// the body's real shoulder-to-torso proportion (~0.8–1.0). When the camera
/// sits on the body's LONG axis — the head- or feet-on view of a prone
/// exerciser — the torso foreshortens toward the camera while the shoulder line
/// spans the frame, pushing the ratio well above 1. That geometry is exactly
/// where the working joint's swing plane runs parallel to the optical axis: the
/// 2D joint angle stops reflecting the movement and reps cannot be counted.
/// The limits are deliberately generous so a legitimate frontal exercise never
/// trips them.
pub const AXIS_VIEW_WARN_OPENNESS: f32 = 1.5;

pub const AXIS_VIEW_CLEAR_OPENNESS: f32 = 1.2;

/// Consecutive frames above [`AXIS_VIEW_WARN_OPENNESS`] before warning, so the
/// banner does not flicker on a single keypoint glitch (~1 s at the throttled
/// detection rate).
const AXIS_VIEW_WARN_FRAMES: u32 = 25;

/// Non-blocking warning that the camera sits on the body's long axis (the
/// head- or feet-on view) instead of the side. In that geometry the joint angle
/// is measured in a plane parallel to the limb's swing and no longer reflects
/// the movement, so counting is unreliable no matter the thresholds.
///
/// Fed once per frame with the `torso_openness` reading. Hysteresis: warns
/// after [`AXIS_VIEW_WARN_FRAMES`] consecutive frames above
/// [`AXIS_VIEW_WARN_OPENNESS`], clears below [`AXIS_VIEW_CLEAR_OPENNESS`]; a
/// reading in the gap (or `None` when the pose is missing) holds the state.
#[derive(Debug, Clone)]
pub struct AxisViewGuard {
    streak: u32,
    warned: bool,
}

impl Default for AxisViewGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl AxisViewGuard {
    pub fn new() -> Self {
        Self {
            streak: 0,
            warned: false,
        }
    }

    /// Feed one frame's torso openness; returns whether the warning is active.
    pub fn update(&mut self, openness: Option<f32>) -> bool {
        match openness {
            Some(o) if o > AXIS_VIEW_WARN_OPENNESS => {
                self.streak = self.streak.saturating_add(1);
                if self.streak >= AXIS_VIEW_WARN_FRAMES {
                    self.warned = true;
                }
            }
            Some(o) if o < AXIS_VIEW_CLEAR_OPENNESS => {
                self.streak = 0;
                self.warned = false;
            }
            // In the hysteresis gap, or no pose this frame: hold the state.
            _ => {}
        }
        self.warned
    }

    /// Forget the history (camera flip / exercise change / pose loss).
    pub fn reset(&mut self) {
        self.streak = 0;
        self.warned = false;
    }

    /// Whether the warning is currently active.
    pub fn warned(&self) -> bool {
        self.warned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The axis-view guard warns only on SUSTAINED high openness (camera on the
    /// body axis) and clears on sustained low openness (side view); a brief
    /// glitch or a reading in the hysteresis gap must not flip it.
    #[test]
    fn axis_view_guard_hysteresis() {
        let mut g = AxisViewGuard::new();
        // Side view (low openness): never warns.
        for _ in 0..50 {
            assert!(!g.update(Some(0.3)));
        }
        // Upright frontal (openness ~0.9, below the clear limit): no warning.
        for _ in 0..50 {
            assert!(!g.update(Some(0.9)));
        }
        // Axial view: warns only after the sustained streak, not on one frame.
        // The streak limit is frame #WARN_FRAMES: frames 1..24 stay silent, the
        // 25th consecutive frame trips the warning.
        for i in 0..AXIS_VIEW_WARN_FRAMES as usize {
            let warned = g.update(Some(2.5));
            if i + 1 < AXIS_VIEW_WARN_FRAMES as usize {
                assert!(!warned, "frame {} must not warn yet", i + 1);
            } else {
                assert!(warned, "frame {} (streak limit) must warn", i + 1);
            }
        }
        assert!(g.warned());
        // A single dip into the gap holds the warning (no flicker).
        assert!(g.update(Some(1.35)));
        // Sustained side view clears it.
        for _ in 0..5 {
            assert!(!g.update(Some(0.4)));
        }
        assert!(!g.warned());
    }

    #[test]
    fn axis_view_guard_reset_and_none() {
        let mut g = AxisViewGuard::new();
        for _ in 0..(AXIS_VIEW_WARN_FRAMES as usize + 5) {
            g.update(Some(2.5));
        }
        assert!(g.warned());
        // None (pose missing) holds the state.
        assert!(g.update(None));
        g.reset();
        assert!(!g.warned());
        assert!(!g.update(None));
    }

    /// A steady approach (bone length growing ~1% per frame) must be flagged
    /// as unstable, and sustained drift must request a state reset.
    #[test]
    fn approach_guard_flags_steady_approach() {
        let mut g = ApproachGuard::new();
        let mut unstable_frames = 0;
        let mut reset_requested = false;
        for i in 0..40 {
            let scale = 0.10 * 1.01f32.powi(i);
            if !g.update(scale) {
                unstable_frames += 1;
            }
            if g.resetting() {
                reset_requested = true;
            }
        }
        assert!(
            unstable_frames >= 10,
            "approach not flagged: {unstable_frames}"
        );
        assert!(reset_requested, "sustained drift must request a reset");
    }

    /// A steady retreat must be flagged too (the trend is symmetric).
    #[test]
    fn approach_guard_flags_steady_retreat() {
        let mut g = ApproachGuard::new();
        let mut flagged = 0;
        for i in 0..40 {
            let scale = 0.20 * 0.99f32.powi(i);
            if !g.update(scale) {
                flagged += 1;
            }
        }
        assert!(flagged >= 10, "retreat not flagged: {flagged}");
    }

    /// A constant bone length (a real repetition does not change it) must stay
    /// stable even with realistic keypoint-level jitter.
    #[test]
    fn approach_guard_stays_stable_on_jitter() {
        let mut g = ApproachGuard::new();
        // ±4% pseudo-random jitter around a constant scale — larger than the
        // noise a real approach produces per frame; the half-means cancel it.
        for i in 0..80 {
            let phase = (i as f32 * 0.7).sin();
            let scale = 0.12 * (1.0 + 0.04 * phase);
            assert!(g.update(scale), "jitter must not flag an approach (i={i})");
            assert!(!g.resetting());
        }
    }

    #[test]
    fn approach_guard_rejects_non_finite_scale() {
        let mut g = ApproachGuard::new();
        assert!(!g.update(f32::NAN));
        assert!(!g.update(f32::INFINITY));
        assert!(g.update(0.1));
    }

    #[test]
    fn approach_guard_reset_clears_history() {
        let mut g = ApproachGuard::new();
        for i in 0..30 {
            g.update(0.10 * 1.01f32.powi(i));
        }
        assert!(g.resetting());
        g.reset();
        assert!(g.update(0.10));
        assert!(!g.resetting());
    }
}
