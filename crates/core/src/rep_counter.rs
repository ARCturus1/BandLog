//! Счётчик повторений по углу сустава.
//!
//! Чистый Rust без браузерных зависимостей: на вход подаётся угол (градусы)
//! и монотонное время; конечный автомат с гистерезисом считает повторения.
//! Тестируется на десктопе синтетическими траекториями.

/// Угол (в градусах) между лучами b->a и b->c в точке b (2D-координаты).
pub fn angle_deg(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let v1 = (a.0 - b.0, a.1 - b.1);
    let v2 = (c.0 - b.0, c.1 - b.1);
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let n1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
    let n2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
    if n1 == 0.0 || n2 == 0.0 {
        return 0.0;
    }
    // cos, зажатый в [-1, 1] против ошибок плавающей точки
    let cos = (dot / (n1 * n2)).clamp(-1.0, 1.0);
    cos.acos().to_degrees()
}

/// Фаза повторения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Исходное (вертикальное) положение.
    Top,
    /// Нижняя точка движения.
    Down,
}

/// Настройка детектора.
#[derive(Debug, Clone)]
pub struct RepConfig {
    /// Угол ниже которого считается «внизу» (например, 100° для приседа).
    pub down_threshold: f32,
    /// Угол выше которого считается «сверху» (гистерезис, например 160°).
    pub up_threshold: f32,
    /// Если в нижней точке провести больше этого времени (мс) —
    /// попытка сбрасывается (передёргивание/отдых).
    pub bottom_timeout_ms: u64,
}

impl Default for RepConfig {
    fn default() -> Self {
        Self {
            down_threshold: 100.0,
            up_threshold: 160.0,
            bottom_timeout_ms: 3_000,
        }
    }
}

/// Конечный автомат подсчёта повторений.
///
/// Использование: на каждый кадр позывать [`RepDetector::update`] с углом
/// сустава и монотонным временем; `true` означает «повторение завершено».
#[derive(Debug)]
pub struct RepDetector {
    cfg: RepConfig,
    phase: Phase,
    reps: u32,
    ///_when начали находиться в нижней точке (для таймаута).
    bottom_since: Option<u64>,
}

impl RepDetector {
    pub fn new(cfg: RepConfig) -> Self {
        Self {
            cfg,
            phase: Phase::Top,
            reps: 0,
            bottom_since: None,
        }
    }

    /// Общее число завершённых повторений.
    pub fn reps(&self) -> u32 {
        self.reps
    }

    /// Текущая фаза (для UI-подсветки).
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Сбросить состояние (например, человек вышел из кадра).
    pub fn reset(&mut self) {
        self.phase = Phase::Top;
        self.bottom_since = None;
    }

    /// Обрабатать новый отсчёт угла. Возвращает `true`, если завершено
    /// одно повторение (угол вернулся сверху после нижней точки).
    pub fn update(&mut self, angle: f32, now_ms: u64) -> bool {
        match self.phase {
            Phase::Top => {
                if angle < self.cfg.down_threshold {
                    self.phase = Phase::Down;
                    self.bottom_since = Some(now_ms);
                }
                false
            }
            Phase::Down => {
                // Передёргивание: слишком долго внизу — сбрасываем попытку.
                if let Some(t0) = self.bottom_since {
                    if now_ms.saturating_sub(t0) > self.cfg.bottom_timeout_ms {
                        self.reset();
                        return false;
                    }
                }
                if angle > self.cfg.up_threshold {
                    self.reps += 1;
                    self.reset();
                    return true;
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RepConfig {
        RepConfig {
            down_threshold: 100.0,
            up_threshold: 160.0,
            bottom_timeout_ms: 3_000,
        }
    }

    /// Синтетическая траектория: N полных циклов 170° -> 90° -> 170°.
    #[test]
    fn counts_full_cycles() {
        let mut d = RepDetector::new(cfg());
        let mut now = 0;
        let mut completed = 0;
        // 3 повторения: вниз по 10°, вверх по 10°, шаг 50 мс
        for _ in 0..3 {
            for angle in (90..=170).step_by(10) {
                if d.update(angle as f32, now) {
                    completed += 1;
                }
                now += 50;
            }
            // траектория симметрична: 170..90 — это фаза сверху->снизу
            for angle in (90..=170).rev().step_by(10) {
                if d.update(angle as f32, now) {
                    completed += 1;
                }
                now += 50;
            }
        }
        assert_eq!(d.reps(), completed);
        assert_eq!(d.reps(), 3, "ожидалось 3 повторения, получено {}", d.reps());
    }

    #[test]
    fn no_reps_without_full_cycle() {
        let mut d = RepDetector::new(cfg());
        // колебание только сверху, не доходим до нижней точки
        for i in 0..20 {
            assert!(!d.update(150.0 + (i % 2) as f32 * 20.0, i * 50));
        }
        assert_eq!(d.reps(), 0);
    }

    #[test]
    fn hysteresis_between_thresholds() {
        let mut d = RepDetector::new(cfg());
        // угол между порогами сам по себе не завершает цикл
        assert!(!d.update(130.0, 0)); // сверху, 130 > 100 — фаза Top
        assert!(!d.update(95.0, 50)); // вниз
        assert!(!d.update(130.0, 100)); // между порогами — не завершение
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Down);
        assert!(d.update(170.0, 150)); // возврат выше up_threshold
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn bottom_timeout_resets_attempt() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0)); // вниз
        assert_eq!(d.phase(), Phase::Down);
        // висим внизу дольше таймаута — попытка сбрасывается
        assert!(!d.update(90.0, 3_500));
        assert_eq!(d.phase(), Phase::Top);
        // следующее полное прохождение считается заново
        assert!(d.update(170.0, 4_000) == false); // Top: 170 не вниз
        assert!(!d.update(90.0, 4_100));
        assert!(d.update(170.0, 4_200));
        assert_eq!(d.reps(), 1);
    }

    #[test]
    fn angle_deg_straight_and_right() {
        let straight = angle_deg((0.0, 0.0), (1.0, 0.0), (2.0, 0.0));
        assert!((straight - 180.0).abs() < 1e-4);
        let right = angle_deg((0.0, 1.0), (0.0, 0.0), (1.0, 0.0));
        assert!((right - 90.0).abs() < 1e-4);
    }
}
