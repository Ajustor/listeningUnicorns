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

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SourceError {
    #[error("serveur injoignable : {0}")]
    Unreachable(String),
    #[error("identifiants refusés")]
    Auth,
    #[error("introuvable sur le serveur")]
    NotFound,
    #[error("erreur du serveur : {0}")]
    Server(String),
    #[error("écriture impossible : {0}")]
    Io(String),
    #[error("annulé")]
    Cancelled,
    /// Message complet, déjà en français, affiché tel quel.
    #[error("{0}")]
    Plain(String),
}
