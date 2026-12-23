//! Sticky side lock for paired (one-sided) exercises: which side the
//! detector watches this frame.

use super::types::Side;

/// Motion dominance ratio for the sticky side lock: the challenger side must
/// move at least this many times more than the locked side (plus a `min_motion`
/// floor) to take over. Damps frame-by-frame flapping during an arm change —
/// every flip resets the detector and swallows the rep in progress.
pub const SIDE_SWITCH_RATIO: f32 = 1.5;

/// Which side the paired detector should watch this frame — a sticky lock.
///
/// The locked side is KEPT while it is visible and fed every frame, even when
/// it stands still: the confirmation filters inside `RepDetector` need
/// consecutive frames at the extremes of the movement, and the extremes are
/// exactly the still frames. Gating the feed by per-frame motion (the old
/// `active_side`) starved those frames — slow reps never completed and the
/// top/bottom confirmations were silently lost.
///
/// A switch happens only on clear dominance: the challenger must be visible
/// and move at least `min_motion` AND at least `SIDE_SWITCH_RATIO` times the
/// locked side's motion (plus the floor again). With no lock, the side with
/// real motion is picked; a fully still frame picks nobody.
pub fn active_side_locked(
    locked: Option<Side>,
    left_visible: bool,
    right_visible: bool,
    left_move: f32,
    right_move: f32,
    min_motion: f32,
) -> Option<Side> {
    let dominates = |challenger: f32, held: f32| {
        challenger >= min_motion && challenger >= held * SIDE_SWITCH_RATIO + min_motion
    };
    // A side stays "in play" while it is visible OR its decayed motion is still
    // elevated. A momentary keypoint dropout (the wrist leaves the frame for a
    // frame or two mid-rep) must not read as "arm gone": otherwise the lock
    // flips to the resting arm and back on every dropout, and each flip resets
    // the detector, so no repetition ever completes.
    let l_in_play = left_visible || left_move >= min_motion;
    let r_in_play = right_visible || right_move >= min_motion;
    match locked {
        Some(Side::Left) if l_in_play => {
            if r_in_play && dominates(right_move, left_move) {
                Some(Side::Right)
            } else {
                Some(Side::Left)
            }
        }
        Some(Side::Right) if r_in_play => {
            if l_in_play && dominates(left_move, right_move) {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
        // No usable lock (None, or the locked side neither visible nor moving):
        // pick by motion; a single in-play side is used even when still, so its
        // frames keep feeding the detector.
        _ => match (l_in_play, r_in_play) {
            (true, true) => {
                if left_move >= min_motion && left_move >= right_move {
                    Some(Side::Left)
                } else if right_move >= min_motion {
                    Some(Side::Right)
                } else {
                    None
                }
            }
            (true, false) => Some(Side::Left),
            (false, true) => Some(Side::Right),
            (false, false) => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_lock_keeps_the_side_while_still() {
        // The locked side is kept even when both sides stand still — the feed
        // must continue so the confirmation filters can complete at the
        // movement extremes.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 0.1, 1.0),
            Some(Side::Left)
        );
        assert_eq!(
            active_side_locked(Some(Side::Right), true, true, 0.1, 0.1, 1.0),
            Some(Side::Right)
        );
    }

    #[test]
    fn sticky_lock_switches_on_clear_dominance() {
        // Right moves strongly, Left stands still: switch.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 2.0, 1.0),
            Some(Side::Right)
        );
        // Left locked, Right moves but not dominantly (below the floor and
        // below the ratio): keep Left — an arm-change jitter must not flip.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 2.0, 2.5, 1.0),
            Some(Side::Left)
        );
        // Challenger below the motion floor: keep the locked side.
        assert_eq!(
            active_side_locked(Some(Side::Left), true, true, 0.1, 0.9, 1.0),
            Some(Side::Left)
        );
    }

    #[test]
    fn sticky_lock_falls_through_when_locked_side_is_lost() {
        // Locked Left disappeared: pick the visible Right even when still.
        assert_eq!(
            active_side_locked(Some(Side::Left), false, true, 0.0, 0.0, 1.0),
            Some(Side::Right)
        );
        // No lock, both visible and still: nobody is picked.
        assert_eq!(active_side_locked(None, true, true, 0.2, 0.2, 1.0), None);
        // No lock, Left moves: picked by motion.
        assert_eq!(
            active_side_locked(None, true, true, 1.5, 0.2, 1.0),
            Some(Side::Left)
        );
    }

    #[test]
    fn sticky_lock_holds_through_a_keypoint_dropout() {
        // The locked Right wrist leaves the frame for a moment (not visible) but
        // its decayed motion is still high: the lock must HOLD Right, not flip to
        // the resting Left. Flipping on every dropout would reset the detector
        // mid-rep so no repetition ever completes.
        assert_eq!(
            active_side_locked(Some(Side::Right), true, false, 0.5, 6.0, 1.0),
            Some(Side::Right)
        );
        // Once the locked side is neither visible nor moving (motion decayed
        // below the floor), the lock is released and the visible side is picked
        // — a genuine arm change still switches.
        assert_eq!(
            active_side_locked(Some(Side::Right), true, false, 1.5, 0.5, 1.0),
            Some(Side::Left)
        );
    }
}
