//! Threshold calibration from raw angle samples: percentiles, margins,
//! reachability guards and runtime stroke offsets.

use super::types::thresholds_are_valid;

/// Largest deviation of a calibrated threshold from the exercise's typical
/// one that is still accepted (degrees).
///
/// Far beyond it the calibration samples were garbage — the person was too
/// close to the camera and the working limb was truncated at the frame edge,
/// so the observed range sits far below the real movement range. Saving such
/// thresholds strands the counter (the bottom never reaches `down`), so they
/// are rejected and the previous thresholds are kept.
pub const CALIB_SANITY_DEG: f32 = 30.0;

/// Default guided-calibration margin, degrees. Used when nothing is stored yet.
///
/// The margin pulls both thresholds inside the observed range: the user has to
/// go a bit deeper than their minimum and a bit higher than their maximum for
/// a repetition to count. A bigger margin = stricter counting, a smaller one =
/// closer to the raw extremes.
pub const CALIB_DEFAULT_MARGIN: f32 = 10.0;

/// Bounds of the calibration-margin slider (degrees).
pub const CALIB_MARGIN_MIN: f32 = 0.0;

pub const CALIB_MARGIN_MAX: f32 = 20.0;

/// Narrowest hysteresis band we will ever produce, degrees.
/// A wide margin on a small observed range would otherwise push `up` below
/// `down` and invert the state machine.
const CALIB_MIN_BAND: f32 = 5.0;

/// Clamp a calibration margin into the slider range.
///
/// Negative and NaN would silently break the thresholds, so they are folded
/// back into the allowed range.
pub fn clamp_calib_margin(margin: f32) -> f32 {
    if margin.is_nan() {
        return CALIB_DEFAULT_MARGIN;
    }
    margin.clamp(CALIB_MARGIN_MIN, CALIB_MARGIN_MAX)
}

/// Thresholds from the observed angle range [min; max] (guided calibration).
///
/// down = min + margin, up = max − margin; guarantees down < up.
///
/// `margin` is the per-exercise calibration margin from `pose_config`
/// (see `CALIB_DEFAULT_MARGIN`); pass `clamp_calib_margin`'s result.
/// The margin never shrinks the band below `CALIB_MIN_BAND`.
fn fallback_threshold_band(lo: f32) -> (f32, f32) {
    let lo = lo.clamp(0.0, 180.0);
    if lo + CALIB_MIN_BAND <= 180.0 {
        (lo, lo + CALIB_MIN_BAND)
    } else {
        ((lo - CALIB_MIN_BAND).max(0.0), lo)
    }
}

pub fn thresholds_from_range(min: f32, max: f32, margin: f32) -> (f32, f32) {
    if !min.is_finite() || !max.is_finite() || min > max {
        return (0.0, 0.0);
    }
    let margin = clamp_calib_margin(margin);
    let down = min + margin;
    let up = (max - margin).max(down + CALIB_MIN_BAND);
    if thresholds_are_valid(down, up) && up - down >= CALIB_MIN_BAND {
        (down, up)
    } else {
        fallback_threshold_band(min)
    }
}

/// Minimal share of the calibration samples that must cross each threshold.
/// Below it the threshold sits in a gap of the observed distribution the user
/// cannot reproduce (e.g. a noisy press bottom swings far below its stable
/// hold), so it gets moved inward until it is attainable.
const CALIB_REACH_MIN_FRAC: f32 = 0.10;

/// Stricter share required specifically for the `up` threshold. The rep
/// completes when the angle climbs back above `up` for `confirm_frames`
/// consecutive frames, so `up` must sit at the SUSTAINED top of the movement,
/// not at a brief peak. A threshold placed at the p95 peak is reachable only
/// for slow, full calibration reps: faster working reps produce shorter peaks
/// (and the smoothing EMA lags them), so the angle never holds above `up` and
/// no repetition ever counts. Requiring a larger fraction of samples above
/// `up` pulls it down into the range the working reps actually sustain.
const CALIB_UP_REACH_FRAC: f32 = 0.30;

