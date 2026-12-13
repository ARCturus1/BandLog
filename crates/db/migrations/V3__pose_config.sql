-- 0003: позная калибровка тренера — угловые пороги повторений на упражнение.
-- down_threshold: угол, ниже которого фаза «внизу»; up_threshold: угол, выше
-- которого повторение засчитывается (гистерезис). Подбираются guided-калибровкой
-- и могут правиться вручную.
CREATE TABLE pose_config (
  exercise_id    TEXT PRIMARY KEY REFERENCES exercise(id) ON DELETE CASCADE,
  down_threshold REAL NOT NULL,
  up_threshold   REAL NOT NULL,
  calibrated_at  TEXT
);