use domain::errors::DomainError;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Résultat de recherche distant, indépendant du fournisseur (YouTube Music…).
#[derive(Debug, Clone)]
pub struct RemoteTrack {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub duration: Duration,
}

/// Port pour une source de musique distante. Implémenté côté infrastructure ;
/// aucune dépendance réseau/codec ne remonte ici.
pub trait RemoteSourcePort: Send + Sync {
    fn search(&self, query: &str) -> Result<Vec<RemoteTrack>, DomainError>;

    /// Télécharge l'audio (AAC/m4a, lisible par rodio) dans `dest_dir`, renvoie le chemin du fichier.
    fn fetch_audio(&self, url: &str, dest_dir: &Path) -> Result<PathBuf, DomainError>;
}
