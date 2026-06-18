use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::Path;

/// Interface for scanning external or local sources to discover tracks.
pub trait LibraryScannerPort: Send + Sync {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError>;
    fn supported_extensions(&self) -> &[&str];
}
