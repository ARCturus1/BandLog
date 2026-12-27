//! Threshold calibration from stroke samples: percentiles, margins,
//! reachability guards, the calibrated motion vector and the static-zone band.
//!
//! All values are in stroke units (fractions of the body scale) — the same
//! units the counter's thresholds live in.

use super::measure::normalize;
use super::spec::stroke_band_is_valid;

/// Largest deviation of a calibrated threshold from the exercise's typical
/// one that is still accepted (stroke units).
///
/// Far beyond it the calibration samples were garbage (truncated limb, extreme
/// proximity), so they are rejected and the previous thresholds are kept.
pub const CALIB_SANITY: f32 = 1.0;

/// Default guided-calibration margin, stroke units. Used when nothing is
/// stored yet. The margin pulls both thresholds inside the observed range.
pub const CALIB_DEFAULT_MARGIN: f32 = 0.10;

/// Bounds of the calibration-margin slider, stroke units.
pub const CALIB_MARGIN_MIN: f32 = 0.0;

pub const CALIB_MARGIN_MAX: f32 = 0.30;

/// Narrowest hysteresis band we will ever produce, stroke units.
const CALIB_MIN_BAND: f32 = 0.05;

/// Clamp a calibration margin into the slider range.
pub fn clamp_calib_margin(margin: f32) -> f32 {
    if margin.is_nan() {
        return CALIB_DEFAULT_MARGIN;
    }
    margin.clamp(CALIB_MARGIN_MIN, CALIB_MARGIN_MAX)
}

fn fallback_threshold_band(lo: f32) -> (f32, f32) {
    let lo = lo.clamp(-10.0, 10.0);
    if lo + CALIB_MIN_BAND <= 10.0 {
        (lo, lo + CALIB_MIN_BAND)
    } else {
        ((lo - CALIB_MIN_BAND).max(-10.0), lo)
    }
}

/// Thresholds from the observed stroke range [min; max] (guided calibration).
///
/// down = min + margin, up = max − margin; guarantees down < up.
pub fn thresholds_from_range(min: f32, max: f32, margin: f32) -> (f32, f32) {
    if !min.is_finite() || !max.is_finite() || min > max {
        return (0.0, 0.0);
    }
    let margin = clamp_calib_margin(margin);
    let down = min + margin;
    let up = (max - margin).max(down + CALIB_MIN_BAND);
    if stroke_band_is_valid(down, up) && up - down >= CALIB_MIN_BAND {
        (down, up)
    } else {
        fallback_threshold_band(min)
    }
}

/// Minimal share of the calibration samples that must cross each threshold.
const CALIB_REACH_MIN_FRAC: f32 = 0.10;

/// Stricter share required specifically for the `up` threshold: the rep
/// completes when the stroke climbs back above `up`, so `up` must sit at the
/// SUSTAINED top of the movement, not at a brief peak. 40% (not 30%) pulls
/// `up` off the calibration peak toward the typical top, so a set performed
/// slightly below the calibration peak still completes its reps instead of
/// parking in `Down`.
const CALIB_UP_REACH_FRAC: f32 = 0.40;

/// Robust calibration thresholds from the raw stroke samples of a session.
///
/// Anchored at the observed extremes (`min`/`max` inset by `margin`), not
/// at p5/p95: the bottom of a rep is held briefly, so p5 sits well above
/// the real bottom and a p5-anchored `down` strands the counter above the
/// dip it must cross. A reachability guard then moves an unattainable
/// threshold inward (single-frame strays drag the anchor, but only
/// sustained bands reach the required shares), bounded by
/// [`CALIB_MIN_BAND`].
pub fn calibrate_thresholds(samples: &[f32], margin: f32) -> (f32, f32) {
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && super::spec::STROKE_RANGE.contains(v))
        .collect();
    if s.is_empty() {
        return (0.0, 0.0);
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let (mut down, mut up) = thresholds_from_range(s[0], s[n - 1], margin);
    let need = ((n as f32) * CALIB_REACH_MIN_FRAC).ceil() as usize;
    let need_up = ((n as f32) * CALIB_UP_REACH_FRAC).ceil() as usize;
    while down + CALIB_MIN_BAND < up && s.iter().filter(|&&a| a < down).count() < need.max(1) {
        down += 0.02;
    }
    while up > down && s.iter().filter(|&&a| a > up).count() < need_up.max(1) {
        up -= 0.02;
    }
    if up < down + CALIB_MIN_BAND {
        down = (up - CALIB_MIN_BAND).max(lo);
    }
    if up < down + CALIB_MIN_BAND || !stroke_band_is_valid(down, up) {
        return fallback_threshold_band(lo);
    }
    (down, up)
}

