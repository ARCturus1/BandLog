-- 0002: интенсивность сессии (лёгкая / средняя / тяжёлая)
ALTER TABLE workout
  ADD COLUMN intensity TEXT
    CHECK (intensity IN ('light','moderate','heavy'));

ALTER TABLE workout
  ADD COLUMN intensity_source TEXT NOT NULL DEFAULT 'default'
    CHECK (intensity_source IN ('manual','inferred','default'));

ALTER TABLE workout
  ADD COLUMN intensity_locked INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_workout_intensity ON workout(intensity, started_at);