-- 0013: подсчёт повторений по описанию формы; каталог упражнений — в БД.
--
-- * Каталог тренера переезжает в БД: `exercise.shape_json` хранит описание
--   формы (отслеживаемое движение, статичные точки, пороги по умолчанию),
--   сеется из bandlog-core при первом открытии; `trainer_order` задаёт
--   порядок в списке тренера. Тренер читает упражнения из БД, а не из кода.
-- * `pose_config` получает калиброванный вектор движения и полосу статичной
--   зоны. Пороги теперь в единицах движения (доли длины тела), а не в
--   градусах — старые угловые пороги неприменимы, поэтому стираются, и
--   каждое упражнение кализуется заново.
-- * Слияние дублей (история и калибровки переходят на базовое упражнение,
--   дубли архивируются):
--     ex-band-squat → ex-squat   (Присед и Присед с резиной — одно упражнение)
--     ex-band-bench → ex-bench   (Жим лёжа и Жим лёжа с резиной)
--     ex-band-row   → ex-row     (Тяга в наклоне и Тяга резинки к поясу;
--                                  ex-row переименовывается в «Тяга к поясу»)
--     ex-ohp-one    → ex-press   (Жим одной рукой и Жим стоя одной рукой)

ALTER TABLE exercise ADD COLUMN shape_json TEXT;
ALTER TABLE exercise ADD COLUMN trainer_order INTEGER;

ALTER TABLE pose_config ADD COLUMN motion_x REAL;
ALTER TABLE pose_config ADD COLUMN motion_y REAL;
ALTER TABLE pose_config ADD COLUMN static_band REAL;

-- Угловые пороги нельзя перевести в единицы движения — перекалибровка.
DELETE FROM pose_config;

-- Присед + Присед с резиной.
UPDATE set_entry SET exercise_id = 'ex-squat' WHERE exercise_id = 'ex-band-squat';
UPDATE set_draft SET exercise_id = 'ex-squat' WHERE exercise_id = 'ex-band-squat';
UPDATE exercise SET archived = 1 WHERE id = 'ex-band-squat';

-- Жим лёжа + Жим лёжа с резиной.
UPDATE set_entry SET exercise_id = 'ex-bench' WHERE exercise_id = 'ex-band-bench';
UPDATE set_draft SET exercise_id = 'ex-bench' WHERE exercise_id = 'ex-band-bench';
UPDATE exercise SET archived = 1 WHERE id = 'ex-band-bench';

-- Тяга в наклоне + Тяга резинки к поясу → «Тяга к поясу».
UPDATE set_entry SET exercise_id = 'ex-row' WHERE exercise_id = 'ex-band-row';
UPDATE set_draft SET exercise_id = 'ex-row' WHERE exercise_id = 'ex-band-row';
UPDATE exercise SET name = 'Тяга к поясу' WHERE id = 'ex-row';
UPDATE exercise SET archived = 1 WHERE id = 'ex-band-row';

-- Жим одной рукой + Жим стоя одной рукой.
UPDATE set_entry SET exercise_id = 'ex-press' WHERE exercise_id = 'ex-ohp-one';
UPDATE set_draft SET exercise_id = 'ex-press' WHERE exercise_id = 'ex-ohp-one';
UPDATE exercise SET archived = 1 WHERE id = 'ex-ohp-one';

-- Настройки-сироты слитых дублей (ручное смещение штриха).
DELETE FROM settings WHERE key IN (
    'stroke_offset_ex-band-squat',
    'stroke_offset_ex-band-bench',
    'stroke_offset_ex-band-row',
    'stroke_offset_ex-ohp-one'
);