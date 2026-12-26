//! Shape-based repetition counting: each exercise is described by WHAT is
//! tracked (a body point), relative to WHAT (a reference point), along WHICH
//! axis, and which STATIC points must stay in their zones for a rep to count.
//!
//! Replaces the old joint-angle counter: the per-frame signal is the stroke
//! coordinate (the tracked point's displacement from its reference, projected
//! on the motion axis and normalized by a bone length — camera-distance
//! invariant), and a repetition counts only when the static conditions hold
//! AND the stroke completes its hysteresis cycle. Junk movements (bent limbs
//! that never travel, walking toward the camera) no longer fake a rep.
//!
//! Pure Rust with no browser dependencies; tested on desktop with synthetic
//! keypoints. Submodules: [`points`] (body points), [`spec`] (the description
//! format), [`measure`] (per-frame stroke + statics), [`counter`] (the
//! hysteresis state machine), [`calibration`] (thresholds, motion vector,
//! static band), [`cycle`] (calibration rep counter), [`guards`] (axis-view),
//! [`side`] (paired side lock), [`seed`] (the built-in catalog).

pub mod calibration;
pub mod counter;
pub mod cycle;
pub mod guards;
pub mod measure;
pub mod points;
pub mod seed;
pub mod side;
pub mod spec;

pub use calibration::*;
pub use counter::*;
pub use cycle::*;
pub use guards::*;
pub use measure::*;
pub use points::*;
pub use seed::{ShapeSeed, seeded_shapes};
pub use side::*;
pub use spec::*;
