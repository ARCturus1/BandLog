//! BandLog core — the pure domain: load computation, intensity, DTO.
//! No tauri / leptos / rusqlite — builds both for wasm and native.

pub mod domain;
pub mod error;
pub mod filters;
pub mod model;
pub mod rep_counter;
pub mod stats;

pub use domain::band::{BandSpec, CalibPoint};
pub use domain::intensity::{Intensity, IntensitySource};
pub use domain::load::{BandSel, Inventory, LoadInput, LoadResult, compute};
pub use error::{Error, IpcError};
