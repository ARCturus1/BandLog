//! Load computation: weights + bands → the working point in kg.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::band::BandSpec;
use crate::error::Error;

/// Band selection in a set: which one and at what stretch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BandSel {
    pub band_id: String,
    /// percent stretch at the peak point (0..=120)
    pub stretch_pct: f64,
}

/// Input for computing the load of one set.
#[derive(Clone, Debug)]
pub struct LoadInput {
    /// Constant load (weight), kg. None — bands only.
    pub weight_kg: Option<f64>,
    /// Bands (may repeat — several identical ones).
    pub bands: Vec<BandSel>,
    /// Stretch at the bottom of the range of motion, % (usually 0).
    pub stretch_at_bottom_pct: f64,
}

/// Computation result.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadResult {
    /// Bands only, peak point, kg
    pub working_load_kg: f64,
    /// Weight + bands at the peak, kg
    pub peak_load_kg: f64,
    /// Weight + bands at the bottom point, kg
    pub bottom_load_kg: f64,
    /// Sum of the passport "from" values, kg
    pub band_total_min_kg: f64,
    /// Sum of the passport "to" values, kg
    pub band_total_max_kg: f64,
}

/// Band inventory available for computation.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    bands: HashMap<String, BandSpec>,
}

impl Inventory {
    pub fn new(bands: Vec<BandSpec>) -> Self {
        Self {
            bands: bands.into_iter().map(|b| (b.id.clone(), b)).collect(),
        }
    }

    pub fn get(&self, band_id: &str) -> Option<&BandSpec> {
        self.bands.get(band_id)
    }

    pub fn len(&self) -> usize {
        self.bands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }
}

/// Load computation. Errors if a band is not found in the inventory.
pub fn compute(input: &LoadInput, inventory: &Inventory) -> Result<LoadResult, Error> {
    let w = input.weight_kg.unwrap_or(0.0).max(0.0);

    let mut working = 0.0;
    let mut bottom = 0.0;
    let mut total_min = 0.0;
    let mut total_max = 0.0;

    for sel in &input.bands {
        let spec = inventory
            .get(&sel.band_id)
            .ok_or_else(|| Error::BandNotFound(sel.band_id.clone()))?;
        working += spec.tension_at(sel.stretch_pct);
        bottom += spec.tension_at(input.stretch_at_bottom_pct);
        total_min += spec.min_kg;
        total_max += spec.max_kg;
    }

    Ok(LoadResult {
        working_load_kg: working,
        peak_load_kg: w + working,
        bottom_load_kg: w + bottom,
        band_total_min_kg: total_min,
        band_total_max_kg: total_max,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, min: f64, max: f64) -> BandSpec {
        BandSpec {
            id: id.into(),
            name: id.into(),
            min_kg: min,
            max_kg: max,
            max_stretch: 1.0,
            calibration: vec![],
        }
    }

    fn inventory() -> Inventory {
        Inventory::new(vec![
            spec("l2", 5.0, 12.0),
            spec("l3", 8.0, 20.0),
            spec("l4", 12.0, 28.0),
        ])
    }

    #[test]
    fn empty_bands_no_weight() {
        let r = compute(
            &LoadInput {
                weight_kg: None,
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
            },
            &inventory(),
        )
        .unwrap();
        assert_eq!(
            r,
            LoadResult {
                working_load_kg: 0.0,
                peak_load_kg: 0.0,
                bottom_load_kg: 0.0,
                band_total_min_kg: 0.0,
                band_total_max_kg: 0.0,
            }
        );
    }

    #[test]
    fn pure_weight_hybrid() {
        let r = compute(
            &LoadInput {
                weight_kg: Some(70.0),
                bands: vec![],
                stretch_at_bottom_pct: 0.0,
            },
            &inventory(),
        )
        .unwrap();
        assert!((r.peak_load_kg - 70.0).abs() < 1e-9);
        assert!((r.working_load_kg).abs() < 1e-9);
    }

    #[test]
    fn two_bands_at_60pct() {
        // L3 (8–20): 8 + 12*0.6 = 15.2; L2 (5–12): 5 + 7*0.6 = 9.2 => 24.4
        let r = compute(
            &LoadInput {
                weight_kg: None,
                bands: vec![
                    BandSel {
                        band_id: "l3".into(),
                        stretch_pct: 60.0,
                    },
                    BandSel {
                        band_id: "l2".into(),
                        stretch_pct: 60.0,
                    },
                ],
                stretch_at_bottom_pct: 0.0,
            },
            &inventory(),
        )
        .unwrap();
        assert!((r.working_load_kg - 24.4).abs() < 1e-9);
        assert!((r.band_total_min_kg - 13.0).abs() < 1e-9);
        assert!((r.band_total_max_kg - 32.0).abs() < 1e-9);
    }

    #[test]
    fn hybrid_peak_and_bottom() {
        // barbell 70 + L4 (12–28): peak 12 + 16*0.7 = 23.2 => 93.2; bottom 12 + 16*0.2 = 15.2 => 85.2
        let r = compute(
            &LoadInput {
                weight_kg: Some(70.0),
                bands: vec![BandSel {
                    band_id: "l4".into(),
                    stretch_pct: 70.0,
                }],
                stretch_at_bottom_pct: 20.0,
            },
            &inventory(),
        )
        .unwrap();
        assert!((r.peak_load_kg - 93.2).abs() < 1e-9);
        // bottom: 12 + (28-12)*0.2 = 15.2
        assert!((r.bottom_load_kg - (70.0 + 15.2)).abs() < 1e-9);
    }

    #[test]
    fn duplicate_band_ids_stack() {
        let r = compute(
            &LoadInput {
                weight_kg: None,
                bands: vec![
                    BandSel {
                        band_id: "l3".into(),
                        stretch_pct: 50.0,
                    },
                    BandSel {
                        band_id: "l3".into(),
                        stretch_pct: 50.0,
                    },
                ],
                stretch_at_bottom_pct: 0.0,
            },
            &inventory(),
        )
        .unwrap();
        assert!((r.working_load_kg - 28.0).abs() < 1e-9);
    }

    #[test]
    fn missing_band_is_error() {
        let e = compute(
            &LoadInput {
                weight_kg: None,
                bands: vec![BandSel {
                    band_id: "nope".into(),
                    stretch_pct: 50.0,
                }],
                stretch_at_bottom_pct: 0.0,
            },
            &inventory(),
        )
        .unwrap_err();
        assert!(matches!(e, Error::BandNotFound(id) if id == "nope"));
    }
}
