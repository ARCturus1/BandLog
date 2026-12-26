//! Body side for paired (one-sided) exercises.

/// Body side — for paired (one-sided) exercises: press/row/curl performed
/// with one arm, then the other; the set records the sum. Paired counting is
/// per-limb — each side has its own rep counter (see the detection loop's
/// `CountState`) — so no "active side" is picked at runtime and a hand change
/// never resets a counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}
