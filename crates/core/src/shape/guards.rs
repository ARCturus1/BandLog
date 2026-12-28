//! Guards that suppress counting when the geometry is unreliable: the camera
//! sitting on the body's long axis (the head/feet-on view).

/// Torso-openness values bounding the "camera on the body axis" warning.
pub const AXIS_VIEW_WARN_OPENNESS: f32 = 1.5;

pub const AXIS_VIEW_CLEAR_OPENNESS: f32 = 1.2;

/// How long (ms) the openness must stay above [`AXIS_VIEW_WARN_OPENNESS`]
/// before warning, so the banner does not flicker on a single keypoint
/// glitch (~1 s at any frame rate).
const AXIS_VIEW_WARN_MS: u64 = 1000;

/// Non-blocking warning that the camera sits on the body's long axis (the
/// head- or feet-on view) instead of the side: the stroke measured in that
/// geometry no longer reflects the movement.
///
/// Hysteresis: warns after [`AXIS_VIEW_WARN_MS`] of continuous openness above
/// [`AXIS_VIEW_WARN_OPENNESS`], clears below [`AXIS_VIEW_CLEAR_OPENNESS`]; a
/// reading in the gap (or `None` when the pose is missing) holds the state.
#[derive(Debug, Clone)]
pub struct AxisViewGuard {
    since: Option<u64>,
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
            since: None,
            warned: false,
        }
    }

    /// Feed one frame's torso openness at monotonic time `now_ms`; returns
    /// whether the warning is active.
    pub fn update(&mut self, openness: Option<f32>, now_ms: u64) -> bool {
        match openness {
            Some(o) if o > AXIS_VIEW_WARN_OPENNESS => {
                let start = *self.since.get_or_insert(now_ms);
                if now_ms.saturating_sub(start) >= AXIS_VIEW_WARN_MS {
                    self.warned = true;
                }
            }
            Some(o) if o < AXIS_VIEW_CLEAR_OPENNESS => {
                self.since = None;
                self.warned = false;
            }
            _ => {}
        }
        self.warned
    }

    /// Forget the history (camera flip / exercise change / pose loss).
    pub fn reset(&mut self) {
        self.since = None;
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
        for i in 0..50 {
            assert!(!g.update(Some(0.3), i * 40));
        }
        for i in 0..50 {
            assert!(!g.update(Some(0.9), 2000 + i * 40));
        }
        // 999 ms of openness above the warn level: no warning yet.
        assert!(!g.update(Some(2.5), 4000));
        assert!(!g.update(Some(2.5), 4999));
        // 1000 ms: warns.
        assert!(g.update(Some(2.5), 5000));
        assert!(g.warned());
        // A reading in the gap (1.35) holds the warning.
        assert!(g.update(Some(1.35), 5100));
        for i in 0..5 {
            assert!(!g.update(Some(0.4), 5200 + i * 40));
        }
        assert!(!g.warned());
    }

    #[test]
    fn axis_view_guard_reset_and_none() {
        let mut g = AxisViewGuard::new();
        g.update(Some(2.5), 0);
        assert!(g.update(Some(2.5), AXIS_VIEW_WARN_MS));
        assert!(g.warned());
        // Missing pose holds the state.
        assert!(g.update(None, AXIS_VIEW_WARN_MS + 100));
        g.reset();
        assert!(!g.warned());
        assert!(!g.update(None, AXIS_VIEW_WARN_MS + 200));
    }
}
