-- 0005: драфт-подходы тренера. Косятся автоматически во время упражнения
-- (только повторения, без веса/резинок) и финализируются в set_entry при
-- нажатии «Готово» (привязка к тренировке). Отдельная таблица, потому что
-- set_entry.workout_id NOT NULL, а драфт ещё не привязан к тренировке.
CREATE TABLE set_draft (
  id          TEXT PRIMARY KEY,
  exercise_id TEXT NOT NULL REFERENCES exercise(id) ON DELETE CASCADE,
  idx         INTEGER NOT NULL,
  reps        INTEGER NOT NULL,
  weight_kg   REAL,
  bands_json  TEXT NOT NULL DEFAULT '[]',
  created_at  TEXT NOT NULL
);

CREATE INDEX idx_drafts_exercise ON set_draft(exercise_id);