use domain::entities::track::{IndexedTrack, Track};
use domain::errors::DomainError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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

    /// Like `scan_directory`, but a file whose fingerprint matches its entry
    /// in `known` is taken from it instead of being read again.
    fn scan_directory_indexed(
        &self,
        path: &Path,
        _known: &HashMap<PathBuf, IndexedTrack>,
    ) -> Result<Vec<IndexedTrack>, DomainError> {
        Ok(self
            .scan_directory(path)?
            .into_iter()
            .map(IndexedTrack::unstamped)
            .collect())
    }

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

/// Where the library index (tracks and file fingerprints) is kept between
/// launches.
pub trait LibraryIndexPort: Send + Sync {
    /// The saved entries; empty when there are none or they are unreadable.
    fn load(&self) -> Vec<IndexedTrack>;
    /// Replaces the saved entries, best effort.
    fn save(&self, entries: &[IndexedTrack]);
}
