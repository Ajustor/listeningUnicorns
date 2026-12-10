use crate::ports::library_port::{Artwork, LibraryScannerPort};
use domain::entities::track::Track;
use domain::entities::track::TrackId;
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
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
        self.scan_and_index_roots(path, &[])
    }

    /// Scan the `primary` folder plus every existing `extra` root and make
    /// the union (deduplicated by track id) the content of the library.
    /// Interrupted downloads (`*.part`) are removed from the extra roots
    /// first. When `primary` cannot be read, the extra roots still become
    /// the library and the error is returned afterwards.
    pub fn scan_and_index_roots(
        &self,
        primary: &Path,
        extra: &[PathBuf],
    ) -> Result<usize, DomainError> {
        let (mut tracks, primary_err) = if primary.is_dir() {
            match self.scanner.scan_directory(primary) {
                Ok(tracks) => (tracks, None),
                Err(e) => (Vec::new(), Some(e)),
            }
        } else {
            let e = DomainError::Io(format!("dossier introuvable : {}", primary.display()));
            (Vec::new(), Some(e))
        };
        for root in extra.iter().filter(|r| r.is_dir()) {
            remove_part_files(root);
            tracks.extend(self.scanner.scan_directory(root)?);
        }
        let mut seen = HashSet::new();
        tracks.retain(|t| seen.insert(t.id.clone()));
        let count = tracks.len();
        {
            let mut repo = self.repository.write().unwrap();
            repo.clear()?;
            repo.save_many(tracks)?;
        }
        match primary_err {
            Some(e) => Err(e),
            None => Ok(count),
        }
    }

    /// Add (or refresh) a single file in the library without rescanning.
    pub fn index_file(&self, path: &Path) -> Result<Track, DomainError> {
        let track = self.scanner.read_track(path).ok_or_else(|| {
            DomainError::Metadata(format!("fichier non pris en charge : {}", path.display()))
        })?;
        self.repository.write().unwrap().save(track.clone())?;
        Ok(track)
    }

    /// Delete the file from disk and drop it from the library. A file that
    /// is already gone still leaves the library.
    pub fn remove_file(&self, path: &Path) -> Result<(), DomainError> {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(DomainError::Io(e.to_string())),
        }
        self.repository
            .write()
            .unwrap()
            .delete(&TrackId::from_path(path))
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

fn remove_part_files(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            remove_part_files(&p);
        } else if p.extension().is_some_and(|x| x == "part") {
            let _ = std::fs::remove_file(&p);
        }
    }
}
