use domain::entities::track::Track;
use std::path::PathBuf;

/// Où en est le fichier local d'un titre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Le fichier est lisible : complet, ou assez avancé pour commencer.
    Ready(PathBuf),
    /// Le début du titre n'est pas encore arrivé.
    Pending,
    /// Le titre ne peut pas être lu ; le message s'affiche tel quel.
    Failed(String),
}

/// Fournit le fichier à lire d'un titre, distant ou non.
pub trait MediaResolver: Send + Sync {
    /// Starts (or finds) the cached file of a remote track.
    fn resolve(&self, track: &Track) -> Resolved;
    /// The next track of the queue, fetched once the current one is complete.
    fn prefetch(&self, next: Option<&Track>);
}
