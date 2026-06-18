use thiserror::Error;

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("Track not found: {0}")]
    NotFound(String),
    #[error("Audio error: {0}")]
    Audio(String),
    #[error("IO error: {0}")]
    Io(String),
    #[error("Metadata error: {0}")]
    Metadata(String),
    #[error("Storage error: {0}")]
    Storage(String),
}
