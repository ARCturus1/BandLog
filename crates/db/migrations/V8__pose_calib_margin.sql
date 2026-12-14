-- 0008: configurable guided-calibration margin for the pose trainer.
--
-- The margin decides how far inside the observed angle range the thresholds
-- land: down = min + margin, up = max - margin. It used to be hardcoded
-- (CALIB_DOWN_MARGIN / CALIB_UP_MARGIN = 10.0 in bandlog-core) and could not
-- be tuned per exercise.
--
-- The CHECK bound is looser than the UI slider (0..20) on purpose: it only
-- guards against nonsense values, while bandlog-core clamps to the slider
-- range before the thresholds are computed.
--
-- Existing rows get 10.0 — the old hardcoded behaviour, so calibration
-- thresholds do not shift for anyone upgrading.
ALTER TABLE pose_config
  ADD COLUMN calib_margin REAL NOT NULL DEFAULT 10.0
    CHECK (calib_margin >= 0 AND calib_margin <= 30);
