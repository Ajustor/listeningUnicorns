use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::Path;

/// Embedded or side-car artwork for a track.
#[derive(Debug, Clone)]
pub struct Artwork {
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// Interface for scanning external or local sources to discover tracks.
pub trait LibraryScannerPort: Send + Sync {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError>;
    fn supported_extensions(&self) -> &[&str];

    /// Track read from the single file at `path`, if it is a supported
    /// audio file.
    fn read_track(&self, _path: &Path) -> Option<Track> {
        None
    }

    /// Artwork of the audio file at `path`, if any.
    fn read_artwork(&self, _path: &Path) -> Option<Artwork> {
        None
    }
}
