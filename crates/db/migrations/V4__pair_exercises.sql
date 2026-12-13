-- 0004: парные (односторонние) упражнения для тренера по камере.
-- Делаются поочерёдно одной рукой, потом другой; в подход пишется сумма.
INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-kb-press',   'Жим гири одной рукой',    'плечи', 'kettlebell', 0),
  ('ex-band-press', 'Жим резинки одной рукой', 'плечи', 'band',       0),
  ('ex-kb-row',     'Тяга гири одной рукой',   'спина', 'kettlebell', 0)
ON CONFLICT(id) DO NOTHING;