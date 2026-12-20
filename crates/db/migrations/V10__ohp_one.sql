-- 0010: добавлено парное упражнение тренера «Жим стоя одной рукой» (ex-ohp-one).
INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-ohp-one', 'Жим стоя одной рукой', 'плечи', 'dumbbell', 0)
ON CONFLICT(id) DO NOTHING;