/// Robust calibration thresholds from the raw angle samples of a calibration
/// session.
///
/// Percentiles (p5/p95) discard single-frame keypoint dips and spikes that
/// would otherwise drag the range to extremes the user never holds; the
/// `margin` then insets both thresholds as in [`thresholds_from_range`].
/// A reachability guard follows: if fewer than ~10% of the samples sat past
/// a threshold, it is moved inward (down up, down up toward the bulk for
/// `down`, down toward the bulk for `up`) until it is attainable, bounded
/// by `CALIB_MIN_BAND`.
pub fn calibrate_thresholds(samples: &[f32], margin: f32) -> (f32, f32) {
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && (0.0..=180.0).contains(v))
        .collect();
    if s.is_empty() {
        return (0.0, 0.0);
    }
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    let lo = s[(n - 1) * 5 / 100];
    let hi = s[(n - 1) * 95 / 100];
    let (mut down, mut up) = thresholds_from_range(lo, hi, margin);
    let need = ((n as f32) * CALIB_REACH_MIN_FRAC).ceil() as usize;
    let need_up = ((n as f32) * CALIB_UP_REACH_FRAC).ceil() as usize;
    // down must be reachable: enough samples actually went below it.
    while down + CALIB_MIN_BAND < up && s.iter().filter(|&&a| a < down).count() < need.max(1) {
        down += 2.0;
    }
    // up must be reachable by the sustained top, not a brief peak: require a
    // larger share of samples above it (see `CALIB_UP_REACH_FRAC`). The step
    // is allowed to cross down + band; the reconcile below restores order.
    while up > down && s.iter().filter(|&&a| a > up).count() < need_up.max(1) {
        up -= 2.0;
    }
    // The guards can move past each other on lumpy distributions — keep the
    // band ordered by pulling `down` back under `up` (still reachable, since
    // `down` only ever moves up toward the bulk of the samples).
    if up < down + CALIB_MIN_BAND {
        down = (up - CALIB_MIN_BAND).max(lo);
    }
    if up < down + CALIB_MIN_BAND || !thresholds_are_valid(down, up) {
        return fallback_threshold_band(lo);
    }
    (down, up)
}

/// Robust observed amplitude of a calibration sample set: `p95 - p5`.
///
/// The amplitude guard must judge the SUSTAINED movement range, not the raw
/// `max - min`: a single transient keypoint dip or spike (a garbage frame from
/// a truncated limb or a perspective glitch) inflates the raw range and lets a
/// session that never actually moved through its full range pass as adequate.
/// Observed in the field (axial camera view): samples hovered at 135–164° with
/// stray dips to 70° — raw amp 97° (would pass the guard) but p5/p95 amp 29°
/// (far too shallow to calibrate against). Percentiles discard the strays and
/// measure what the person actually held; [`calibrate_thresholds`] already
/// places the thresholds from these same percentiles, so the guard and the
/// thresholds now judge the same range.
///
/// Returns `None` for an empty sample set.
pub fn robust_amplitude(samples: &[f32]) -> Option<f32> {
    let mut s: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && (0.0..=180.0).contains(v))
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
/// takes the FULL fraction — that is the behaviour the manual offset was tuned
/// with, so keeping it whole means existing tuning never regresses — while
/// `up` takes half of it, tolerating a top that falls short of the calibrated
/// `up` as well.
const STROKE_OFFSET_UP_FRAC: f32 = 0.5;

/// Safety factor for the `up` shift: it may use at most this share of the room
/// left between the raised `down` and the original `up`. Keeps the band width
/// strictly positive even at `frac = 0.9`, so the band can never invert (an
/// inverted `down >= up` band would be rejected by `set_thresholds`).
const STROKE_OFFSET_UP_ROOM: f32 = 0.85;

