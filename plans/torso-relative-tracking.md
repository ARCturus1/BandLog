# Torso-relative tracking

## Goal

Remove garbage reps when the user walks toward the phone holding an arm,
by measuring a joint's displacement relative to the torso
(`HipMid` / `Torso` scale) instead of its bend relative to a neighbouring
joint (`Shoulder` / `UpperArm` scale). Walking toward the camera scales
both numerator and denominator equally, so the stroke is distance-invariant;
the unstable shoulder keypoint at the bottom drops out of the measurement.

## Principle

One shared builder in `crates/core/src/shape/seed.rs` (`torso_arm_shape`):
`Wrist − HipMid`, `Radial`, `ScaleBasis::Torso`, no static anchors.
Configure one arm exercise there and the rest follow.

Derived midpoints degrade to the single visible side (side view: the far
hip/shoulder is occluded): `resolve()` in `points.rs` uses `midpoint()`,
falling back to whichever keypoint is usable. `None` only when neither is.

## Steps

### 0. Base (done)

- Committed and pushed: `c8a4a58`, `22faa7b` on
  `feature/shape-based-rep-counting`.
- Merged into `develop` (`cfb66c7`), pushed.
- Branch: `feature/torso-relative-tracking`.

### 1. Arm shapes (core)

Translate to `torso_arm_shape`:

| Exercise | pair | count_at | defaults (down / up / min_amp) |
|---|---|---|---|
| ex-press | true | Up | 0.75 / 1.45 / 0.5 |
| ex-ohp | false | Up | 0.75 / 1.45 / 0.5 |
| ex-bench | false | Up | 0.75 / 1.45 / 0.5 |
| ex-curl | true | Up (was Down) | 0.45 / 0.8 / 0.35 |
| ex-curl-both | false | Up (was Down) | 0.45 / 0.8 / 0.35 |

Wrist-to-hip distance *grows* on a curl (hanging wrist near the hip,
curled wrist near the shoulder), so curls complete on the ascent.

### 2. DB configurability (db)

- Migration `V14`: table `shape_override(exercise_id, shape_json)` —
  a manual DB configuration survives seed rewrites; no UI yet (SQL insert
  is enough).
- `list_trainer_exercises` prefers an override when present (invalid
  override falls back to the seed shape).
- Migration deletes `pose_config` for the five translated exercises:
  their thresholds are in old `UpperArm` units and do not apply to `Torso`
  units (precedent: V13 wiped all configs on the shape-system switch).

### 3. Simulation (core/tests)

`sim_press.rs` (mirroring `sim_pushup.rs`):

- Full rep counts, shallow rep does not count.
- Stroke is invariant when all keypoints are scaled about a centre
  (walking toward the camera).
- All five translated shapes use `HipMid` + `Torso`.

### 4. Verification

- `cargo test --workspace`, `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets` — all clean.
- Rebuild APK; on-device: press both hands + walk toward the phone
  holding the arm — no garbage reps expected.

### Phase 2 (done)

- Legs: `HipMid − AnkleMid` (new derived point, single-side fallback)
  for squat / lunge via `torso_leg_shape`; `sim_squat` regression.
- `row-chest`, `row-chest-one`, `facepull` → `Wrist − HipMid`,
  `VerticalUp`, `Torso`, `count_at` `Down → Up`.
- `pushup` → `HipMid − Wrist`, `VerticalUp`, `Torso`.
- `rdl`, `deadlift`: scale `Thigh → Torso` (point/reference unchanged).
- Migration `V15` wipes `pose_config` for the eight changed exercises.

## Risks

- `HipMid` / `Torso` need at least one hip and one shoulder visible;
  the single-side fallback in `resolve()` covers the pure side view.
- Curl defaults are geometry estimates, not device measurements —
  re-tune after the on-device test.
- `source_indices` still lists both midpoint keypoints for quality gates;
  a far hip out of frame may still flag truncation in calibration.
  Revisit if side-view calibration is rejected for `trunc > 25%`.
