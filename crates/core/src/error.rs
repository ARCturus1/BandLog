use serde::{Deserialize, Serialize};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("резинка не найдена: {0}")]
    BandNotFound(String),
    #[error("некорректные данные: {0}")]
    Invalid(String),
}

/// Ошибки, сериализуемые через IPC.
#[derive(thiserror::Error, Debug, Serialize, Deserialize)]
pub enum IpcError {
    #[error("резинка не найдена: {0}")]
    BandNotFound(String),
    #[error("некорректные данные: {0}")]
    Invalid(String),
}

impl From<Error> for IpcError {
    fn from(e: Error) -> Self {
        match e {
            Error::BandNotFound(id) => IpcError::BandNotFound(id),
            Error::Invalid(s) => IpcError::Invalid(s),
        }
    }
}
