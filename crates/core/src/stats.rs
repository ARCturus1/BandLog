//! Простая статистика: e1RM, тоннаж.

/// Epley e1RM: вес × (1 + повторения / 30).
pub fn e1rm(weight_kg: f64, reps: u16) -> f64 {
    weight_kg * (1.0 + reps as f64 / 30.0)
}

/// Тоннаж подхода: нагрузка (кг) × повторения.
pub fn volume_kg(load_kg: f64, reps: u16) -> f64 {
    load_kg * reps as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e1rm_epley() {
        assert!((e1rm(100.0, 1) - 103.333).abs() < 0.01);
        assert!((e1rm(80.0, 5) - 93.333).abs() < 0.01);
        assert!((e1rm(50.0, 0) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn volume() {
        assert!((volume_kg(60.0, 10) - 600.0).abs() < 1e-9);
    }
}
