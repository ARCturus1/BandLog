//! Guards that suppress counting when the geometry is unreliable: the camera
//! sitting on the body's long axis (the head/feet-on view).

/// Torso-openness values bounding the "camera on the body axis" warning.
pub const AXIS_VIEW_WARN_OPENNESS: f32 = 1.5;

pub const AXIS_VIEW_CLEAR_OPENNESS: f32 = 1.2;

/// Consecutive frames above [`AXIS_VIEW_WARN_OPENNESS`] before warning, so the
/// banner does not flicker on a single keypoint glitch (~1 s at the throttled
/// detection rate).
const AXIS_VIEW_WARN_FRAMES: u32 = 25;

/// Non-blocking warning that the camera sits on the body's long axis (the
/// head- or feet-on view) instead of the side: the stroke measured in that
/// geometry no longer reflects the movement.
///
/// Hysteresis: warns after [`AXIS_VIEW_WARN_FRAMES`] consecutive frames above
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

    #[test]
    fn axis_view_guard_hysteresis() {
        let mut g = AxisViewGuard::new();
        for _ in 0..50 {
            assert!(!g.update(Some(0.3)));
        }
        for _ in 0..50 {
            assert!(!g.update(Some(0.9)));
        }
        for i in 0..AXIS_VIEW_WARN_FRAMES as usize {
            let warned = g.update(Some(2.5));
            if i + 1 < AXIS_VIEW_WARN_FRAMES as usize {
                assert!(!warned, "frame {} must not warn yet", i + 1);
            } else {
                assert!(warned, "frame {} (streak limit) must warn", i + 1);
            }
        }
        assert!(g.warned());
        assert!(g.update(Some(1.35)));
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
        assert!(g.update(None));
        g.reset();
        assert!(!g.warned());
        assert!(!g.update(None));
    }
}
