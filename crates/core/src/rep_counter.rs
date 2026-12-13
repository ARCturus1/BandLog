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
                if let Some(t0) = self.bottom_since
                    && now_ms.saturating_sub(t0) > self.cfg.bottom_timeout_ms
                {
                    self.reset();
                    return false;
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

    /// Обновить пороги без сброса счётчика — живая подстройка ползунками.
    pub fn set_thresholds(&mut self, down: f32, up: f32) {
        self.cfg.down_threshold = down;
        self.cfg.up_threshold = up;
    }

    /// Обнулить счётчик и фазу (новый подход / смена упражнения).
    pub fn restart(&mut self) {
        self.reps = 0;
        self.reset();
    }
}

/// Отступы guided-калибровки: пороги ставятся внутри наблюдаемого
/// диапазона угла с запасом, чтобы гистерезис был надёжным.
pub const CALIB_DOWN_MARGIN: f32 = 10.0;
pub const CALIB_UP_MARGIN: f32 = 10.0;

/// Пороги из наблюдаемого диапазона [min; max] угла (guided-калибровка).
/// down = min + отступ, up = max − отступ; гарантируем down < up.
pub fn thresholds_from_range(min: f32, max: f32) -> (f32, f32) {
    let down = min + CALIB_DOWN_MARGIN;
    let up = (max - CALIB_UP_MARGIN).max(down + 5.0);
    (down, up)
}

/// Счётчик циклов для guided-калибровки: считает повторения по локальным
/// минимумам сглаженного угла (разворот «вниз → вверх»), без порогов заранее.
/// Нужен, чтобы понять, что пользователь сделал нужное число повторений,
/// пока мы накапливаем мин/макс диапазона для калибровки.
#[derive(Debug, Clone)]
pub struct CycleCounter {
    reps: u32,
    init: bool,
    /// локальный минимум текущего снижения (кандидат в «дно»)
    extremum: f32,
    /// -1 = идём вниз, +1 = идём вверх
    direction: i8,
}

impl Default for CycleCounter {
    fn default() -> Self {
        Self {
            reps: 0,
            init: false,
            extremum: 0.0,
            direction: 0,
        }
    }
}

impl CycleCounter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reps(&self) -> u32 {
        self.reps
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Вернуть true, когда завершён один цикл (подтверждён разворот от дна).
    pub fn update(&mut self, angle: f32) -> bool {
        if !self.init {
            self.init = true;
            self.extremum = angle;
            return false;
        }
        const TURN: f32 = 4.0; // градусы — фильтр шума сглаженного сигнала
        let mut completed = false;
        if angle < self.extremum - TURN {
            self.extremum = angle; // дно опускается
            self.direction = -1;
        } else if angle > self.extremum + TURN {
            if self.direction == -1 {
                self.reps += 1;
                completed = true; // подтвердили разворот от дна
                self.direction = 1;
            }
            self.extremum = angle;
        }
        completed
    }
}

