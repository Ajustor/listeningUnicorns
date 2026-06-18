use std::path::Path;
use std::sync::{Arc, RwLock};
use domain::entities::track::Track;
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::ports::library_port::LibraryScannerPort;

pub struct LibraryUseCase {
    scanner: Arc<dyn LibraryScannerPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
}

impl LibraryUseCase {
    pub fn new(
        scanner: Arc<dyn LibraryScannerPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
    ) -> Self {
        Self { scanner, repository }
    }

    pub fn scan_and_index(&self, path: &Path) -> Result<usize, DomainError> {
        let tracks = self.scanner.scan_directory(path)?;
        let count = tracks.len();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(count)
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
