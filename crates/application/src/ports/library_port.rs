use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::{Path, PathBuf};

/// Interface for scanning external or local sources to discover tracks.
pub trait LibraryScannerPort: Send + Sync {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError>;
    /// Scanne une liste de chemins (fichiers et/ou dossiers) et renvoie les pistes trouvées.
    fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError>;
    fn supported_extensions(&self) -> &[&str];
}
