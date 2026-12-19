//! What a context's port answers when it cannot do what it was asked.

use thiserror::Error;

/// The refusal of a context's port. `Refused` carries the stable error code the contract names.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PortError {
    #[error("refused with {code}: {message}")]
    Refused { code: String, message: String },
    #[error("no such record for the project")]
    NotFound,
    #[error("{0}")]
    Failed(String),
}

impl PortError {
    pub fn refused(code: &str, message: impl Into<String>) -> Self {
        Self::Refused {
            code: code.to_string(),
            message: message.into(),
        }
    }
}
