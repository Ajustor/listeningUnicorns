use crate::ports::library_port::{Artwork, LibraryScannerPort};
use domain::entities::track::Track;
use domain::entities::track::TrackId;
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::path::Path;
use std::sync::{Arc, RwLock};

pub struct LibraryUseCase {
    scanner: Arc<dyn LibraryScannerPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
}

impl LibraryUseCase {
    pub fn new(
        scanner: Arc<dyn LibraryScannerPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
    ) -> Self {
        Self {
            scanner,
            repository,
        }
    }

    /// Scan `path` and make it the content of the library (previous
    /// content is replaced).
    pub fn scan_and_index(&self, path: &Path) -> Result<usize, DomainError> {
        if !path.is_dir() {
            return Err(DomainError::Io(format!(
                "dossier introuvable : {}",
                path.display()
            )));
        }
        let tracks = self.scanner.scan_directory(path)?;
        let count = tracks.len();
        let mut repo = self.repository.write().unwrap();
        repo.clear()?;
        repo.save_many(tracks)?;
        Ok(count)
    }

    pub fn artwork(&self, id: &TrackId) -> Result<Option<Artwork>, DomainError> {
        let track = self.repository.read().unwrap().find_by_id(id)?;
        Ok(track.and_then(|t| self.scanner.read_artwork(&t.path)))
    }

    pub fn get_all_tracks(&self) -> Result<Vec<Track>, DomainError> {
        self.repository.read().unwrap().find_all()
    }

    pub fn search(&self, query: &str) -> Result<Vec<Track>, DomainError> {
        if query.is_empty() {
            return self.get_all_tracks();
        }
        self.repository.read().unwrap().search(query)
    }

    pub fn track_count(&self) -> usize {
        self.repository.read().unwrap().count().unwrap_or(0)
    }
}
