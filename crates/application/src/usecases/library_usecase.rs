use crate::ports::library_port::{Artwork, LibraryIndexPort, LibraryScannerPort};
use domain::entities::track::TrackId;
use domain::entities::track::{IndexedTrack, Track};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::collections::{HashMap, HashSet};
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
        self.scan_and_index_roots_indexed(primary, extra, None)
    }

    /// `scan_and_index_roots` helped by `index`: files unchanged since the
    /// last scan are not read again. The index then holds the new entries
    /// of every root scanned, and keeps the old entries of any other root
    /// (unreadable now, or no longer scanned), so they are not read again
    /// once it comes back.
    pub fn scan_and_index_roots_indexed(
        &self,
        primary: &Path,
        extra: &[PathBuf],
        index: Option<&dyn LibraryIndexPort>,
    ) -> Result<usize, DomainError> {
        let old = index.map(|i| i.load()).unwrap_or_default();
        let known: HashMap<PathBuf, IndexedTrack> = old
            .iter()
            .map(|e| (e.track.path.clone(), e.clone()))
            .collect();
        let mut scanned_roots: Vec<&Path> = Vec::new();
        let (mut entries, primary_err) = if primary.is_dir() {
            match self.scanner.scan_directory_indexed(primary, &known) {
                Ok(found) => {
                    scanned_roots.push(primary);
                    (found, None)
                }
                Err(e) => (Vec::new(), Some(e)),
            }
        } else {
            let e = DomainError::Io(format!("dossier introuvable : {}", primary.display()));
            (Vec::new(), Some(e))
        };
        for root in extra.iter().filter(|r| r.is_dir()) {
            remove_part_files(root);
            entries.extend(self.scanner.scan_directory_indexed(root, &known)?);
            scanned_roots.push(root);
        }
        let mut seen = HashSet::new();
        entries.retain(|e| seen.insert(e.track.id.clone()));
        let tracks: Vec<Track> = entries.iter().map(|e| e.track.clone()).collect();
        let count = tracks.len();
        {
            let mut repo = self.repository.write().unwrap();
            repo.clear()?;
            repo.save_many(tracks)?;
        }
        if let Some(index) = index {
            let kept = old.into_iter().filter(|e| {
                !scanned_roots.iter().any(|r| e.track.path.starts_with(r))
                    && seen.insert(e.track.id.clone())
            });
            let all: Vec<IndexedTrack> = entries.into_iter().chain(kept).collect();
            index.save(&all);
        }
        match primary_err {
            Some(e) => Err(e),
            None => Ok(count),
        }
    }

    /// The tracks of `index` under `primary` or one of `extra`, made the
    /// content of the library: what to show before the next scan ends.
    pub fn cached_tracks(
        &self,
        index: &dyn LibraryIndexPort,
        primary: &Path,
        extra: &[PathBuf],
    ) -> Vec<Track> {
        let mut seen = HashSet::new();
        let tracks: Vec<Track> = index
            .load()
            .into_iter()
            .map(|e| e.track)
            .filter(|t| {
                (t.path.starts_with(primary) || extra.iter().any(|r| t.path.starts_with(r)))
                    && seen.insert(t.id.clone())
            })
            .collect();
        let mut repo = self.repository.write().unwrap();
        if repo
            .clear()
            .and_then(|_| repo.save_many(tracks.clone()))
            .is_err()
        {
            return Vec::new();
        }
        tracks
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