/// Robust observed amplitude of a calibration sample set: `p95 - p5`.
///
/// Judges the SUSTAINED movement range, not the raw `max - min` that a single
/// transient keypoint stray inflates. Returns `None` for an empty set.
pub fn robust_amplitude(samples: &[f32]) -> Option<f32> {
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && super::spec::STROKE_RANGE.contains(v))
        .collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let hi = s[(n - 1) * 95 / 100];
    Some(hi - lo)
}

/// Fraction of the stroke offset applied to the `up` side. The `down` side
/// takes the FULL fraction — the behaviour the manual offset was tuned with —
/// while `up` takes half of it.
const STROKE_OFFSET_UP_FRAC: f32 = 0.5;

/// Safety factor for the `up` shift: at most this share of the room left
/// between the raised `down` and the original `up`.
const STROKE_OFFSET_UP_ROOM: f32 = 0.85;

/// Two-sided stroke offset: narrows the counting band from BOTH ends so
/// short-amplitude repetitions count. A manual runtime offset applied on top
/// of the calibrated thresholds. Returns `(down_eff, up_eff)`; `frac` is
/// clamped to [0, 0.9].
pub fn stroke_offset_band(down: f32, up: f32, frac: f32) -> (f32, f32) {
    if !stroke_band_is_valid(down, up) || !frac.is_finite() {
        return (down, up);
    }
    let frac = frac.clamp(0.0, 0.9);
    let width = up - down;
    let down_eff = down + frac * width;
    let room = (up - down_eff) * STROKE_OFFSET_UP_ROOM;
    let up_shift = (frac * width * STROKE_OFFSET_UP_FRAC).min(room);
    let result = (down_eff, up - up_shift);
    if stroke_band_is_valid(result.0, result.1) {
        result
    } else {
        (down, up)
    }
}

/// Minimum separation (in scale units) between the displacements at the two
/// stroke extremes that still yields a trustworthy motion direction.
const MOTION_VECTOR_MIN_SEP: f32 = 0.15;

/// Calibrated motion vector: the unit direction of the tracked point's travel
/// from the stroke's bottom extremum to its top extremum.
///
/// `disp_low` / `disp_high` are the raw displacements (tracked − reference,
/// frame units) recorded at the stroke's minimum and maximum during
/// calibration; `scale` normalizes them to scale units so the separation bar
/// is camera-distance invariant. `None` when the two extremes are too close
/// (the travel direction is undefined — keep the fallback axis).
pub fn motion_vector(disp_low: [f32; 2], disp_high: [f32; 2], scale: f32) -> Option<[f32; 2]> {
    if !scale.is_finite() || scale <= 1e-6 {
        return None;
    }
    let d = [
        (disp_high[0] - disp_low[0]) / scale,
        (disp_high[1] - disp_low[1]) / scale,
    ];
    let len = d[0].hypot(d[1]);
    if !len.is_finite() || len < MOTION_VECTOR_MIN_SEP {
        return None;
    }
    normalize(d)
}

/// Percentile share of the static-deviation samples used for the calibrated
/// zone band: the band must cover what the user actually held, not a stray.
const STATIC_BAND_PERCENTILE: usize = 95;

/// Extra slack added on top of the percentile deviation, stroke units.
const STATIC_BAND_MARGIN: f32 = 0.05;

/// Minimum zone band a calibration may produce, stroke units — a band tighter
/// than this would reject the user's own jitter.
const STATIC_BAND_MIN: f32 = 0.10;

