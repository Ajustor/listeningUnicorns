use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::library_organizer;
use crate::playlist;
use crate::ports::file_import_port::FileImportPort;
use crate::ports::library_port::LibraryScannerPort;

pub struct LibraryUseCase {
    scanner: Arc<dyn LibraryScannerPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
    importer: Arc<dyn FileImportPort>,
}

impl LibraryUseCase {
    pub fn new(
        scanner: Arc<dyn LibraryScannerPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
        importer: Arc<dyn FileImportPort>,
    ) -> Self {
        Self { scanner, repository, importer }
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

    /// Ajoute des fichiers/dossiers à la bibliothèque (sans déplacer les fichiers).
    pub fn add_paths(&self, paths: &[PathBuf]) -> Result<usize, DomainError> {
        let tracks = self.scanner.scan_paths(paths)?;
        let count = tracks.len();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(count)
    }

    /// Copie les fichiers dans la bibliothèque gérée (`Artiste/Album/NN - Titre.ext`) puis indexe.
    pub fn import_into_library(&self, paths: &[PathBuf], root: &Path) -> Result<usize, DomainError> {
        let sources = self.scanner.scan_paths(paths)?;
        let mut copied = Vec::new();
        for track in &sources {
            let desired = root.join(library_organizer::target_relative_path(track));
            if let Some(parent) = desired.parent() {
                self.importer.ensure_dir(parent)?;
            }
            let target = library_organizer::unique_path(desired, |p| self.importer.path_exists(p));
            self.importer.copy_file(&track.path, &target)?;
            copied.push(target);
        }
        self.add_paths(&copied)
    }

    /// Importe une playlist `.m3u`/`.pls`. Renvoie (ids des pistes dans l'ordre, nb d'entrées
    /// introuvables sur le disque).
    pub fn import_playlist(&self, playlist_path: &Path) -> Result<(Vec<TrackId>, usize), DomainError> {
        let content = self.importer.read_to_string(playlist_path)?;
        let base = playlist_path.parent().unwrap_or(Path::new("."));
        let ext = playlist_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let entries = if ext == "pls" {
            playlist::parse_pls(&content)
        } else {
            playlist::parse_m3u(&content)
        };
        let resolved: Vec<PathBuf> = entries
            .iter()
            .filter_map(|e| playlist::resolve_entry(e, base))
            .collect();
        let total = resolved.len();
        let paths: Vec<PathBuf> = resolved
            .into_iter()
            .filter(|p| self.importer.path_exists(p))
            .collect();
        let not_found = total - paths.len();
        let tracks = self.scanner.scan_paths(&paths)?;
        let ids: Vec<TrackId> = tracks.iter().map(|t| t.id.clone()).collect();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok((ids, not_found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::file_import_port::FileImportPort;
    use crate::ports::library_port::LibraryScannerPort;
    use domain::entities::track::{Track, TrackId};
    use domain::repositories::track_repository::TrackRepository;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct FakeScanner;
    impl LibraryScannerPort for FakeScanner {
        fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
            self.scan_paths(&[path.to_path_buf()])
        }
        fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
            Ok(paths
                .iter()
                .map(|p| {
                    let mut t = Track::new(
                        p.file_stem().unwrap().to_string_lossy().to_string(),
                        "Artist",
                        "Album",
                        p.clone(),
                    );
                    t.id = TrackId::from_path(p);
                    t
                })
                .collect())
        }
        fn supported_extensions(&self) -> &[&str] {
            &["mp3"]
        }
    }

    #[derive(Default)]
    struct FakeImporter {
        copies: Mutex<Vec<(PathBuf, PathBuf)>>,
        files: Mutex<HashMap<PathBuf, String>>, // pour read_to_string
    }
    impl FileImportPort for FakeImporter {
        fn ensure_dir(&self, _dir: &Path) -> Result<(), DomainError> {
            Ok(())
        }
        fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError> {
            self.copies.lock().unwrap().push((from.to_path_buf(), to.to_path_buf()));
            Ok(())
        }
        fn path_exists(&self, _path: &Path) -> bool {
            false
        }
        fn read_to_string(&self, path: &Path) -> Result<String, DomainError> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| DomainError::Io("absent".into()))
        }
    }

