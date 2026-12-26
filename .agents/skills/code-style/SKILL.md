---
name: code-style
description: BandLog code conventions — no magic numbers or string literals; extract meaningful values into named, documented constants. Use when writing, reviewing, or refactoring Rust/Leptos code in this repository.
---

# Code style for BandLog

## Main rules

1. **No magic numbers or string literals.** Meaningful values — domain
   thresholds, counts, durations, timeouts, polling intervals, camera/pose
   constants, UI hints, labels, messages — must be **named constants**, not bare
   literals scattered through the code. If a reader would have to ask "what is
   this number/text?", it belongs in a constant.
2. **Name + document every constant.** `const NAME: Type = value;` in
   `SCREAMING_SNAKE_CASE`, with a short doc comment (`///`) saying what it is
   and why it has that value.
3. **Place constants near their use.** At the top of the module, or directly
   above the function/component that uses them. Keep related constants grouped.
4. **Visibility as needed.** Default to private `const`; use `pub const` only
   when another module genuinely needs it (e.g. `MIN_SCORE`, `KEYPOINT_COUNT`
   are shared across `trainer` submodules).
5. **Structural literals are exempt.** Values with no domain meaning may stay
   inline: `0`, `1`, `true`/`false`, range bounds like `1..=N`, unit conversions
   like `* 100.0` for a percentage. The rule targets semantic values, not
   arithmetic scaffolding.

## Examples

```rust
// Bad — the meaning of 17 / 3 / 1000 / the hint string is hidden.
if kps.len() >= 17 && (0..17).all(|i| kps[i].score >= 0.3) { /* … */ }
for i in (1..=3u8).rev() { sleep_ms(1000).await; }
info.set("Отойдите, чтобы всё тело было в кадре…".into());

// Good — each value is named, documented, and reusable.
/// Number of MoveNet body keypoints (COCO order). The pre-session readiness
/// gate requires all of them to be visible before the countdown starts.
pub const KEYPOINT_COUNT: usize = 17;
/// Readiness countdown hold duration in seconds, shown over the camera as 3→1.
const COUNTDOWN_SECS: u8 = 3;
/// One countdown tick lasts this many milliseconds.
const COUNTDOWN_TICK_MS: u32 = 1000;
/// Hint shown while waiting for the user to step back until the whole body is
/// in frame (all keypoints visible).
const READY_HINT: &str = "Отойдите, чтобы всё тело было в кадре…";
```

## Why

Magic numbers/strings make code hard to read, slow to tune, and easy to let
drift (the same threshold copy-pasted in several places diverges). Named
constants are self-documenting, and a value changes in exactly one spot.

## Checklist before finishing a change

- [ ] No bare semantic literals left in the diff (numbers, durations, hints).
- [ ] Each new constant has a doc comment and a `SCREAMING_SNAKE_CASE` name.
- [ ] Constants sit next to the code that uses them.
- [ ] `cargo fmt --all` + `cargo clippy --workspace --all-targets` clean.