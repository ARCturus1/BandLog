//! Session intensity classification (light / moderate / heavy).

use serde::{Deserialize, Serialize};

/// Load-score weight of each intensity level (Heavy = full load), used in the
/// weekly "load score".
const LOAD_FACTOR_HEAVY: f64 = 1.00;
const LOAD_FACTOR_MODERATE: f64 = 0.60;
const LOAD_FACTOR_LIGHT: f64 = 0.25;

/// Average-RIR boundaries: `rir <= RIR_HEAVY_MAX` → Heavy,
/// `rir <= RIR_MODERATE_MAX` → Moderate, otherwise Light.
const RIR_HEAVY_MAX: f64 = 1.0;
const RIR_MODERATE_MAX: f64 = 3.0;

/// Relative-load (peak load vs 30-day e1RM) boundaries: `p >= REL_LOAD_HEAVY_MIN`
/// → Heavy, `p >= REL_LOAD_MODERATE_MIN` → Moderate, otherwise Light.
const REL_LOAD_HEAVY_MIN: f64 = 0.90;
const REL_LOAD_MODERATE_MIN: f64 = 0.75;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intensity {
    /// Light: technique, recovery work, RIR 4+
    Light,
    /// Moderate: working, RIR 2–3
    #[default]
    Moderate,
    /// Heavy: to failure, RIR 0–1
    Heavy,
}

impl Intensity {
    pub const ALL: [Intensity; 3] = [Intensity::Light, Intensity::Moderate, Intensity::Heavy];

    /// Weight of a level in the weekly "load score".
    pub fn load_factor(self) -> f64 {
        match self {
            Intensity::Heavy => LOAD_FACTOR_HEAVY,
            Intensity::Moderate => LOAD_FACTOR_MODERATE,
            Intensity::Light => LOAD_FACTOR_LIGHT,
        }
    }
}

/// Where the label came from. Manual is never overwritten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntensitySource {
    /// Chosen by the user
    Manual,
    /// Computed from RIR / load
    Inferred,
    /// From a template, or just Moderate
    #[default]
    Default,
}

/// Estimate from the session's average RIR.
pub fn from_rir(avg_rir: Option<f64>) -> Option<Intensity> {
    let rir = avg_rir?;
    Some(if rir <= RIR_HEAVY_MAX {
        Intensity::Heavy
    } else if rir <= RIR_MODERATE_MAX {
        Intensity::Moderate
    } else {
        Intensity::Light
    })
}

/// Estimate by relative load: share of peak load over the 30-day e1RM.
pub fn from_relative_load(peak_to_e1rm: Option<f64>) -> Option<Intensity> {
    let p = peak_to_e1rm?;
    Some(if p >= REL_LOAD_HEAVY_MIN {
        Intensity::Heavy
    } else if p >= REL_LOAD_MODERATE_MIN {
        Intensity::Moderate
    } else {
        Intensity::Light
    })
}

/// Combined: RIR first, otherwise the relative load.
pub fn infer(avg_rir: Option<f64>, rel_load: Option<f64>) -> Intensity {
    from_rir(avg_rir)
        .or_else(|| from_relative_load(rel_load))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rir_thresholds() {
        assert_eq!(from_rir(Some(1.0)), Some(Intensity::Heavy));
        assert_eq!(from_rir(Some(0.0)), Some(Intensity::Heavy));
        assert_eq!(from_rir(Some(2.0)), Some(Intensity::Moderate));
        assert_eq!(from_rir(Some(3.0)), Some(Intensity::Moderate));
        assert_eq!(from_rir(Some(3.5)), Some(Intensity::Light));
        assert_eq!(from_rir(None), None);
    }

    #[test]
    fn relative_load_thresholds() {
        assert_eq!(from_relative_load(Some(0.90)), Some(Intensity::Heavy));
        assert_eq!(from_relative_load(Some(0.80)), Some(Intensity::Moderate));
        assert_eq!(from_relative_load(Some(0.50)), Some(Intensity::Light));
        assert_eq!(from_relative_load(None), None);
    }

    #[test]
    fn infer_falls_back() {
        assert_eq!(infer(Some(0.5), None), Intensity::Heavy);
        assert_eq!(infer(None, Some(0.95)), Intensity::Heavy);
        assert_eq!(infer(None, None), Intensity::Moderate);
    }

    #[test]
    fn load_factors() {
        assert!(Intensity::Heavy.load_factor() > Intensity::Moderate.load_factor());
        assert!(Intensity::Moderate.load_factor() > Intensity::Light.load_factor());
    }
}
