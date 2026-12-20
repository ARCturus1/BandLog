-- 0009: каталог упражнений тренера.
-- * «Жим гири одной рукой» и «Жим резинки одной рукой» объединены в
--   «Жим одной рукой» (ex-press); история подходов перенесена на новый id.
-- * «Сгибания рук» переименованы в «Подъём на бицепс одной рукой» (ex-curl),
--   добавлен двухручной «Подъём на бицепс» (ex-curl-both).

INSERT INTO exercise (id, name, muscle_group, equipment, is_custom) VALUES
  ('ex-press',     'Жим одной рукой',        'плечи',  'mixed',    0),
  ('ex-curl-both', 'Подъём на бицепс',       'бицепс', 'dumbbell', 0)
ON CONFLICT(id) DO NOTHING;

UPDATE exercise SET name = 'Подъём на бицепс одной рукой' WHERE id = 'ex-curl';

-- Перенос калибровок: при конфликте (оба старых упражнения откалиброваны)
-- остаётся калибровка ex-kb-press, т.к. пороги у обоих жимов одинаковые.
DELETE FROM pose_config
WHERE exercise_id = 'ex-band-press'
  AND EXISTS (SELECT 1 FROM pose_config WHERE exercise_id = 'ex-kb-press');
UPDATE pose_config SET exercise_id = 'ex-press'
WHERE exercise_id IN ('ex-kb-press', 'ex-band-press');

-- Перенос истории подходов на объединённое упражнение.
UPDATE set_entry SET exercise_id = 'ex-press'
WHERE exercise_id IN ('ex-kb-press', 'ex-band-press');
UPDATE set_draft SET exercise_id = 'ex-press'
WHERE exercise_id IN ('ex-kb-press', 'ex-band-press');

-- Старые упражнения больше не предлагаются (архивируются).
UPDATE exercise SET archived = 1
WHERE id IN ('ex-kb-press', 'ex-band-press');