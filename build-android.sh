#!/usr/bin/env bash
# Assemble a self-contained Android APK (ARM64).
#
# Note: `cargo tauri android build` does NOT copy `build.frontendDist` into
# the Android project's assets — such an APK ships without UI. This script
# runs trunk, copies the bundle into gen/android assets, builds the APK,
# collects it into apk/, and cleans the staging copy afterwards (the files
# are already inside the APK; keeping them around only trips source scanners).
set -euo pipefail

cd "$(dirname "$0")"

ASSETS=src-tauri/gen/android/app/src/main/assets
APK_OUT=src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk

echo "==> Building frontend (trunk build --release)"
(cd crates/app && trunk build --release)

echo "==> Copying frontend bundle into Android assets"
mkdir -p "$ASSETS"
rm -f "$ASSETS"/*_bg.wasm
cp crates/app/dist/index.html crates/app/dist/*_bg.wasm \
   crates/app/dist/*.js crates/app/dist/*.css "$ASSETS"/

echo "==> Building APK (aarch64)"
(cd src-tauri && cargo tauri android build --target aarch64 --apk --ci)

echo "==> Collecting APK into apk/BandLog-release-arm64.apk"
mkdir -p apk
cp "$APK_OUT" apk/BandLog-release-arm64.apk

echo "==> Cleaning staging frontend copy (already inside the APK)"
rm -f "$ASSETS"/*_bg.wasm "$ASSETS"/*.js "$ASSETS"/index.html "$ASSETS"/*.css

echo "Done: apk/BandLog-release-arm64.apk"