-- 0014: torso-relative arm shapes + DB shape overrides.
--
-- * press / ohp / bench / curl / curl-both now measure the wrist against
--   the hip midpoint, normalized by the torso, instead of the wrist against
--   the shoulder, normalized by the upper arm. Thresholds calibrated in
--   upper-arm units do not apply to torso units, so their pose_config is
--   wiped and each exercise recalibrates (precedent: V13).
-- * `shape_override` lets a shape be configured in the DB (one row per
--   exercise) without recompiling: `list_trainer_exercises` prefers an
--   override over the seeded `exercise.shape_json`, which keeps being
--   rewritten on every open.

CREATE TABLE shape_override (
    exercise_id TEXT PRIMARY KEY,
    shape_json TEXT NOT NULL
);

-- Torso-unit thresholds cannot be translated from upper-arm units.
DELETE FROM pose_config WHERE exercise_id IN (
    'ex-press', 'ex-ohp', 'ex-bench', 'ex-curl', 'ex-curl-both'
);
