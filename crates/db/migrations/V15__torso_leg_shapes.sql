-- 0015: torso-relative leg / chest / push-up shapes.
--
-- * squat / lunge now measure the hip midpoint against the ankle midpoint,
--   normalized by the torso (was knee vs hip / thigh).
-- * row-chest / row-chest-one / facepull now measure wrist height above the
--   hip midpoint, normalized by the torso (was wrist vs neck / upper arm),
--   and complete on the ascent.
-- * pushup now measures hip height above the planted wrist, normalized by
--   the torso (was neck vs wrist / upper arm).
-- * rdl / deadlift keep hip vs knee but normalize by the torso (was thigh).
--
-- Thresholds calibrated in the old units do not apply, so the affected
-- pose_config rows are wiped and each exercise recalibrates (precedent:
-- V13, V14).

DELETE FROM pose_config WHERE exercise_id IN (
    'ex-squat', 'ex-lunge', 'ex-row-chest', 'ex-row-chest-one',
    'ex-band-facepull', 'ex-pushup', 'ex-rdl', 'ex-deadlift'
);
