-- 0007: индексы под основные запросы (без изменения схемы).
--
-- Существующие индексы V1 покрывали только выборку подходов по workout_id
-- и по exercise_id. Ниже — то, что EXPLAIN QUERY PLAN подтвердил как реально
-- используемое.
--
-- UNIQUE здесь сознательно НЕ ставится: дедупликация (workout_id, exercise_id,
-- idx) — вопрос корректности, а не производительности, и UNIQUE на уже
-- существующих данных может не примениться.

-- get_active_workout / add_set: WHERE finished_at IS NULL ORDER BY started_at.
-- Частичный индекс — незавершённых тренировок всегда 0-1, поэтому он крошечный.
-- PLAN: SCAN workout USING INDEX idx_workout_active
CREATE INDEX idx_workout_active ON workout(started_at DESC)
  WHERE finished_at IS NULL;

-- add_set / save_set_draft: SELECT COALESCE(MAX(idx), 0) + 1
--   WHERE workout_id = ? AND exercise_id = ?
-- Третий индекс (exercise_id, workout_id, idx) намеренно шире V1-шного
-- idx_sets_exercise: с ним MAX(idx) becomes index-only scan.
-- PLAN: SEARCH set_entry USING COVERING INDEX idx_sets_exercise_workout
CREATE INDEX idx_sets_exercise_workout ON set_entry(exercise_id, workout_id, idx);

-- list_set_drafts: WHERE exercise_id = ? ORDER BY idx — без temp B-tree.
-- PLAN: SEARCH set_draft USING INDEX idx_drafts_exercise_idx
CREATE INDEX idx_drafts_exercise_idx ON set_draft(exercise_id, idx);

-- Сознательно НЕ добавлены (проверено через EXPLAIN QUERY PLAN):
--
-- 1. workout(started_at) для list_workouts. Запрос группирует по w.id
--    (LEFT JOIN set_entry), поэтому SQLite всё равно строит temp B-tree для
--    ORDER BY started_at и индекс для сортировки не выбирает — планировщик
--    берёт sqlite_autoindex_workout_1.
--
-- 2. Индекс под фильтр по дате в dashboard. Там `datetime(started_at) >= ...`
--    — функция на столбце, индекс применим только к «сырому» столбцу.
--    Индексируемым фильтр станет после приведения started_at к UTC на записи
--    (см. C1 в plans/perf-review.md: started_at пишется с offset клиента),
--    это изменение модели данных, а не индекс.
