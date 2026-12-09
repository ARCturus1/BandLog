//! Классификация интенсивности сессии (лёгкая / средняя / тяжёлая).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intensity {
    /// Лёгкая: техника, восстановительная, RIR 4+
    Light,
    /// Средняя: рабочая, RIR 2–3
    #[default]
    Moderate,
    /// Тяжёлая: предельная, RIR 0–1
    Heavy,
}

impl Intensity {
    pub const ALL: [Intensity; 3] = [Intensity::Light, Intensity::Moderate, Intensity::Heavy];

    /// Вес уровня в «нагрузочной оценке» недели.
    pub fn load_factor(self) -> f64 {
        match self {
            Intensity::Heavy => 1.00,
            Intensity::Moderate => 0.60,
            Intensity::Light => 0.25,
        }
    }
}

/// Откуда взята метка. Manual никогда не перезаписывается.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntensitySource {
    /// Пользователь выбрал сам
    Manual,
    /// Вычислено из RIR / нагрузки
    Inferred,
    /// Из шаблона или просто Moderate
    #[default]
    Default,
}

/// Оценка по среднему RIR за сессию.
pub fn from_rir(avg_rir: Option<f64>) -> Option<Intensity> {
    let rir = avg_rir?;
    Some(if rir <= 1.0 {
        Intensity::Heavy
    } else if rir <= 3.0 {
        Intensity::Moderate
    } else {
        Intensity::Light
    })
}

/// Оценка по относительной нагрузке: доля пиковой нагрузки от e1RM за 30 дней.
pub fn from_relative_load(peak_to_e1rm: Option<f64>) -> Option<Intensity> {
    let p = peak_to_e1rm?;
    Some(if p >= 0.90 {
        Intensity::Heavy
    } else if p >= 0.75 {
        Intensity::Moderate
    } else {
        Intensity::Light
    })
}

/// Комбинированная: сначала RIR, если нет — относительная нагрузка.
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
