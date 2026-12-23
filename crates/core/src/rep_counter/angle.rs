//! Joint-angle geometry: the angle between three keypoints and frame-bounds
//! checks for keypoints.

/// Angle (degrees) between rays b->a and b->c at point b (2D coordinates).
pub fn angle_deg(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let v1 = (a.0 - b.0, a.1 - b.1);
    let v2 = (c.0 - b.0, c.1 - b.1);
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let n1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
    let n2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
    if !n1.is_finite() || !n2.is_finite() || n1 <= 1e-6 || n2 <= 1e-6 {
        return f32::NAN;
    }
    let cos = dot / (n1 * n2);
    if !cos.is_finite() {
        return f32::NAN;
    }
    // cos clamped to [-1, 1] against floating point errors
    cos.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Keypoints outside the frame (plus a margin) are unreliable: the model
/// extrapolates truncated limbs and the angle computed from them is garbage.
/// A raised arm leaving the frame, for example, drags a calibration range far
/// below the exercise's real one and strands the counter — such keypoints
/// must not reach the angle math.
pub const FRAME_MARGIN: f32 = 0.05;

pub fn keypoint_in_frame(x: f32, y: f32) -> bool {
    // NaN fails every comparison — a NaN keypoint is rejected.
    (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&x)
        && (-FRAME_MARGIN..=1.0 + FRAME_MARGIN).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keypoint_in_frame_bounds() {
        assert!(keypoint_in_frame(0.0, 0.0));
        assert!(keypoint_in_frame(1.0, 1.0));
        // Slight overshoot is tolerated (keypoints can land a hair outside).
        assert!(keypoint_in_frame(0.5, -0.03));
        // Clearly outside: a truncated limb.
        assert!(!keypoint_in_frame(1.2, 0.5));
        assert!(!keypoint_in_frame(-0.3, 0.5));
        // NaN fails every comparison — rejected.
        assert!(!keypoint_in_frame(f32::NAN, 0.5));
    }

    #[test]
    fn angle_deg_straight_and_right() {
        let straight = angle_deg((0.0, 0.0), (1.0, 0.0), (2.0, 0.0));
        assert!((straight - 180.0).abs() < 1e-4);
        let right = angle_deg((0.0, 1.0), (0.0, 0.0), (1.0, 0.0));
        assert!((right - 90.0).abs() < 1e-4);
    }

    #[test]
    fn angle_deg_degenerate_is_not_a_valid_zero() {
        assert!(angle_deg((0.0, 0.0), (0.0, 0.0), (1.0, 0.0)).is_nan());
        assert!(angle_deg((0.0, 0.0), (1.0, 0.0), (1.0, 0.0)).is_nan());
        assert!(angle_deg((f32::NAN, 0.0), (1.0, 0.0), (2.0, 0.0)).is_nan());
    }
}