    fn repo() -> Arc<RwLock<dyn TrackRepository>> {
        use domain::entities::track::Track as T;
        #[derive(Default)]
        struct MemRepo {
            map: HashMap<TrackId, T>,
        }
        impl TrackRepository for MemRepo {
            fn find_by_id(&self, id: &TrackId) -> Result<Option<T>, DomainError> {
                Ok(self.map.get(id).cloned())
            }
            fn find_all(&self) -> Result<Vec<T>, DomainError> {
                Ok(self.map.values().cloned().collect())
            }
            fn search(&self, _q: &str) -> Result<Vec<T>, DomainError> {
                Ok(vec![])
            }
            fn save(&mut self, t: T) -> Result<(), DomainError> {
                self.map.insert(t.id.clone(), t);
                Ok(())
            }
            fn save_many(&mut self, tracks: Vec<T>) -> Result<(), DomainError> {
                for t in tracks {
                    self.map.insert(t.id.clone(), t);
                }
                Ok(())
            }
            fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
                self.map.remove(id);
                Ok(())
            }
            fn count(&self) -> Result<usize, DomainError> {
                Ok(self.map.len())
            }
        }
        Arc::new(RwLock::new(MemRepo::default()))
    }

    #[test]
    fn import_into_library_copies_and_indexes() {
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(Arc::new(FakeScanner), repo(), importer.clone());
        let n = uc
            .import_into_library(&[PathBuf::from("/src/Song.mp3")], Path::new("/lib"))
            .unwrap();
        assert_eq!(n, 1);
        let copies = importer.copies.lock().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].0, PathBuf::from("/src/Song.mp3"));
        assert_eq!(
            copies[0].1,
            PathBuf::from("/lib").join("Artist").join("Album").join("Song.mp3")
        );
        assert_eq!(uc.track_count(), 1);
    }

    #[test]
    fn import_playlist_returns_ordered_ids() {
        let importer = Arc::new(FakeImporter::default());
        importer.files.lock().unwrap().insert(
            PathBuf::from("/lists/p.m3u"),
            "a.mp3\nb.mp3\n".to_string(),
        );
        // path_exists renvoie false par défaut ; on l'accepte : on teste le passage
        // par scan_paths sur les chemins résolus. On surcharge donc l'existence :
        struct AlwaysExists(Arc<FakeImporter>);
        impl FileImportPort for AlwaysExists {
            fn ensure_dir(&self, d: &Path) -> Result<(), DomainError> {
                self.0.ensure_dir(d)
            }
            fn copy_file(&self, f: &Path, t: &Path) -> Result<(), DomainError> {
                self.0.copy_file(f, t)
            }
            fn path_exists(&self, _p: &Path) -> bool {
                true
            }
            fn read_to_string(&self, p: &Path) -> Result<String, DomainError> {
                self.0.read_to_string(p)
            }
        }
        let uc = LibraryUseCase::new(Arc::new(FakeScanner), repo(), Arc::new(AlwaysExists(importer)));
        let (ids, not_found) = uc.import_playlist(Path::new("/lists/p.m3u")).unwrap();
        assert_eq!(not_found, 0);
        assert_eq!(ids.len(), 2);
        // Les ids sont dérivés des chemins résolus comme dans le code (résolution
        // relative à `base`), ce qui rend l'assertion indépendante du séparateur de
        // chemin de la plateforme (`/` sous Unix, `\` sous Windows).
        let base = Path::new("/lists");
        assert_eq!(ids[0], TrackId::from_path(&base.join("a.mp3")));
        assert_eq!(ids[1], TrackId::from_path(&base.join("b.mp3")));
    }
}
