---
name: commit-style
description: Commit message conventions for the BandLog project — English conventional-commit messages with crate scopes, logical grouping, and pre-commit checks. Use for any commit in this repository.
---

# Commit style for BandLog

## Main rules

1. **Messages in English only.** Hard project rule (owner decision, 2026-06-12).
2. **Format:** `type(scope): summary` — conventional commits. Scope = crate or
   workspace area: `core`, `db`, `app`, `pose`, `tauri`; inside `app` — the
   submodule name (`trainer`). For repo-wide changes the scope is omitted
   (`docs: ...`).
3. **Types:** `feat`, `fix`, `refactor`, `test`, `docs`, `chore`.
4. **Subject:** imperative mood, ≤ 72 characters, no trailing period. Details
   go in the body: blank line after the subject, then a what/why list.
5. **One commit = one logical topic.** Split mixed work into separate commits
   (`docs` / `refactor` / `test` / `fix`). Order commits so each one builds:
   dependencies first (`core` → `db` → `tauri` → `app`).
6. **Review references:** when a commit closes an analysis item, cite it
   (e.g. `review item C1`, `IMPROVEMENTS A2`).

## Examples (real repository history)

```text
docs: improvements plan IMPROVEMENTS.md (sections C/A/B/D, completion status)
refactor(core): split rep_counter.rs (2083 lines) into a 9-module directory; public API preserved via re-exports
fix(core): domain validation for drafts (BandDraft/ExerciseDraft/CalibrationArgs)
test(pose): unit tests for letterbox_into/decode without ONNX
fix(db): atomic save_all_sets, affected-row checks, finished-only dashboard, e1RM via stats, corrupted-JSON signals
refactor(app): trainer - split detection/{mod,support}, extract share.rs, pure webview helper, settings-toggle error surfacing
feat(tauri): save_all_sets command, typed IPC errors, NNAPI crash guard extracted to nnapi.rs with tests
fix(app): IPC error banners in views, history pagination, RIR "3+" maps to Light
```

## Never commit

- Build artifacts: `apk/`, `crates/app/dist/`, `src-tauri/gen/android/` build
  directories — already gitignored; never force them into the index.
- Secrets: `bandlog-release.keystore`, `keystore.properties` — never add them
  to the index or history, not even with force.

## Before committing

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets` — 0 warnings
- `cargo test --workspace` — all green
- UI changes: owner verifies on-device first (Android APK via
  `build-android.sh`).
- **Do not merge or push without explicit permission** — merging is a separate
  decision.

## Legacy style

Older history contains messages like `Trainer: disable approach guard for OHP
one`, `Fix detection: ...`. Use the conventional style above for new commits;
do not propagate the legacy style.