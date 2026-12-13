//! BandLog core — чистый домен: расчёт нагрузки, интенсивность, DTO.
//! Без tauri / leptos / rusqlite — собирается и под wasm, и под натив.

pub mod domain;
pub mod error;
pub mod model;
pub mod rep_counter;
pub mod stats;

pub use domain::band::{BandSpec, CalibPoint};
pub use domain::intensity::{Intensity, IntensitySource};
pub use domain::load::{BandSel, Inventory, LoadInput, LoadResult, compute};
pub use error::{Error, IpcError};