/// Calibrated static-zone band: the p95 of the observed point-level deviations
/// plus a slack, floored at [`STATIC_BAND_MIN`].
///
/// The band adapts the "hands at neck level" zone to the user's actual hand
/// level (arm length, camera angle); `None` for an empty deviation set (the
/// spec band stays in use).
pub fn calibrated_static_band(deviations: &[f32]) -> Option<f32> {
    let mut s: Vec<f32> = deviations
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let p95 = s[(n - 1) * STATIC_BAND_PERCENTILE.min(99) / 100];
    Some((p95 + STATIC_BAND_MARGIN).max(STATIC_BAND_MIN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_never_returns_an_inverted_band() {
        let mut samples = vec![0.4; 10];
        samples.extend([0.5, 0.52, 0.9, 1.0]);
        let (down, up) = calibrate_thresholds(&samples, 0.05);
        assert!(stroke_band_is_valid(down, up));
        assert!(up - down >= CALIB_MIN_BAND);
    }

    /// Brief bottom (3 of 23 samples at 0.55–0.65, rest standing at 0.95):
    /// `down` must anchor near the bottom, not at p5+margin (~0.70), which
    /// the smoothed dip barely crosses.
    #[test]
    fn calibrate_thresholds_anchor_down_at_brief_bottom() {
        let mut samples = vec![0.95; 20];
        samples.extend([0.55, 0.6, 0.65]);
        let (down, up) = calibrate_thresholds(&samples, CALIB_DEFAULT_MARGIN);
        assert!((0.55..0.7).contains(&down), "down={down}");
        assert!((0.84..0.95).contains(&up), "up={up}");
        assert!(stroke_band_is_valid(down, up));
    }

    #[test]
    fn thresholds_from_range_insets_and_orders() {
        let (down, up) = thresholds_from_range(-0.2, 0.9, CALIB_DEFAULT_MARGIN);
        assert!((down - (-0.1)).abs() < 1e-6);
        assert!((up - 0.8).abs() < 1e-6);
        assert!(down < up);
    }

    #[test]
    fn thresholds_follow_the_margin() {
        let (down_big, up_big) = thresholds_from_range(-0.2, 0.9, 0.2);
        let (down_small, up_small) = thresholds_from_range(-0.2, 0.9, 0.05);
        assert!(down_big > down_small);
        assert!(up_big < up_small);
        let (down_zero, up_zero) = thresholds_from_range(-0.2, 0.9, 0.0);
        assert!((down_zero - (-0.2)).abs() < 1e-6);
        assert!((up_zero - 0.9).abs() < 1e-6);
    }

    #[test]
    fn margin_is_clamped() {
        assert_eq!(clamp_calib_margin(-0.5), CALIB_MARGIN_MIN);
        assert_eq!(clamp_calib_margin(9.0), CALIB_MARGIN_MAX);
        assert_eq!(clamp_calib_margin(0.075), 0.075);
        assert_eq!(clamp_calib_margin(f32::NAN), CALIB_DEFAULT_MARGIN);
    }

    /// One-frame stray far below the stable bottom hold must not drag the
    /// range, and `down` must land inside the reachable bottom band.
    #[test]
    fn calibrate_thresholds_ignore_transient_dips() {
        let mut s: Vec<f32> = vec![-0.9]; // transient dip
        for a in [-0.2, -0.15, -0.1, -0.05, 0.0] {
            s.extend([a; 4]);
        }
        for a in [0.7, 0.75, 0.8, 0.85] {
            s.extend([a; 4]);
        }
        let (down, up) = calibrate_thresholds(&s, CALIB_DEFAULT_MARGIN);
        assert!(down > -0.5, "down={down} dragged by the dip");
        assert!(down < 0.0, "down={down} unreachable from the bottom band");
        assert!(up > 0.6 && up < 0.85, "up={up}");
        assert!(down < up);
    }

    #[test]
    fn calibrate_thresholds_empty_samples() {
        assert_eq!(calibrate_thresholds(&[], 0.1), (0.0, 0.0));
    }

    #[test]
    fn robust_amplitude_ignores_transient_strays() {
        let mut s: Vec<f32> = Vec::new();
        for a in [0.3, 0.35, 0.4, 0.45, 0.5] {
            for _ in 0..12 {
                s.push(a);
            }
        }
        for a in [-0.5, -0.6] {
            s.push(a);
        }
        let robust = robust_amplitude(&s).unwrap();
        assert!(robust < 0.35, "robust amp {robust} should reflect the band");
        assert!(robust < 1.1);
    }

    #[test]
    fn stroke_offset_band_shortens_the_stroke_from_both_ends() {
        let (d0, u0) = stroke_offset_band(-0.1, 0.5, 0.0);
        assert!((d0 - (-0.1)).abs() < 1e-6);
        assert!((u0 - 0.5).abs() < 1e-6);
        let (d1, u1) = stroke_offset_band(-0.1, 0.5, 0.5);
        // down rises by the full half-band: -0.1 + 0.3 = 0.2
        assert!((d1 - 0.2).abs() < 1e-6);
        // up falls by half of that: 0.5 - 0.15 = 0.35
        assert!((u1 - 0.35).abs() < 1e-6);
        assert!(d1 > d0);
        assert!(u1 < u0);
    }

    #[test]
    fn stroke_offset_band_never_inverts_the_band() {
        for &(down, up) in &[(-0.1, -0.05), (0.2, 0.5), (-1.0, -0.9), (-0.1, 0.5)] {
            let (d, u) = stroke_offset_band(down, up, 0.9);
            assert!(d < u, "band inverted for ({down}, {up}): ({d}, {u})");
            assert!(d.is_finite() && u.is_finite());
        }
        let (d_hi, u_hi) = stroke_offset_band(-0.1, 0.5, 5.0);
        assert!(d_hi <= 0.5);
        assert!(u_hi >= d_hi);
        let (d_lo, u_lo) = stroke_offset_band(-0.1, 0.5, -1.0);
        assert!(d_lo >= -0.1);
        assert!(u_lo <= 0.5);
    }

    /// The calibrated motion vector: the direction from the bottom-extremum
    /// displacement to the top-extremum displacement, normalized.
    #[test]
    fn motion_vector_is_the_travel_direction() {
        // Bottom: knee 0.3 above the hip (deep squat); top: knee 0.3 below.
        let disp_low = [0.0, -0.09];
        let disp_high = [0.0, 0.09];
        let v = motion_vector(disp_low, disp_high, 0.3).unwrap();
        // Direction bottom→top = +y (downward in image coords).
        assert!((v[0] - 0.0).abs() < 1e-6);
        assert!((v[1] - 1.0).abs() < 1e-6);
        // Diagonal travel.
        let v2 = motion_vector([0.0, 0.0], [0.06, 0.08], 0.2).unwrap();
        assert!((v2[0] - 0.6).abs() < 1e-6);
        assert!((v2[1] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn motion_vector_rejects_degenerate_separation() {
        // Extremums barely apart: the direction is noise — keep the fallback.
        assert!(motion_vector([0.0, 0.1], [0.0, 0.105], 0.3).is_none());
        // Degenerate scale.
        assert!(motion_vector([0.0, 0.0], [0.3, 0.0], 0.0).is_none());
    }

    #[test]
    fn calibrated_static_band_covers_the_observed_deviations() {
        // Deviations up to 0.12 (hand hovering below the neck level).
        let devs: Vec<f32> = (0..20).map(|i| 0.12 - i as f32 * 0.005).collect();
        let band = calibrated_static_band(&devs).unwrap();
        assert!(band >= 0.12, "band {band} must cover the p95 deviation");
        // Empty set: no calibration — the spec band stays.
        assert!(calibrated_static_band(&[]).is_none());
        // A tiny deviation set still floors at the minimum band.
        let band2 = calibrated_static_band(&[0.01, 0.02]).unwrap();
        assert!((band2 - STATIC_BAND_MIN).abs() < 1e-6);
    }
}
