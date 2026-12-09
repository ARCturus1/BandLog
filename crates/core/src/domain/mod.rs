//! Общие DTO, пересекающие границу IPC / БД / UI.
//! Живут в обоих процессах — типы физически одни, ts-rs не нужен.

pub mod band;
pub mod intensity;
pub mod load;
