//! Fichiers du cache de streaming vus par le serveur de cast.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Un lecteur sans octet nouveau pendant ce délai abandonne : l'appareil de cast reçoit
/// une erreur plutôt qu'une attente sans fin.
pub const CAST_IDLE_LIMIT: Duration = Duration::from_secs(30);

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// Fichiers du cache de streaming vus par le serveur de cast.
pub trait GrowingMedia: Send + Sync {
    /// Lecteur de `path` s'il se télécharge encore, avec sa taille entière si connue ;
    /// `None` : fichier ordinaire (complet ou hors cache).
    fn open_growing(&self, path: &Path) -> Option<(Box<dyn ReadSeek>, Option<u64>)>;
    /// Part reçue de `path` (voir `StreamCache::received_share`).
    fn received_share(&self, path: &Path) -> Option<f64>;
    /// Les fichiers partagés : jamais effacés du cache tant qu'ils le sont. Appelé sous le
    /// verrou de la table de `MediaShare` : ne doit ni bloquer ni rappeler `MediaShare`.
    fn keep_shared(&self, paths: Vec<PathBuf>);
}