/// Сторона тела — для парных (односторонних) упражнений: жим/тяга/сгибание
/// поочерёдно одной рукой, потом другой, а в подход пишется сумма.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Активная сторона по движению: у какой стороны за кадр угол изменился
/// сильнее. Возвращает `None`, если данных нет или обе стороны почти
/// неподвижны (изменение меньше `min_motion` градусов) — в этом случае
/// счётчик повторений не трогаем.
///
/// `left`/`right` — текущий угол стороны, `prev_left`/`prev_right` — угол
/// на предыдущем кадре. Углы должны быть сглажены (EMA), чтобы шум детекции
/// не создавал ложное «движение».
pub fn active_side(
    left: Option<f32>,
    right: Option<f32>,
    prev_left: Option<f32>,
    prev_right: Option<f32>,
    min_motion: f32,
) -> Option<Side> {
    let l_move = match (left, prev_left) {
        (Some(l), Some(p)) => (l - p).abs(),
        _ => 0.0,
    };
    let r_move = match (right, prev_right) {
        (Some(r), Some(p)) => (r - p).abs(),
        _ => 0.0,
    };
    match (left.is_some(), right.is_some()) {
        (true, true) => {
            if l_move < min_motion && r_move < min_motion {
                None // обе стороны стоят — не считаем
            } else if l_move >= r_move {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
        (true, false) => Some(Side::Left),
        (false, true) => Some(Side::Right),
        (false, false) => None,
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

    #[test]
    fn cycle_counter_counts_three_reps() {
        let mut c = CycleCounter::new();
        let mut completed = 0;
        for _ in 0..3 {
            for a in (90..=160).rev().step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
            for a in (90..=160).step_by(5) {
                if c.update(a as f32) {
                    completed += 1;
                }
            }
        }
        assert_eq!(c.reps(), 3, "reps={}", c.reps());
        assert_eq!(completed, 3);
    }

    #[test]
    fn cycle_counter_ignores_noise() {
        let mut c = CycleCounter::new();
        // мелкий шум вокруг 150° (размах 2° < TURN) не считается повторением
        for i in 0..40 {
            let a = 150.0 + ((i % 2) as f32) * 2.0;
            assert!(!c.update(a));
        }
        assert_eq!(c.reps(), 0);
    }

    #[test]
    fn thresholds_from_range_insets_and_orders() {
        let (down, up) = thresholds_from_range(85.0, 170.0);
        assert!((down - 95.0).abs() < 1e-3);
        assert!((up - 160.0).abs() < 1e-3);
        assert!(down < up);
    }

    #[test]
    fn thresholds_from_range_narrow_keeps_order() {
        let (down, up) = thresholds_from_range(150.0, 160.0);
        assert!(down < up, "down={down} up={up}");
    }

    #[test]
    fn restart_zeroes_count() {
        let mut d = RepDetector::new(cfg());
        assert!(!d.update(90.0, 0));
        assert!(d.update(170.0, 100));
        assert_eq!(d.reps(), 1);
        d.restart();
        assert_eq!(d.reps(), 0);
        assert_eq!(d.phase(), Phase::Top);
    }

    #[test]
    fn active_side_picks_more_moving() {
        // левая движется strongly, правая стоит
        assert_eq!(
            active_side(Some(100.0), Some(170.0), Some(80.0), Some(170.0), 3.0),
            Some(Side::Left)
        );
        // правая движется, левая стоит
        assert_eq!(
            active_side(Some(100.0), Some(150.0), Some(100.0), Some(170.0), 3.0),
            Some(Side::Right)
        );
    }

    #[test]
    fn active_side_none_when_both_still() {
        // обе стороны почти неподвижны (шум < min_motion)
        assert_eq!(
            active_side(Some(100.0), Some(170.0), Some(101.0), Some(171.0), 3.0),
            None
        );
        // нет данных
        assert_eq!(active_side(None, None, None, None, 3.0), None);
    }

    #[test]
    fn active_side_single_visible() {
        // видна только одна сторона
        assert_eq!(
            active_side(Some(100.0), None, None, None, 3.0),
            Some(Side::Left)
        );
        assert_eq!(
            active_side(None, Some(100.0), None, None, 3.0),
            Some(Side::Right)
        );
    }

    /// Один полный повтор: 170° → 90° → 170° (вниз и обратно вверх).
    fn feed_rep(det: &mut RepDetector) {
        for a in (90..=170).rev().step_by(10) {
            det.update(a as f32, 0);
        }
        for a in (90..=170).step_by(10) {
            det.update(a as f32, 0);
        }
    }

    #[test]
    fn pair_reps_sum_across_two_arms() {
        // Левая рука: 2 повторения, затем правая: 2 повторения.
        // Один детектор; при смене стороны фаза сбрасывается, счётчик копится.
        let mut det = RepDetector::new(cfg());
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 2, "левая рука: 2");
        // смена стороны: сброс фазы (счёт сохраняется)
        det.reset();
        assert_eq!(det.reps(), 2, "счёт копится между руками");
        // правая рука: ещё 2 повторения
        feed_rep(&mut det);
        feed_rep(&mut det);
        assert_eq!(det.reps(), 4, "сумма за обе руки = 4");
    }
}