/// Two-sided stroke offset: narrows the counting band from BOTH ends so
/// short-amplitude repetitions count whether the limb stops short at the
/// bottom OR falls short at the top.
///
/// - `down` rises toward `up` by the full `frac` (tolerates a shallow bottom —
///   the original one-sided behaviour, preserved).
/// - `up` falls toward `down` by `frac * STROKE_OFFSET_UP_FRAC`, capped to
///   `STROKE_OFFSET_UP_ROOM` of the room left under `up`.
///
/// A manual runtime offset applied on top of the calibrated thresholds.
/// Returns `(down_eff, up_eff)`; `frac` is clamped to [0, 0.9] so an
/// out-of-range slider value cannot strand the band.
pub fn stroke_offset_band(down: f32, up: f32, frac: f32) -> (f32, f32) {
    if !thresholds_are_valid(down, up) || !frac.is_finite() {
        return (down, up);
    }
    let frac = frac.clamp(0.0, 0.9);
    let width = up - down;
    // Raise `down` toward `up`: a shallow bottom still confirms the phase.
    let down_eff = down + frac * width;
    // Lower `up` toward `down`: a top short of the calibrated `up` still
    // confirms the rep. Capped so the band keeps a positive width.
    let room = (up - down_eff) * STROKE_OFFSET_UP_ROOM;
    let up_shift = (frac * width * STROKE_OFFSET_UP_FRAC).min(room);
    let result = (down_eff, up - up_shift);
    if thresholds_are_valid(result.0, result.1) {
        result
    } else {
        (down, up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_never_returns_an_inverted_band() {
        let mut samples = vec![137.72; 10];
        samples.extend([147.84, 148.09, 189.11, 199.77]);
        let (down, up) = calibrate_thresholds(&samples, 0.5);
        assert!(thresholds_are_valid(down, up));
        assert!(up - down >= CALIB_MIN_BAND);
    }

    #[test]
    fn thresholds_from_range_insets_and_orders() {
        let (down, up) = thresholds_from_range(85.0, 170.0, CALIB_DEFAULT_MARGIN);
        assert!((down - 95.0).abs() < 1e-3);
        assert!((up - 160.0).abs() < 1e-3);
        assert!(down < up);
    }

    #[test]
    fn thresholds_from_range_narrow_keeps_order() {
        let (down, up) = thresholds_from_range(150.0, 160.0, CALIB_DEFAULT_MARGIN);
        assert!(down < up, "down={down} up={up}");
    }

    #[test]
    fn thresholds_follow_the_margin() {
        // A bigger margin sits deeper inside the observed range.
        let (down_big, up_big) = thresholds_from_range(85.0, 170.0, 18.0);
        let (down_small, up_small) = thresholds_from_range(85.0, 170.0, 2.0);
        assert!(down_big > down_small, "down {down_big} vs {down_small}");
        assert!(up_big < up_small, "up {up_big} vs {up_small}");
        // zero margin = the raw extremes
        let (down_zero, up_zero) = thresholds_from_range(85.0, 170.0, 0.0);
        assert!((down_zero - 85.0).abs() < 1e-3);
        assert!((up_zero - 170.0).abs() < 1e-3);
    }

    #[test]
    fn wide_margin_on_small_range_keeps_order() {
        // 12° range with a 20° margin would invert the band without the clamp.
        let (down, up) = thresholds_from_range(150.0, 162.0, 20.0);
        assert!(down < up, "down={down} up={up}");
        assert!(
            (up - down) >= CALIB_MIN_BAND - 1e-3,
            "band too narrow: down={down} up={up}"
        );
    }

    #[test]
    fn margin_is_clamped() {
        assert_eq!(clamp_calib_margin(-5.0), CALIB_MARGIN_MIN);
        assert_eq!(clamp_calib_margin(99.0), CALIB_MARGIN_MAX);
        assert_eq!(clamp_calib_margin(7.5), 7.5);
        // NaN must not leak into the thresholds
        assert_eq!(clamp_calib_margin(f32::NAN), CALIB_DEFAULT_MARGIN);
    }

    /// One-frame keypoint dip far below the stable bottom hold, plus a normal
    /// bottom band (60–90) and a top band (125–140): the dip must not drag
    /// the range, and `down` must land inside the reachable bottom band.
    #[test]
    fn calibrate_thresholds_ignore_transient_dips() {
        let mut s: Vec<f32> = vec![45.0]; // transient dip
        for a in [60.0, 65.0, 70.0, 75.0, 80.0, 85.0, 90.0, 70.0, 65.0, 60.0] {
            s.push(a);
        }
        for a in [125.0, 130.0, 135.0, 140.0, 130.0, 128.0, 132.0, 138.0] {
            s.push(a);
        }
        let (down, up) = calibrate_thresholds(&s, CALIB_DEFAULT_MARGIN);
        assert!(down > 55.0, "down={down} dragged by the dip");
        assert!(down < 90.0, "down={down} unreachable from the bottom band");
        assert!(up > 120.0 && up < 140.0, "up={up}");
        assert!(down < up);
    }

    /// A threshold sitting in an empty gap of the distribution is moved
    /// inward until enough samples cross it.
    #[test]
    fn calibrate_thresholds_reachability_guard() {
        // 20 samples at 60–80 (bottom) and 2 at 150 (spiky top): with a big
        // margin `up` would sit above almost nothing and must come down.
        let mut s: Vec<f32> = Vec::new();
        for a in [60.0, 65.0, 70.0, 75.0, 80.0, 62.0, 68.0, 74.0, 78.0, 66.0] {
            s.push(a);
            s.push(a);
        }
        s.push(150.0);
        s.push(150.0);
        let (down, up) = calibrate_thresholds(&s, 20.0);
        let above = s.iter().filter(|&&a| a > up).count();
        assert!(
            above >= (s.len() as f32 * CALIB_REACH_MIN_FRAC).ceil() as usize,
            "up={up} unreachable: only {above} samples above"
        );
        assert!(down < up);
    }

    /// The `up` threshold must sit at the sustained top, not at a brief peak:
    /// faster working reps produce shorter peaks (and the smoothing EMA lags
    /// them), so a threshold parked at the spike is never reached and no rep
    /// counts. A larger reachability share for `up` pulls it into the range the
    /// working reps actually sustain.
    #[test]
    fn calibrate_up_threshold_avoids_a_brief_peak() {
        let mut s: Vec<f32> = Vec::new();
        // Bottom band.
        for a in [70.0, 75.0, 80.0, 85.0, 90.0] {
            s.push(a);
            s.push(a);
            s.push(a);
            s.push(a);
        }
        // Sustained top band (~150-160): where the working reps actually hold.
        for a in [150.0, 155.0, 158.0, 160.0] {
            s.push(a);
            s.push(a);
            s.push(a);
        }
        // A brief cluster at full extension: more than the old 10% reach floor
        // (so the old rule would park `up` here) but below the sustained top.
        for a in [176.0, 179.0] {
            s.push(a);
            s.push(a);
            s.push(a);
            s.push(a);
        }
        let (down, up) = calibrate_thresholds(&s, CALIB_DEFAULT_MARGIN);
        // `up` must drop to the sustained top (~150-160), not sit at the
        // 176-179 cluster; otherwise faster reps never climb above it.
        assert!(up < 165.0, "up={up} parked at the brief peak");
        assert!(up >= 145.0, "up={up} fell below the sustained top");
        assert!(down < up);
    }

    #[test]
    fn calibrate_thresholds_empty_samples() {
        assert_eq!(calibrate_thresholds(&[], 10.0), (0.0, 0.0));
    }

    /// The amplitude guard must judge the sustained range, not stray frames:
    /// a session hovering at 135–164° with a few garbage dips to 70° has a raw
    /// amp of ~97° but a robust (p5/p95) amp of ~29° — the guard must see the
    /// latter and reject it as too shallow.
    #[test]
    fn robust_amplitude_ignores_transient_strays() {
        let mut s: Vec<f32> = Vec::new();
        // Sustained hover band.
        for a in [135.0, 140.0, 145.0, 150.0, 155.0, 160.0, 164.0] {
            for _ in 0..12 {
                s.push(a);
            }
        }
        // A handful of garbage frames far below the band.
        for a in [70.0, 74.0, 68.0] {
            s.push(a);
        }
        let robust = robust_amplitude(&s).unwrap();
        let raw =
            s.iter().cloned().fold(f32::MIN, f32::max) - s.iter().cloned().fold(f32::MAX, f32::min);
        assert!(
            robust < 35.0,
            "robust amp {robust} should reflect the sustained band"
        );
        assert!(raw > 90.0, "raw amp {raw} is inflated by the strays");
        assert!(robust < raw);
    }

    #[test]
    fn robust_amplitude_empty_and_single() {
        assert_eq!(robust_amplitude(&[]), None);
        assert_eq!(robust_amplitude(&[120.0]), Some(0.0));
    }

    #[test]
    fn stroke_offset_band_shortens_the_stroke_from_both_ends() {
        // frac 0 keeps the calibrated band untouched.
        let (d0, u0) = stroke_offset_band(90.0, 160.0, 0.0);
        assert!((d0 - 90.0).abs() < 1e-4);
        assert!((u0 - 160.0).abs() < 1e-4);
        // frac 0.5: down rises by the full half-band (90 + 35 = 125) ...
        let (d1, u1) = stroke_offset_band(90.0, 160.0, 0.5);
        assert!((d1 - 125.0).abs() < 1e-4);
        // ... and up falls by half of that (160 - 17.5 = 142.5): two-sided.
        assert!((u1 - 142.5).abs() < 1e-4);
        // The band always narrows (both thresholds move toward each other).
        assert!(d1 > d0);
        assert!(u1 < u0);
    }

    #[test]
    fn stroke_offset_band_never_inverts_the_band() {
        // Even at the clamp ceiling (frac 0.9) and on a narrow band the result
        // stays ordered (down_eff < up_eff) with a positive width.
        for &(down, up) in &[(90.0, 95.0), (53.0, 84.0), (0.0, 10.0), (90.0, 160.0)] {
            let (d, u) = stroke_offset_band(down, up, 0.9);
            assert!(d < u, "band inverted for ({down}, {up}): ({d}, {u})");
            assert!(d.is_finite() && u.is_finite());
        }
        // Clamped fractions: out-of-range values cannot push past the bounds.
        let (d_hi, u_hi) = stroke_offset_band(90.0, 160.0, 5.0);
        assert!(d_hi <= 160.0);
        assert!(u_hi >= d_hi);
        let (d_lo, u_lo) = stroke_offset_band(90.0, 160.0, -1.0);
        assert!(d_lo >= 90.0);
        assert!(u_lo <= 160.0);
    }
}
