-- 0012: парное (односторонее) упражнение «Горизонтальная тяга к груди одной
-- рукой» (ex-row-chest-one): тяга резины поочерёдно одной рукой, в подход
-- пишется сумма повторений.
INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-row-chest-one', 'Горизонтальная тяга к груди одной рукой', 'спина', 'band', 0)
ON CONFLICT(id) DO NOTHING;