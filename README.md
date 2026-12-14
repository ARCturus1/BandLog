# BandLog

A strength-training log for elastic resistance bands. It computes the load in
kg taking band stretch into account, tracks workout history, intensity
(light / moderate / heavy), statistics and tonnage. Everything is written in
Rust: the backend is a native Tauri 2 app, the UI is Leptos CSR (WASM), and
the database is SQLite.

## Features

- **Workout sessions** — start/finish, set logging, intensity selection
  (L/M/H) set manually or inferred from RIR
- **Bands** — inventory with a "spec sheet" (min/max force), calibration
  points (stretch → kg) with linear interpolation
- **Load computation** — working / peak / bottom load per set including
  bands, cached in history (doesn't drift when recalibration changes)
- **Exercises** — a catalog of reference strength movements plus custom ones
- **History and analytics** — workout list, per-exercise history, dashboard:
  tonnage, weekly intensity balance
- **Pose trainer** — form estimation from a camera frame (MoveNet SinglePose
  Lightning, ONNX Runtime, 17 body keypoints)

## Project structure

```text
BandLog/
├─ Cargo.toml          # workspace
├─ crates/
│  ├─ core/            # pure domain: load computation, intensity, statistics
│  ├─ db/              # rusqlite (bundled) + migrations + repositories
│  ├─ pose/            # pose inference (MoveNet ONNX) for the trainer
│  └─ app/             # frontend: Leptos 0.8 CSR → WASM (trunk)
├─ src-tauri/          # native shell: Tauri commands, AppState
│  └─ gen/android/     # Android project (gradle), signing
└─ apk/                # built APKs
```

## Requirements

- Rust (stable, edition 2024)
- [trunk](https://trunkrs.dev/) — WASM frontend builder
- [wasm-opt](https://github.com/WebAssembly/binaryen) (Binaryen) in `PATH` — required
  for release size optimization. Without it trunk silently falls back to `-O`
  (speed) instead of `-Oz` (size), and the WASM bundle grows several-fold
- cargo-tauri (`cargo install tauri-cli`)
- For Android: Android SDK + NDK, targets `aarch64-linux-android`
  (and/or `armv7-linux-androideabi`), JDK

## Building

### Desktop (dev)

```bash
cargo tauri dev
```

### Desktop (release)

```bash
cargo tauri build
```

### Tests

```bash
cargo test   # core + db
```

### Android

```bash
cd src-tauri

# release, ARM64 only
cargo tauri android build --target aarch64 --apk --ci

# ARMv7
cargo tauri android build --target armv7 --apk --ci
```

The APK is produced under `src-tauri/gen/android/app/build/outputs/apk/…/release/`.
Finished builds are kept in `apk/` (debug, release-arm64, release-armv7).

Release signing: `src-tauri/gen/android/keystore.properties` (gitignored)
pointing to the `bandlog-release.keystore` and its passwords. Without it the
release build stays unsigned.

## Known issues / v2 roadmap

Not in the MVP yet (from `PLAN_IMPL.md` and `plan.md`):

- **Analytics charts** — stretch-% and working-point progression per exercise,
  tonnage graphs, RIR dynamics, e1RM (currently plain CSS bars, no chart
  library)
- **Workout programs / templates** — a prebuilt split that can be expanded
  into a session in one tap
- **Calibrator wizard** — "stretch the band to point X, enter the dynamometer
  reading" to build the tension curve
- **Export / backup** — JSON + CSV export, auto-backup to a separate folder
- **Settings** — units (kg/lbs), rest-timer duration, RIR shortcuts
- **Recovery recommendations** — hints based on training load
- **Mobile polish** — haptics on the rest timer, wake lock during a session
  (mobile APK builds already work)

## License

Personal project; no license chosen yet.