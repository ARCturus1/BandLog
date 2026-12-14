//! Shared DTO crossing the IPC / DB / UI boundary.
//! They live in both processes — the types are literally the same, no ts-rs needed.

pub mod band;
pub mod intensity;
pub mod load;
