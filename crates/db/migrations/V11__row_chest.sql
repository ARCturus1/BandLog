-- 0011: добавлено упражнение «Горизонтальная тяга к груди» (ex-row-chest):
-- тяга резины двумя руками стоя, руки вперёд на уровне груди.
INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-row-chest', 'Горизонтальная тяга к груди', 'спина', 'band', 0)
ON CONFLICT(id) DO NOTHING;