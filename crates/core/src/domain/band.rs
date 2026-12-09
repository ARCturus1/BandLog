//! Ядро модели натяжения резинок.
//!
//! Натяжение резинки при заданном растяжении:
//! - если есть калибровочные точки (замеры динамометром) — линейная
//!   интерполяция между ними, экстраполяция по крайним сегментам;
//! - иначе — линейно от паспорта: `min_kg` при 0% растяжения,
//!   `max_kg` при `max_stretch` растяжения.

use serde::{Deserialize, Serialize};

/// Точка калибровки: растяжение в % → натяжение в кг.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibPoint {
    /// 0..=120 (проценты растяжения от исходной длины)
    pub stretch_pct: f64,
    pub tension_kg: f64,
}

/// Паспорт + калибровка одной резинки.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BandSpec {
    /// Идентификатор (ключ в инвентаре)
    pub id: String,
    pub name: String,
    /// Паспорт «от», кг
    pub min_kg: f64,
    /// Паспорт «до», кг
    pub max_kg: f64,
    /// Предельное растяжение (доля, 1.0 = 100%)
    pub max_stretch: f64,
    /// Точки калибровки, отсортированные по stretch_pct.
    pub calibration: Vec<CalibPoint>,
}

impl BandSpec {
    /// Натяжение резинки при растяжении `stretch_pct` (проценты, 0..=120).
    /// Значения за границами не обрываются: экстраполируем по крайнему
    /// сегменту, но не ниже нуля.
    pub fn tension_at(&self, stretch_pct: f64) -> f64 {
        let pct = stretch_pct.max(0.0);
        if self.calibration.len() >= 2 {
            interp_calibrated(&self.calibration, pct)
        } else {
            self.tension_passport(pct)
        }
    }

    /// Паспортная линейная модель: min_kg при 0%, max_kg при max_stretch*100%.
    fn tension_passport(&self, pct: f64) -> f64 {
        let full = self.max_stretch.max(0.01) * 100.0;
        let k = (self.max_kg - self.min_kg) / full;
        (self.min_kg + k * pct).max(0.0)
    }
}

/// Линейная интерполяция отсортированных точек калибровки.
/// Слева от первой точки — экстраполяция по первому сегменту,
/// справа от последней — по последнему.
fn interp_calibrated(points: &[CalibPoint], pct: f64) -> f64 {
    debug_assert!(
        points
            .windows(2)
            .all(|w| w[0].stretch_pct <= w[1].stretch_pct)
    );
    if let Some(p) = points
        .iter()
        .find(|p| (p.stretch_pct - pct).abs() < f64::EPSILON)
    {
        return p.tension_kg.max(0.0);
    }
    let (a, b) = if pct < points[0].stretch_pct {
        (points[0], points[1])
    } else if pct > points[points.len() - 1].stretch_pct {
        (points[points.len() - 2], points[points.len() - 1])
    } else {
        let i = points.partition_point(|p| p.stretch_pct <= pct);
        (points[i - 1], points[i])
    };
    let span = b.stretch_pct - a.stretch_pct;
    if span.abs() < f64::EPSILON {
        return a.tension_kg.max(0.0);
    }
    let v = a.tension_kg + (b.tension_kg - a.tension_kg) * (pct - a.stretch_pct) / span;
    v.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passport() -> BandSpec {
        BandSpec {
            id: "l3".into(),
            name: "L3 жёлтая".into(),
            min_kg: 8.0,
            max_kg: 20.0,
            max_stretch: 1.0,
            calibration: vec![],
        }
    }

    #[test]
    fn passport_linear_at_bounds() {
        let b = passport();
        assert!((b.tension_at(0.0) - 8.0).abs() < 1e-9);
        assert!((b.tension_at(50.0) - 14.0).abs() < 1e-9);
        assert!((b.tension_at(100.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn passport_negative_clamps_to_zero() {
        let b = passport();
        assert!(b.tension_at(-10.0) >= 0.0);
    }

    #[test]
    fn calibrated_exact_point() {
        let b = BandSpec {
            calibration: vec![
                CalibPoint {
                    stretch_pct: 30.0,
                    tension_kg: 6.0,
                },
                CalibPoint {
                    stretch_pct: 60.0,
                    tension_kg: 14.0,
                },
                CalibPoint {
                    stretch_pct: 90.0,
                    tension_kg: 25.0,
                },
            ],
            ..passport()
        };
        assert!((b.tension_at(60.0) - 14.0).abs() < 1e-9);
        // интерполяция между 30 и 60
        assert!((b.tension_at(45.0) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn calibrated_extrapolates_beyond_bounds() {
        let b = BandSpec {
            calibration: vec![
                CalibPoint {
                    stretch_pct: 30.0,
                    tension_kg: 6.0,
                },
                CalibPoint {
                    stretch_pct: 60.0,
                    tension_kg: 14.0,
                },
            ],
            ..passport()
        };
        // за правым boundary: сегмент 30→60 даёт наклон 8 кг на 30 %
        assert!((b.tension_at(90.0) - (14.0 + 30.0 * 8.0 / 30.0)).abs() < 1e-9);
        // за левый boundary не ниже нуля
        assert!(b.tension_at(0.0) >= 0.0);
    }

    #[test]
    fn single_calibration_point_falls_back_to_passport() {
        let b = BandSpec {
            calibration: vec![CalibPoint {
                stretch_pct: 50.0,
                tension_kg: 99.0,
            }],
            ..passport()
        };
        assert!((b.tension_at(50.0) - 14.0).abs() < 1e-9);
    }
}
