-- 0001: базовая схема
CREATE TABLE band (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  color       TEXT,
  length_mm   INTEGER,
  min_kg      REAL NOT NULL,
  max_kg      REAL NOT NULL,
  max_stretch REAL NOT NULL DEFAULT 1.0,
  archived    INTEGER NOT NULL DEFAULT 0,
  notes       TEXT
);

CREATE TABLE band_calibration (
  band_id     TEXT NOT NULL REFERENCES band(id) ON DELETE CASCADE,
  stretch_pct REAL NOT NULL,
  tension_kg  REAL NOT NULL,
  measured_on TEXT,
  PRIMARY KEY (band_id, stretch_pct)
);

CREATE TABLE exercise (
  id           TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  muscle_group TEXT,
  equipment    TEXT NOT NULL DEFAULT 'mixed',
  is_custom    INTEGER NOT NULL DEFAULT 0,
  archived     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE workout (
  id            TEXT PRIMARY KEY,
  started_at    TEXT NOT NULL,
  finished_at   TEXT,
  bodyweight_kg REAL,
  note          TEXT
);

CREATE TABLE set_entry (
  id                    TEXT PRIMARY KEY,
  workout_id            TEXT NOT NULL REFERENCES workout(id) ON DELETE CASCADE,
  exercise_id           TEXT NOT NULL REFERENCES exercise(id),
  idx                   INTEGER NOT NULL,
  -- постоянная нагрузка (веса)
  weight_kg             REAL,
  -- резинки: JSON-массив [{bandId, stretchPct}]
  bands_json            TEXT NOT NULL DEFAULT '[]',
  stretch_at_bottom_pct REAL NOT NULL DEFAULT 0.0,
  -- результат
  reps                  INTEGER NOT NULL,
  rir                   INTEGER,
  tempo_ecc             REAL,
  rest_sec              INTEGER,
  -- кэшированный расчёт: история не «поезжает» при правке модели
  working_load_kg       REAL NOT NULL DEFAULT 0.0,
  peak_load_kg          REAL NOT NULL DEFAULT 0.0,
  bottom_load_kg        REAL NOT NULL DEFAULT 0.0,
  note                  TEXT
);

CREATE INDEX idx_sets_workout ON set_entry(workout_id);
CREATE INDEX idx_sets_exercise ON set_entry(exercise_id, workout_id);

CREATE TABLE measurement (
  id          TEXT PRIMARY KEY,
  measured_on TEXT NOT NULL,
  kind        TEXT NOT NULL,
  value       REAL NOT NULL,
  unit        TEXT NOT NULL
);

-- Референсный каталог упражнений
INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-bench',      'Жим лёжа',              'грудь',      'barbell',    0),
  ('ex-squat',      'Присед',               'ноги',       'barbell',    0),
  ('ex-deadlift',   'Становая тяга',        'спина',      'barbell',    0),
  ('ex-rdl',        'Румынская тяга',       'бицепс бедра','barbell',   0),
  ('ex-row',        'Тяга штанги в наклоне','спина',      'barbell',    0),
  ('ex-ohp',        'Жим стоя',             'плечи',      'barbell',    0),
  ('ex-pullup',     'Подтягивания',         'спина',      'bodyweight', 0),
  ('ex-pushup',     'Отжимания',            'грудь',      'bodyweight', 0),
  ('ex-dip',        'Отжимания на брусьях', 'трицепс',    'bodyweight', 0),
  ('ex-curl',       'Сгибания рук',         'бицепс',     'dumbbell',   0),
  ('ex-band-row',   'Тяга резинки к поясу', 'спина',      'band',       0),
  ('ex-band-facepull','Тяга резинки к лицу','плечи',      'band',       0),
  ('ex-band-bench', 'Жим лёжа с резиной',   'грудь',      'mixed',      0),
  ('ex-band-squat', 'Присед с резиной',     'ноги',       'mixed',      0),
  ('ex-lunge',      'Выпады',               'ноги',       'bodyweight', 0),
  ('ex-hipthrust',  'Ягодичный мост',       'ягодицы',    'bodyweight', 0);