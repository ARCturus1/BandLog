//! Repetition counter by joint angle.
//!
//! Pure Rust with no browser dependencies: takes an angle (degrees)
//! and monotonic time; a hysteresis state machine counts repetitions.
//! Tested on desktop with synthetic trajectories.
//!
//! Split into focused submodules: [`types`] (shared vocabulary), [`angle`]
//! (joint-angle geometry), [`gate`] (hand-travel confirmation), [`detector`]
//! (the counting state machine), [`calibration`] (threshold derivation from
//! samples), [`cycle`] (calibration rep counter), [`side`] (paired-exercise
//! side lock) and [`guards`] (approach / axis-view guards). The re-exports
//! below keep the historical `rep_counter::*` import path stable.

mod angle;
mod calibration;
mod cycle;
mod detector;
mod gate;
mod guards;
mod side;
mod types;

pub use angle::*;
pub use calibration::*;
pub use cycle::*;
pub use detector::*;
pub use gate::*;
pub use guards::*;
pub use side::*;
pub use types::*;
