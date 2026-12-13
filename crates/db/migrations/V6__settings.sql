-- 0006: таблица настроек приложения (key-value). Пока единственное
-- использование — сохранённый режим камеры тренера («camera_facing» →
-- «front»/«back»), чтобы выбор камеры переживал перезапуск приложения.
CREATE TABLE settings (
  key   TEXT PRIMARY KEY NOT NULL,
  value TEXT NOT NULL
);